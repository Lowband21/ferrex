//! Immutable Lab checkpoint and grounded selection contracts.
use ferrex_model::{LibraryId, MediaID};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

/// Recipe policy used when a create request leaves it out.
pub fn default_policy() -> Value {
    json!({"max_entries":50,"repeat":"stop"})
}

pub const SNAPSHOT_LIMIT: usize = 2_000;
pub const CANDIDATE_LIMIT: usize = 48;
pub const ALTERNATE_LIMIT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Movie,
    Series,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRow {
    pub media_id: MediaID,
    pub title: String,
    pub year: Option<i32>,
    #[serde(default)]
    pub genres: Vec<String>,
    pub summary: Option<String>,
    pub runtime_minutes: Option<u32>,
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub synthetic_fields: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub library_id: LibraryId,
    pub captured_at_epoch_seconds: i64,
    pub title: String,
    pub rows: Vec<SnapshotRow>,
    pub content_hash: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardFilters {
    #[serde(default)]
    pub media_kinds: Vec<MediaKind>,
    #[serde(default)]
    pub genres_any: Vec<String>,
    /// Every named genre is required; independent of the existing OR list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres_all: Vec<String>,
    pub min_year: Option<i32>,
    pub max_year: Option<i32>,
    pub max_runtime_minutes: Option<u32>,
    #[serde(default)]
    pub exclude_media_ids: Vec<MediaID>,
    #[serde(default)]
    pub available_only: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub revision: u64,
    pub snapshot_id: Uuid,
    pub title: String,
    pub intent: String,
    pub filters: HardFilters,
    pub target_count: usize,
    pub alternate_count: usize,
    pub exact_movie_count: Option<usize>,
    pub policy: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateRow {
    pub reference: String,
    pub media: SnapshotRow,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateExclusion {
    pub media_id: MediaID,
    pub reason: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateCheckpoint {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub recipe_id: Uuid,
    pub recipe_revision: u64,
    pub snapshot_id: Uuid,
    pub snapshot_hash: String,
    pub filter_hash: String,
    pub content_hash: String,
    pub rows: Vec<CandidateRow>,
    pub exclusions: Vec<CandidateExclusion>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalMode {
    Deterministic,
    ModelChoice,
    Manual,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalItem {
    pub reference: String,
    pub media: SnapshotRow,
    pub reason: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proposal {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub recipe_id: Uuid,
    pub recipe_revision: u64,
    pub candidate_id: Uuid,
    pub candidate_hash: String,
    pub snapshot_hash: String,
    pub parent_id: Option<Uuid>,
    pub mode: ProposalMode,
    pub status: ProposalStatus,
    pub run_id: Option<Uuid>,
    pub items: Vec<ProposalItem>,
    pub alternates: Vec<ProposalItem>,
    pub locked_refs: Vec<String>,
    pub excluded_refs: Vec<String>,
    pub selection_hash: String,
    pub error: Option<String>,
    pub policy: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotCreateRequest {
    pub library_id: LibraryId,
    pub title: String,
    pub rows: Vec<SnapshotRow>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeCreateRequest {
    pub snapshot_id: Uuid,
    pub title: String,
    pub intent: String,
    #[serde(default)]
    pub filters: HardFilters,
    pub target_count: usize,
    #[serde(default)]
    pub alternate_count: usize,
    pub exact_movie_count: Option<usize>,
    #[serde(default = "default_policy")]
    pub policy: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeUpdateRequest {
    pub expected_revision: u64,
    pub recipe: RecipeCreateRequest,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateCreateRequest {
    pub recipe_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalCreateRequest {
    pub recipe_id: Uuid,
    pub candidate_id: Uuid,
    pub mode: ProposalMode,
    #[serde(default)]
    pub locked_refs: Vec<String>,
    #[serde(default)]
    pub excluded_refs: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalForkRequest {
    pub expected_parent_hash: String,
    pub mode: ProposalMode,
    #[serde(default)]
    pub locked_refs: Vec<String>,
    #[serde(default)]
    pub excluded_refs: Vec<String>,
    pub items: Option<Vec<String>>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub items: Vec<String>,
    pub alternates: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackPreference {
    Preferred,
    Tie,
    Neither,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedbackRequest {
    pub proposal_id: Uuid,
    pub compared_proposal_id: Option<Uuid>,
    pub relevance: Option<u8>,
    pub cohesion: Option<u8>,
    pub preference: Option<FeedbackPreference>,
    pub would_save: Option<bool>,
    #[serde(default)]
    pub keep_refs: Vec<String>,
    #[serde(default)]
    pub remove_refs: Vec<String>,
    #[serde(default)]
    pub note: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Feedback {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub request: FeedbackRequest,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcceptedSelection {
    pub proposal_id: Uuid,
    pub library_id: LibraryId,
    pub recipe_id: Uuid,
    pub recipe_revision: u64,
    pub snapshot_hash: String,
    pub candidate_hash: String,
    pub selection_hash: String,
    pub media_ids: Vec<MediaID>,
    pub locked_media_ids: Vec<MediaID>,
    pub provenance: Value,
    pub policy: Value,
}
