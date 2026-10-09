//! Typed planner diagnostics preserve the original validation and error variants.
#[cfg(test)]
mod tests;
use super::*;
use crate::query::discovery_logic::DiscoveryLogicValidationDiagnostics;

#[derive(Debug)]
pub struct DiscoveryPlanValidationError {
    pub reason: DiscoveryFailureReason,
    pub diagnostics: DiscoveryLogicValidationDiagnostics,
    pub source: MediaError,
}
impl std::fmt::Display for DiscoveryPlanValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.source, f)
    }
}
impl std::error::Error for DiscoveryPlanValidationError {}

fn reject(
    reason: DiscoveryFailureReason,
    source: MediaError,
) -> DiscoveryPlanValidationError {
    DiscoveryPlanValidationError {
        reason,
        diagnostics: Default::default(),
        source,
    }
}

/// The legacy wrapper delegates here. Classification is selected at the exact
/// failing invariant; it is never inferred from the wording of a source error.
pub fn validate_plan_detailed(
    mut plan: DiscoveryQueryPlan,
    request: &DiscoveryRequest,
) -> std::result::Result<DiscoveryQueryPlan, DiscoveryPlanValidationError> {
    if plan.version == 1 && plan.semantic_criteria.is_empty() {
        return Err(reject(
            DiscoveryFailureReason::MissingSemantics,
            invalid(
                "Planner omitted semantic criteria; the original semantic intent has not been evaluated. Prior results are unchanged",
            ),
        ));
    }
    if !matches!(plan.version, 1 | 2 | 3 | 4)
        || plan.semantic_criteria.len() > 8
        || plan.assumptions.len() > 12
        || plan.semantic_criteria.iter().any(|c| {
            c.id.is_empty()
                || c.id.len() > 64
                || c.question.trim().is_empty()
                || c.question.len() > 512
                || c.scope.len() > 1024
                || c.positive_criteria.len() > 16
                || c.negative_criteria.len() > 16
                || c.required_fields.len() > 32
                || c.positive_criteria
                    .iter()
                    .chain(&c.negative_criteria)
                    .any(|v| v.trim().is_empty() || v.len() > 512)
        })
        || plan.assumptions.iter().any(|a| {
            a.id.is_empty()
                || a.id.len() > 64
                || a.interpretation.trim().is_empty()
                || a.interpretation.len() > 1024
        })
    {
        return Err(reject(
            DiscoveryFailureReason::PlanStructure,
            invalid("Unsupported query plan or overlong semantic criteria"),
        ));
    }
    if plan.version >= 3
        && plan.semantic_criteria.iter().any(|c| {
            c.research_recipe.as_ref().is_none_or(|r| {
                r.version != if plan.version >= 4 { 2 } else { 1 }
                    || (plan.version >= 4 && r.kind.is_none())
                    || r.question.trim().is_empty()
                    || r.question.len() > 1024
                    || r.scope.trim().is_empty()
                    || r.scope.len() > 1024
                    || r.required_evidence.is_empty()
                    || r.required_evidence.len() > 8
                    || r.required_evidence
                        .iter()
                        .any(|s| s.trim().is_empty() || s.len() > 512)
                    || r.obvious_gap_fields.len() > 32
                    || r.shared_targets.len() > 32
                    || r.shared_targets.iter().collect::<HashSet<_>>().len()
                        != r.shared_targets.len()
            })
        })
    {
        return Err(reject(
            DiscoveryFailureReason::PlanStructure,
            invalid(
                "Version 3 requires explicit versioned criterion research recipes",
            ),
        ));
    }
    let mut ids = HashSet::new();
    if plan
        .semantic_criteria
        .iter()
        .any(|criterion| !ids.insert(&criterion.id))
    {
        return Err(reject(
            DiscoveryFailureReason::PlanStructure,
            invalid("Query criteria must have distinct identities"),
        ));
    }
    if !plan.conflicts.is_empty() {
        return Err(reject(
            DiscoveryFailureReason::PlanStructure,
            MediaError::Conflict(format!(
                "Interpretation conflicts: {}",
                plan.conflicts.join("; ")
            )),
        ));
    }
    if plan.version >= 2 {
        if plan.semantic_criteria.iter().any(|criterion| {
            criterion.scope.trim().is_empty()
                || criterion.positive_criteria.is_empty()
        }) {
            return Err(reject(
                DiscoveryFailureReason::MissingSemantics,
                invalid(
                    "Version 2 criteria require explicit scope and positive criteria",
                ),
            ));
        }
        let logic = plan.logic.as_ref().ok_or_else(|| {
            reject(
                DiscoveryFailureReason::PlanStructure,
                invalid("Version 2 requires complete Boolean logic"),
            )
        })?;
        logic
            .validate_detailed(&plan.semantic_criteria)
            .map_err(|error| DiscoveryPlanValidationError {
                reason: error.reason,
                diagnostics: error.diagnostics,
                source: invalid(error.source.to_string()),
            })?;
        // Typed user filters remain globally authoritative; model-authored OR
        // branches are never flattened or promoted into immutable controls.
        plan.explicit_filters = request.filters.clone();
        plan.hard_filters = request.filters.clone();
        plan.hard_filters.available_only = true;
        validate_discovery_request(request).map_err(|source| {
            reject(DiscoveryFailureReason::PlanStructure, source)
        })?;
        return Ok(plan);
    }
    if plan.logic.is_some() {
        return Err(reject(
            DiscoveryFailureReason::PlanStructure,
            invalid("Version 1 cannot carry version 2 logic"),
        ));
    }
    let constraints = explicit_constraints(request).map_err(|source| {
        reject(DiscoveryFailureReason::ImmutableFilters, source)
    })?;
    let explicit = constraints.filters;
    plan.recognized_clauses
        .extend(constraints.recognized_clauses);
    plan.explicit_filters = explicit.clone();
    intersect_filters(&explicit, &mut plan.hard_filters).map_err(|source| {
        reject(DiscoveryFailureReason::ImmutableFilters, source)
    })?;
    let mut check = request.clone();
    check.filters = plan.hard_filters.clone();
    validate_discovery_request(&check).map_err(|source| {
        reject(DiscoveryFailureReason::ImmutableFilters, source)
    })?;
    Ok(plan)
}
