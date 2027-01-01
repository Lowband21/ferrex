//! A per-library preview of the audio a Music Assistant key may see.
//! The native collection remains the authority for membership and sharing.
use super::*;

pub const LISTENING_PATH: &str =
    "/api/v1/collections/{collection_id}/listening";
pub const LISTENING_SAMPLE: usize = 40;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CollectionListeningAction {
    Inspect,
    Page {
        revision: u64,
        digest: String,
        library: LibraryId,
        offset: usize,
    },
    Update {
        operation_id: Uuid,
        revision: u64,
        digest: String,
        record_listens: bool,
        /// An explicit allow-list. A new source library starts disabled.
        libraries: Vec<LibraryId>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListeningProjection {
    pub library: LibraryId,
    pub name: String,
    pub enabled: bool,
    pub tracks: usize,
    /// How many of the saved occurrences contribute one or more tracks.
    pub included: usize,
    pub offset: usize,
    pub titles: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListeningPreview {
    pub collection_id: CollectionId,
    pub title: String,
    pub revision: u64,
    pub digest: String,
    pub record_listens: bool,
    pub public: bool,
    pub bridge: bool,
    pub entries: usize,
    pub projections: Vec<ListeningProjection>,
}

impl ListeningPreview {
    pub fn valid(&self, id: CollectionId) -> bool {
        let mut seen = std::collections::HashSet::new();
        self.collection_id == id
            && self.revision > 0
            && !self.digest.is_empty()
            && self.projections.iter().all(|p| {
                seen.insert(p.library)
                    && !p.library.0.is_nil()
                    && p.tracks <= ORDERED_COLLECTION_LIMIT
                    && p.included <= self.entries
                    && p.offset <= p.tracks
                    && p.titles.len()
                        == (p.tracks - p.offset).min(LISTENING_SAMPLE)
                    && (self.public || !p.enabled)
            })
    }
}

/// Optional display data for one visible Music occurrence. The image
/// revision is resolved by the current catalog session on each visit.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CollectionMusic {
    pub revision: i64,
    pub cover_revision: Option<i64>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
}
