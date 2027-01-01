//! Durable occurrences are independent of presentation and queue runs.
use super::*;
use crate::api::types::catalog::PlaylistAccess;
use ferrex_model::catalog::ItemRef;

/// A library-scoped collection retains its station, shared audience and
/// existing entry IDs. A rule never grants a viewer access to its criteria.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryPlaylist {
    pub library: LibraryId,
    pub imported: bool,
    pub smart: bool,
    pub owned: bool,
}

pub const ORDERED_COLLECTION_LIMIT: usize = 32_768;
pub const ORDERED_PAGE: usize = 250;
pub const ORDERED_BATCH: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CollectionTarget {
    Video {
        library: LibraryId,
        media_id: MediaID,
    },
    Catalog {
        target: ItemRef,
    },
}

impl CollectionTarget {
    pub fn library(self) -> LibraryId {
        match self {
            Self::Video { library, .. } => library,
            Self::Catalog { target } => target.library,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderedCollectionEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music: Option<CollectionMusic>,
    pub id: Uuid,
    /// A withheld target never conveys a title or a playable identifier.
    pub target: Option<CollectionTarget>,
    /// Same code as catalog Summary.kind, absent for videos and redactions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_kind: Option<String>,
    pub title: String,
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderedCollectionPage {
    /// A native manual or smart source visible beyond its owner. A reader must still
    /// request and accept a fresh offer to join any listening session.
    #[serde(default)]
    pub shared_source: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_playlist: Option<LibraryPlaylist>,
    /// Applies to the run, including deliberate insertions.
    #[serde(default = "record_by_default")]
    pub record_listens: bool,
    /// True when the video-only grid would omit an occurrence.
    pub requires_ordered: bool,
    /// The original music station and listening policy for this viewer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<PlaylistAccess>,
    pub collection_id: CollectionId,
    pub revision: u64,
    pub title: String,
    pub editable: bool,
    pub duplicate_policy: CollectionDuplicatePolicy,
    pub entries: Vec<OrderedCollectionEntry>,
    pub next: Option<usize>,
    pub total: usize,
    pub observation: String,
}

/// A reviewed whole-order edit. Use an occurrence key to retain its
/// attribution and position among repeats. Only new items carry a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ReviewedMember {
    Keep(Uuid),
    Add(CollectionTarget),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OrderedCollectionEdit {
    /// The complete reviewed order. Valid only as a single operation.
    Replace {
        members: Vec<ReviewedMember>,
    },
    /// Ensure membership. A second Save produces no delta.
    Save {
        target: CollectionTarget,
    },
    /// Explicit occurrences only. May include the same target many times.
    Append {
        targets: Vec<CollectionTarget>,
    },
    /// Copy one complete, previously reviewed order without re-sending a
    /// potentially very large or permission-filtered array of item IDs.
    Copy {
        source: CollectionId,
        observation: String,
        count: usize,
    },
    /// Remove precisely the acknowledged delta at its resulting revision.
    UndoAdditions {
        operation_id: Uuid,
    },
    Move {
        entry: Uuid,
        before: Option<Uuid>,
    },
    Remove {
        entry: Uuid,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditOrderedCollection {
    pub operation_id: Uuid,
    pub expected_revision: u64,
    pub observation: String,
    pub edits: Vec<OrderedCollectionEdit>,
    /// An explicit policy change is part of the same revisioned Save.
    pub keep_all: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderedCollectionReceipt {
    pub operation_id: Uuid,
    pub collection_id: CollectionId,
    pub revision: u64,
    /// Only occurrences actually inserted by this operation, in request order.
    pub added: Vec<Uuid>,
    pub replayed: bool,
}

/// The same visible occurrences as the opened Playlist. A dynamic selection
/// has no fixed total before a reader or a host resolves its rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistCard {
    pub total: usize,
    /// Absent for a container, an unavailable entry or any missing duration.
    pub duration_ms: Option<u64>,
    /// One visible entry with cover art, or the first visible recording for
    /// the standard fallback. Its identity remains library-qualified.
    pub lead: Option<OrderedCollectionEntry>,
}

/// A directory projection, never a second playlist definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderedCollectionSummary {
    /// Music can request card data. Save pickers and older clients omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<PlaylistCard>,

    /// Whether this account owns this order, independent of manual edit access.
    /// Older directories did not distinguish shared lists from read-only rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_playlist: Option<LibraryId>,
    pub collection_id: CollectionId,
    pub title: String,
    pub revision: u64,
    pub editable: bool,
    pub playlist: bool,
    pub imported: bool,
    pub smart: bool,
    pub scope: CollectionMediaScope,
}

impl OrderedCollectionSummary {
    pub fn accepts(&self, target: CollectionTarget) -> bool {
        if let Some(library) = self.library_playlist {
            return self.editable
                && matches!(target,CollectionTarget::Catalog{target} if target.library==library);
        }
        self.editable && self.scope.allows_target(target)
    }
}

impl CollectionMediaScope {
    pub fn allows_target(&self, target: CollectionTarget) -> bool {
        if let CollectionMediaScope::Library { library_id, .. } = self
            && *library_id != target.library()
        {
            return false;
        }
        match target {
            CollectionTarget::Video { media_id, .. } => {
                self.allows_media(&media_id)
            }
            CollectionTarget::Catalog { .. } => {
                matches!(self, CollectionMediaScope::All)
                    || matches!(self,CollectionMediaScope::Library{media_types,..} if media_types.is_empty())
            }
        }
    }
}
fn record_by_default() -> bool {
    true
}
