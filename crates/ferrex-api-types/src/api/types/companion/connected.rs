//! Connected playback uses authoritative contexts; legacy Pause remains separate.
use crate::api::types::channels::{
    ChannelPlaybackTicket, PersonalChannelPlaybackTicket,
};
use crate::domain::watch::{
    OrdinaryViewingBinding, OrdinaryViewingStartIntent,
};
use chrono::{DateTime, Utc};
use ferrex_model::MediaID;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextKind {
    Ordinary,
    FiniteChannel,
    PersonalChannel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlaybackContext {
    Ordinary {
        binding: OrdinaryViewingBinding,
    },
    FiniteChannel {
        mode_revision: u64,
        session_revision: u64,
        ticket: ChannelPlaybackTicket,
    },
    PersonalChannel {
        mode_revision: u64,
        session_revision: u64,
        ticket: PersonalChannelPlaybackTicket,
    },
}
impl PlaybackContext {
    pub fn kind(&self) -> ContextKind {
        match self {
            Self::Ordinary { .. } => ContextKind::Ordinary,
            Self::FiniteChannel { .. } => ContextKind::FiniteChannel,
            Self::PersonalChannel { .. } => ContextKind::PersonalChannel,
        }
    }
    pub fn media_id(&self) -> MediaID {
        match self {
            Self::Ordinary { binding } => binding.media_id,
            Self::FiniteChannel { ticket, .. } => ticket.media_id,
            Self::PersonalChannel { ticket, .. } => ticket.ticket.media_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiverFence {
    pub incarnation: Uuid,
    pub control_epoch: u64,
    pub local_generation: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmedPosition {
    pub event_sequence: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeState {
    Idle,
    Loading,
    Playing,
    Paused,
    Seeking,
    Ended,
    Failed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerVolume {
    pub level: u16,
    pub muted: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub id: String,
    pub label: String,
    pub language: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Play,
    Pause,
    Seek,
    NextEpisode,
    NextItem,
    NextTurn,
    SetVolume,
    SetMuted,
    SelectAudio,
    SelectSubtitle,
    PlaySelected,
    QueueRemove,
    QueueMove,
    Transfer,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiverCapabilities {
    pub contexts: Vec<ContextKind>,
    pub actions: Vec<ActionKind>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiverSnapshot {
    pub version: u16,
    /// Native reducer revision, shared across HTTP/live publication counters.
    /// Scoped to receiver incarnation and local_generation; never a clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_observation_revision: Option<u64>,
    pub fence: ReceiverFence,
    pub sequence: u64,
    pub context: Option<PlaybackContext>,
    pub state: RuntimeState,
    /// Once present, retain the last actual sample for this engine generation
    /// through position gaps/seeking. A new generation may begin with None.
    pub position: Option<ConfirmedPosition>,
    pub volume: Option<PlayerVolume>,
    pub audio_tracks: Vec<Track>,
    pub subtitle_tracks: Vec<Track>,
    pub selected_audio: Option<String>,
    pub selected_subtitle: Option<String>,
    pub capabilities: ReceiverCapabilities,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedPlayback {
    pub fence: ReceiverFence,
    pub snapshot_sequence: u64,
    pub context: Option<PlaybackContext>,
}
impl ReceiverSnapshot {
    pub fn expected(&self) -> ExpectedPlayback {
        ExpectedPlayback {
            fence: self.fence.clone(),
            snapshot_sequence: self.sequence,
            context: self.context.clone(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StartTarget {
    OrdinaryMedia {
        media_id: MediaID,
        intent: OrdinaryViewingStartIntent,
    },
    FiniteChannel {
        channel_id: Uuid,
    },
    PersonalChannel {
        channel_id: Uuid,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    Now,
    Next,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Play,
    Pause,
    Seek {
        position_ms: u64,
    },
    NextEpisode,
    NextItem,
    NextTurn,
    SetVolume {
        level: u16,
    },
    SetMuted {
        muted: bool,
    },
    SelectAudio {
        track_id: String,
    },
    SelectSubtitle {
        track_id: Option<String>,
    },
    PlaySelected {
        target: StartTarget,
        placement: Placement,
    },
    QueueRemove {
        entry_id: Uuid,
        expected_queue_revision: u64,
    },
    QueueMove {
        entry_id: Uuid,
        before_entry_id: Option<Uuid>,
        expected_queue_revision: u64,
    },
}
impl Action {
    pub fn kind(&self) -> ActionKind {
        match self {
            Self::Play => ActionKind::Play,
            Self::Pause => ActionKind::Pause,
            Self::Seek { .. } => ActionKind::Seek,
            Self::NextEpisode => ActionKind::NextEpisode,
            Self::NextItem => ActionKind::NextItem,
            Self::NextTurn => ActionKind::NextTurn,
            Self::SetVolume { .. } => ActionKind::SetVolume,
            Self::SetMuted { .. } => ActionKind::SetMuted,
            Self::SelectAudio { .. } => ActionKind::SelectAudio,
            Self::SelectSubtitle { .. } => ActionKind::SelectSubtitle,
            Self::PlaySelected { .. } => ActionKind::PlaySelected,
            Self::QueueRemove { .. } => ActionKind::QueueRemove,
            Self::QueueMove { .. } => ActionKind::QueueMove,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitCommand {
    pub version: u16,
    pub operation_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub grant_id: Uuid,
    pub grant_revision: u64,
    pub expected: ExpectedPlayback,
    pub action: Action,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Execution {
    Pending,
    Authorized,
    Observed,
    FailedBeforeEffect,
    Unknown,
    Cancelled,
    Superseded,
    Expired,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ObservedEffect {
    /// Server-confirmed queue mutation; it does not certify native playback.
    QueueChanged {
        revision: u64,
        entry_id: Uuid,
    },
    PlaybackState {
        playing: bool,
    },
    Seek {
        position: ConfirmedPosition,
    },
    Volume {
        volume: PlayerVolume,
    },
    Audio {
        track_id: String,
    },
    Subtitle {
        track_id: Option<String>,
    },
    Started {
        context: PlaybackContext,
        first_position: Option<ConfirmedPosition>,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandReceipt {
    pub version: u16,
    pub operation_id: Uuid,
    pub sequence: u64,
    pub accepted_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub expected: ExpectedPlayback,
    pub action: Action,
    pub execution: Execution,
    pub execution_id: Option<Uuid>,
    pub observed: Option<ObservedEffect>,
    pub reason: Option<String>,
}
/// Only authorization POST may return a fresh permit. Readback never does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionPermit {
    pub execution_id: Uuid,
    pub operation_id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub expected: ExpectedPlayback,
    pub action: Action,
    pub prepared: Option<PreparedPlayback>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedCommand {
    pub execution_id: Uuid,
    /// Existing reporter request identity; server reconciles its admitted receipt.
    #[serde(default)]
    pub progress: Option<IdentifiedObservation>,
    pub effect: ObservedEffect,
    pub snapshot: ReceiverSnapshot,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectedServiceCapabilities {
    pub version: u16,
    pub contexts: Vec<ContextKind>,
    pub actions: Vec<ActionKind>,
    pub target_state: bool,
    pub command_lifecycle: bool,
    pub queue: bool,
    pub transfer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reliable_transfer_version: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_session_version: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_observation_version: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passive_quiescence_version: Option<u16>,
    pub max_queue_entries: u16,
    pub max_event_page: u16,
    pub command_seconds: i64,
    pub execution_seconds: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectSelection {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub selection_grant_id: Uuid,
    pub expected_revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectedGrant {
    pub grant_id: Uuid,
    pub revision: u64,
    pub selection_grant_id: Uuid,
    pub target_incarnation: Uuid,
    pub expires_at: DateTime<Utc>,
    pub actions: Vec<ActionKind>,
}

/// An acknowledged server start is distinct from a native Started observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PreparedPlayback {
    Ordinary {
        binding: OrdinaryViewingBinding,
        initial_viewing_revision: u64,
        resume_position_ms: u64,
    },
    FiniteChannel {
        mode_revision: u64,
        session_revision: u64,
        ticket: ChannelPlaybackTicket,
        initial_viewing_revision: u64,
        resume_position_ms: u64,
    },
    PersonalChannel {
        mode_revision: u64,
        session_revision: u64,
        ticket: PersonalChannelPlaybackTicket,
        initial_viewing_revision: u64,
        resume_position_ms: u64,
    },
}
impl PreparedPlayback {
    /// Exact acknowledged context; this conversion grants no native authority.
    pub fn context(&self) -> PlaybackContext {
        match self {
            Self::Ordinary { binding, .. } => PlaybackContext::Ordinary {
                binding: binding.clone(),
            },
            Self::FiniteChannel {
                mode_revision,
                session_revision,
                ticket,
                ..
            } => PlaybackContext::FiniteChannel {
                mode_revision: *mode_revision,
                session_revision: *session_revision,
                ticket: ticket.clone(),
            },
            Self::PersonalChannel {
                mode_revision,
                session_revision,
                ticket,
                ..
            } => PlaybackContext::PersonalChannel {
                mode_revision: *mode_revision,
                session_revision: *session_revision,
                ticket: ticket.clone(),
            },
        }
    }
}

mod recovery;
pub use recovery::*;
mod queue;
pub use queue::*;

mod selected;
pub use selected::*;
mod transfer;
pub use transfer::*;
/// Link the exact normal reporter request, preserving generation, terminal intent
/// and the ordinary watch-row revision separately from its binding delivery fence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum IdentifiedObservation {
    Ordinary {
        request: crate::domain::watch::OrdinaryViewingObservationRequest,
    },
    FiniteChannel {
        request: crate::api::types::channels::ChannelCommandRequest,
    },
    PersonalChannel {
        request: crate::api::types::channels::PersonalChannelCommandRequest,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DomainPhase {
    Observe,
    Exit,
    Start,
    Suspend,
    Resume,
    TransferCommit,
}
/// Persist once per (operation_id, phase); never share Exit and Start UUIDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainAttempt {
    pub operation_id: Uuid,
    pub phase: DomainPhase,
    pub domain_command_id: Uuid,
    pub request: DomainRequest,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DomainRequest {
    BeginOrdinary {
        request: crate::domain::watch::BeginOrdinaryViewingRequest,
    },
    ObserveOrdinary {
        request: crate::domain::watch::OrdinaryViewingObservationRequest,
    },
    FiniteChannel {
        request: crate::api::types::channels::ChannelCommandRequest,
    },
    PersonalChannel {
        request: crate::api::types::channels::PersonalChannelCommandRequest,
    },
}

/// Payload digest is generated/stored by the server. Receivers return it verbatim;
/// Kotlin never needs to reproduce Rust's canonical serialized request bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandDelivery {
    pub event_sequence: u64,
    pub receipt: CommandReceipt,
    pub payload_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandEventPage {
    pub next_sequence: u64,
    pub events: Vec<CommandDelivery>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcknowledgeDelivery {
    pub payload_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizeCommand {
    pub payload_digest: String,
    pub snapshot: ReceiverSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    BeforeEffect,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportFailure {
    pub execution_id: Uuid,
    /// BeforeEffect is a positive receiver witness; ambiguous dispatch is Unknown.
    pub kind: FailureKind,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelCommand {
    pub expected_sequence: u64,
}

/// Own-receiver enrollment facts; never recovered playback or execution authority.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiverEnrollment {
    pub version: u16,
    pub receiver: super::ReceiverPresence,
    pub control_epoch: u64,
    pub local_sequence: u64,
    pub snapshot_sequence: Option<u64>,
    pub server_time: DateTime<Utc>,
}

mod reliable;
pub use reliable::*;
mod session;
pub use session::*;
