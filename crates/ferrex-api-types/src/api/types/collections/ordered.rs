//! Durable occurrences are independent of presentation and queue runs.
use super::*;
use crate::api::types::catalog::PlaylistAccess;
use ferrex_model::catalog::ItemRef;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OrderedCollectionEdit {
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

/// A directory projection, never a second playlist definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderedCollectionSummary {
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
