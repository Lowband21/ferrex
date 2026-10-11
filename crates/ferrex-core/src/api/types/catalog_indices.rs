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
