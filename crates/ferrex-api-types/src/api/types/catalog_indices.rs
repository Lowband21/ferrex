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
