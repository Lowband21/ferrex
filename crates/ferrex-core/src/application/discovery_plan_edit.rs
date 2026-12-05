//! Pure typed acceptance and backwards-compatible discovery command storage.
use crate::{
    api::types::{lab::HardFilters, semantic_discovery::*},
    application::{
        discovery_constraints,
        discovery_refinement::{self, DiscoveryRuleRequest},
        lab_selection::canonical_hash,
    },
    error::MediaError,
    query::expression::QueryMetadata,
};
use ferrex_model::MediaID;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub type PlanEditResult<T> = std::result::Result<T, DiscoveryPlanEditError>;
use DiscoveryPlanEditErrorCode as Code;

pub fn media_error(
    error: MediaError,
    conflict: Code,
) -> DiscoveryPlanEditError {
    let code = match error {
        MediaError::NotFound(_) => Code::NotFound,
        MediaError::Conflict(_) => conflict,
        MediaError::DiscoveryRetired(_) => Code::UnsupportedBase,
        MediaError::InvalidMedia(_) => Code::InvalidPlan,
        MediaError::ConcurrencyLimit(_) => Code::ExecutionBusy,
        _ => Code::Internal,
    };
    DiscoveryPlanEditError::new(code)
}
fn hash(value: &impl Serialize) -> PlanEditResult<String> {
    canonical_hash(value)
        .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))
}
fn same(a: &impl Serialize, b: &impl Serialize) -> PlanEditResult<bool> {
    Ok(hash(a)? == hash(b)?)
}

pub fn validate_preview_request(
    request: &DiscoveryPlanEditPreviewRequest,
) -> PlanEditResult<()> {
    if request.schema_version != 1 {
        return Err(DiscoveryPlanEditError::new(Code::UnsupportedVersion));
    }
    let encoded = serde_json::to_vec(request)
        .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
    let draft = serde_json::to_vec(&request.draft)
        .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?;
    if encoded.len() > PLAN_EDIT_REQUEST_BYTES
        || draft.len() > PLAN_EDIT_DRAFT_BYTES
    {
        return Err(DiscoveryPlanEditError::new(Code::RequestTooLarge));
    }
    if request.base_proposal_id.is_nil()
        || request.base_revision.is_empty()
        || request.base_revision.len() > 128
        || request.reviewed_media_ids.len() > PLAN_EDIT_REVIEWED_LIMIT
        || !discovery_refinement::unique_works(&request.reviewed_media_ids)
        || !discovery_refinement::unique_works(&request.keep_media_ids)
        || !discovery_refinement::unique_works(&request.exclude_media_ids)
        || request
            .keep_media_ids
            .iter()
            .chain(&request.exclude_media_ids)
            .any(|id| !request.reviewed_media_ids.contains(id))
    {
        return Err(DiscoveryPlanEditError::new(Code::InvalidDecisions));
    }
    if let DiscoveryRefinementScope::Selection { media_ids } = &request.scope
        && (media_ids.is_empty()
            || !discovery_refinement::unique_works(media_ids)
            || media_ids
                .iter()
                .any(|id| !request.reviewed_media_ids.contains(id)))
    {
        return Err(DiscoveryPlanEditError::new(Code::InvalidDecisions));
    }
    Ok(())
}

pub fn preview_revision(
    request: &DiscoveryPlanEditPreviewRequest,
    preview: &DiscoveryPlanEditPreview,
) -> PlanEditResult<String> {
    let mut body = preview.clone();
    body.preview_revision = None;
    hash(&("discovery_plan_edit_preview_v1", request, body))
}

/// No I/O or inference: the repository supplies verified evidence/current metadata.
pub fn prepare_preview(
    parent: &DiscoveryProposal,
    parent_rule: &DiscoveryRule,
    authority: &DiscoveryAuthority,
    request: &DiscoveryPlanEditPreviewRequest,
    evidence: &[DiscoveryEvidence],
    metadata: &[(MediaID, QueryMetadata)],
) -> PlanEditResult<DiscoveryPlanEditPreview> {
    validate_preview_request(request)?;
    if parent.id != request.base_proposal_id
        || discovery_refinement::proposal_revision(parent, parent_rule)
            .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?
            != request.base_revision
    {
        return Err(DiscoveryPlanEditError::new(Code::BaseChanged));
    }
    if authority != &request.expected_authority
        || parent.owner_id != authority.owner_id
        || parent.server_id != authority.server_id
        || parent.policy_revision != authority.policy_revision
        || parent.corpus_revision != authority.corpus_revision
    {
        return Err(DiscoveryPlanEditError::new(Code::AuthorityChanged));
    }
    let old = parent
        .query_plan
        .as_ref()
        .filter(|plan| plan.version == 4)
        .ok_or_else(|| DiscoveryPlanEditError::new(Code::UnsupportedBase))?;
    let ordered = request
        .reviewed_media_ids
        .iter()
        .map(|id| {
            let evidence = evidence
                .iter()
                .find(|e| e.metadata.media_id == *id)
                .ok_or_else(|| {
                    DiscoveryPlanEditError::new(Code::InvalidDecisions)
                })?;
            let metadata = metadata
                .iter()
                .find(|(key, _)| key == id)
                .map(|(_, m)| m)
                .ok_or_else(|| {
                    DiscoveryPlanEditError::new(Code::EvidenceChanged)
                })?;
            Ok((id, evidence, metadata))
        })
        .collect::<PlanEditResult<Vec<_>>>()?;
    if !same(
        &request.draft.filters.exclude_media_ids,
        &parent_rule.filters.exclude_media_ids,
    )? {
        return Err(DiscoveryPlanEditError::new(Code::InvalidPlan));
    }
    let retained_media_ids: Vec<_> = request.reviewed_media_ids.iter().copied().filter(|id| {
        request.keep_media_ids.contains(id) || matches!(&request.scope,
            DiscoveryRefinementScope::Selection { media_ids } if !media_ids.contains(id))
    }).collect();
    let mut filters: HardFilters = request.draft.filters.clone();
    filters.available_only = true;
    for id in &request.exclude_media_ids {
        if !filters.exclude_media_ids.contains(id) {
            filters.exclude_media_ids.push(*id);
        }
    }
    let mut rule = parent_rule.clone();
    rule.filters = filters.clone();
    rule.original_filters = Some(filters);
    rule.target_count = rule.target_count.max(request.reviewed_media_ids.len());
    let mut effective = rule
        .to_request(parent.request.request_id)
        .map_err(|error| media_error(error, Code::InvalidPlan))?;
    effective.pinned_media_ids = retained_media_ids.clone();
    discovery_constraints::validate_discovery_request(&effective)
        .map_err(|error| media_error(error, Code::InvalidPlan))?;
    let mut accepted_expressions = Vec::new();
    for filter in &request.draft.logic.deterministic_filters {
        filter.expression.validate().map_err(|_| {
            let mut error = DiscoveryPlanEditError::new(Code::InvalidPlan);
            error.reason = Some(DiscoveryFailureReason::ToolExpression);
            error
        })?;
        accepted_expressions.push(filter.expression.clone());
    }
    let plan = DiscoveryQueryPlan {
        version: 4,
        logic: Some(request.draft.logic.clone()),
        explicit_filters: effective.filters.clone(),
        hard_filters: effective.filters.clone(),
        semantic_criteria: request.draft.semantic_criteria.clone(),
        assumptions: request.draft.assumptions.clone(),
        recognized_clauses: old.recognized_clauses.clone(),
        conflicts: vec![],
    };
    let plan = discovery_constraints::validate_plan_detailed(plan, &effective)
        .map_err(|rejection| {
            let mut error = DiscoveryPlanEditError::new(Code::InvalidPlan);
            error.reason = Some(rejection.reason);
            error.details = rejection.diagnostics.safe_counts();
            error
        })?;
    let logic = plan.logic.as_ref().expect("v4 validation requires logic");
    logic
        .validate_expression_bindings_detailed(&accepted_expressions)
        .map_err(|rejection| {
            let mut error = DiscoveryPlanEditError::new(Code::InvalidPlan);
            error.reason = Some(rejection.reason);
            error.details = rejection.diagnostics.safe_counts();
            error
        })?;
    let mut conflicts = Vec::new();
    for (kind, ids) in [
        (
            DiscoveryPlanEditConflictKind::ExcludedRetained,
            retained_media_ids
                .iter()
                .filter(|id| request.exclude_media_ids.contains(id))
                .copied()
                .collect::<Vec<_>>(),
        ),
        (
            DiscoveryPlanEditConflictKind::HardFilters,
            ordered
                .iter()
                .filter(|(id, e, _)| {
                    retained_media_ids.contains(id)
                        && !discovery_constraints::matches_hard_filters(
                            &plan.hard_filters,
                            &e.metadata,
                        )
                })
                .map(|(id, _, _)| **id)
                .collect(),
        ),
        (
            DiscoveryPlanEditConflictKind::DeterministicBranch,
            ordered
                .iter()
                .filter(|(id, _, m)| {
                    retained_media_ids.contains(id)
                        && !logic.has_supported_deterministic_branch(m)
                })
                .map(|(id, _, _)| **id)
                .collect(),
        ),
    ] {
        if !ids.is_empty() {
            conflicts.push(DiscoveryPlanEditConflict {
                kind,
                media_ids: ids,
            });
        }
    }
    if logic
        .result_limit
        .is_some_and(|limit| limit < retained_media_ids.len())
    {
        conflicts.push(DiscoveryPlanEditConflict {
            kind: DiscoveryPlanEditConflictKind::ResultLimit,
            media_ids: retained_media_ids.clone(),
        });
    }
    let mut changed_sections = Vec::new();
    for (section, differs) in [
        (
            DiscoveryPlanEditSection::Filters,
            !same(&plan.hard_filters, &old.hard_filters)?,
        ),
        (
            DiscoveryPlanEditSection::Logic,
            !same(&plan.logic, &old.logic)?,
        ),
        (
            DiscoveryPlanEditSection::SemanticCriteria,
            !same(&plan.semantic_criteria, &old.semantic_criteria)?,
        ),
        (
            DiscoveryPlanEditSection::Assumptions,
            !same(&plan.assumptions, &old.assumptions)?,
        ),
    ] {
        if differs {
            changed_sections.push(section);
        }
    }
    let mut preview = DiscoveryPlanEditPreview {
        schema_version: 1,
        authority: authority.clone(),
        base_proposal_id: parent.id,
        base_revision: request.base_revision.clone(),
        base_evaluation_revision: parent
            .evaluation
            .as_ref()
            .map(|e| e.revision.clone()),
        reviewed_evidence_revision: hash(&ordered)?,
        canonical_plan: plan,
        effective_rule: rule,
        retained_media_ids,
        changed_sections,
        conflicts,
        preview_revision: None,
        evaluation_required: true,
    };
    if preview.conflicts.is_empty() {
        preview.preview_revision = Some(preview_revision(request, &preview)?);
    }
    Ok(preview)
}

pub fn accept_preview(
    request: DiscoveryPlanEditCommitRequest,
    preview: DiscoveryPlanEditPreview,
) -> PlanEditResult<DiscoveryPlanEditAccepted> {
    if request.schema_version != 1 {
        return Err(DiscoveryPlanEditError::new(Code::UnsupportedVersion));
    }
    validate_preview_request(&request.preview_request)?;
    if serde_json::to_vec(&request)
        .map_err(|_| DiscoveryPlanEditError::new(Code::Internal))?
        .len()
        > PLAN_EDIT_REQUEST_BYTES
    {
        return Err(DiscoveryPlanEditError::new(Code::RequestTooLarge));
    }
    if request.request_id.is_nil() || request.preview_revision.len() > 128 {
        return Err(DiscoveryPlanEditError::new(Code::InvalidDecisions));
    }
    if !preview.conflicts.is_empty() {
        let mut error = DiscoveryPlanEditError::new(Code::RetentionConflict);
        error.conflicts = preview.conflicts;
        return Err(error);
    }
    if preview.preview_revision.as_ref() != Some(&request.preview_revision)
        || preview_revision(&request.preview_request, &preview)?
            != request.preview_revision
    {
        return Err(DiscoveryPlanEditError::new(Code::PreviewChanged));
    }
    Ok(DiscoveryPlanEditAccepted { request, preview })
}

/// Rules over an accepted plan edit. They stay in core with the plan-edit
/// checks they call; `DiscoveryPlanEditAccepted` itself is a wire type in
/// ferrex-api-types.
pub trait DiscoveryPlanEditRules {
    fn effective_request(&self) -> PlanEditResult<DiscoveryRequest>;
    fn validate(&self) -> PlanEditResult<()>;
}

impl DiscoveryPlanEditRules for DiscoveryPlanEditAccepted {
    fn effective_request(&self) -> PlanEditResult<DiscoveryRequest> {
        self.validate()?;
        let mut request = self
            .preview
            .effective_rule
            .to_request(self.request.request_id)
            .map_err(|error| media_error(error, Code::InvalidPlan))?;
        request.pinned_media_ids = self.preview.retained_media_ids.clone();
        Ok(request)
    }
    fn validate(&self) -> PlanEditResult<()> {
        validate_preview_request(&self.request.preview_request)?;
        if self.preview.schema_version != 1
            || !self.preview.evaluation_required
            || self.preview.authority
                != self.request.preview_request.expected_authority
            || self.preview.base_proposal_id
                != self.request.preview_request.base_proposal_id
            || self.preview.base_revision
                != self.request.preview_request.base_revision
        {
            return Err(DiscoveryPlanEditError::new(Code::PreviewChanged));
        }
        accept_preview(self.request.clone(), self.preview.clone()).map(|_| ())
    }
}

/// Existing legacy bytes serialize unchanged; new contexts are explicitly tagged.
#[derive(Debug, Clone)]
pub enum DiscoveryStoredRefinementContext {
    Legacy(DiscoveryRefinementContext),
    PlanEdit(DiscoveryPlanEditAccepted),
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanEditContext {
    schema_version: u32,
    kind: PlanEditKind,
    request: DiscoveryPlanEditCommitRequest,
    preview: DiscoveryPlanEditPreview,
    rule: DiscoveryRule,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PlanEditKind {
    PlanEdit,
}
impl Serialize for DiscoveryStoredRefinementContext {
    fn serialize<S: Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Legacy(context) => context.serialize(serializer),
            Self::PlanEdit(accepted) => PlanEditContext {
                schema_version: 1,
                kind: PlanEditKind::PlanEdit,
                request: accepted.request.clone(),
                preview: accepted.preview.clone(),
                rule: accepted.preview.effective_rule.clone(),
            }
            .serialize(serializer),
        }
    }
}
impl<'de> Deserialize<'de> for DiscoveryStoredRefinementContext {
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        use serde::de::Error;
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("kind").is_some() {
            let context: PlanEditContext =
                serde_json::from_value(value).map_err(D::Error::custom)?;
            if context.schema_version != 1
                || !same(&context.rule, &context.preview.effective_rule)
                    .map_err(D::Error::custom)?
            {
                return Err(D::Error::custom(
                    "Unsupported or inconsistent discovery edit context",
                ));
            }
            let accepted = DiscoveryPlanEditAccepted {
                request: context.request,
                preview: context.preview,
            };
            accepted.validate().map_err(D::Error::custom)?;
            Ok(Self::PlanEdit(accepted))
        } else {
            serde_json::from_value(value)
                .map(Self::Legacy)
                .map_err(D::Error::custom)
        }
    }
}
impl DiscoveryStoredRefinementContext {
    pub fn rule(&self) -> &DiscoveryRule {
        match self {
            Self::Legacy(c) => &c.rule,
            Self::PlanEdit(c) => &c.preview.effective_rule,
        }
    }
}
