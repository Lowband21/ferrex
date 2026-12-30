//! Negotiated renewable channels. Finite version-1 DTOs remain unchanged.
use super::{
    ChannelDefinition, ChannelMode, ChannelSession, CollectionId,
    CollectionSourceEvidence,
};
use ferrex_model::MediaID;
pub use ferrex_model::channels::{
    CanonicalMediaKey, CanonicalProvider, CanonicalSeriesKey,
    ChannelProgressPolicy, ChannelViewingBinding,
    PersonalChannelPlaybackObservation, PersonalChannelPlaybackTicket,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PERSONAL_CHANNELS_VERSION: u16 = 1;
pub const PERSONAL_CHANNEL_SCHEMA_VERSION: u16 = 2;
pub const PERSONAL_MAX_SOURCES: usize = 50;
pub const PERSONAL_MAX_TURN_ITEMS: usize = 50;
pub const PERSONAL_MAX_FORECAST_ITEMS: usize = 50;
pub const PERSONAL_REFRESH_AFTER_MS: u64 = 30_000;

#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq,
)]
#[serde(deny_unknown_fields)]
pub struct ChannelNegotiation {
    pub collection_source_version: Option<u16>,
    pub personal_channels_version: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonalChannelsCapability {
    pub version: u16,
    pub definition_schema_version: u16,
    pub session_schema_version: u16,
    pub source_orders: Vec<SourceOrder>,
    pub turn_lengths: Vec<String>,
    pub collection_processing: Vec<CollectionProcessing>,
    pub progress_policies: Vec<ChannelProgressPolicy>,
    pub independent_start: Vec<IndependentStart>,
    pub caught_up: Vec<CaughtUpBehavior>,
    pub follow: bool,
    pub identified_ordinary_viewings: bool,
    pub manual_watch_commands: bool,
    #[serde(default)]
    pub bulk_watch_commands: bool,
    pub undo: bool,
    pub max_sources: u16,
    pub max_turn_items: u16,
    pub max_forecast_items: u16,
    pub refresh_after_ms: u64,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceOrder {
    Ordered,
    ShuffledRounds,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TurnLength {
    OneItem,
    EpisodeCount { episodes: u16 },
    ApproximateTime { target_ms: u64 },
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CollectionProcessing {
    AfterEpisode,
    AfterTurn,
    AfterSeries,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IndependentStart {
    FromOrdinary,
    Beginning,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaughtUpBehavior {
    Wait,
    Repeat,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PersonalChannelSource {
    Collection { collection_id: CollectionId },
    Series { media_id: MediaID },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SourceEntryDraft {
    pub source_id: Uuid,
    pub source: PersonalChannelSource,
    pub collection_processing: CollectionProcessing,
    pub progress_policy: ChannelProgressPolicy,
    pub independent_start: Option<IndependentStart>,
    pub caught_up: CaughtUpBehavior,
}
pub type SourceEntry = SourceEntryDraft;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PersonalChannelDraft {
    pub title: String,
    pub source_order: SourceOrder,
    pub turn_length: TurnLength,
    pub sources: Vec<SourceEntryDraft>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceEvidence {
    pub source_id: Uuid,
    pub source_revision: u64,
    pub programming_hash: String,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub collection_evidence: Option<CollectionSourceEvidence>,
    pub canonical_series_key: Option<CanonicalSeriesKey>,
    pub complete: bool,
    pub evaluated_at: i64,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceReadiness {
    Ready,
    Waiting,
    Unavailable,
    NeedsStartingPoint,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceNotice {
    pub source_id: Uuid,
    pub state: SourceReadiness,
    pub code: String,
    pub message: String,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InitializationDisposition {
    RequiresChoice,
    Initialize,
    RetainExisting,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CursorInitialization {
    pub source_id: Uuid,
    pub canonical_series_key: Option<CanonicalSeriesKey>,
    pub canonical_media_key: Option<CanonicalMediaKey>,
    pub disposition: InitializationDisposition,
    pub selected_start: Option<IndependentStart>,
    pub cursor_id: Option<Uuid>,
    pub cursor_revision: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PersonalChannelPreviewRequest {
    pub channel_id: Option<Uuid>,
    pub expected_definition_revision: Option<u64>,
    pub draft: PersonalChannelDraft,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonalChannelPreviewV2 {
    pub schema_version: u16,
    pub preview_id: Uuid,
    pub expires_at: i64,
    pub content_hash: String,
    pub channel_id: Option<Uuid>,
    pub expected_definition_revision: Option<u64>,
    pub draft: PersonalChannelDraft,
    pub source_evidence: Vec<SourceEvidence>,
    pub initialization: Vec<CursorInitialization>,
    pub forecast: ChannelForecastV2,
    pub warnings: Vec<SourceNotice>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelFollowRole {
    NormalPersonal,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonalChannelDefinitionV2 {
    pub id: Uuid,
    pub schema_version: u16,
    pub revision: u64,
    pub title: String,
    pub archived: bool,
    pub source_order: SourceOrder,
    pub turn_length: TurnLength,
    pub sources: Vec<SourceEntry>,
    pub follow_role: Option<ChannelFollowRole>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", content = "definition", rename_all = "snake_case")]
pub enum ChannelDocument {
    Finite(ChannelDefinition),
    Personal(PersonalChannelDefinitionV2),
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PersonalSessionStatus {
    Paused,
    Playing,
    Waiting,
    NeedsAttention,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoundState {
    pub round_id: Uuid,
    pub number: u64,
    pub source_ids: Vec<Uuid>,
    pub next_index: u16,
    pub visited_source_ids: Vec<Uuid>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonalSourceState {
    pub source_id: Uuid,
    pub traversal_revision: u64,
    pub state: SourceReadiness,
    pub suspended_turn_id: Option<Uuid>,
}
/// Permission-safe explanation attached to one retained committed occurrence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelItemNotice {
    pub code: String,
    pub message: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommittedTurnItem {
    pub occurrence_id: Uuid,
    pub viewing_id: Uuid,
    pub media_id: MediaID,
    pub canonical_media_key: CanonicalMediaKey,
    pub canonical_series_key: Option<CanonicalSeriesKey>,
    pub title: String,
    pub duration_ms: Option<u64>,
    pub initial_position_ms: u64,
    pub progress_policy: ChannelProgressPolicy,
    pub cursor_id: Option<Uuid>,
    pub cursor_cycle: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<ChannelItemNotice>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommittedTurn {
    pub turn_id: Uuid,
    pub source_id: Uuid,
    pub round_id_at_commit: Uuid,
    pub definition_revision: u64,
    pub source_revision: u64,
    pub committed_at: i64,
    pub progress_policy: ChannelProgressPolicy,
    pub turn_length: TurnLength,
    pub collection_processing: CollectionProcessing,
    pub caught_up: CaughtUpBehavior,
    pub content_hash: String,
    pub items: Vec<CommittedTurnItem>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ForecastItem {
    pub media_id: MediaID,
    pub canonical_media_key: CanonicalMediaKey,
    pub title: String,
    pub duration_ms: Option<u64>,
    pub resume_position_ms: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ForecastTurn {
    pub preview_turn_key: String,
    pub source_id: Uuid,
    pub progress_policy: ChannelProgressPolicy,
    pub items: Vec<ForecastItem>,
    pub partial: bool,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelForecastV2 {
    pub forecast_revision: String,
    pub definition_revision: u64,
    pub scheduler_revision: u64,
    pub watch_revision: u64,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub evaluated_at: i64,
    pub refresh_after_ms: u64,
    pub stale: bool,
    pub turns: Vec<ForecastTurn>,
    pub notices: Vec<SourceNotice>,
    pub has_more: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonalChannelSessionV2 {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub schema_version: u16,
    pub revision: u64,
    pub definition_revision: u64,
    pub scheduler_revision: u64,
    pub status: PersonalSessionStatus,
    pub round: RoundState,
    pub current_turn: Option<CommittedTurn>,
    /// Authorized previous actual delivery; absence means navigation is unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_item: Option<CommittedTurnItem>,
    /// Committed forward navigation target, including replay history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_item: Option<CommittedTurnItem>,
    /// The scheduler is suspended while navigating previously delivered
    /// titles. NextItem is valid here, but SkipTurn would discard the cursor.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub item_replay: bool,
    pub item_index: u16,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub ticket: Option<PersonalChannelPlaybackTicket>,
    pub source_states: Vec<PersonalSourceState>,
    pub future: ChannelForecastV2,
}

impl PersonalChannelSessionV2 {
    /// A repeated title can be two independent deliveries. A withdrawal in
    /// any copy of one occurrence suppresses all copies of that occurrence.
    pub fn item_withdrawn(&self, occurrence: Uuid) -> bool {
        self.current_turn
            .iter()
            .flat_map(|turn| &turn.items)
            .chain(self.previous_item.iter())
            .chain(self.next_item.iter())
            .any(|item| {
                item.occurrence_id == occurrence && item.notice.is_some()
            })
    }

    /// A replay may point to a title that has since been withdrawn.
    pub fn can_go_back(&self) -> bool {
        self.previous_item
            .as_ref()
            .is_some_and(|item| !self.item_withdrawn(item.occurrence_id))
    }

    /// Only the current scheduler turn can be suspended. During a replay
    /// the user needs Next item to return to that turn.
    pub fn can_skip_turn(&self) -> bool {
        self.status == PersonalSessionStatus::Playing && !self.replaying_item()
    }

    /// Older servers only signal replay when the next delivery is
    /// outside the current turn. A single-item turn alone is not a replay.
    pub fn replaying_item(&self) -> bool {
        self.item_replay
            || self.next_item.as_ref().is_some_and(|next| {
                self.current_turn.as_ref().is_some_and(|turn| {
                    turn.items
                        .iter()
                        .all(|item| item.occurrence_id != next.occurrence_id)
                })
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "session", rename_all = "snake_case")]
pub enum ChannelSessionDocument {
    Finite(ChannelSession),
    Personal(PersonalChannelSessionV2),
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NegotiatedChannelModeResponse {
    pub mode: ChannelMode,
    pub sessions: Vec<ChannelSessionDocument>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PersonalCompletionReason {
    Eof,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PersonalChannelCommand {
    Start {
        channel_id: Uuid,
    },
    Resume {
        channel_id: Uuid,
    },
    /// Resume a still-retained paused occurrence without cold resume advancement.
    ResumeRetained {
        ticket: PersonalChannelPlaybackTicket,
    },
    /// Resume an idle selection only if the previous renderer has expired.
    /// Supported with channel admission v5. Never retry as an explicit move.
    AcquireIdle {
        channel_id: Uuid,
    },
    /// Explicitly move channel ownership at its last acknowledged cursor.
    TakeOver {
        channel_id: Uuid,
    },
    Switch {
        channel_id: Uuid,
        observation: Option<PersonalChannelPlaybackObservation>,
    },
    Checkpoint {
        observation: PersonalChannelPlaybackObservation,
    },
    Pause {
        observation: PersonalChannelPlaybackObservation,
    },
    Exit {
        observation: Option<PersonalChannelPlaybackObservation>,
    },
    CompleteItem {
        ticket: PersonalChannelPlaybackTicket,
        observation: PersonalChannelPlaybackObservation,
        reason: PersonalCompletionReason,
    },
    NextItem {
        ticket: PersonalChannelPlaybackTicket,
        observation: Option<PersonalChannelPlaybackObservation>,
    },
    PreviousItem {
        ticket: PersonalChannelPlaybackTicket,
        observation: Option<PersonalChannelPlaybackObservation>,
    },
    SkipTurn {
        ticket: PersonalChannelPlaybackTicket,
        observation: Option<PersonalChannelPlaybackObservation>,
    },
    RetryCurrent {
        ticket: PersonalChannelPlaybackTicket,
    },
    LoadFailed {
        ticket: PersonalChannelPlaybackTicket,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PersonalChannelCommandRequest {
    pub command_id: Uuid,
    pub expected_mode_revision: u64,
    pub expected_session_revision: Option<u64>,
    pub expected_definition_revision: Option<u64>,
    pub device_id: Uuid,
    pub command: PersonalChannelCommand,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelCommandReceipt {
    pub command_id: Uuid,
    pub mode_revision: u64,
    pub session_revision: Option<u64>,
    pub replayed: bool,
    /// False when a receipt is older than current executable state.
    pub directive_current: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonalChannelCommandResponse {
    pub mode: ChannelMode,
    pub session: Option<PersonalChannelSessionV2>,
    pub directive: Option<PersonalChannelPlaybackTicket>,
    pub receipt: ChannelCommandReceipt,
}
#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq,
)]
#[serde(deny_unknown_fields)]
pub struct ChannelForecastQuery {
    pub personal_channels_version: Option<u16>,
    pub collection_source_version: Option<u16>,
    pub limit: Option<u16>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FollowChannelRequest {
    pub command_id: Uuid,
    pub media_id: MediaID,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FollowChannelResponse {
    pub channel: PersonalChannelDefinitionV2,
    pub source_id: Uuid,
    pub canonical_series_key: CanonicalSeriesKey,
    pub already_member: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FollowingMember {
    pub canonical_series_key: CanonicalSeriesKey,
    pub channel_id: Uuid,
    pub source_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FollowingResponse {
    pub members: Vec<FollowingMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "ticket", rename_all = "snake_case")]
pub enum ChannelPlaybackDirective {
    Finite(super::ChannelPlaybackTicket),
    Personal(PersonalChannelPlaybackTicket),
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NegotiatedChannelCommandResponse {
    pub mode: ChannelMode,
    pub session: Option<ChannelSessionDocument>,
    pub directive: Option<ChannelPlaybackDirective>,
    pub receipt: ChannelCommandReceipt,
}
