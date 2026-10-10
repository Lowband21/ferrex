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
