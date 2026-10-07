//! Explicit semantic discovery. Every selectable identity is server grounded.
use super::lab::{HardFilters, SnapshotRow};
use ferrex_model::{LibraryId, MediaID};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const NEMOTRON_MODEL: &str = "nvidia/nemotron-3-super-120b-a12b:free";
pub const NEMOTRON_PROVIDER: &str = "nvidia";
/// Memory/validation ceiling; the serialized envelope determines actual exposure.
pub const DISCOVERY_CANDIDATE_LIMIT: usize = 256;
pub const DISCOVERY_SELECTION_CONTRACT_VERSION: u32 = 2;
/// Version of the concise, model-authored answer-level selection interpretation.
pub const DISCOVERY_SELECTION_RATIONALE_VERSION: u32 = 1;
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
    /// Explicit opt-in; omitted historical requests keep their canonical bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<DiscoveryPipelineOptions>,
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
    pub version: u32,
    pub text: String,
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

impl DiscoveryProposal {
    /// Continue reuses a stored evaluation, including a partial evaluation. A
    /// historical thematic proposal has no plan or snapshot to resume.
    pub fn can_continue_evaluation(&self) -> bool {
        let (Some(_), Some(plan), Some(evaluation)) =
            (&self.request.pipeline, &self.query_plan, &self.evaluation)
        else {
            return false;
        };
        matches!(plan.version, 1 | 2)
            && evaluation.version == 1
            && !evaluation.revision.is_empty()
            && crate::application::lab_selection::canonical_hash(plan)
                .is_ok_and(|revision| {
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

/// Inspectable accepted intent. Per-run Keeps and collection Pins are not rules.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryRule {
    pub version: u32,
    /// Original explicit constraints remain distinct from editable planner assumptions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_filters: Option<HardFilters>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<DiscoveryPipelineOptions>,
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
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryComparisonProfile {
    Local,
    /// Explicit, bounded comparison of a stored packet through OpenRouter Luna.
    /// This does not select a pipeline planning or tool-loop profile.
    Luna,
}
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
    pub max_output_tokens: u32,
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
    Luna,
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
    pub url: String,
    pub excerpt: String,
    pub retrieved_at: String,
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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryPipelineCapabilities {
    pub version: u32,
    pub enabled: bool,
    pub profiles: Vec<DiscoveryPipelineProfile>,
    pub classifier_available: bool,
    pub max_evaluated_candidates: usize,
    pub max_requested_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryConsideredIdentitiesRequest {
    pub media_ids: Vec<MediaID>,
}

#[cfg(test)]
mod rationale_tests {
    use super::*;
    use crate::application::{
        discovery_refinement::proposal_revision, lab_selection::canonical_hash,
    };
    use serde_json::{Value, json};

    fn legacy_pair() -> (Value, DiscoveryProposal, DiscoveryRule) {
        let wire: Value = serde_json::from_str(include_str!(
            "../../../tests/semantic_discovery/fixtures/legacy_v2_wire_contract.json"
        ))
        .unwrap();
        let proposal = serde_json::from_value(wire[0].clone()).unwrap();
        let rule = serde_json::from_value(wire[1].clone()).unwrap();
        (wire, proposal, rule)
    }

    #[test]
    fn absent_rationale_preserves_deployed_proposal_and_request_digests() {
        let (wire, proposal, rule) = legacy_pair();
        assert!(proposal.choices[0].selection_rationale.is_none());
        assert_eq!(serde_json::to_value((&proposal, &rule)).unwrap(), wire);
        assert_eq!(
            proposal_revision(&proposal, &rule).unwrap(),
            "v1:4df14e3c10500560df00f9a1fe92c682ff4d99d2055ebc4ddbbf5cc6c10b5821"
        );
        assert_eq!(
            canonical_hash(&proposal.request).unwrap(),
            canonical_hash(&wire[0]["request"]).unwrap()
        );
    }

    #[test]
    fn rationale_text_and_version_are_immutable_proposal_content() {
        let (wire, mut proposal, rule) = legacy_pair();
        let original_revision = proposal_revision(&proposal, &rule).unwrap();
        let request_digest = canonical_hash(&proposal.request).unwrap();
        let rationale = DiscoverySelectionRationale {
            version: DISCOVERY_SELECTION_RATIONALE_VERSION,
            text: "Its tense pursuit fits your request for an urgent 1980s story; production technique remains uncertain.".into(),
        };
        proposal.choices[0].selection_rationale = Some(rationale.clone());
        let with_rationale = serde_json::to_value(&proposal).unwrap();
        assert_eq!(
            with_rationale["choices"][0]["selection_rationale"],
            json!({"version":1,"text":rationale.text})
        );
        assert_eq!(with_rationale["request"], wire[0]["request"]);
        assert_eq!(with_rationale["candidates"], wire[0]["candidates"]);
        assert_ne!(
            proposal_revision(&proposal, &rule).unwrap(),
            original_revision
        );
        assert_eq!(canonical_hash(&proposal.request).unwrap(), request_digest);

        // A later/unknown stored version must not be silently rewritten to v1.
        let mut future = with_rationale;
        future["choices"][0]["selection_rationale"]["version"] = json!(77);
        let restored: DiscoveryProposal =
            serde_json::from_value(future.clone()).unwrap();
        assert_eq!(serde_json::to_value(&restored).unwrap(), future);
        assert_eq!(
            proposal_revision(&restored, &rule).unwrap(),
            canonical_hash(&(future, &rule)).unwrap()
        );
    }
}
