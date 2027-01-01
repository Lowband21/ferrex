//! Listening lists and custom watch orders use one library and one account.
//! A list may contain duplicate recordings, video cuts and unavailable files.
use super::super::sharing::{ChannelProgress, SharingVisibility};
use super::*;

/// Bound a single edit separately from list length and the response window.
pub const PLAYLIST_BATCH: usize = 2048;
pub const PLAYLIST_LIMIT: usize = 32_768;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaylistRequest {
    pub expected: Scope,
    pub library: LibraryId,
    pub action: PlaylistAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaylistKey {
    pub id: Uuid,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaylistCursor {
    pub after: Uuid,
    pub revision: i64,
    pub viewer: i64,
}

/// Saved filters are data. There is no query expression or SQL supplied by a client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaylistRule {
    pub filter: CatalogFilter,
    pub minimum_rating: u8,
    pub favorites_only: bool,
    pub unplayed_only: bool,
}

impl PlaylistRule {
    pub fn valid(&self) -> bool {
        self.minimum_rating <= 5
            && self.filter.valid()
            && (self.filter.is_topic(false)
                || self.filter.is_topic(true)
                || matches!(
                    self.filter.view.as_str(),
                    "all"
                        | "songs"
                        | "videos"
                        | "films"
                        | "episodes"
                        | "recent"
                        | "top"
                        | "rated"
                        | "favorites"
                        | "unplayed"
                        | "resume"
                ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlaylistAction {
    Index {
        after: Option<Uuid>,
    },
    Read {
        list: PlaylistKey,
        cursor: Option<PlaylistCursor>,
    },
    Create {
        name: String,
        items: Vec<ItemId>,
        rule: Option<PlaylistRule>,
    },
    /// Update an existing smart source without replacing its audience or station.
    ReviseRule {
        list: PlaylistKey,
        name: String,
        rule: PlaylistRule,
    },
    Rename {
        list: PlaylistKey,
        name: String,
    },
    Append {
        list: PlaylistKey,
        items: Vec<ItemId>,
    },
    Move {
        list: PlaylistKey,
        entry: Uuid,
        before: Option<Uuid>,
    },
    Remove {
        list: PlaylistKey,
        entry: Uuid,
    },
    Delete {
        list: PlaylistKey,
    },
}

impl PlaylistAction {
    pub fn key(&self) -> Option<&PlaylistKey> {
        match self {
            Self::Index { .. } | Self::Create { .. } => None,
            Self::Read { list, .. }
            | Self::ReviseRule { list, .. }
            | Self::Rename { list, .. }
            | Self::Append { list, .. }
            | Self::Move { list, .. }
            | Self::Remove { list, .. }
            | Self::Delete { list } => Some(list),
        }
    }

    pub fn valid(&self) -> bool {
        if self.key().is_some_and(|k| {
            k.id.is_nil() || !(1..i64::MAX).contains(&k.revision)
        }) {
            return false;
        }
        let name_ok = |name: &str| {
            !name.trim().is_empty()
                && name.len() <= 256
                && !name.chars().any(char::is_control)
        };
        let items_ok = |items: &[ItemId]| {
            items.len() <= PLAYLIST_BATCH && items.iter().all(|i| !i.0.is_nil())
        };
        match self {
            Self::Index { after } => after.is_none_or(|v| !v.is_nil()),
            Self::Read { cursor, .. } => cursor.as_ref().is_none_or(|v| {
                !v.after.is_nil() && v.revision >= 0 && v.viewer >= 0
            }),
            Self::Create { name, items, rule } => {
                name_ok(name)
                    && items_ok(items)
                    && rule
                        .as_ref()
                        .is_none_or(|r| items.is_empty() && r.valid())
            }
            Self::ReviseRule { name, rule, .. } => {
                name_ok(name) && rule.valid()
            }
            Self::Rename { name, .. } => name_ok(name),
            Self::Append { items, .. } => !items.is_empty() && items_ok(items),
            Self::Move { entry, before, .. } => {
                !entry.is_nil()
                    && before.is_none_or(|b| !b.is_nil() && b != *entry)
            }
            Self::Remove { entry, .. } => !entry.is_nil(),
            Self::Delete { .. } => true,
        }
    }

    pub fn read_only(&self) -> bool {
        matches!(self, Self::Index { .. } | Self::Read { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub key: PlaylistKey,
    pub name: String,
    pub rule: Option<PlaylistRule>,
    pub imported: bool,
    /// Available for Music lists published from a Ferrex account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<PlaylistAccess>,
}

/// A listener never receives any account IDs or the publisher's rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistAccess {
    pub is_owner: bool,
    pub visibility: SharingVisibility,
    pub progress: ChannelProgress,
    pub record_listens: bool,
    pub smart: bool,
    /// Stable sync identity, separate from a playlist occurrence or a file.
    pub station: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub id: Uuid,
    pub title: Summary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistPage {
    pub library: LibraryId,
    pub lists: Vec<Playlist>,
    pub entries: Vec<PlaylistEntry>,
    pub next: Option<PlaylistCursor>,
}

/// The room grants an occurrence. Each player still opens the exact cut
/// under its own account before it can request a byte range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaylistOpen {
    pub station: Uuid,
    pub occurrence: Uuid,
    pub file: Uuid,
    pub request: OpenRequest,
}

pub fn playlist_file(manifest: &Manifest) -> Option<Uuid> {
    let [part] = manifest.parts.as_slice() else {
        return None;
    };
    if manifest.kind != ItemKind::Recording || !manifest.valid() {
        return None;
    }
    let mut key = b"ferrex/catalog/playlist/v1".to_vec();
    for id in [
        manifest.target.item.0,
        manifest.edition.0,
        manifest.rendition.0,
        part.id.0,
        part.asset.0,
    ] {
        key.extend_from_slice(id.as_bytes());
    }
    key.extend_from_slice(&manifest.revision.to_be_bytes());
    key.extend_from_slice(&part.asset_revision.to_be_bytes());
    match part.extent {
        Extent::Segment { start_ms, end_ms } => {
            key.extend_from_slice(&start_ms.to_be_bytes());
            key.extend_from_slice(&end_ms.to_be_bytes());
        }
        Extent::Whole => {}
        Extent::Shared { .. } => return None,
    }
    Some(Uuid::new_v5(&manifest.target.library.0, &key))
}

/// An independent local copy of a published order still obeys that
/// publication's history setting. It never receives a room identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonalPlaylist {
    pub station: Uuid,
    pub record_listens: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonalOpen {
    pub playlist: PersonalPlaylist,
    pub request: OpenRequest,
}
