//! Engine-side channel bindings. These values carry no authentication secret;
//! the channel service owns authorization, receipts and durable advancement.
use ferrex_core::player_prelude::MediaID;
use uuid::Uuid;

/// Immutable identity of an acknowledged server playback directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPlaybackTicket {
    pub directive_id: Uuid,
    pub channel_id: Uuid,
    pub session_id: Uuid,
    pub occurrence_id: Uuid,
    pub server_generation: u64,
    pub lease_epoch: Option<u64>,
    pub media_id: MediaID,
    pub resume_position_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PlaybackContext {
    #[default]
    Ordinary,
    Channel(ChannelPlaybackTicket),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelObservationKind {
    ConfirmedPosition,
    Eof,
    LoadFailed,
}

/// Actual engine observation, never a requested seek position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelObservation {
    pub ticket: ChannelPlaybackTicket,
    pub local_engine_generation: u64,
    pub event_sequence: u64,
    pub kind: ChannelObservationKind,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
}

/// Requests to the authoritative channel controller. It assigns a stable
/// command ID once and preserves it when retrying the HTTP operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelCommand {
    Observation(ChannelObservation),
    Skip {
        ticket: ChannelPlaybackTicket,
        /// Captured before local suspension; never reconstructed from a requested offset.
        observation: Option<ChannelObservation>,
    },
    Pause {
        ticket: ChannelPlaybackTicket,
        /// Captured before local suspension; never reconstructed from a requested offset.
        observation: Option<ChannelObservation>,
    },
    Resume {
        ticket: ChannelPlaybackTicket,
    },
    Exit {
        ticket: ChannelPlaybackTicket,
        /// Captured before local suspension; never reconstructed from a requested offset.
        observation: Option<ChannelObservation>,
    },
    /// Local recoverable failure; does not authorize a server cursor update.
    NeedsAttention {
        ticket: ChannelPlaybackTicket,
        reason: String,
    },
}
