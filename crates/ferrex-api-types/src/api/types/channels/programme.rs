//! Collection channels whose entries may be ordinary video or catalog media.
//! Keep the same command, cursor and ticket protocol with a qualified target.
//! A legacy preview cannot be opened through this endpoint or vice versa.
use super::*;
use crate::api::types::catalog::{OrderSource, PlayTarget, Scope};

/// One interruption is part of the current channel session only. Its
/// identity is never accepted as a saved collection member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ProgrammeMember {
    Saved(Uuid),
    Once,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgrammeInsertion {
    pub change: Uuid,
    pub device: Uuid,
    pub ticket: ProgrammeTicket,
    pub mode_revision: u64,
    pub session_revision: u64,
    pub definition_revision: u64,
    pub item: PlayTarget,
}

pub const PROGRAMME_CAPACITY: usize = CHANNEL_MAX_ENTRIES + 1;

pub const PROGRAMME_VERSION: u16 = 1;
pub const PROGRAMME_PATH: &str = "/api/v1/channels/programme";
pub type ProgrammeEntry = ChannelEntry<PlayTarget, ProgrammeMember>;
pub type ProgrammeSession = ChannelSession<PlayTarget, ProgrammeMember>;
pub type ProgrammeTicket = ChannelPlaybackTicket<PlayTarget>;
pub type ProgrammeObservation = ChannelPlaybackObservation<PlayTarget>;
pub type ProgrammeControl = ChannelCommandRequest<PlayTarget>;
pub type ProgrammeReceipt = ChannelCommandResponse<PlayTarget, ProgrammeMember>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgrammeRequest {
    pub version: u16,
    pub expected: Scope,
    pub action: ProgrammeAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ProgrammeAction {
    Directory,
    Read {
        channel: Uuid,
    },
    Preview(ProgrammeSelection),
    Insert(ProgrammeInsertion),
    Publish {
        change: Uuid,
        preview: Uuid,
        /// The exact preview must be approved. A bounded selection has
        /// an extra explicit confirmation even when only its tail is cut.
        content_hash: String,
        accept_subset: bool,
        replace: Option<ProgrammeVersion>,
    },
    Archive {
        change: Uuid,
        expected: ProgrammeVersion,
        archived: bool,
    },
    Control {
        channel: Uuid,
        request: ProgrammeControl,
        stop_at_boundary: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgrammeVersion {
    pub channel: Uuid,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgrammeSelection {
    pub title: String,
    pub collection: CollectionId,
    pub revision: u64,
    /// An offset into resolved playable occurrences. Repeated entries and
    /// repeated members of the same album each consume one slot.
    pub offset: u16,
    pub limit: u16,
    /// Channels may opt out of history even if the parent permits it.
    pub independent: bool,
}

impl ProgrammeSelection {
    pub fn valid(&self) -> bool {
        !self.collection.0.is_nil()
            && i64::try_from(self.revision).is_ok()
            && !self.title.trim().is_empty()
            && self.title.len() <= 200
            && !self.title.chars().any(char::is_control)
            && (1..=CHANNEL_MAX_ENTRIES).contains(&usize::from(self.limit))
            && usize::from(self.offset)
                < crate::api::types::catalog::MAX_QUEUE_ITEMS
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgrammePreview {
    /// Scoped display metadata, keyed by occurrence. The approved
    /// definition and stored cursor do not include this projection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<crate::api::types::collections::OrderedCollectionEntry>,
    pub id: Uuid,
    pub expires_at: i64,
    pub selection: ProgrammeSelection,
    pub source: OrderSource,
    pub entries: Vec<ProgrammeEntry>,
    pub more: bool,
    pub content_hash: String,
}

impl ProgrammePreview {
    pub fn subset(&self) -> bool {
        self.more || self.selection.offset != 0
    }
    pub fn independent(&self) -> bool {
        self.selection.independent || !self.source.record_history
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgrammeSummary {
    pub archived: bool,
    pub version: ProgrammeVersion,
    pub selection: ProgrammeSelection,
    pub independent: bool,
    pub position: u16,
    pub count: u16,
    pub status: ChannelSessionStatus,
    pub installed_revision: u64,
    pub session_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Programme {
    /// Scoped display metadata, keyed by occurrence. The approved
    /// definition and stored cursor do not include this projection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<crate::api::types::collections::OrderedCollectionEntry>,
    pub summary: ProgrammeSummary,
    pub source: OrderSource,
    pub session: ProgrammeSession,
    pub mode: ChannelMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ProgrammeReply {
    Directory(Vec<ProgrammeSummary>),
    Preview(ProgrammePreview),
    Saved(ProgrammeVersion),
    Archived,
    Programme(Box<Programme>),
    Controlled(Box<ProgrammeReceipt>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgrammeResponse {
    pub version: u16,
    pub scope: Scope,
    pub result: ProgrammeReply,
}
