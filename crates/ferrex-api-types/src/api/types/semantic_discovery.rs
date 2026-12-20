//! Explicit semantic discovery. Every selectable identity is server grounded.
use super::lab::{HardFilters, SnapshotRow};
use ferrex_model::{LibraryId, MediaID};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

mod failure;
mod plan_edit;
mod runtime_progress;
pub use failure::{
    DiscoveryFailure, DiscoveryFailureDetails, DiscoveryFailureKind,
    DiscoveryFailureReason, DiscoveryFailureStage,
};
pub use plan_edit::*;
pub use runtime_progress::*;

pub const NEMOTRON_MODEL: &str = "nvidia/nemotron-3-super-120b-a12b:free";
pub const NEMOTRON_PROVIDER: &str = "nvidia";
/// Memory/validation ceiling; the serialized envelope determines actual exposure.
pub const DISCOVERY_CANDIDATE_LIMIT: usize = 256;
pub const DISCOVERY_SELECTION_CONTRACT_VERSION: u32 = 2;
/// Version of the concise, model-authored answer-level selection interpretation.
pub const DISCOVERY_SELECTION_RATIONALE_VERSION: u32 = 1;
/// Recall-oriented selector-authored reason, caveat and provenance.
pub const DISCOVERY_RECOMMENDATION_VERSION: u32 = 2;
/// Unicode character ceiling applied when accepting a new model rationale.
pub const DISCOVERY_SELECTION_RATIONALE_MAX_CHARS: usize = 640;
// Three bounded 64 KiB prompts plus three 2500-token generations, rounded up.
// Conservatively allow one input token per byte; missing usage keeps this charge.
pub const DISCOVERY_RESERVED_TOKENS: i64 = 205_000;
pub const DISCOVERY_RESERVED_REQUESTS: i64 = 9;

fn default_count() -> usize {
    8
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryRequest {
    pub request_id: Uuid,
    /// Required reviewed discovery settings. Missing or null settings are invalid.
    pub pipeline: DiscoveryPipelineOptions,
    pub prompt: String,
    #[serde(default)]
    pub library_ids: Vec<LibraryId>,
    #[serde(default)]
    pub filters: HardFilters,
    /// Reference context is retained even when the same title is excluded.
    #[serde(default)]
    pub reference_media_ids: Vec<MediaID>,
    #[serde(default)]
    pub pinned_media_ids: Vec<MediaID>,
    #[serde(default = "default_count")]
    pub target_count: usize,
    #[serde(default)]
    pub use_watch_history: bool,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryEvidence {
    pub reference: String,
    pub library_id: LibraryId,
    pub metadata: SnapshotRow,
    pub metadata_hash: String,
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplement: Option<DiscoverySupplement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<DiscoveryEvidenceDetails>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscoveryCoverage {
    pub scanned_works: u64,
    pub eligible_works: u64,
    pub candidate_works: usize,
    pub complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<super::search::GlobalSearchCard>,
    pub media_id: MediaID,
    pub title: String,
    pub evidence_reference: String,
    /// Facts are rendered from the evidence packet, never copied from model prose.
    pub facts: Vec<String>,
    pub interpretation: String,
    /// Advisory model interpretation bound to this accepted choice and proposal.
    /// Missing historical rationales remain omitted to preserve canonical hashes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_rationale: Option<DiscoverySelectionRationale>,
    /// Present only for the reliability pipeline; uncertainty is never a filter waiver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncertain: Option<bool>,
}

/// A concise, query-specific reason for a pick, separate from catalog facts and
/// server-derived uncertainty. Historical versions/text are retained verbatim;
/// consumers render only versions they support.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoverySelectionRationale {
    /// Model-authored qualification; the server validates its shape, not its judgment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caveat: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub basis: Vec<DiscoveryRationaleBasis>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_handles: Vec<String>,
    pub version: u32,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryRationaleBasis {
    Catalog,
    StoredSources,
    ModelKnowledge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryProposal {
    /// Absent on historical proposals: omission preserves their immutable digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_contract_version: Option<u32>,
    /// Server-derived constraints, separate from the immutable original request.
    /// Missing on older proposals and omitted to preserve their canonical hashes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eligibility: Option<DiscoveryEligibility>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_plan: Option<DiscoveryQueryPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluation: Option<DiscoveryEvaluationSnapshot>,
    pub id: Uuid,
    pub run_id: Uuid,
    pub owner_id: Uuid,
    pub server_id: Uuid,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub request: DiscoveryRequest,
    pub candidates: Vec<DiscoveryEvidence>,
    pub reference_context: Vec<DiscoveryEvidence>,
    pub coverage: DiscoveryCoverage,
    pub choices: Vec<DiscoveryChoice>,
    pub notices: Vec<String>,
    pub model: String,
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
            original_filters: Some(request.filters.clone()),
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
}

impl DiscoveryProposal {
    /// Continue reuses the matching stored plan and evaluation, including a
    /// partial evaluation.
    pub fn can_continue_evaluation(&self) -> bool {
        let (Some(plan), Some(evaluation)) =
            (&self.query_plan, &self.evaluation)
        else {
            return false;
        };
        plan.version == 4
            && evaluation.version == 2
            && !evaluation.revision.is_empty()
            && crate::canonical::canonical_hash(plan).is_ok_and(|revision| {
                revision == evaluation.query_plan_revision
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryEligibility {
    pub version: u32,
    pub filters: HardFilters,
    /// Recognized affirmative clauses. Ambiguous/soft wording is not a filter.
    pub recognized_clauses: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryStartResponse {
    pub proposal_id: Uuid,
    pub run_id: Uuid,
}

/// Authority captured by the reviewed operation, not supplied to widen access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryAuthority {
    pub owner_id: Uuid,
    pub server_id: Uuid,
    pub policy_revision: i64,
    pub corpus_revision: i64,
}

/// Semantic steering is distinct from the code-enforced hard filters.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DiscoveryRefinementTarget {
    Results,
    Title { media_id: MediaID },
    Quality { media_id: MediaID, quality: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoverySteering {
    pub target: DiscoveryRefinementTarget,
    pub instruction: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DiscoveryRefinementScope {
    /// Retain every current choice outside this exact selection.
    Selection { media_ids: Vec<MediaID> },
    /// Refine everything except the explicit Keeps.
    Remaining,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryRefinementRequest {
    pub request_id: Uuid,
    pub base_proposal_id: Uuid,
    pub base_revision: String,
    /// Reviewed order including manual additions from the server-owned snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_media_ids: Option<Vec<MediaID>>,
    /// Reuse this exact plan and completed evaluation work, preserving reviewed
    /// membership and order while adding further suggestions. Omitted on
    /// historical refinements.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub continue_evaluation: bool,
    pub scope: DiscoveryRefinementScope,
    pub steering: DiscoverySteering,
    #[serde(default)]
    pub keep_media_ids: Vec<MediaID>,
    #[serde(default)]
    pub exclude_media_ids: Vec<MediaID>,
}

impl DiscoveryRefinementRequest {
    /// A plain adjustment to the remaining suggestions. Every caller sends
    /// the identity and revision of the exact proposal it reviewed.
    pub fn follow_up(
        request_id: Uuid,
        base_proposal_id: Uuid,
        base_revision: String,
        instruction: String,
    ) -> Self {
        Self {
            request_id,
            base_proposal_id,
            base_revision,
            scope: DiscoveryRefinementScope::Remaining,
            steering: DiscoverySteering {
                target: DiscoveryRefinementTarget::Results,
                instruction,
            },
            reviewed_media_ids: None,
            continue_evaluation: false,
            keep_media_ids: Vec::new(),
            exclude_media_ids: Vec::new(),
        }
    }
}

/// Inspectable accepted intent. Per-run Keeps and collection Pins are not rules.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryRule {
    pub version: u32,
    /// Original explicit constraints remain distinct from editable planner assumptions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_filters: Option<HardFilters>,
    /// Required settings for every accepted discovery rule.
    pub pipeline: DiscoveryPipelineOptions,
    pub prompt: String,
    pub library_ids: Vec<LibraryId>,
    pub filters: HardFilters,
    pub reference_media_ids: Vec<MediaID>,
    pub target_count: usize,
    pub use_watch_history: bool,
    pub language: Option<String>,
    pub steering: Vec<DiscoverySteering>,
}

/// Persisted atomically with the run reservation. Scope remains replayable even
/// after its parent is no longer eligible for a new inference operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryRefinementContext {
    pub request: DiscoveryRefinementRequest,
    pub rule: DiscoveryRule,
    pub base_order: Vec<MediaID>,
    pub retained_media_ids: Vec<MediaID>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryOperation {
    pub request_id: Uuid,
    pub authority: DiscoveryAuthority,
    pub record: DiscoveryRunRecord,
    /// v1 SHA-256 of the immutable proposal and its structured rule.
    pub proposal_revision: Option<String>,
    pub rule: DiscoveryRule,
    pub refinement: Option<DiscoveryRefinementRequest>,
    pub comparison: Option<DiscoveryComparisonResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_edit: Option<DiscoveryPlanEditAccepted>,
    /// Absent for historical runs or unavailable/unsupported progress data.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "runtime_progress::deserialize_optional_progress"
    )]
    pub progress: Option<DiscoveryProgressReadback>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryComparisonProfile {
    Local,
    /// Explicit, bounded comparison of a stored packet through the configured OpenRouter model.
    /// This does not select a pipeline planning or tool-loop profile.
    // Legacy wire ID retained for existing clients and stored records.
    #[serde(rename = "luna")]
    Hosted,
}
/// Historical fixture model; runtime routing comes from advertised configuration.
pub const LUNA_COMPARISON_MODEL: &str = "openai/gpt-6-luna";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryComparisonRequest {
    pub request_id: Uuid,
    pub base_proposal_id: Uuid,
    pub base_revision: String,
    pub profile: DiscoveryComparisonProfile,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryProviderProfile {
    pub id: String,
    pub model: String,
    pub is_default: bool,
}

/// Server-only persisted comparison input. A client cannot supply evidence.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryComparisonContext {
    pub request: DiscoveryComparisonRequest,
    pub rule: DiscoveryRule,
    pub base_proposal: DiscoveryProposal,
    pub retained_order: Option<DiscoveryRefinementContext>,
    pub model: String,
    pub evidence_revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryComparisonResult {
    pub request: DiscoveryComparisonRequest,
    pub evidence_revision: String,
    pub requested_model: String,
    pub actual_model: Option<String>,
    /// Wall time including queue time; null while unfinished.
    pub elapsed_ms: Option<i64>,
    pub accounted_tokens: i64,
    pub usage_known: bool,
    pub provider_requests: i64,
}

/// An advisory annotation cannot replace explicit account or selection policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassifierAnnotation {
    pub media_id: MediaID,
    pub model_revision: String,
    pub rubric_revision: String,
    pub metadata_hash: String,
    pub label: String,
    pub score: Option<f32>,
    pub insufficient_evidence: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryRunRecord {
    pub proposal_id: Uuid,
    pub run_id: Uuid,
    pub status: super::lab::ProposalStatus,
    pub proposal: Option<DiscoveryProposal>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<DiscoveryFailure>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscoveryBudgetPolicy {
    pub background_enabled: bool,
    pub monthly_token_budget: i64,
    pub monthly_request_budget: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoverySupplement {
    pub summary: Option<String>,
    pub genres: Vec<String>,
    pub source: String,
}

/// Runtime profiles are server configured. A client cannot name arbitrary paid models.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryPipelineProfile {
    #[default]
    Super,
    // Legacy wire ID retained for existing clients and stored records.
    #[serde(rename = "luna")]
    Hosted,
    Astra,
}
fn default_evaluation_limit() -> usize {
    4096
}
fn default_classifier() -> bool {
    true
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryPipelineOptions {
    #[serde(default)]
    pub planner_profile: DiscoveryPipelineProfile,
    #[serde(default)]
    pub selector_profile: DiscoveryPipelineProfile,
    #[serde(default = "default_classifier")]
    pub classifier_enabled: bool,
    /// An explicit processing bound; coverage reports when this stops evaluation.
    #[serde(default = "default_evaluation_limit")]
    pub max_evaluated_candidates: usize,
}
impl Default for DiscoveryPipelineOptions {
    fn default() -> Self {
        Self {
            planner_profile: Default::default(),
            selector_profile: Default::default(),
            classifier_enabled: true,
            max_evaluated_candidates: default_evaluation_limit(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(Default)]
pub struct DiscoverySemanticCriterion {
    /// Absent only on historical plans. Version 3 requires a valid recipe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub research_recipe: Option<DiscoveryResearchRecipe>,
    pub id: String,
    /// One independently answerable semantic question, never year arithmetic.
    pub question: String,
    /// The exact person, role, work, or branch to which the question applies.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub positive_criteria: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub negative_criteria: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_fields: Vec<crate::query::expression::QueryField>,
}
/// Server-owned operation policy. Never accepted from a discovery request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryEvaluationPolicy {
    pub version: u32,
    pub candidate_window: usize,
    pub research_requests_per_operation: usize,
}
impl Default for DiscoveryEvaluationPolicy {
    fn default() -> Self {
        Self {
            version: 1,
            candidate_window: 96,
            research_requests_per_operation: 8,
        }
    }
}
impl DiscoveryEvaluationPolicy {
    pub fn valid(&self) -> bool {
        self.version == 1
            && (1..=4096).contains(&self.candidate_window)
            && self.research_requests_per_operation <= 64
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryResearchKind {
    Factual,
    Interpretive,
}
/// Planner-authored retrieval requirements; runtime supplies exact candidate identity.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryResearchRecipe {
    pub version: u32,
    /// Required for recipe v2; absent only on historical recipes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<DiscoveryResearchKind>,
    pub question: String,
    pub required_evidence: Vec<String>,
    pub scope: String,
    /// Search is useful before judging when these named facts are unavailable.
    /// Empty means the current candidate only. Shared retrieval requires exact
    /// authorized targets; an actor name never grants cross-work applicability.
    pub shared_targets: Vec<MediaID>,
    pub requires_external_evidence: bool,
    pub obvious_gap_fields: Vec<crate::query::expression::QueryField>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryAssumption {
    pub id: String,
    pub interpretation: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryQueryPlan {
    pub version: u32,
    /// Version 2 preserves complete branch logic; absent on historical v1 plans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logic: Option<crate::query::discovery_logic::DiscoveryPlanLogic>,
    pub explicit_filters: HardFilters,
    pub hard_filters: HardFilters,
    pub semantic_criteria: Vec<DiscoverySemanticCriterion>,
    pub assumptions: Vec<DiscoveryAssumption>,
    pub recognized_clauses: Vec<String>,
    pub conflicts: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryResearchSource {
    /// Historical excerpts have no binding and cannot enter the v3 cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<DiscoveryEvidenceBinding>,
    pub url: String,
    pub excerpt: String,
    pub retrieved_at: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryEvidenceBinding {
    pub version: u32,
    pub identity: MediaID,
    pub criteria: Vec<String>,
    pub recipe_revision: String,
    pub scope: Vec<String>,
    pub source_hash: String,
    pub applicable_targets: Vec<MediaID>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscoveryEvidenceDetails {
    pub version: u32,
    pub credits: Vec<String>,
    pub keywords: Vec<String>,
    pub context: Vec<String>,
    pub missing_information: Vec<String>,
    pub research_sources: Vec<DiscoveryResearchSource>,
    /// Complete structured catalog evidence and its explicit coverage. Absent
    /// on historical proposals so their persisted revision stays unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_metadata: Option<crate::query::expression::QueryMetadata>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matched_filter_facts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_criteria: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deterministic_match: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryClassifierJudgment {
    pub version: u32,
    pub media_id: MediaID,
    pub model_snapshot: String,
    pub rubric_revision: String,
    pub query_plan_version: u32,
    pub evidence_hash: String,
    /// Noul match probability; distribution concentration is not used for sorting.
    pub match_probability: Option<f64>,
    pub evidence_sufficient: Option<bool>,
    pub raw: serde_json::Value,
    pub usage: serde_json::Value,
    /// False until representative held-out query calibration supports rejection.
    pub calibrated: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryEvaluationSnapshot {
    pub version: u32,
    pub revision: String,
    pub query_plan_revision: String,
    pub evaluated_count: usize,
    pub classified_count: usize,
    pub inspected_count: usize,
    pub complete: bool,
    pub partial_reason: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryConsideredCandidate {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matched_filter_facts: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deterministic_match: bool,
    pub media_id: MediaID,
    pub title: String,
    pub year: Option<i32>,
    pub card: Option<super::search::GlobalSearchCard>,
    pub evidence_hash: String,
    pub judgment: Option<DiscoveryClassifierJudgment>,
    pub estimated_match_probability: Option<f64>,
    pub classified: bool,
    pub inspected: bool,
    pub selected: bool,
    pub uncertain: bool,
    pub rank: usize,
}
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryConsideredSort {
    #[default]
    Relevance,
    Title,
    Year,
}
fn default_considered_page_size() -> usize {
    48
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryConsideredPageRequest {
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default = "default_considered_page_size")]
    pub page_size: usize,
    #[serde(default)]
    pub sort: DiscoveryConsideredSort,
}
impl Default for DiscoveryConsideredPageRequest {
    fn default() -> Self {
        Self {
            cursor: None,
            page_size: default_considered_page_size(),
            sort: Default::default(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryConsideredPage {
    pub version: u32,
    pub proposal_id: Uuid,
    pub proposal_revision: String,
    pub evidence_revision: String,
    pub items: Vec<DiscoveryConsideredCandidate>,
    pub next_cursor: Option<String>,
    pub total: usize,
}
/// Exact, independently admitted read of an immutable evaluation. No inference.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryEvidenceExportRequest {
    pub export_id: Uuid,
    pub evaluation_revision: String,
    pub offset: usize,
    pub limit: usize,
}
impl DiscoveryEvidenceExportRequest {
    pub fn valid(&self) -> bool {
        !self.export_id.is_nil()
            && (1..=4).contains(&self.limit)
            && self.evaluation_revision.len() == 64
            && self
                .evaluation_revision
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
    }
    /// Domain-separated hash input shared by server and native driver.
    pub fn admission_body(&self, proposal_id: Uuid) -> serde_json::Value {
        serde_json::json!({"operation":"read_evaluated_evidence", "proposal_id":proposal_id,"query":self})
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryEvidenceExportItem {
    pub evidence_hash: String,
    pub evidence: DiscoveryEvidence,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryEvidenceExportPage {
    pub version: u32,
    pub proposal_id: Uuid,
    pub run_id: Uuid,
    pub evaluation: DiscoveryEvaluationSnapshot,
    pub query_plan: DiscoveryQueryPlan,
    pub request: DiscoveryRequest,
    pub items: Vec<DiscoveryEvidenceExportItem>,
    pub offset: usize,
    pub next_offset: Option<usize>,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryPipelineCapabilities {
    pub version: u32,
    pub enabled: bool,
    pub profiles: Vec<DiscoveryPipelineProfile>,
    pub classifier_available: bool,
    pub max_evaluated_candidates: usize,
    pub max_requested_count: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan_edit_v1: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryConsideredIdentitiesRequest {
    pub media_ids: Vec<MediaID>,
}
