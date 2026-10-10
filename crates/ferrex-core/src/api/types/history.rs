//! Portable submitted history. Device UI state and recovery journals are excluded.
use crate::query::types::{MediaFilters, SearchField};
use chrono::{DateTime, Utc};
use ferrex_model::LibraryId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistorySearch {
    pub query: String,
    pub fields: Vec<SearchField>,
    #[serde(deserialize_with = "strict_filters")]
    pub filters: MediaFilters,
    pub fuzzy: bool,
    pub library: Option<LibraryId>,
    pub series: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryDiscovery {
    pub request_id: Uuid,
    pub proposal_id: Uuid,
    pub run_id: Uuid,
    /// None follows completion of this exact authorized run; Some pins a revision.
    pub proposal_revision: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryKind {
    Search,
    Discovery,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryRecord {
    pub schema_version: u32,
    pub id: Uuid,
    pub recorded_at: DateTime<Utc>,
    pub kind: HistoryKind,
    pub search: HistorySearch,
    pub discovery: Option<HistoryDiscovery>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub revision: i64,
    pub updated_at: DateTime<Utc>,
    #[serde(flatten)]
    pub record: HistoryRecord,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistorySummary {
    pub id: Uuid,
    pub revision: i64,
    pub kind: HistoryKind,
    pub query: String,
    pub recorded_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryAvailability {
    Ready,
    Unavailable,
    AuthorityChanged,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryReopen {
    pub schema_version: u32,
    pub entry: HistoryEntry,
    pub discovery_availability: HistoryAvailability,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryListQuery {
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryPage {
    pub schema_version: u32,
    pub server_id: Uuid,
    pub epoch: i64,
    pub revision: i64,
    pub legacy_import_allowed: bool,
    pub entries: Vec<HistorySummary>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryPut {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub epoch: i64,
    pub expected_revision: Option<i64>,
    pub record: HistoryRecord,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryDelete {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub epoch: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryClear {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub expected_epoch: i64,
    pub expected_revision: i64,
    pub confirmed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryImportEntry {
    pub source_entry_id: Uuid,
    /// None explicitly reports an unsupported legacy entry; never send a journal.
    pub record: Option<HistoryRecord>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryImport {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub epoch: i64,
    pub source_id: Uuid,
    pub entries: Vec<HistoryImportEntry>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryOutcome {
    Saved,
    Deleted,
    Cleared,
    Imported,
    AlreadyImported,
    LocalOnly,
    Superseded,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryImportOutcome {
    pub source_entry_id: Uuid,
    pub outcome: HistoryOutcome,
}
/// Receipts NEVER retain queries or portable payloads, even before deletion.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryReceipt {
    pub schema_version: u32,
    pub mutation_id: Uuid,
    pub epoch: i64,
    pub revision: i64,
    pub outcome: HistoryOutcome,
    pub entry_id: Option<Uuid>,
    pub imports: Vec<HistoryImportOutcome>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryMutationResponse {
    pub receipt: HistoryReceipt,
    pub entry: Option<HistoryEntry>,
}

// Reuse the query DTO without broadening its deserializer globally.
fn strict_filters<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<MediaFilters, D::Error> {
    use serde::de::Error;
    let value = serde_json::Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("history filters must be an object"))?;
    let allowed = [
        "media_type",
        "watch_status",
        "genres",
        "year_range",
        "rating_range",
        "resolution_range",
        "library_ids",
    ];
    if object.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(D::Error::custom("unknown history filter field"));
    }
    for key in ["year_range", "rating_range", "resolution_range"] {
        if let Some(range) = object.get(key).and_then(|v| v.as_object()) {
            if range.keys().any(|k| k != "min" && k != "max") {
                return Err(D::Error::custom("unknown history range field"));
            }
        }
    }
    serde_json::from_value(value).map_err(D::Error::custom)
}
