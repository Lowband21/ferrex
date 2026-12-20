use crate::{
    api::types::semantic_discovery::*,
    application::lab_selection::canonical_hash,
    error::{MediaError, Result},
};
use ferrex_model::MediaID;
use std::collections::HashSet;
use uuid::Uuid;

fn invalid(message: &str) -> MediaError {
    MediaError::InvalidMedia(message.into())
}

/// The persisted projection of a rule and its revisions. Bound the typed
/// inputs separately so JSON escaping and history never eat the viewer's
/// remaining prompt allowance. Identity and access checks follow at binding.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExecutableIntent {
    pub original_intent: String,
    pub semantic_steering: Vec<DiscoverySteering>,
}

impl ExecutableIntent {
    pub fn parse(prompt: &str) -> Result<Option<Self>> {
        // Includes up to six bytes of JSON escaping per input byte.
        if prompt.len() > 64 * 1024 {
            return Err(invalid("Discovery request exceeds its bounds"));
        }
        let value = serde_json::from_str::<serde_json::Value>(prompt).ok();
        let Some(mut value) = value.filter(|v| {
            v.get("original_intent").is_some()
                && v.get("semantic_steering").is_some()
        }) else {
            if prompt.trim().is_empty() || prompt.len() > 2048 {
                return Err(invalid("Discovery request exceeds its bounds"));
            }
            return Ok(None);
        };
        // Early saved adjustments contained just an instruction. Their
        // scope was the results. Decode only that exact legacy shape and
        // keep malformed targets and the public write contract strict.
        if let Some(steps) = value["semantic_steering"].as_array_mut() {
            for step in steps {
                if let Some(fields) = step.as_object_mut()
                    && fields.len() == 1
                    && fields.contains_key("instruction")
                {
                    fields.insert(
                        "target".into(),
                        serde_json::json!(DiscoveryRefinementTarget::Results),
                    );
                }
            }
        }
        let intent: Self = serde_json::from_value(value)
            .map_err(|_| invalid("Invalid structured discovery intent"))?;
        if intent.original_intent.trim().is_empty()
            || intent.original_intent.len() > 2048
            || intent.semantic_steering.len() > 8
        {
            return Err(invalid("Discovery request exceeds its bounds"));
        }
        for step in &intent.semantic_steering {
            if step.instruction.trim().is_empty()
                || step.instruction.len() > 512
            {
                return Err(invalid("Invalid discovery steering instruction"));
            }
            if let DiscoveryRefinementTarget::Quality { quality, .. } =
                &step.target
                && (quality.trim().is_empty() || quality.len() > 160)
            {
                return Err(invalid("Invalid discovery steering quality"));
            }
        }
        Ok(Some(intent))
    }
}

/// Builds the discovery request a persisted rule stands for. It lives here,
/// not with [`DiscoveryRule`] in ferrex-api-types, because it answers with
/// core's [`MediaError`].
pub trait DiscoveryRuleRequest {
    /// Deterministic persisted intent for discovery and live refresh. The
    /// runtime binds steering identities to current authorized reference
    /// evidence before any model sees it. No model generates or modifies the
    /// hard constraints.
    fn to_request(&self, request_id: Uuid) -> Result<DiscoveryRequest>;
}

impl DiscoveryRuleRequest for DiscoveryRule {
    fn to_request(&self, request_id: Uuid) -> Result<DiscoveryRequest> {
        if self.version != 1 || self.steering.len() > 8 {
            return Err(invalid("Unsupported or overlong discovery rule"));
        }
        let prompt = if self.steering.is_empty() {
            self.prompt.clone()
        } else {
            serde_json::to_string(&serde_json::json!({
                "original_intent": self.prompt,
                "semantic_steering": self.steering,
            }))?
        };
        Ok(DiscoveryRequest {
            pipeline: self.pipeline.clone(),
            request_id,
            prompt,
            library_ids: self.library_ids.clone(),
            filters: self.filters.clone(),
            reference_media_ids: self.reference_media_ids.clone(),
            pinned_media_ids: Vec::new(),
            target_count: self.target_count,
            use_watch_history: self.use_watch_history,
            language: self.language.clone(),
        })
    }
}

pub fn proposal_revision(
    proposal: &DiscoveryProposal,
    rule: &DiscoveryRule,
) -> Result<String> {
    canonical_hash(&(proposal, rule))
}

pub fn unique_works(ids: &[MediaID]) -> bool {
    ids.iter()
        .all(|id| matches!(id, MediaID::Movie(_) | MediaID::Series(_)))
        && ids.iter().collect::<HashSet<_>>().len() == ids.len()
}

/// Only identities present in the reviewed parent can define a target/decision.
/// Scope controls which current choices may change; Keeps are enforced in code.
pub fn prepare_refinement(
    parent: &DiscoveryProposal,
    parent_rule: &DiscoveryRule,
    request: DiscoveryRefinementRequest,
) -> Result<(DiscoveryRequest, DiscoveryRefinementContext)> {
    prepare_refinement_with_evidence(parent, parent_rule, request, &[])
}
pub fn prepare_refinement_with_evidence(
    parent: &DiscoveryProposal,
    parent_rule: &DiscoveryRule,
    request: DiscoveryRefinementRequest,
    reviewed_evidence: &[DiscoveryEvidence],
) -> Result<(DiscoveryRequest, DiscoveryRefinementContext)> {
    if request.request_id.is_nil()
        || request.base_proposal_id != parent.id
        || request.base_revision != proposal_revision(parent, parent_rule)?
    {
        return Err(MediaError::Conflict("Refinement parent changed".into()));
    }
    if request.continue_evaluation && !parent.can_continue_evaluation() {
        return Err(invalid(
            "These results have no matching saved evaluation to continue. Start a new discovery.",
        ));
    }
    if (!request.continue_evaluation
        && request.steering.instruction.trim().is_empty())
        || request.steering.instruction.len() > 512
        || !unique_works(&request.keep_media_ids)
        || !unique_works(&request.exclude_media_ids)
    {
        return Err(invalid("Invalid refinement instruction or decisions"));
    }
    let mut reviewed_parent = parent.clone();
    for evidence in reviewed_evidence {
        if !reviewed_parent
            .candidates
            .iter()
            .any(|e| e.metadata.media_id == evidence.metadata.media_id)
        {
            reviewed_parent.candidates.push(evidence.clone());
        }
    }
    let parent = &reviewed_parent;
    let base_order: Vec<_> = request
        .reviewed_media_ids
        .clone()
        .unwrap_or_else(|| parent.choices.iter().map(|c| c.media_id).collect());
    if !unique_works(&base_order)
        || base_order.iter().any(|id| {
            !parent.candidates.iter().any(|e| e.metadata.media_id == *id)
        })
    {
        return Err(invalid(
            "Reviewed refinement membership must belong to the parent snapshot",
        ));
    }
    if request
        .keep_media_ids
        .iter()
        .chain(&request.exclude_media_ids)
        .any(|id| !base_order.contains(id))
    {
        return Err(invalid(
            "Refinement decisions must belong to the reviewed results",
        ));
    }
    let scope = match &request.scope {
        DiscoveryRefinementScope::Selection { media_ids } => {
            if media_ids.is_empty()
                || !unique_works(media_ids)
                || media_ids.iter().any(|id| !base_order.contains(id))
            {
                return Err(invalid(
                    "Refinement selection must name reviewed results",
                ));
            }
            media_ids.clone()
        }
        DiscoveryRefinementScope::Remaining => base_order.clone(),
    };
    let retained_media_ids: Vec<_> = base_order
        .iter()
        .copied()
        .filter(|id| {
            request.continue_evaluation
                || !scope.contains(id)
                || request.keep_media_ids.contains(id)
        })
        .collect();
    if request
        .exclude_media_ids
        .iter()
        .any(|id| retained_media_ids.contains(id))
    {
        return Err(invalid(
            "An exclusion cannot discard a retained reviewed result; remove it from the reviewed set first",
        ));
    }
    let mut rule = parent_rule.clone();
    // A reviewed corpus may contain more manually accepted works than the
    // original model quota. Refine preserves that concrete working set.
    rule.target_count = rule.target_count.max(base_order.len());
    rule.filters = rule
        .original_filters
        .clone()
        .unwrap_or_else(|| parent.request.filters.clone());
    for id in &parent_rule.filters.exclude_media_ids {
        if !rule.filters.exclude_media_ids.contains(id) {
            rule.filters.exclude_media_ids.push(*id);
        }
    }
    // Explicit original free-text decade remains authority; model-authored
    // working year assumptions may be changed by the newest steering.
    if parent
        .query_plan
        .as_ref()
        .is_none_or(|plan| plan.version == 1)
        && let Some((min, max)) =
            crate::application::discovery_constraints::explicit_decade(
                &rule.prompt,
            )?
    {
        rule.filters.min_year =
            Some(rule.filters.min_year.unwrap_or(min).max(min));
        rule.filters.max_year =
            Some(rule.filters.max_year.unwrap_or(max).min(max));
    }
    if parent
        .query_plan
        .as_ref()
        .is_none_or(|plan| plan.version == 1)
        && let Some((min, max)) =
            crate::application::discovery_constraints::explicit_decade(
                &request.steering.instruction,
            )?
    {
        rule.filters.min_year =
            Some(rule.filters.min_year.unwrap_or(min).max(min));
        rule.filters.max_year =
            Some(rule.filters.max_year.unwrap_or(max).min(max));
        if rule
            .filters
            .min_year
            .zip(rule.filters.max_year)
            .is_some_and(|(a, b)| a > b)
        {
            return Err(MediaError::Conflict(
                "New explicit decade conflicts with original hard constraints"
                    .into(),
            ));
        }
    }
    let reference = match &request.steering.target {
        DiscoveryRefinementTarget::Results => None,
        DiscoveryRefinementTarget::Title { media_id } => Some(*media_id),
        DiscoveryRefinementTarget::Quality { media_id, quality } => {
            if quality.trim().is_empty() || quality.len() > 160 {
                return Err(invalid(
                    "A refinement quality must be explicitly named",
                ));
            }
            Some(*media_id)
        }
    };
    if let Some(id) = reference {
        if !base_order.contains(&id)
            && !parent
                .reference_context
                .iter()
                .any(|e| e.metadata.media_id == id)
        {
            return Err(invalid(
                "Refinement target is not grounded in the parent",
            ));
        }
        if !rule.reference_media_ids.contains(&id) {
            rule.reference_media_ids.push(id);
        }
    }
    for id in &request.exclude_media_ids {
        if !rule.filters.exclude_media_ids.contains(id) {
            rule.filters.exclude_media_ids.push(*id);
        }
    }
    rule.original_filters = Some(rule.filters.clone());
    if !request.continue_evaluation {
        rule.steering.push(request.steering.clone());
    }
    let mut effective = rule.to_request(request.request_id)?;
    if parent
        .query_plan
        .as_ref()
        .is_none_or(|plan| plan.version == 1)
    {
        effective.filters =
            crate::application::discovery_constraints::explicit_constraints(
                &effective,
            )?
            .filters;
        rule.filters = effective.filters.clone();
        rule.original_filters = Some(effective.filters.clone());
    }
    effective.pinned_media_ids = retained_media_ids.clone();
    if request.continue_evaluation {
        // Reject unusable stored plans before reserving a new run or dispatching
        // inference. Continue never invents a new plan for historical results.
        crate::application::discovery_constraints::validate_plan(
            parent
                .query_plan
                .clone()
                .expect("continuation plan checked"),
            &effective,
        )?;
    }
    for id in &retained_media_ids {
        let evidence = parent
            .candidates
            .iter()
            .find(|e| e.metadata.media_id == *id)
            .ok_or_else(|| {
                invalid("A retained choice has no current server evidence")
            })?;
        if !crate::application::discovery_constraints::matches_hard_filters(
            &effective.filters,
            &evidence.metadata,
        ) {
            return Err(MediaError::Conflict("The new hard filters conflict with a Keep, manual addition or out-of-scope result; edit those decisions first".into()));
        }
    }
    Ok((
        effective,
        DiscoveryRefinementContext {
            request,
            rule,
            base_order,
            retained_media_ids,
        },
    ))
}

/// Keep retained identities in their original slots relative to other retained
/// identities; new choices fill the editable slots. Model order cannot move Keeps.
pub fn order_refinement_choices(
    choices: &mut Vec<DiscoveryChoice>,
    context: &DiscoveryRefinementContext,
) {
    order_reviewed_choices(
        choices,
        &context.base_order,
        &context.retained_media_ids,
    );
}

pub fn order_reviewed_choices(
    choices: &mut Vec<DiscoveryChoice>,
    base_order: &[MediaID],
    retained_media_ids: &[MediaID],
) {
    let mut remaining = std::mem::take(choices);
    for id in base_order {
        let index = if retained_media_ids.contains(id) {
            remaining.iter().position(|choice| choice.media_id == *id)
        } else {
            remaining.iter().position(|choice| {
                !retained_media_ids.contains(&choice.media_id)
            })
        };
        if let Some(index) = index {
            choices.push(remaining.remove(index));
        }
    }
    choices.extend(remaining);
}

#[cfg(test)]
mod rationale_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::discovery_constraints::validate_discovery_request;

    #[test]
    fn revisions_do_not_consume_the_original_text_allowance_or_hide_oversized_inputs()
     {
        let mut rule = DiscoveryRule {
            version: 1,
            original_filters: None,
            pipeline: Default::default(),
            prompt: "\"".repeat(2048),
            library_ids: vec![],
            filters: Default::default(),
            reference_media_ids: vec![],
            target_count: 8,
            use_watch_history: false,
            language: None,
            steering: vec![
                DiscoverySteering {
                    target: DiscoveryRefinementTarget::Results,
                    instruction: "é".repeat(256)
                };
                8
            ],
        };
        let mut valid = rule.to_request(Uuid::new_v4()).unwrap();
        validate_discovery_request(&valid).unwrap();
        let parsed = ExecutableIntent::parse(&valid.prompt).unwrap().unwrap();
        assert_eq!(parsed.original_intent, rule.prompt);
        assert_eq!(
            parsed.semantic_steering[7].instruction,
            rule.steering[7].instruction
        );
        valid.prompt = "a".repeat(2049);
        assert!(validate_discovery_request(&valid).is_err());
        rule.steering[0].instruction.push('x');
        assert!(
            validate_discovery_request(
                &rule.to_request(Uuid::new_v4()).unwrap()
            )
            .is_err()
        );
        rule.steering[0].instruction = "Briefer".into();
        rule.prompt.push('x');
        assert!(
            validate_discovery_request(
                &rule.to_request(Uuid::new_v4()).unwrap()
            )
            .is_err()
        );
    }
}
