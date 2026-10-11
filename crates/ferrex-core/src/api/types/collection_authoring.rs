//! Versioned, owner-aware collection editing. Capability flags require a wired executor.
use super::{
    collections::*, filters::FilterIndicesRequest, live_collections::*,
};
use crate::query::{
    expression::QueryExpression,
    types::{MediaFilters, MediaTypeFilter, SearchQuery, SortBy, SortCriteria},
};
use ferrex_model::{LibraryId, MediaID};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const COLLECTION_AUTHORING_VERSION: u16 = 1;
pub const BROWSE_MEMBER_LIMIT: usize = 100_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionAuthoringCapabilities {
    pub schema_version: u16,
    pub browse_query_v1: bool,
    pub atomic_edit_v1: bool,
    pub live_order_v1: bool,
    pub supported_media_types: Vec<MediaTypeFilter>,
    pub supported_sorts: Vec<SortBy>,
    pub supported_search_modes: Vec<String>,
    pub max_query_members: usize,
    pub max_batch_edits: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionBrowseQuery {
    pub filters: MediaFilters,
    pub search: Option<SearchQuery>,
    pub expression: Option<QueryExpression>,
    pub sort: SortCriteria,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BrowseCollectionInput {
    LibraryControls {
        library_id: LibraryId,
        filters: FilterIndicesRequest,
    },
    Expression {
        query: CollectionBrowseQuery,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CollectionAuthoringAuthority {
    pub server_id: Uuid,
    pub policy_revision: i64,
    pub corpus_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BrowseCollectionObservation {
    pub query_hash: String,
    pub authority: CollectionAuthoringAuthority,
    pub ordered_membership_hash: String,
    pub member_count: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewBrowseCollectionRequest {
    pub schema_version: u16,
    pub input: BrowseCollectionInput,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowseCollectionPreview {
    pub schema_version: u16,
    pub normalized_query: CollectionBrowseQuery,
    pub observation: BrowseCollectionObservation,
    pub complete: bool,
    pub sample: Vec<MediaID>,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBrowseCollectionRequest {
    pub schema_version: u16,
    pub operation_id: Uuid,
    pub title: String,
    pub input: BrowseCollectionInput,
    pub expected_observation: BrowseCollectionObservation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateBrowseCollectionRequest {
    pub schema_version: u16,
    pub operation_id: Uuid,
    pub expected_revision: u64,
    pub title: String,
    pub input: BrowseCollectionInput,
    pub expected_observation: BrowseCollectionObservation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionAuthoringState {
    pub schema_version: u16,
    pub collection_id: CollectionId,
    pub definition_revision: u64,
    pub title: String,
    pub definition: CollectionAuthoringDefinition,
    pub authority: CollectionAuthoringAuthority,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CollectionAuthoringDefinition {
    BrowseQuery {
        query: CollectionBrowseQuery,
        query_hash: String,
    },
    LegacyDynamic {
        rule: DynamicCollectionRule,
    },
    Manual,
    Live {
        version: LiveCollectionVersion,
        policy: LiveCollectionPolicyState,
        pinned: Vec<MediaID>,
        excluded: Vec<MediaID>,
        order: Vec<MediaID>,
    },
    ReadOnly {
        collection_kind: CollectionKind,
        reason: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionAuthoringReceipt {
    pub schema_version: u16,
    pub operation_id: Uuid,
    pub payload_hash: String,
    pub collection_id: CollectionId,
    pub base_revision: Option<u64>,
    pub result_revision: u64,
    pub definition_hash: String,
    pub membership_hash: String,
    pub member_count: usize,
    /// S1 definition writes have no staged manual edits; this array is empty.
    pub outcomes: Vec<CollectionAuthoringOutcome>,
    pub available: bool,
    pub replayed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionAuthoringOutcome {
    pub edit_index: usize,
    pub client_key: Option<String>,
    pub member_key: Option<CollectionMemberKey>,
    pub status: String,
}
