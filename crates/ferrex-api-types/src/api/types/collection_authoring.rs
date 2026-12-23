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
    /// Conditional ranking is negotiated separately from strict complete order.
    #[serde(default)]
    pub live_order_intent_v1: bool,
    /// Requires all older writers to be drained before deployment opt-in.
    #[serde(default)]
    pub terminal_operation_resolution_v1: bool,
    pub supported_media_types: Vec<MediaTypeFilter>,
    pub supported_sorts: Vec<SortBy>,
    pub supported_search_modes: Vec<String>,
    pub max_query_members: usize,
    pub max_batch_edits: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "serde_json::Value")]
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
        #[serde(deserialize_with = "strict_fields")]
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
    #[serde(default)]
    pub duplicate_policy: CollectionDuplicatePolicy,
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
    /// Live ownership/version is known, but policy references are not disclosable.
    LiveRestricted {
        version: LiveCollectionVersion,
    },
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_version: Option<LiveCollectionVersion>,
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

/// A complete edit base, never a viewport or a permission-filtered prefix.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionEditableSnapshot {
    pub schema_version: u16,
    pub state: CollectionAuthoringState,
    pub observation: CollectionEditObservation,
    pub items: Vec<CollectionEditableMember>,
    pub complete: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CollectionEditObservation {
    pub definition_revision: u64,
    pub authority: CollectionAuthoringAuthority,
    pub live_version: Option<LiveCollectionVersion>,
    pub ordered_membership_hash: String,
    pub member_count: usize,
}

// Existing shared query DTOs predate deny_unknown_fields. Preserve every input
// key recursively so future/hidden clauses cannot disappear during decoding.
fn preserves_keys(
    input: &serde_json::Value,
    output: &serde_json::Value,
) -> bool {
    match input {
        serde_json::Value::Object(fields) => {
            output.as_object().is_some_and(|out| {
                fields.iter().all(|(key, value)| {
                    out.get(key).is_some_and(|v| preserves_keys(value, v))
                })
            })
        }
        serde_json::Value::Array(values) => {
            output.as_array().is_some_and(|out| {
                out.len() == values.len()
                    && values.iter().zip(out).all(|(a, b)| preserves_keys(a, b))
            })
        }
        _ => true,
    }
}
// Empty selections are omitted on the wire to preserve existing query
// hashes. Only normalize the typed filter object, never expression keys.
fn omit_empty_ratings(filters: &mut serde_json::Value) {
    if let Some(fields) = filters.as_object_mut()
        && fields
            .get("content_ratings")
            .and_then(|v| v.as_array())
            .is_some_and(Vec::is_empty)
    {
        fields.remove("content_ratings");
    }
}

pub(crate) fn strict_fields<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Serialize,
{
    let mut value = serde_json::Value::deserialize(deserializer)?;
    omit_empty_ratings(&mut value);
    let parsed: T = serde_json::from_value(value.clone())
        .map_err(serde::de::Error::custom)?;
    let output =
        serde_json::to_value(&parsed).map_err(serde::de::Error::custom)?;
    if !preserves_keys(&value, &output) {
        return Err(serde::de::Error::custom(
            "unsupported query field; refusing lossy decoding",
        ));
    }
    Ok(parsed)
}
impl TryFrom<serde_json::Value> for CollectionBrowseQuery {
    type Error = String;
    fn try_from(mut value: serde_json::Value) -> Result<Self, Self::Error> {
        if let Some(filters) = value.get_mut("filters") {
            omit_empty_ratings(filters);
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            filters: MediaFilters,
            search: Option<SearchQuery>,
            expression: Option<QueryExpression>,
            sort: SortCriteria,
        }
        let fields: Fields =
            serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        let query = Self {
            filters: fields.filters,
            search: fields.search,
            expression: fields.expression,
            sort: fields.sort,
        };
        let output = serde_json::to_value(&query).map_err(|e| e.to_string())?;
        if !preserves_keys(&value, &output) {
            return Err(
                "unsupported query field; refusing lossy decoding".into()
            );
        }
        Ok(query)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionEditableMember {
    /// Collection-scoped opaque identity; never decode this into a media UUID.
    pub item_key: CollectionMemberKey,
    pub position: u32,
    pub media_id: Option<MediaID>,
    pub title: Option<String>,
    pub availability: CollectionEditableAvailability,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CollectionEditableAvailability {
    Available,
    Unavailable,
    Restricted,
}

pub const COLLECTION_EDIT_LIMIT: usize = 512;

/// A staged Save always starts from a complete server-issued edit observation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveCollectionEditsRequest {
    pub schema_version: u16,
    pub operation_id: Uuid,
    pub expected: CollectionEditVersion,
    pub expected_observation: CollectionEditObservation,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub duplicate_policy: Option<CollectionDuplicatePolicy>,
    pub edits: Vec<CollectionEdit>,
    #[serde(default)]
    pub order: Option<Vec<CollectionEditKey>>,
    /// Omission preserves existing canonical request hashes and receipt replay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_order_intent: Option<LiveOrderIntent>,
}

/// Rank known survivors; membership admission always remains server-owned.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LiveOrderIntent {
    SurvivorsThenAppendV1 { keys: Vec<CollectionEditKey> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CollectionEditVersion {
    Manual {
        definition_revision: u64,
    },
    Live {
        definition_revision: u64,
        version: LiveCollectionVersion,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CollectionEdit {
    Add {
        client_key: String,
        media_id: MediaID,
        #[serde(default)]
        title_override: Option<String>,
    },
    Remove {
        item_key: CollectionMemberKey,
    },
    ClearOverlay {
        media_id: MediaID,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CollectionEditKey {
    Existing { item_key: CollectionMemberKey },
    Added { client_key: String },
}

/// Explicit resolution carries the retained request, not a reconstructed draft.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveCollectionAuthoringOperationRequest {
    pub schema_version: u16,
    pub expected_server_id: Uuid,
    pub operation: OriginalCollectionAuthoringOperation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OriginalCollectionAuthoringOperation {
    CreateBrowse {
        request_json: String,
    },
    UpdateBrowse {
        collection_id: CollectionId,
        request_json: String,
    },
    SaveEdits {
        collection_id: CollectionId,
        request_json: String,
    },
}

/// Unresolved is snapshot absence, never a terminal failure or a dispatch fence.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionAuthoringOperationResult {
    pub schema_version: u16,
    pub account_id: Uuid,
    pub server_id: Uuid,
    pub outcome: CollectionAuthoringOperationOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CollectionAuthoringOperationOutcome {
    Committed {
        receipt: CollectionAuthoringReceipt,
    },
    Rejected {
        rejection: CollectionAuthoringRejection,
    },
    Unresolved {
        operation_id: Uuid,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionAuthoringRejection {
    pub operation_id: Uuid,
    pub payload_hash: String,
    pub reason: CollectionAuthoringRejectionReason,
}

/// Only the four pre-mutation validation failures can close an explicit resolve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CollectionAuthoringRejectionReason {
    #[serde(rename = "collection_query_source_changed")]
    QuerySourceChanged,
    #[serde(rename = "collection_revision_changed")]
    RevisionChanged,
    #[serde(rename = "collection_edit_observation_changed")]
    EditObservationChanged,
    #[serde(rename = "collection_edit_version_changed")]
    EditVersionChanged,
}
