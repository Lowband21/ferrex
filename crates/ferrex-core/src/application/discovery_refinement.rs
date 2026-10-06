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
        if let Some(eligibility) = &proposal.eligibility {
            self.filters = eligibility.filters.clone();
        }
        self
    }

    pub fn from_request(request: &DiscoveryRequest) -> Self {
        Self {
            original_filters: request.pipeline.as_ref().map(|_| request.filters.clone()),
            version: 1,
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
    if request.request_id.is_nil()
        || request.base_proposal_id != parent.id
        || request.base_revision != proposal_revision(parent, parent_rule)?
    {
        return Err(MediaError::Conflict("Refinement parent changed".into()));
    }
    if request.steering.instruction.trim().is_empty()
        || request.steering.instruction.len() > 512
        || !unique_works(&request.keep_media_ids)
        || !unique_works(&request.exclude_media_ids)
    {
        return Err(invalid("Invalid refinement instruction or decisions"));
    }
    let base_order: Vec<_> =
        parent.choices.iter().map(|c| c.media_id).collect();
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
        .filter(|id| !scope.contains(id) || request.keep_media_ids.contains(id))
        .collect();
    if request
        .exclude_media_ids
        .iter()
        .any(|id| retained_media_ids.contains(id))
    {
        return Err(invalid(
            "An exclusion cannot discard a Keep or an out-of-scope result",
        ));
    }
    let mut rule = parent_rule.clone();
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
    rule.steering.push(request.steering.clone());
    let mut effective = rule.to_request(request.request_id)?;
    effective.pinned_media_ids = retained_media_ids.clone();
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
