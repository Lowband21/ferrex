//! Exact typed edits; preview is validation evidence, never recommendation output.
use super::*;
use crate::query::discovery_logic::DiscoveryPlanLogic;

pub const PLAN_EDIT_REQUEST_BYTES: usize = 1024 * 1024;
pub const PLAN_EDIT_DRAFT_BYTES: usize = 64 * 1024;
pub const PLAN_EDIT_REVIEWED_LIMIT: usize = 10_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryPlanEditDraft {
    pub filters: HardFilters,
    pub logic: DiscoveryPlanLogic,
    pub semantic_criteria: Vec<DiscoverySemanticCriterion>,
    pub assumptions: Vec<DiscoveryAssumption>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryPlanEditPreviewRequest {
    pub schema_version: u32,
    pub base_proposal_id: Uuid,
    pub base_revision: String,
    pub expected_authority: DiscoveryAuthority,
    pub reviewed_media_ids: Vec<MediaID>,
    pub scope: DiscoveryRefinementScope,
    pub keep_media_ids: Vec<MediaID>,
    pub exclude_media_ids: Vec<MediaID>,
    pub draft: DiscoveryPlanEditDraft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryPlanEditSection {
    Filters,
    Logic,
    SemanticCriteria,
    Assumptions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryPlanEditConflictKind {
    ExcludedRetained,
    HardFilters,
    DeterministicBranch,
    InsufficientMetadata,
    ResultLimit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryPlanEditConflict {
    pub kind: DiscoveryPlanEditConflictKind,
    pub media_ids: Vec<MediaID>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryPlanEditPreview {
    pub schema_version: u32,
    pub authority: DiscoveryAuthority,
    pub base_proposal_id: Uuid,
    pub base_revision: String,
    pub base_evaluation_revision: Option<String>,
    pub reviewed_evidence_revision: String,
    pub canonical_plan: DiscoveryQueryPlan,
    pub effective_rule: DiscoveryRule,
    pub retained_media_ids: Vec<MediaID>,
    pub changed_sections: Vec<DiscoveryPlanEditSection>,
    pub conflicts: Vec<DiscoveryPlanEditConflict>,
    pub preview_revision: Option<String>,
    pub evaluation_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryPlanEditCommitRequest {
    pub schema_version: u32,
    pub request_id: Uuid,
    pub preview_request: DiscoveryPlanEditPreviewRequest,
    pub preview_revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryPlanEditAccepted {
    pub request: DiscoveryPlanEditCommitRequest,
    pub preview: DiscoveryPlanEditPreview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryPlanEditErrorCode {
    MalformedRequest,
    RequestTooLarge,
    UnsupportedVersion,
    InvalidPlan,
    InvalidDecisions,
    NotFound,
    UnsupportedBase,
    BaseChanged,
    AuthorityChanged,
    EvidenceChanged,
    PreviewChanged,
    RetentionConflict,
    RequestConflict,
    ExecutionBusy,
    PlanEditUnavailable,
    Internal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryPlanEditError {
    pub code: DiscoveryPlanEditErrorCode,
    pub message: String,
    pub status: u16,
    pub reason: Option<DiscoveryFailureReason>,
    pub details: DiscoveryFailureDetails,
    pub conflicts: Vec<DiscoveryPlanEditConflict>,
}

impl DiscoveryPlanEditError {
    pub fn new(code: DiscoveryPlanEditErrorCode) -> Self {
        use DiscoveryPlanEditErrorCode::*;
        let (status, message) = match code {
            MalformedRequest => (400, "Invalid plan edit request"),
            RequestTooLarge => (413, "Plan edit request exceeds its bounds"),
            UnsupportedVersion => (422, "Unsupported plan edit version"),
            InvalidPlan => (422, "The typed plan is invalid"),
            InvalidDecisions => {
                (422, "The reviewed scope or decisions are invalid")
            }
            NotFound => (404, "Discovery operation not found"),
            UnsupportedBase => {
                (409, "A completed version 4 proposal is required")
            }
            BaseChanged => (409, "The reviewed proposal changed"),
            AuthorityChanged => (409, "Discovery authority changed"),
            EvidenceChanged => (409, "Reviewed evidence changed"),
            PreviewChanged => (409, "The validated preview changed"),
            RetentionConflict => {
                (409, "The edit conflicts with retained results")
            }
            RequestConflict => (409, "Request identity names another command"),
            ExecutionBusy => {
                (429, "Discovery admission is temporarily unavailable")
            }
            PlanEditUnavailable => (503, "Plan edit execution is unavailable"),
            Internal => (500, "Plan edit could not be completed"),
        };
        Self {
            code,
            status,
            message: message.into(),
            reason: None,
            details: Default::default(),
            conflicts: Vec::new(),
        }
    }
}

impl std::fmt::Display for DiscoveryPlanEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for DiscoveryPlanEditError {}
