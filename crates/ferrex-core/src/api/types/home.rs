//! Home service v1; account preferences are independent of seeded placements.
use super::{collections::CollectionId, discovery::DiscoveryItem};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeRowKind {
    ContinueWatching,
    Collection,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeRowState {
    Ready,
    Empty,
    Hidden,
    Unavailable,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeRow {
    pub row_key: String,
    pub kind: HomeRowKind,
    pub title: String,
    pub reason: Option<String>,
    pub collection_id: Option<CollectionId>,
    pub definition_revision: Option<String>,
    pub position: u32,
    pub pinned: bool,
    pub hidden: bool,
    pub state: HomeRowState,
    pub items: Vec<DiscoveryItem>,
    pub evaluated_at: Option<DateTime<Utc>>,
    pub can_copy: bool,
    pub unavailable_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<HomeRowSource>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeAuthority {
    pub policy_revision: i64,
    pub corpus_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeTaste {
    pub supported: bool,
    pub enabled: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeCatalogStatus {
    Unconfigured,
    Ready,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeResponse {
    pub schema_version: u32,
    pub server_id: Uuid,
    pub authority: HomeAuthority,
    pub catalog_status: HomeCatalogStatus,
    pub catalog_revision: String,
    pub layout_revision: i64,
    pub taste: HomeTaste,
    pub rows: Vec<HomeRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestions: Option<HomeSuggestions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_sources: Option<HomeRowSourceSupport>,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeQuery {
    #[serde(default)]
    pub include_hidden: bool,
    pub limit: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomePreference {
    pub row_key: String,
    pub hidden: bool,
    pub pinned: bool,
    pub position: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeLayoutRequest {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub expected_revision: i64,
    pub expected_catalog_revision: String,
    pub rows: Vec<HomePreference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion_action: Option<HomeSuggestionAction>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeLayoutReceipt {
    pub mutation_id: Uuid,
    pub revision: i64,
    pub catalog_revision: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeLayoutResponse {
    pub schema_version: u32,
    pub layout_revision: i64,
    pub catalog_revision: String,
    pub rows: Vec<HomePreference>,
    pub receipt: HomeLayoutReceipt,
    pub replayed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion_enrollment: Option<HomeSuggestionEnrollment>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeCopyRequest {
    pub schema_version: u32,
    pub request_id: Uuid,
    pub expected_catalog_revision: String,
    pub title: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeCopyOutcome {
    Created,
    Replayed,
    Unavailable,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeCopyResponse {
    pub schema_version: u32,
    pub request_id: Uuid,
    pub outcome: HomeCopyOutcome,
    pub collection_id: Option<CollectionId>,
    pub collection_revision: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeSuggestionEnrollment {
    Pending,
    Skipped,
    Configured,
}
impl HomeSuggestionEnrollment {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Skipped => "skipped",
            Self::Configured => "configured",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeSuggestionAction {
    SaveChoices,
    Skip,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeSuggestionsV1 {
    pub version: u32,
    pub enrollment: HomeSuggestionEnrollment,
    pub recommended_row_keys: Vec<String>,
}
/// Unknown versions decode without interpreting their enrollment payload.
/// Only `v1()` grants support for sending a suggestion_action; absence does not.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum HomeSuggestions {
    V1(HomeSuggestionsV1),
    Unsupported { version: u32 },
}
impl HomeSuggestions {
    pub fn new(
        enrollment: HomeSuggestionEnrollment,
        recommended_row_keys: Vec<String>,
    ) -> Self {
        Self::V1(HomeSuggestionsV1 {
            version: 1,
            enrollment,
            recommended_row_keys,
        })
    }
    pub fn v1(&self) -> Option<&HomeSuggestionsV1> {
        match self {
            Self::V1(value) if value.version == 1 => Some(value),
            _ => None,
        }
    }
}
impl<'de> Deserialize<'de> for HomeSuggestions {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let version = value
            .get("version")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| {
                serde::de::Error::custom(
                    "missing or invalid Home suggestions version",
                )
            })?;
        if version == 1 {
            serde_json::from_value(value)
                .map(Self::V1)
                .map_err(serde::de::Error::custom)
        } else {
            Ok(Self::Unsupported { version })
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HomeRowSource {
    Operational,
    Catalog {
        definition_revision: String,
    },
    Collection {
        collection_id: CollectionId,
        definition_revision: u64,
        rule_hash: Option<String>,
        window_limit: Option<u16>,
        membership_fingerprint: Option<String>,
        evaluated_at: DateTime<Utc>,
    },
    #[serde(other)]
    Unsupported,
}
#[derive(Debug, Clone, Serialize)]
pub struct HomeRowSourceSupport {
    pub version: u32,
    #[serde(default)]
    pub max_rows: u32,
    #[serde(default)]
    pub max_attached_collections: u32,
}
impl<'de> Deserialize<'de> for HomeRowSourceSupport {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let version = value
            .get("version")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| {
                serde::de::Error::custom(
                    "missing or invalid Home row sources version",
                )
            })?;
        if version != 1 {
            return Ok(Self {
                version,
                max_rows: 0,
                max_attached_collections: 0,
            });
        }
        #[derive(Deserialize)]
        struct V1 {
            max_rows: u32,
            max_attached_collections: u32,
        }
        let supported: V1 =
            serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(Self {
            version,
            max_rows: supported.max_rows,
            max_attached_collections: supported.max_attached_collections,
        })
    }
}
impl HomeRowSourceSupport {
    pub fn supports_v1(&self) -> bool {
        self.version == 1
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeAttachRequest {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub expected_revision: i64,
    pub expected_catalog_revision: String,
    pub collection_id: CollectionId,
    pub rows: Vec<HomePreference>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeDetachRequest {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub expected_revision: i64,
    pub expected_catalog_revision: String,
    pub collection_id: CollectionId,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeSourceMutationResponse {
    pub schema_version: u32,
    pub collection_id: CollectionId,
    pub source_present: bool,
    pub layout: HomeLayoutResponse,
}
