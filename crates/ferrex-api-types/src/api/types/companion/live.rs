//! Live controls are inputs to an existing player, not durable operations.
//! A stable target survives playback changes; a run and playback generation do not.
use super::{ReceiverPlatform, ReceiverPresence, connected::*};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const VERSION: u16 = 1;
pub const NATIVE_OBSERVATION_PROTOCOL_VERSION: u16 = 3;
pub const PATH: &str = "/api/v1/companion/live";
pub const COMMAND_MILLIS: u64 = 5_000;
pub const MAX_PENDING: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TargetKey {
    pub server_id: Uuid,
    pub account_id: Uuid,
    pub client_device_id: Uuid,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub key: TargetKey,
    pub receiver: ReceiverPresence,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_observation_revision: Option<u64>,
    /// Publish: receiver connection cursor. State: committed subscriber delivery
    /// cursor. Result correlation translates the former into the latter.
    pub sequence: u64,
    pub generation: u64,
    pub context: Option<PlaybackContext>,
    pub state: RuntimeState,
    pub position: Option<ConfirmedPosition>,
    pub volume: Option<PlayerVolume>,
    pub audio_tracks: Vec<Track>,
    pub subtitle_tracks: Vec<Track>,
    pub selected_audio: Option<String>,
    pub selected_subtitle: Option<String>,
    pub capabilities: ReceiverCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<PlaybackSessionFence>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub control_epoch: u64,
}
impl PlaybackState {
    pub fn idle(sequence: u64, generation: u64) -> Self {
        Self {
            native_observation_revision: None,
            sequence,
            generation,
            context: None,
            state: RuntimeState::Idle,
            position: None,
            volume: None,
            audio_tracks: vec![],
            subtitle_tracks: vec![],
            selected_audio: None,
            selected_subtitle: None,
            capabilities: ReceiverCapabilities::default(),
            session: None,
            control_epoch: 0,
        }
    }
    pub fn valid(&self) -> bool {
        self.sequence > 0
            && self
                .native_observation_revision
                .is_none_or(|r| r > 0 && r <= i64::MAX as u64)
            && self.generation > 0
            && self.volume.as_ref().is_none_or(|v| v.level <= 1000)
            && self.audio_tracks.len() <= 128
            && self.subtitle_tracks.len() <= 128
            && self
                .audio_tracks
                .iter()
                .chain(&self.subtitle_tracks)
                .all(|t| t.id.len() <= 256 && t.label.len() <= 1024)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Control {
    Play,
    Stop,
    Pause,
    Seek {
        generation: u64,
        position_ms: u64,
    },
    SetVolume {
        level: u16,
    },
    SetMuted {
        muted: bool,
    },
    SelectAudio {
        generation: u64,
        track_id: String,
    },
    SelectSubtitle {
        generation: u64,
        track_id: Option<String>,
    },
}
impl Control {
    pub fn generation(&self) -> Option<u64> {
        match self {
            Self::Seek { generation, .. }
            | Self::SelectAudio { generation, .. }
            | Self::SelectSubtitle { generation, .. } => Some(*generation),
            _ => None,
        }
    }
    pub fn valid(&self) -> bool {
        self.generation().is_none_or(|g| g > 0)
            && match self {
                Self::SetVolume { level } => *level <= 1000,
                Self::SelectAudio { track_id, .. } => {
                    !track_id.is_empty() && track_id.len() <= 256
                }
                Self::SelectSubtitle { track_id, .. } => track_id
                    .as_ref()
                    .is_none_or(|id| !id.is_empty() && id.len() <= 256),
                _ => true,
            }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlOutcome {
    Observed,
    Rejected,
    Expired,
    Disconnected,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientMessage {
    Hello {
        version: u16,
        platform: ReceiverPlatform,
        run_id: Uuid,
    },
    Subscribe {
        target: Option<TargetKey>,
    },
    Publish {
        state: PlaybackState,
    },
    /// Strictly increasing within this authenticated connection. Duplicate or
    /// reordered inputs cannot become new work after the result cache expires.
    Control {
        id: Uuid,
        sequence: u64,
        target: TargetKey,
        incarnation: Uuid,
        action: Control,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<PlaybackSessionFence>,
        #[serde(default, skip_serializing_if = "is_zero")]
        control_epoch: u64,
    },
    Result {
        id: Uuid,
        outcome: ControlOutcome,
        /// Exact accepted Publish cursor; never a subscriber State cursor.
        state_sequence: Option<u64>,
    },
    Ping,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Welcome {
        version: u16,
        connection_id: Uuid,
        target: Target,
        server_time: DateTime<Utc>,
    },
    Directory {
        targets: Vec<Target>,
    },
    State {
        target: Target,
        state: PlaybackState,
    },
    Execute {
        id: Uuid,
        controller_id: Uuid,
        incarnation: Uuid,
        expires_at: DateTime<Utc>,
        action: Control,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<PlaybackSessionFence>,
        #[serde(default, skip_serializing_if = "is_zero")]
        control_epoch: u64,
    },
    Result {
        id: Uuid,
        outcome: ControlOutcome,
        state_sequence: Option<u64>,
    },
    Cancel {
        id: Uuid,
    },
    DurableChanged,
    Pong {
        server_time: DateTime<Utc>,
    },
    Replaced,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}
