//! A finite working order is a private playback snapshot. It names neither
//! a stream lease nor an authorization to follow a saved source.
use super::*;
use std::collections::{HashMap, HashSet};

pub const RECENT_QUEUE_LIMIT: usize = 12;
pub const RECENT_QUEUE_DAYS: i32 = 14;
pub const ORDER_WINDOW: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueMedia {
    Movie,
    Episode,
    Catalog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayTarget {
    pub reference: ItemRef,
    pub kind: QueueMedia,
    /// An explicitly selected catalog edition or video file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Uuid>,
}

impl PlayTarget {
    pub fn video(library: LibraryId, id: CollectionVideoId) -> Option<Self> {
        let kind = match id {
            CollectionVideoId::Movie(_) => QueueMedia::Movie,
            CollectionVideoId::Episode(_) => QueueMedia::Episode,
            _ => return None,
        };
        Some(Self {
            reference: ItemRef::from_video(library, id),
            kind,
            version: None,
        })
    }

    pub fn catalog(reference: ItemRef) -> Self {
        Self {
            reference,
            kind: QueueMedia::Catalog,
            version: None,
        }
    }

    pub fn video_id(self) -> Option<CollectionVideoId> {
        let kind = match self.kind {
            QueueMedia::Movie => "movie",
            QueueMedia::Episode => "episode",
            QueueMedia::Catalog => return None,
        };
        collection_video_id(kind, self.reference.item.0)
    }
}

/// The time for just this insertion, independent of the library bookmark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum EntryStart {
    Beginning,
    Resume(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayEntry {
    pub occurrence: Uuid,
    pub target: PlayTarget,
    pub start: EntryStart,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<Uuid>,
    /// When expanding a saved entry, several occurrences may share it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_entry: Option<Uuid>,
    #[serde(default)]
    pub priority: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayBlockKind {
    Album,
    Season,
    Story,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayBlock {
    pub id: Uuid,
    pub parent: ItemRef,
    pub kind: PlayBlockKind,
    /// A suggestion only. It never expands as a side effect of reaching EOF.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub following: Option<ItemRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayCursor {
    pub occurrence: Uuid,
    pub play: Uuid,
    pub position_ms: u64,
    pub finished: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderSource {
    pub collection: Option<Uuid>,
    pub revision: Option<i64>,
    pub record_history: bool,
    /// Compatibility binding for an existing published playlist. Reopen
    /// through its own authority. This ID alone never grants admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<Uuid>,
}

impl OrderSource {
    pub fn valid(self) -> bool {
        let identity = match (self.collection, self.revision) {
            (Some(id), Some(version)) => !id.is_nil() && version > 0,
            (None, None) => self.station.is_some(),
            _ => false,
        };
        identity && self.station.is_none_or(|id| !id.is_nil())
    }
}

/// Only references, never cached display data or a shareable capability.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkingOrder {
    pub id: Uuid,
    pub source: Option<OrderSource>,
    pub entries: Vec<PlayEntry>,
    pub blocks: Vec<PlayBlock>,
    /// Empty until shuffled, then a permutation of occurrence keys.
    pub original: Vec<Uuid>,
    pub repeat: QueueRepeat,
    pub cursor: Option<PlayCursor>,
}

fn valid_ref(item: ItemRef) -> bool {
    !item.item.0.is_nil() && !item.library.0.is_nil()
}

impl WorkingOrder {
    pub fn current_index(&self) -> Option<usize> {
        let current = self.cursor?.occurrence;
        self.entries.iter().position(|e| e.occurrence == current)
    }

    pub fn current(&self) -> Option<&PlayEntry> {
        self.entries.get(self.current_index()?)
    }

    pub fn valid(&self) -> bool {
        if self.id.is_nil()
            || !(1..=MAX_QUEUE_ITEMS).contains(&self.entries.len())
            || self.blocks.len() > self.entries.len()
            || self.source.is_some_and(|s| !s.valid())
        {
            return false;
        }
        let mut blocks = HashMap::with_capacity(self.blocks.len());
        for block in &self.blocks {
            if block.id.is_nil()
                || !valid_ref(block.parent)
                || block.following.is_some_and(|next| {
                    !valid_ref(next)
                        || next.library != block.parent.library
                        || next == block.parent
                        || block.kind == PlayBlockKind::Album
                })
                || blocks.insert(block.id, (block, false)).is_some()
            {
                return false;
            }
        }
        let mut keys = HashSet::with_capacity(self.entries.len());
        for entry in &self.entries {
            if entry.occurrence.is_nil()
                || !keys.insert(entry.occurrence)
                || !valid_ref(entry.target.reference)
                || entry.target.version.is_some_and(|v| v.is_nil())
                || entry
                    .source_entry
                    .is_some_and(|id| id.is_nil() || self.source.is_none())
                || matches!(entry.start, EntryStart::Resume(ms) if ms > i64::MAX as u64)
            {
                return false;
            }
            if let Some(id) = entry.block {
                let Some((block, used)) = blocks.get_mut(&id) else {
                    return false;
                };
                if entry.target.reference.library != block.parent.library
                    || matches!(
                        (block.kind, entry.target.kind),
                        (
                            PlayBlockKind::Album,
                            QueueMedia::Movie | QueueMedia::Episode
                        ) | (PlayBlockKind::Season, QueueMedia::Movie)
                    )
                {
                    return false;
                }
                *used = true;
            }
        }
        if blocks.values().any(|(_, used)| !used)
            || self.cursor.is_some_and(|cursor| {
                cursor.play.is_nil()
                    || cursor.position_ms > i64::MAX as u64
                    || !keys.contains(&cursor.occurrence)
            })
        {
            return false;
        }
        self.original.is_empty()
            || (self.original.len() == keys.len()
                && self.original.iter().all(|key| keys.remove(key)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderRequest {
    pub expected: Scope,
    pub action: OrderAction,
}

/// A write has one idempotency key and observes exactly one revision. Reading
/// a recent queue never transfers a running output or extends retention.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum OrderAction {
    /// Verify the history binding and current visibility before opening an
    /// occurrence. At launch the selected revision must still be current.
    Verify {
        source: OrderSource,
        launch: bool,
    },
    Store {
        change: Uuid,
        output: Uuid,
        expected: i64,
        order: WorkingOrder,
        active: bool,
    },
    Checkpoint {
        id: Uuid,
        change: Uuid,
        output: Uuid,
        expected: i64,
        cursor: PlayCursor,
        active: bool,
    },
    Discard {
        id: Uuid,
        expected: i64,
        output: Uuid,
    },
    Recent,
    Read {
        id: Uuid,
        revision: i64,
        offset: u16,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentOrder {
    /// The still-readable source for the private Resume shortcut.
    /// This grants neither access nor permission to edit the collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<Uuid>,
    pub id: Uuid,
    pub revision: i64,
    pub target: PlayTarget,
    pub title: String,
    pub total: u16,
    pub index: u16,
    pub cursor: Option<PlayCursor>,
    pub active: bool,
    pub updated_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderWindow {
    pub id: Uuid,
    pub revision: i64,
    pub source: Option<OrderSource>,
    pub offset: u16,
    pub total: u16,
    pub entries: Vec<PlayEntry>,
    pub titles: Vec<String>,
    pub blocks: Vec<PlayBlock>,
    pub original: Vec<Uuid>,
    pub repeat: QueueRepeat,
    pub cursor: Option<PlayCursor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum OrderReply {
    Verified { source: OrderSource },
    Stored { revision: i64 },
    Discarded,
    Recent(Vec<RecentOrder>),
    Window(OrderWindow),
}
