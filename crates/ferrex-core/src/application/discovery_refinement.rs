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

impl DiscoveryRule {
    /// Apply only the persisted server record, never re-parse an old proposal.
    pub fn with_eligibility(mut self, proposal: &DiscoveryProposal) -> Self {
        if let Some(plan) = &proposal.query_plan {
            self.original_filters = Some(plan.explicit_filters.clone());
        }
        if let Some(eligibility) = &proposal.eligibility {
            self.filters = eligibility.filters.clone();
        }
        self
    }

    pub fn from_request(request: &DiscoveryRequest) -> Self {
        Self {
            version: 1,
            original_filters: request
                .pipeline
                .as_ref()
                .map(|_| request.filters.clone()),
            pipeline: request.pipeline.clone(),
            prompt: request.prompt.clone(),
            library_ids: request.library_ids.clone(),
            filters: request.filters.clone(),
            reference_media_ids: request.reference_media_ids.clone(),
            target_count: request.target_count,
            use_watch_history: request.use_watch_history,
            language: request.language.clone(),
            steering: Vec::new(),
        }
    }

    /// Deterministic persisted intent for discovery and live refresh. The runtime
    /// binds steering identities to current authorized reference evidence before
    /// any model sees it. No model generates or modifies the hard constraints.
    pub fn to_request(&self, request_id: Uuid) -> Result<DiscoveryRequest> {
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
    if request.continue_evaluation
        && (parent_rule.pipeline.is_none() || !parent.can_continue_evaluation())
    {
        return Err(invalid(
            "These results have no saved evaluation to continue. Start a new Super discovery.",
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
    if rule.pipeline.is_some() {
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
                return Err(MediaError::Conflict("New explicit decade conflicts with original hard constraints".into()));
            }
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
    if rule.pipeline.is_some() {
        rule.original_filters = Some(rule.filters.clone());
    }
    if !request.continue_evaluation {
        rule.steering.push(request.steering.clone());
    }
    let mut effective = rule.to_request(request.request_id)?;
    if rule.pipeline.is_some()
        && parent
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
    let mut remaining = std::mem::take(choices);
    for id in &context.base_order {
        let index = if context.retained_media_ids.contains(id) {
            remaining.iter().position(|choice| choice.media_id == *id)
        } else {
            remaining.iter().position(|choice| {
                !context.retained_media_ids.contains(&choice.media_id)
            })
        };
        if let Some(index) = index {
            choices.push(remaining.remove(index));
        }
    }
    choices.extend(remaining);
}
