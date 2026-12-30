//! Server-owned, authorized combined Browse indices. Positions belong to one response.
use super::{
    FilterIndicesRequest,
    collection_authoring::{
        BrowseCollectionObservation, CollectionBrowseQuery,
    },
};
use crate::query::types::SortBy;
use ferrex_model::{LibraryId, MediaID};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const ALL_LIBRARY_INDEX_VERSION: u16 = 1;
pub const ALL_LIBRARY_INDEX_LIMIT: usize = 100_000;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogIndicesCapabilities {
    pub schema_version: u16,
    #[serde(default)]
    pub all_libraries_v1: bool,
    /// Absent/false on servers without the separate presentation summary API.
    #[serde(default)]
    pub card_summaries_v1: bool,
    /// Absent/false unless this server accepts an explicit single-library scope.
    #[serde(default)]
    pub library_scoped_indices_v1: bool,
    /// Absent/false until the bounded native Home executor is wired and tested.
    #[serde(default)]
    pub home_row_windows_v1: bool,
    pub supported_sorts: Vec<SortBy>,
    pub supported_filter_modes: Vec<String>,
    pub max_members: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AllLibraryIndexStamp {
    pub account_id: Uuid,
    pub server_id: Uuid,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub catalog_sequence: i64,
    pub watch_sequence: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllLibraryIndicesRequest {
    pub schema_version: u16,
    pub request_id: Uuid,
    /// None selects all permitted libraries; Some selects one permitted library.
    /// Omit on the wire unless library_scoped_indices_v1 is advertised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_id: Option<LibraryId>,
    #[serde(deserialize_with = "super::collection_authoring::strict_fields")]
    pub filters: FilterIndicesRequest,
    pub expected: Option<AllLibraryIndexStamp>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogIndexEntry {
    pub media_id: MediaID,
    pub library_id: LibraryId,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogPartitionCount {
    pub total: usize,
    pub matched: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogPartitionCounts {
    pub movies: CatalogPartitionCount,
    pub series: CatalogPartitionCount,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllLibraryIndicesResponse {
    /// Contiguous runs in `items` order. Older servers omit this presentation hint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sort_groups: Vec<CatalogSortGroup>,
    /// Primary sort scalars aligned with `items`. An empty vector means
    /// title order or an older server. A null in a complete vector means
    /// the individual title has no value (e.g. never watched).
    ///
    /// Dates are UTC days from the Unix epoch. Rating and popularity use
    /// thousandths, certifications are one-based PARENTAL_RATINGS ordinals
    /// (0 other, -1 unrated). Other fields use minutes, bps, bytes or pixels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sort_values: Vec<Option<i64>>,
    pub schema_version: u16,
    pub request_id: Uuid,
    pub stamp: AllLibraryIndexStamp,
    pub items: Vec<CatalogIndexEntry>,
    pub movies: Vec<u32>,
    pub series: Vec<u32>,
    pub counts: CatalogPartitionCounts,
    pub complete: bool,
    pub normalized_query: Option<CollectionBrowseQuery>,
    pub observation: Option<BrowseCollectionObservation>,
}

/// First member of one occupied unit of the primary sort, up to the next
/// group's start (or the end of the answer). Labels can recur under a
/// database collation, so the position, not the label, identifies the run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogSortGroup {
    pub start: u32,
    pub label: String,
}

impl AllLibraryIndicesResponse {
    /// An incomplete hint must not shift another title's value onto this one.
    pub fn valid_sort_values(&self) -> &[Option<i64>] {
        if self.sort_values.len() == self.items.len() {
            &self.sort_values
        } else {
            &[]
        }
    }

    /// A bad presentation hint must never change membership or open a card.
    /// Validate once at admission, before deriving partition-local ranges.
    pub fn valid_sort_groups(&self) -> &[CatalogSortGroup] {
        let groups = &self.sort_groups;
        if groups.len() > self.items.len()
            || groups.first().is_none_or(|g| g.start != 0)
            || groups
                .last()
                .is_some_and(|g| g.start as usize >= self.items.len())
            || groups.windows(2).any(|w| w[0].start >= w[1].start)
            || groups.iter().any(|g| {
                g.label.len() > 32
                    || g.label.trim().is_empty()
                    || g.label.chars().any(char::is_control)
            })
        {
            return &[];
        }
        groups
    }
}
/// An optional request header on the existing index POST. Its value is the
/// number of leading cards useful to this viewport (1..=MEDIA_CARDS_LIMIT).
/// No header, an old server or a skipped preview yields the original index.
pub const FIRST_CARDS_V1: &str = "ferrex-first-cards-v1";

/// Only returned on opt-in. Both answers share the request ID and exact
/// catalog/watch stamp. The body is distinct from an ordinary v1 index so
/// older endpoints can simply ignore the hint.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowsePageV1 {
    pub index: AllLibraryIndicesResponse,
    pub first_cards: super::media_cards::ResolveMediaCardsResponse,
}

/// Retry only the still-active authorized request when its scalar projection
/// is preparing. HTTP 409 uses this exact error.code and error.message, with
/// error.retry_after_seconds and Retry-After both set to the value below.
/// This does not change capability negotiation or authorize rich fallback.
pub const CATALOG_INDEX_PREPARING: &str = "catalog_index_preparing";
pub const CATALOG_INDEX_RETRY_AFTER_SECONDS: u64 = 1;
