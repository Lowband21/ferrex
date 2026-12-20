//! Private bounded model feedback; audit/public failures use only typed codes/counts.
use super::*;
use crate::query::discovery_logic::DiscoveryLogicValidationError;

#[path = "planner_schema.rs"]
mod planner_schema;

pub(super) struct ValidatedDraft {
    pub plan: DiscoveryQueryPlan,
    pub intent_coverage: Option<Value>,
}

pub(super) struct Rejection {
    pub reason: DiscoveryFailureReason,
    pub counts: DiscoveryFailureDetails,
    pub feedback: Value,
    pub needs_tools: bool,
}
impl Rejection {
    pub fn new(
        reason: DiscoveryFailureReason,
        diagnostic: impl ToString,
    ) -> Self {
        Self {
            reason,
            counts: Default::default(),
            feedback: json!({"category":"query_plan_validation","reason":reason,"error":redacted_excerpt(&diagnostic.to_string(),256)}),
            needs_tools: false,
        }
    }
    fn logic(error: DiscoveryLogicValidationError) -> Self {
        let mut rejected = Self::new(error.reason, error.source);
        rejected.counts = error.diagnostics.safe_counts();
        rejected.feedback["predicates"] = error.diagnostics.model_feedback();
        rejected
    }
    pub fn failure(&self, repairs: usize, dispatches: usize) -> MediaError {
        let mut details = self.counts.clone();
        details.validation_repairs = Some(repairs as u8);
        details.model_dispatches = Some(dispatches as u16);
        MediaError::DiscoveryFailed(
            DiscoveryFailure::new(
                DiscoveryFailureKind::ProviderOutput,
                DiscoveryFailureStage::Planning,
                true,
                details,
            )
            .with_reason(self.reason),
        )
    }
    pub fn audit(
        &self,
        repairs: usize,
        dispatches: usize,
        repair_available: bool,
    ) -> Value {
        let mut counts = self.counts.clone();
        counts.validation_repairs = Some(repairs as u8);
        counts.model_dispatches = Some(dispatches as u16);
        let mut audit = json!({"stage":"planning","reason":self.reason,"details":counts,"repair_available":repair_available});
        // These paths and keywords originate in the canonical server schema.
        // Do not persist instance paths, model values or the private diagnostic.
        if let Some(issues) = self.feedback["schema"]["issues"].as_array() {
            audit["schema_issues"] = json!(issues.iter().take(8).map(|issue|
                json!({"schema_path":issue["schema_path"],"keyword":issue["keyword"]})
            ).collect::<Vec<_>>());
        }
        audit
    }
}

/// No repository/provider/authority errors enter this function. Explicit plan
/// conflicts are model draft errors and share bounded repairs. True request
/// validation errors remain outside this adapter; no authority/storage I/O occurs.
pub(super) fn validate_draft(
    content: Option<&str>,
    request: &DiscoveryRequest,
    accepted: &[QueryExpression],
    resolved: &std::collections::BTreeSet<(String, i64)>,
    coverage: &planner_coverage::Obligations,
) -> Result<std::result::Result<ValidatedDraft, Rejection>> {
    validate_discovery_request(request)?;
    let value: Value = match content.and_then(|s| serde_json::from_str(s).ok())
    {
        Some(value) => value,
        None => {
            return Ok(Err(Rejection::new(
                DiscoveryFailureReason::PlanSchema,
                "Planner omitted a complete JSON query plan",
            )));
        }
    };
    let schema = coverage.schema();
    if let Err(error) =
        IntelligenceJsonSchema::new("ferrex_query_plan", schema.clone())
            .validate(&value)
    {
        let mut rejected =
            Rejection::new(DiscoveryFailureReason::PlanSchema, error);
        rejected.feedback["schema"] = planner_schema::feedback(&value, &schema);
        return Ok(Err(rejected));
    }
    let (value, source_refs) = coverage.project(value);
    let draft: DiscoveryQueryPlan = match serde_json::from_value(value.clone())
    {
        Ok(plan) => plan,
        Err(error) => {
            let mut rejected =
                Rejection::new(DiscoveryFailureReason::PlanSchema, error);
            rejected.feedback["schema"] =
                planner_schema::feedback(&value, &plan_schema());
            return Ok(Err(rejected));
        }
    };
    // Independently report evidence bindings alongside structural diagnostics.
    // Only bounded, individually valid expressions enter this private report.
    let extras = if let Some(logic) = &draft.logic {
        if logic.deterministic_filters.len() <= 128
            && logic
                .deterministic_filters
                .iter()
                .all(|f| f.id.len() <= 64 && f.expression.validate().is_ok())
        {
            let mut entities = std::collections::BTreeSet::new();
            for filter in &logic.deterministic_filters {
                expression_entity_ids(&filter.expression, &mut entities);
            }
            let unresolved: Vec<_> =
                entities.difference(resolved).cloned().collect();
            Some((unbound_filter_report(logic, accepted)?, unresolved))
        } else {
            None
        }
    } else {
        None
    };
    let authored_conflicts = !draft.conflicts.is_empty();
    let validated =
        crate::application::discovery_constraints::validate_plan_detailed(
            draft, request,
        );
    let mut rejection = None;
    let plan = match validated {
        Ok(plan) => Some(plan),
        Err(error) => {
            if !matches!(&error.source, MediaError::InvalidMedia(_))
                && !(authored_conflicts
                    && error.reason == DiscoveryFailureReason::PlanStructure
                    && matches!(&error.source, MediaError::Conflict(_)))
            {
                return Err(error.source);
            }
            let mut rejected = Rejection::new(error.reason, error.source);
            rejected.counts = error.diagnostics.safe_counts();
            rejected.feedback["predicates"] =
                error.diagnostics.model_feedback();
            rejection = Some(rejected);
            None
        }
    };
    if rejection.is_none()
        && let Some(logic) = plan.as_ref().and_then(|p| p.logic.as_ref())
    {
        if let Err(error) =
            logic.validate_expression_bindings_detailed(accepted)
        {
            rejection = Some(Rejection::logic(error));
        } else {
            rejection = validate_scope(logic, request, &request.prompt).err();
        }
    }
    if let Some((bindings, unresolved)) = extras {
        if !unresolved.is_empty() && rejection.is_none() {
            rejection = Some(Rejection::new(
                DiscoveryFailureReason::UnresolvedEntity,
                "Resolve every used identity through the approved entity_lookup; memory is not authorized lookup evidence",
            ));
        }
        if let Some(rejected) = rejection.as_mut() {
            if !bindings.is_null() {
                rejected.counts.unbound_filters =
                    bindings["unbound_filter_count"]
                        .as_u64()
                        .map(|n| n.min(u16::MAX as u64) as u16);
                rejected.feedback["expression_bindings"] = bindings;
                rejected.needs_tools = true;
            }
            if !unresolved.is_empty() {
                rejected.counts.unresolved_entities =
                    Some(unresolved.len().min(u16::MAX as usize) as u16);
                rejected.feedback["unresolved_entities"] = json!({"count":unresolved.len(),"entities":unresolved.iter().take(4).map(|(kind,id)|json!({"kind":kind,"id":id})).collect::<Vec<_>>(),"omitted_count":unresolved.len().saturating_sub(4)});
                rejected.needs_tools = true;
            }
        }
    }
    if let Some(rejected) = rejection {
        return Ok(Err(rejected));
    }
    let plan = plan.expect("validated plan");
    let receipt = match coverage.validate(&plan, &source_refs) {
        Ok(receipt) => receipt,
        Err(rejected) => return Ok(Err(rejected)),
    };
    let intent_coverage =
        receipt.map(|receipt| receipt.audit(&plan)).transpose()?;
    Ok(Ok(ValidatedDraft {
        plan,
        intent_coverage,
    }))
}

pub(super) fn validate_scope(
    logic: &crate::query::discovery_logic::DiscoveryPlanLogic,
    request: &DiscoveryRequest,
    scope_text: &str,
) -> std::result::Result<(), Rejection> {
    let kinds = validate_credit_scope(logic, request)?;
    logic
        .validate_explicit_media_kind_clauses_detailed(scope_text, &kinds)
        .map_err(Rejection::logic)
}

pub(super) fn validate_credit_scope(
    logic: &crate::query::discovery_logic::DiscoveryPlanLogic,
    request: &DiscoveryRequest,
) -> std::result::Result<Vec<IntelligenceMediaKind>, Rejection> {
    let kinds: Vec<_> = request
        .filters
        .media_kinds
        .iter()
        .map(|k| match k {
            LabMediaKind::Movie => IntelligenceMediaKind::Movie,
            LabMediaKind::Series => IntelligenceMediaKind::Series,
        })
        .collect();
    logic
        .validate_credit_scope_branches_detailed(&kinds)
        .map_err(Rejection::logic)?;
    Ok(kinds)
}

pub(super) fn tool_rejection(error: impl ToString) -> Value {
    json!({"validated":false,"category":"approved_tool_arguments","reason":DiscoveryFailureReason::ToolExpression,"error":redacted_excerpt(&error.to_string(),256)})
}

/// Fixed outcome keys and server-observed numeric/Boolean values only. No
/// argument, lookup name/identity, AST, catalog text or provider payload escapes.
pub(super) fn tool_outcome(
    name: &str,
    result: &Value,
    validated: bool,
) -> Value {
    if !validated {
        return json!({"accepted":false});
    }
    match name {
        "entity_lookup" => {
            json!({"returned_identities":result["entities"].as_array().map_or(0,Vec::len),"complete":result["complete"].as_bool(),"truncated":result["truncated"].as_bool()})
        }
        "expression_preview" => {
            json!({"matched":result["matched"].as_u64(),"unknown":result["unknown"].as_u64(),"inspected":result["scanned"].as_u64(),"complete":result["complete"].as_bool()})
        }
        "compile_query" => json!({"compiled":true}),
        "catalog_facets" | "filter_preview" => {
            json!({"authorized_works":result["authorized_works"].as_u64(),"complete":result["complete"].as_bool()})
        }
        "supported_fields" => json!({"accepted":true}),
        _ => unreachable!("allowlisted tool outcome"),
    }
}
