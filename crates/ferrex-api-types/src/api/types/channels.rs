//! Versioned channels: authoring has no playback side effects.
pub mod builder;
pub mod collection_source;
pub mod directory;
pub mod personal;
pub mod programme;
pub mod selection_activity;
pub mod standard_desktop;
use super::collections::{CollectionId, DynamicCollectionRule};
pub use collection_source::*;
pub use directory::*;
pub use ferrex_model::channels::{
    ChannelPlaybackObservation, ChannelPlaybackTicket,
};
use ferrex_model::{LibraryId, MediaID};
pub use personal::*;
pub use selection_activity::*;
use serde::{Deserialize, Serialize};
pub use standard_desktop::*;
use uuid::Uuid;

pub const CHANNEL_SCHEMA_VERSION: u16 = 1;
pub const CHANNEL_MAX_ENTRIES: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChannelSource {
    Manual { media_ids: Vec<MediaID> },
    Filter { rule: DynamicCollectionRule },
    Proposal { proposal_id: Uuid },
    Collection { collection_id: CollectionId },
}
#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq,
)]
#[serde(rename_all = "snake_case")]
pub enum ChannelRepeat {
    #[default]
    Stop,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChannelPolicy {
    #[serde(default = "default_max_entries")]
    pub max_entries: u16,
    #[serde(default)]
    pub repeat: ChannelRepeat,
}
fn default_max_entries() -> u16 {
    CHANNEL_MAX_ENTRIES as u16
}
impl Default for ChannelPolicy {
    fn default() -> Self {
        Self {
            max_entries: default_max_entries(),
            repeat: ChannelRepeat::Stop,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChannelPreviewRequest {
    pub title: String,
    pub library_id: LibraryId,
    #[serde(default)]
    pub additional_library_ids: Vec<LibraryId>,
    pub source: ChannelSource,
    #[serde(default)]
    pub policy: ChannelPolicy,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelEntry<M = MediaID, S = MediaID> {
    pub occurrence_id: Uuid,
    pub media_id: M,
    pub title: String,
    pub duration_ms: Option<u64>,
    pub resume_position_ms: u64,
    pub source_media_id: S,
    #[serde(default)]
    pub locked: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChannelPreview {
    pub preview_id: Uuid,
    pub schema_version: u16,
    pub expires_at: i64,
    pub content_hash: String,
    pub request: ChannelPreviewRequest,
    pub entries: Vec<ChannelEntry>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub authoring_provenance: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_source: Option<CollectionSourceEvidence>,
}
impl ChannelPreview {
    /// Compare a refreshed, non-collection selection with its saved source.
    /// Titles, occurrence IDs and expanded episodes can change. Every
    /// required movie or series must still contribute protected entries.
    pub fn preserves_selection(&self, saved: &Self) -> bool {
        let input = &self.request;
        let original = &saved.request;
        if self.collection_source.is_some()
            || saved.collection_source.is_some()
            || self.authoring_provenance != saved.authoring_provenance
            || input.library_id != original.library_id
            || input.additional_library_ids != original.additional_library_ids
            || input.source != original.source
            || input.policy != original.policy
            || self.entries.len() > usize::from(original.policy.max_entries)
        {
            return false;
        }
        let required = saved
            .entries
            .iter()
            .filter(|entry| entry.locked)
            .map(|entry| entry.source_media_id)
            .collect::<std::collections::HashSet<_>>();
        let mut pending = required.clone();
        for entry in &self.entries {
            if required.contains(&entry.source_media_id) {
                if !entry.locked {
                    return false;
                }
                pending.remove(&entry.source_media_id);
            }
        }
        pending.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SaveChannelRequest {
    pub preview_id: Uuid,
    pub command_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UpdateChannelRequest {
    pub preview_id: Uuid,
    pub command_id: Uuid,
    pub expected_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ArchiveChannelRequest {
    pub expected_revision: u64,
    pub archived: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChannelDefinition {
    pub id: Uuid,
    pub schema_version: u16,
    pub revision: u64,
    pub preview: ChannelPreview,
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_source_state: Option<CollectionSourceState>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelLineup<M = MediaID, S = MediaID> {
    pub id: Uuid,
    pub definition_revision: u64,
    pub content_hash: String,
    pub entries: Vec<ChannelEntry<M, S>>,
}
#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq,
)]
#[serde(rename_all = "snake_case")]
pub enum ChannelSessionStatus {
    #[default]
    Paused,
    Playing,
    Exhausted,
    NeedsAttention,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelSession<M = MediaID, S = MediaID> {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub revision: u64,
    pub lineup: ChannelLineup<M, S>,
    pub cursor: usize,
    /// Keeps the current occurrence protected after Exit clears its ticket.
    #[serde(default)]
    pub has_started: bool,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub status: ChannelSessionStatus,
    pub ticket: Option<ChannelPlaybackTicket<M>>,
    pub last_engine_generation: Option<u64>,
    pub last_event_sequence: Option<u64>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelMode {
    pub revision: u64,
    pub active_channel_id: Option<Uuid>,
    pub device_id: Option<Uuid>,
    pub generation: u64,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelModeResponse {
    pub mode: ChannelMode,
    pub sessions: Vec<ChannelSession>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelAdvanceReason {
    Eof,
    UserSkip,
    Unavailable,
}
/// Unversioned consumers continue to send and read ordinary video IDs.
pub type ChannelCommand = ProgrammeCommand<MediaID>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProgrammeCommand<M> {
    Start {
        channel_id: Uuid,
    },
    Resume {
        channel_id: Uuid,
    },
    /// Resume a still-retained paused occurrence without cold resume advancement.
    ResumeRetained {
        ticket: ChannelPlaybackTicket<M>,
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
        observation: Option<ChannelPlaybackObservation<M>>,
    },
    Pause {
        observation: ChannelPlaybackObservation<M>,
    },
    Exit {
        observation: Option<ChannelPlaybackObservation<M>>,
    },
    Checkpoint {
        observation: ChannelPlaybackObservation<M>,
    },
    Advance {
        ticket: ChannelPlaybackTicket<M>,
        reason: ChannelAdvanceReason,
        observation: Option<ChannelPlaybackObservation<M>>,
    },
    /// Explicit item navigation never reports natural completion.
    NextItem {
        ticket: ChannelPlaybackTicket<M>,
        observation: Option<ChannelPlaybackObservation<M>>,
    },
    PreviousItem {
        ticket: ChannelPlaybackTicket<M>,
        observation: Option<ChannelPlaybackObservation<M>>,
    },
    ApplyUpcoming {
        channel_id: Uuid,
        occurrence_ids: Vec<Uuid>,
    },
    LoadFailed {
        ticket: ChannelPlaybackTicket<M>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChannelCommandRequest<M = MediaID> {
    pub command_id: Uuid,
    pub expected_mode_revision: u64,
    pub expected_session_revision: Option<u64>,
    #[serde(default)]
    pub expected_definition_revision: Option<u64>,
    pub device_id: Uuid,
    pub command: ProgrammeCommand<M>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelCommandResponse<M = MediaID, S = MediaID> {
    pub mode: ChannelMode,
    pub session: Option<ChannelSession<M, S>>,
    pub directive: Option<ChannelPlaybackTicket<M>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelCapabilities {
    pub schema_version: u16,
    pub max_entries: u16,
    pub clock_policy: String,
    pub repeat: Vec<ChannelRepeat>,
    pub proposal_authoring: bool,
    pub multiple_active_devices: bool,
    pub takeover_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_source: Option<CollectionSourceCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_channels: Option<PersonalChannelsCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_only_version: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_navigation_version: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_resume_version: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory_version: Option<u16>,
    /// A planner is available for new drafts. Never needed to play or edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_version: Option<u16>,
}
impl Default for ChannelCapabilities {
    fn default() -> Self {
        Self {
            schema_version: CHANNEL_SCHEMA_VERSION,
            max_entries: CHANNEL_MAX_ENTRIES as u16,
            clock_policy: "selected_channel_only_v1".into(),
            repeat: vec![ChannelRepeat::Stop],
            proposal_authoring: false,
            multiple_active_devices: false,
            takeover_supported: false,
            collection_source: None,
            personal_channels: None,
            receipt_only_version: None,
            item_navigation_version: None,
            retained_resume_version: None,
            directory_version: None,
            builder_version: None,
        }
    }
}
