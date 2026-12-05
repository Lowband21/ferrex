//! Atomic manual marks over an authorized, playable target set.
use ferrex_model::MediaID;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const BULK_WATCH_VERSION: u16 = 1;
pub const MAX_BULK_WATCH_ITEMS: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BulkWatchScope {
    Series { id: Uuid },
    Season { id: Uuid },
    Items { ids: Vec<MediaID> },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BulkWatchPreviewRequest {
    pub version: u16,
    pub watched: bool,
    pub scope: BulkWatchScope,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BulkWatchRequest {
    pub version: u16,
    pub command_id: Uuid,
    pub watched: bool,
    pub scope: BulkWatchScope,
    /// Refuse a changed catalog count so the client can ask again.
    #[serde(default)]
    pub expected_resolved: Option<u32>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BulkWatchResponse {
    pub resolved: u32,
    pub changed: u32,
    pub unchanged: u32,
    pub ordinary_watch_revision: u64,
}
