//! Watch-state domain logic for tracking per-user media progress.
//!
//! Consolidates the previous `watch_status` root module under the domain layer
//! so downstream crates can import via `crate::domain::watch::*` while legacy
//! paths continue to work through compatibility shims.

mod bulk;
pub use bulk::*;

// Re-export identity types from model for convenience
pub use crate::types::watch::{
    EpisodeKey, EpisodeStatus, NextEpisode, NextReason, SeasonKey,
    SeasonWatchStatus, SeriesWatchStatus,
};
use ferrex_model::{LibraryId, MediaID, VideoMediaType};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
};
use uuid::Uuid;

pub const FERREX_WATCH_COMPLETION_THRESHOLD_ENV: &str =
    "FERREX_WATCH_COMPLETION_THRESHOLD";
pub const FERREX_WATCH_RESUME_MIN_POSITION_SECONDS_ENV: &str =
    "FERREX_WATCH_RESUME_MIN_POSITION_SECONDS";
pub const FERREX_WATCH_RESUME_MIN_PROGRESS_RATIO_ENV: &str =
    "FERREX_WATCH_RESUME_MIN_PROGRESS_RATIO";
pub const FERREX_WATCH_RESUME_MIN_REMAINING_SECONDS_ENV: &str =
    "FERREX_WATCH_RESUME_MIN_REMAINING_SECONDS";

/// Default completion threshold used by shared watch-state helpers.
pub const DEFAULT_COMPLETION_THRESHOLD: f32 = 0.95;
/// Minimum playback position before a partially watched item is resumable.
pub const DEFAULT_RESUME_MIN_POSITION_SECONDS: f32 = 30.0;
/// Minimum playback ratio before a partially watched item is resumable.
pub const DEFAULT_RESUME_MIN_PROGRESS_RATIO: f32 = 0.02;
/// Minimum remaining runtime required to show a resume action.
pub const DEFAULT_RESUME_MIN_REMAINING_SECONDS: f32 = 60.0;

/// Server-configurable watch-state thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchResumePolicy {
    pub completion_threshold: f32,
    pub resume_min_position_seconds: f32,
    pub resume_min_progress_ratio: f32,
    pub resume_min_remaining_seconds: f32,
}

impl WatchResumePolicy {
    pub const fn default_values() -> Self {
        Self {
            completion_threshold: DEFAULT_COMPLETION_THRESHOLD,
            resume_min_position_seconds: DEFAULT_RESUME_MIN_POSITION_SECONDS,
            resume_min_progress_ratio: DEFAULT_RESUME_MIN_PROGRESS_RATIO,
            resume_min_remaining_seconds: DEFAULT_RESUME_MIN_REMAINING_SECONDS,
        }
    }

    pub fn from_env() -> Self {
        let defaults = Self::default_values();
        Self {
            completion_threshold: parse_watch_threshold_env(
                FERREX_WATCH_COMPLETION_THRESHOLD_ENV,
                defaults.completion_threshold,
            )
            .clamp(0.0, 1.0),
            resume_min_position_seconds: parse_watch_threshold_env(
                FERREX_WATCH_RESUME_MIN_POSITION_SECONDS_ENV,
                defaults.resume_min_position_seconds,
            ),
            resume_min_progress_ratio: parse_watch_threshold_env(
                FERREX_WATCH_RESUME_MIN_PROGRESS_RATIO_ENV,
                defaults.resume_min_progress_ratio,
            )
            .clamp(0.0, 1.0),
            resume_min_remaining_seconds: parse_watch_threshold_env(
                FERREX_WATCH_RESUME_MIN_REMAINING_SECONDS_ENV,
                defaults.resume_min_remaining_seconds,
            ),
        }
    }

    pub fn is_completed_progress(&self, position: f32, duration: f32) -> bool {
        duration > 0.0 && position / duration >= self.completion_threshold
    }

    pub fn is_resume_eligible(&self, position: f32, duration: f32) -> bool {
        if duration <= 0.0 || position < self.resume_min_position_seconds {
            return false;
        }

        if self.is_completed_progress(position, duration) {
            return false;
        }

        let progress = position / duration;
        let remaining = (duration - position).max(0.0);

        progress >= self.resume_min_progress_ratio
            && remaining >= self.resume_min_remaining_seconds
    }
}

impl Default for WatchResumePolicy {
    fn default() -> Self {
        Self::default_values()
    }
}

fn parse_watch_threshold_env(name: &str, default: f32) -> f32 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(default)
}

/// User's complete watch state across all media
///
/// Maintains two collections:
/// - `in_progress`: Active items being watched (limited to ~50 items)
/// - `completed`: Set of completed media for efficient lookup
///
/// The server can keep a late bookmark for a cut with extra scenes.
#[derive(Debug, Clone)]
pub struct UserWatchState {
    /// Applies to ordinary progress without a verified ending. Older
    /// servers send no policy and retain the shared defaults.
    pub resume_policy: WatchResumePolicy,

    /// List of actively watching items (typically 10-50 items)
    ///
    /// Ordered by last_watched timestamp (most recent first)
    pub in_progress: HashMap<Uuid, InProgressItem>,

    /// Set of completed media IDs for efficient "watched" badge display
    ///
    /// Uses HashSet for O(1) lookup performance
    pub completed: HashSet<Uuid>,
}

// Custom serialization to handle HashMap with MediaID keys
impl Serialize for UserWatchState {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use serde::ser::SerializeStruct;

        // Convert HashMap<MediaID, InProgressItem> to Vec<&InProgressItem> for serialization
        let in_progress_vec: Vec<&InProgressItem> =
            self.in_progress.values().collect();

        let custom = self.resume_policy != WatchResumePolicy::default();
        let mut state = serializer
            .serialize_struct("UserWatchState", 2 + usize::from(custom))?;
        state.serialize_field("in_progress", &in_progress_vec)?;
        state.serialize_field("completed", &self.completed)?;
        if custom {
            state.serialize_field("resume_policy", &self.resume_policy)?;
        }
        state.end()
    }
}

impl<'de> Deserialize<'de> for UserWatchState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Debug, Deserialize)]
        struct UserWatchStateHelper {
            #[serde(default)]
            resume_policy: WatchResumePolicy,
            in_progress: Vec<InProgressItem>,
            completed: Vec<Uuid>,
        }

        let helper = UserWatchStateHelper::deserialize(deserializer)?;

        let mut in_progress_map = HashMap::new();
        for item in helper.in_progress {
            in_progress_map.insert(item.media_id, item);
        }

        Ok(UserWatchState {
            resume_policy: helper.resume_policy,
            in_progress: in_progress_map,
            completed: helper.completed.into_iter().collect(),
        })
    }
}

impl UserWatchState {
    pub fn get_watch_progress(&self, media_id: &Uuid) -> Option<WatchProgress> {
        if self.completed.contains(media_id) {
            Some(WatchProgress::new(1.0))
        } else if let Some(item) = self.get_by_media_id(media_id) {
            Some(item.to_watch_progress())
        } else {
            Some(WatchProgress::new(0.0))
        }
    }

    pub fn get_by_media_id(&self, media_id: &Uuid) -> Option<&InProgressItem> {
        self.in_progress.get(media_id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Hash, PartialEq, Eq)]
pub enum ItemWatchStatus {
    InProgress(InProgressItem),
    Completed(CompletedItem),
}

impl ItemWatchStatus {
    pub fn to_watch_progress(self) -> WatchProgress {
        match self {
            ItemWatchStatus::InProgress(in_progress_item) => {
                in_progress_item.to_watch_progress()
            }
            ItemWatchStatus::Completed(completed_item) => {
                completed_item.to_watch_progress()
            }
        }
    }
}

/// Item currently being watched
///
/// Represents a single media item with viewing progress.
/// The server keeps it until the cut-specific or configured finish time.
///
/// # Example
///
/// ```json
/// {
///   "media_id": "movie:550e8400-e29b-41d4-a716-446655440000",
///   "position": 3600.0,
///   "duration": 7200.0,
///   "last_watched": 1704067200
/// }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InProgressItem {
    /// The media being watched
    pub media_id: Uuid,
    /// Only this file has a verified ending that may override the usual
    /// percentage or remaining-time cutoff. Older servers omit the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending_file_id: Option<Uuid>,
    /// Current playback position in seconds
    pub position: f32,
    /// Total duration in seconds
    pub duration: f32,
    /// Unix timestamp of last update
    pub last_watched: i64,
}

impl Eq for InProgressItem {}

impl PartialEq for InProgressItem {
    fn eq(&self, other: &Self) -> bool {
        self.media_id == other.media_id
    }
}

impl Hash for InProgressItem {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.media_id.hash(state);
    }
}

impl InProgressItem {
    pub fn to_watch_progress(&self) -> WatchProgress {
        WatchProgress::from(self)
    }
}

/// Hint describing the primary action for a continue-watching card.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ContinueWatchingActionHint {
    Resume,
    NextEpisode,
}

/// Playback target clients should invoke for a continue-watching card.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ContinueWatchingActionTarget {
    pub media_id: Uuid,
    pub media_type: VideoMediaType,
}

/// Display/action-ready continue-watching row returned by JSON APIs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContinueWatchingItem {
    /// Backwards-compatible primary playback target for existing JSON clients.
    pub media_id: Uuid,
    /// Media type of the card itself.
    pub media_type: VideoMediaType,
    /// Logical movie/series item represented by the card.
    pub card_media_id: Uuid,
    /// Explicit action target for deterministic client recovery/resume flows.
    pub action_target: ContinueWatchingActionTarget,
    /// Hint describing the primary card action.
    pub action_hint: ContinueWatchingActionHint,
    /// Current playback position in seconds for the action target.
    pub position: f32,
    /// Total runtime in seconds for the action target.
    pub duration: f32,
    /// Unix timestamp of the last meaningful watch activity.
    pub last_watched: i64,
    /// Denormalized display title for the card.
    pub title: String,
    /// Optional subtitle / episode label for rendering resume intent.
    #[serde(default)]
    pub subtitle: Option<String>,
    /// Optional poster image iid for the card.
    #[serde(default)]
    pub poster_iid: Option<Uuid>,
}

/// Library-scoped continue/next-up row for a series card.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SeriesContinueWatchingItem {
    /// Series card represented by this row.
    pub series_id: Uuid,
    /// Library that supplied the series card and playback target.
    pub library_id: LibraryId,
    /// Reliable episode action target when one was resolved in the library.
    pub action_episode_id: Option<Uuid>,
    /// Hint describing whether the action resumes progress or plays next up.
    pub action_hint: ContinueWatchingActionHint,
    /// Current playback position in seconds for resume rows, or zero for next-up.
    pub position: f32,
    /// Total media duration in seconds for resume rows, or zero for next-up.
    pub duration: f32,
    /// Unix timestamp of the last meaningful watch activity in this series.
    pub last_watched: i64,
    /// Denormalized display title for the series card when available.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional subtitle / episode label for rendering resume intent.
    #[serde(default)]
    pub subtitle: Option<String>,
    /// Optional poster image iid for the series card.
    #[serde(default)]
    pub poster_iid: Option<Uuid>,
}

/// Watched item
///
/// Represents a single completed media item.
/// # Example
///
/// ```json
/// {
///   "media_id": "movie:550e8400-e29b-41d4-a716-446655440000",
///   "last_watched": 1704067200
/// }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletedItem {
    /// The media being watched
    pub media_id: MediaID,
    /// Unix timestamp of last update
    pub last_watched: i64,
}

impl Eq for CompletedItem {}

impl PartialEq for CompletedItem {
    fn eq(&self, other: &Self) -> bool {
        self.media_id == other.media_id
    }
}

impl Hash for CompletedItem {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.media_id.hash(state);
    }
}

impl CompletedItem {
    pub fn to_watch_progress(&self) -> WatchProgress {
        WatchProgress::from(self)
    }
}

/// Filter for watch status queries
///
/// Used to filter media by watch status in query operations.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum WatchStatusFilter {
    /// Media never watched by the user
    Unwatched,
    /// Media currently being watched, including unfinished late scenes
    InProgress,
    /// Media watched to completion
    Completed,
    /// Media watched within the specified number of days
    RecentlyWatched {
        /// Number of days to look back
        days: u32,
    },
}

/// Progress update request
///
/// Sent by clients to update viewing progress. Progress updates
/// are typically sent every 10-30 seconds during playback.
///
/// # Validation
///
/// - `position` must be >= 0
/// - `duration` must be > 0
/// - `position` should not exceed `duration`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProgressRequest {
    /// Media to update progress for (required for movies; for episodes this is the EpisodeReference id)
    pub media_id: Uuid,
    /// Type of media (movie, series, season, episode)
    pub media_type: VideoMediaType,
    /// Current playback position in seconds
    pub position: f32,
    /// Total media duration in seconds
    pub duration: f32,
    /// Optional identity locator for episodes to update identity-based state
    #[serde(default)]
    pub episode: Option<EpisodeKey>,
    /// Optional hint of the specific media UUID used for playback (useful for identity rows)
    #[serde(default)]
    pub last_media_uuid: Option<Uuid>,
}

/// Maximum canonical-plus-alias UUIDs transported for one progress mutation.
/// 4,096 UUIDs occupy 64 KiB of UUID payload (about 80 KiB in PostgreSQL's
/// binary array format). Preparation probes at most one extra entry and refuses
/// overflow before returning an array or changing watch state; it never truncates.
pub const MAX_WATCH_PROGRESS_CLEANUP_UUIDS: usize = 4096;

/// Internal write policy; this is not a client wire field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchProgressValidation {
    JsonBounds,
    ExistingStreaming,
}

/// Raw target submitted to the repository's authorized progress boundary.
/// Canonical identity, cleanup aliases and episode identity are prepared there,
/// on one connection after authority and account locks. Client episode hints
/// deliberately have no place in this input.
#[derive(Debug, Clone)]
pub struct WatchProgressInput {
    pub media_id: Uuid,
    pub media_type: Option<VideoMediaType>,
    pub position: f32,
    pub duration: f32,
    pub last_media_uuid: Option<Uuid>,
    pub validation: WatchProgressValidation,
}

/// Watch progress percentage
#[derive(Debug, Clone, Copy)]
pub struct WatchProgress {
    fraction: f32,
    completed: bool,
}

impl WatchProgress {
    /// Create a new watch progress, clamping between 0.0 and 1.0
    pub fn new(progress: f32) -> Self {
        Self {
            fraction: progress.clamp(0.0, 1.0),
            completed: progress >= DEFAULT_COMPLETION_THRESHOLD,
        }
    }

    /// Get the progress as a percentage (0.0 to 1.0)
    pub fn as_percentage(&self) -> f32 {
        self.fraction
    }

    /// The server can preserve a position beyond the default threshold.
    pub fn is_completed(&self) -> bool {
        self.completed
    }

    /// Check if this item has been started
    pub fn is_started(&self) -> bool {
        self.fraction > 0.0
    }
}

impl From<&InProgressItem> for WatchProgress {
    fn from(item: &InProgressItem) -> Self {
        // InProgressItem is an explicit decision. Keep the true percentage
        // for the bar, even if an extra scene is in the last few seconds.
        Self {
            fraction: (item.position / item.duration).clamp(0.0, 1.0),
            completed: false,
        }
    }
}

impl From<&CompletedItem> for WatchProgress {
    fn from(_: &CompletedItem) -> Self {
        WatchProgress::new(1.0)
    }
}

impl UserWatchState {
    /// Create a new empty watch state
    pub fn new() -> Self {
        Self {
            resume_policy: WatchResumePolicy::default(),
            in_progress: HashMap::new(),
            completed: HashSet::new(),
        }
    }

    /// Update progress for a media item
    pub fn update_progress(
        &mut self,
        media_id: Uuid,
        position: f32,
        duration: f32,
    ) -> InProgressItem {
        let progress_item = InProgressItem {
            media_id,
            ending_file_id: None,
            position,
            duration,
            last_watched: chrono::Utc::now().timestamp(),
        };

        if self.resume_policy.is_completed_progress(position, duration) {
            self.in_progress.remove(&media_id);
            self.completed.insert(media_id);
        } else if position > 0.0 && duration > 0.0 {
            self.completed.remove(&media_id);
            self.in_progress.insert(media_id, progress_item.clone());
        }
        progress_item
    }

    /// Check if a media item is completed
    pub fn is_completed(&self, media_id: &Uuid) -> bool {
        self.completed.contains(media_id)
    }

    /// Get progress for a specific media item
    pub fn get_progress(&self, media_id: &Uuid) -> Option<WatchProgress> {
        self.in_progress.get(media_id).map(WatchProgress::from)
    }

    /// Get continue watching items (sorted by last watched)
    pub fn get_continue_watching(
        self,
        _limit: usize,
    ) -> HashMap<Uuid, InProgressItem> {
        self.in_progress
        //let mut items: Vec<InProgressItem> = self.in_progress.values().cloned().collect();
        //items.sort_by(|a, b| b.last_watched.cmp(&a.last_watched));
        //items.truncate(limit);
        //items
    }

    /// Clear watch progress for a specific item
    pub fn clear_progress(&mut self, media_id: &Uuid) {
        self.in_progress.remove(media_id);
        self.completed.remove(media_id);
    }
}

impl Default for UserWatchState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_resume_keeps_its_position_and_pending_status() {
        let item = InProgressItem {
            media_id: Uuid::nil(),
            ending_file_id: Some(Uuid::new_v4()),
            position: 7150.0,
            duration: 7200.0,
            last_watched: 1,
        };
        let mut state = UserWatchState::new();
        state.in_progress.insert(item.media_id, item.clone());
        for progress in [
            item.to_watch_progress(),
            state.get_progress(&item.media_id).unwrap(),
            state.get_watch_progress(&item.media_id).unwrap(),
        ] {
            assert!(!progress.is_completed());
            assert!(progress.as_percentage() > 0.99);
        }
    }

    #[test]
    fn watch_state_carries_only_overridden_policy_and_keeps_the_same_cutoff() {
        let mut state = UserWatchState::new();
        let old = serde_json::to_value(&state).unwrap();
        assert!(old.get("resume_policy").is_none());
        let old: UserWatchState = serde_json::from_value(old).unwrap();
        assert_eq!(old.resume_policy, WatchResumePolicy::default());

        state.resume_policy.completion_threshold = 0.98;
        let id = Uuid::new_v4();
        state.update_progress(id, 6912., 7200.);
        let mut read: UserWatchState =
            serde_json::from_value(serde_json::to_value(&state).unwrap())
                .unwrap();
        assert_eq!(read.resume_policy, state.resume_policy);
        assert!(read.resume_policy.is_resume_eligible(6912., 7200.));
        assert!(!read.get_progress(&id).unwrap().is_completed());

        for (ms, done) in [(7_055_999, false), (7_056_000, true)] {
            for intent in [
                WatchObservationIntent::Heartbeat,
                WatchObservationIntent::Stop,
            ] {
                assert_eq!(
                    intent.qualifies_completion(
                        ms,
                        Some(7_200_000),
                        read.resume_policy
                    ),
                    done
                );
            }
            read.update_progress(id, ms as f32 / 1000., 7200.);
            assert_eq!(read.is_completed(&id), done);
        }
    }

    #[test]
    fn watch_resume_policy_has_exact_server_defaults() {
        assert_eq!(
            WatchResumePolicy::default(),
            WatchResumePolicy {
                completion_threshold: 0.95,
                resume_min_position_seconds: 30.0,
                resume_min_progress_ratio: 0.02,
                resume_min_remaining_seconds: 60.0,
            }
        );
    }

    #[test]
    fn watch_progress_below_threshold_is_not_completed() {
        assert!(!WatchProgress::new(0.949).is_completed());
    }

    #[test]
    fn watch_progress_marks_exact_threshold_as_completed() {
        assert!(
            WatchProgress::new(DEFAULT_COMPLETION_THRESHOLD).is_completed()
        );
    }

    #[test]
    fn watch_progress_negative_sentinel_is_not_completed() {
        assert!(!WatchProgress::new(-1.0).is_completed());
    }

    #[test]
    fn resume_policy_uses_exact_default_eligibility_boundaries() {
        let policy = WatchResumePolicy::default();

        assert!(policy.is_resume_eligible(30.0, 1_500.0));
        assert!(!policy.is_resume_eligible(29.9, 1_500.0));
        assert!(!policy.is_resume_eligible(30.0, 1_600.0));
        assert!(!policy.is_resume_eligible(1_440.0, 1_500.0));
    }

    #[test]
    fn update_watch_progress_moves_exact_threshold_item_to_completed() {
        let media_id = Uuid::new_v4();
        let mut state = UserWatchState::new();

        state.update_progress(media_id, 95.0, 100.0);

        assert!(state.completed.contains(&media_id));
        assert!(!state.in_progress.contains_key(&media_id));
    }
}

// Global watched/count is deliberately separate from UserWatchState's ordinary
// completed-first projection. It must never supply ordinary Resume/Next Up.
pub use ferrex_model::channels::{CanonicalMediaKey, ChannelProgressPolicy};
pub const GLOBAL_WATCH_VERSION: u16 = 2;
pub const WATCH_COMMAND_VERSION: u16 = 1;
pub const GLOBAL_WATCH_MAX_TARGETS: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GlobalWatchQuery {
    pub version: u16,
    pub media_ids: Vec<MediaID>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlobalWatchItem {
    pub media_id: MediaID,
    pub canonical_media_key: CanonicalMediaKey,
    pub is_watched: bool,
    pub completion_count: u64,
    pub revision: u64,
    pub last_completed_at: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlobalWatchResponse {
    pub version: u16,
    pub items: Vec<GlobalWatchItem>,
    pub watch_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BeginOrdinaryViewingRequest {
    pub intent: OrdinaryViewingStartIntent,
    pub command_id: Uuid,
    pub media_id: MediaID,
    pub resume_viewing_id: Option<Uuid>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrdinaryViewingStartIntent {
    Resume,
    ReplayFromBeginning,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrdinaryViewingBinding {
    pub version: u16,
    pub viewing_id: Uuid,
    pub media_id: MediaID,
    pub canonical_media_key: CanonicalMediaKey,
    pub device_id: Uuid,
    pub delivery_id: Uuid,
    pub server_generation: u64,
    pub revision: u64,
    pub progress_policy: ChannelProgressPolicy,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrdinaryViewingTerminal {
    Heartbeat,
    Eof,
    Stop,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OrdinaryViewingObservationRequest {
    pub command_id: Uuid,
    pub binding: OrdinaryViewingBinding,
    pub local_engine_generation: u64,
    pub event_sequence: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub terminal: OrdinaryViewingTerminal,
    pub expected_viewing_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrdinaryViewingReceipt {
    pub command_id: Uuid,
    pub viewing_id: Uuid,
    pub accepted_event_sequence: u64,
    pub viewing_revision: u64,
    pub ordinary_watch_revision: u64,
    pub global_watch_revision: u64,
    pub completion_applied: bool,
    pub playback_closed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WatchCommand {
    MarkWatched {
        media_id: MediaID,
        expected_revision: u64,
    },
    MarkUnwatched {
        media_id: MediaID,
        expected_revision: u64,
    },
    Undo {
        action_id: Uuid,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WatchCommandRequest {
    pub version: u16,
    pub command_id: Uuid,
    pub command: WatchCommand,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchCommandResponse {
    pub command_id: Uuid,
    pub action_id: Uuid,
    pub undone_action_id: Option<Uuid>,
    pub items: Vec<GlobalWatchItem>,
    pub ordinary_watch_revision: u64,
    pub count_delta: i64,
    pub committed: bool,
}

/// Skip observations persist position but cannot complete a viewing, even at
/// the threshold. EOF counts independently of a known duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchObservationIntent {
    Heartbeat,
    Eof,
    Skip,
    Stop,
}
impl WatchObservationIntent {
    pub fn qualifies_completion(
        self,
        position_ms: u64,
        duration_ms: Option<u64>,
        policy: WatchResumePolicy,
    ) -> bool {
        match self {
            Self::Skip => false,
            Self::Eof => true,
            Self::Heartbeat | Self::Stop => duration_ms.is_some_and(|d| {
                // Use the same seconds and precision as ordinary progress.
                // Widening just the policy would move an exact 98% stop
                // below its own threshold. Bound endings use integer clocks.
                policy.is_completed_progress(
                    position_ms as f32 / 1000.,
                    d as f32 / 1000.,
                )
            }),
        }
    }
}
