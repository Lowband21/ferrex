//! A per-viewer restart point. Queue rows are library-qualified references,
//! never a saved response, access token or authority to open a stream.
use super::*;

pub const MAX_QUEUE_ITEMS: usize = 32_768;
pub const QUEUE_PAGE: usize = 64;

/// An opaque routing identity for this acknowledged revision. The hub
/// never receives a stream lease. This ID does not authorize any request.
pub fn listening_station(queue: Uuid, lease: Uuid, sequence: i64) -> Uuid {
    let mut name = b"ferrex:queue:v1".to_vec();
    name.extend_from_slice(queue.as_bytes());
    name.extend_from_slice(&sequence.to_be_bytes());
    Uuid::new_v5(&lease, &name)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueRequest {
    pub expected: Scope,
    pub library: LibraryId,
    pub action: QueueAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueRepeat {
    Off,
    All,
    One,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueOrder {
    /// Audible order. Duplicates denote separate occurrences.
    pub items: Vec<ItemId>,
    /// An optional permutation of positions to restore before shuffling.
    pub original: Vec<u16>,
}

impl QueueOrder {
    pub fn valid(&self) -> bool {
        let n = self.items.len();
        if !(1..=MAX_QUEUE_ITEMS).contains(&n)
            || self.items.iter().any(|id| id.0.is_nil())
        {
            return false;
        }
        if self.original.is_empty() {
            return true;
        }
        let mut seen = vec![false; n];
        self.original.len() == n
            && self.original.iter().all(|&i| {
                seen.get_mut(i as usize)
                    .is_some_and(|v| !std::mem::replace(v, true))
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueAction {
    Remember {
        id: Uuid,
        sequence: i64,
        lease: Uuid,
        content: Uuid,
        at: u16,
        repeat: QueueRepeat,
        order: Option<QueueOrder>,
    },
    /// Take ownership only after the destination has opened and read
    /// the active rendition. A resume without this command is independent.
    Move {
        id: Uuid,
        sequence: i64,
        lease: Uuid,
        successor: Uuid,
        content: Uuid,
        revision: i64,
    },
    /// Replace one occurrence with the opposite presentation of the
    /// same verified recording after opening and probing the destination.
    Switch {
        id: Uuid,
        sequence: i64,
        from: Uuid,
        lease: Uuid,
        revision: i64,
        position_ms: u64,
    },
    Latest,
    More {
        id: Uuid,
        sequence: i64,
        start: u16,
        revision: i64,
    },
}

impl QueueAction {
    pub fn valid(&self) -> bool {
        match self {
            Self::Latest => true,
            Self::Switch {
                id,
                sequence,
                from,
                lease,
                revision,
                position_ms,
            } => {
                !id.is_nil()
                    && *sequence > 0
                    && !from.is_nil()
                    && !lease.is_nil()
                    && from != lease
                    && *revision >= 0
                    && *position_ms <= i64::MAX as u64
            }
            Self::Move {
                id,
                sequence,
                lease,
                successor,
                content,
                revision,
            } => {
                !id.is_nil()
                    && *sequence > 0
                    && !lease.is_nil()
                    && id != successor
                    && !successor.is_nil()
                    && !content.is_nil()
                    && *revision >= 0
            }
            Self::More {
                id,
                sequence,
                start,
                revision,
            } => {
                !id.is_nil()
                    && *sequence > 0
                    && *revision >= 0
                    && *start > 0
                    && (*start as usize) < MAX_QUEUE_ITEMS
                    && (*start as usize).is_multiple_of(QUEUE_PAGE)
            }
            Self::Remember {
                id,
                sequence,
                lease,
                content,
                at,
                order,
                ..
            } => {
                !id.is_nil()
                    && *sequence > 0
                    && !lease.is_nil()
                    && !content.is_nil()
                    && (*at as usize) < MAX_QUEUE_ITEMS
                    && order.as_ref().is_none_or(|order| {
                        order.valid() && (*at as usize) < order.items.len()
                    })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueWindow {
    /// The saved order was handed off to a group. A lease-to-lease
    /// handoff cannot displace a group clock.
    #[serde(default)]
    pub synchronized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist: Option<PersonalPlaylist>,
    pub library: LibraryId,
    pub id: Uuid,
    pub sequence: i64,
    pub revision: i64,
    pub total: u16,
    pub start: u16,
    pub at: u16,
    pub repeat: QueueRepeat,
    pub position_ms: Option<u64>,
    pub finished: bool,
    pub titles: Vec<Summary>,
    pub original: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueResponse {
    Stored {
        id: Uuid,
        sequence: i64,
    },
    Moved {
        id: Uuid,
        sequence: i64,
        successor: Uuid,
        lease: Uuid,
        position_ms: u64,
    },
    Switched {
        from: Uuid,
        lease: Uuid,
        position_ms: u64,
    },
    NeedOrder,
    Empty,
    Window(QueueWindow),
}
