//! Accepted live policy, durable overlays and immutable membership revisions.
use super::{collections::CollectionId, semantic_discovery::DiscoveryRequest};
use chrono::{DateTime, Utc};
use ferrex_model::MediaID;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateLiveCollectionFromProposalRequest {
    pub request_id: Uuid,
    pub authority: super::semantic_discovery::DiscoveryAuthority,
    pub proposal_id: Uuid,
    pub proposal_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_revision: Option<String>,
    pub reviewed_media_ids: Vec<MediaID>,
    pub rule: super::semantic_discovery::DiscoveryRule,
    pub title: String,
    pub refresh_interval_minutes: u32,
    pub automatic: bool,
    #[serde(default)]
    pub pinned_media_ids: Vec<MediaID>,
    #[serde(default)]
    pub excluded_media_ids: Vec<MediaID>,
}

/// The exact original transaction result. Read current collection state
/// separately; replay never rewrites that collection, even after deletion.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatedLiveCollectionReceipt {
    pub request_id: Uuid,
    pub authority: super::semantic_discovery::DiscoveryAuthority,
    pub collection_id: CollectionId,
    pub collection_revision: i64,
    pub version: LiveCollectionVersion,
    pub proposal_id: Uuid,
    pub proposal_revision: String,
    pub rule: super::semantic_discovery::DiscoveryRule,
    pub members: Vec<MediaID>,
    pub pinned: Vec<MediaID>,
    pub excluded: Vec<MediaID>,
    pub replayed: bool,
    pub collection_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveCollectionPolicy {
    pub discovery: DiscoveryRequest,
    pub refresh_interval_minutes: u32,
    pub automatic: bool,
}

/// An incompatible stored policy remains readable as collection membership,
/// but cannot be interpreted as today's execution settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum LiveCollectionPolicyState {
    Configured { policy: LiveCollectionPolicy },
    ReconfigurationRequired,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct LiveCollectionVersion {
    pub policy: i64,
    pub membership: i64,
    pub overlay: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptLivePolicyRequest {
    pub request_id: Uuid,
    pub expected: LiveCollectionVersion,
    pub expected_collection_revision: i64,
    pub policy: LiveCollectionPolicy,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LiveOverlayAction {
    Pin,
    Exclude,
    Clear,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateLiveOverlayRequest {
    pub request_id: Uuid,
    pub expected: LiveCollectionVersion,
    pub media_id: MediaID,
    pub action: LiveOverlayAction,
    #[serde(default)]
    pub expected_collection_revision: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveCollectionState {
    pub collection_id: CollectionId,
    pub version: LiveCollectionVersion,
    pub policy: LiveCollectionPolicyState,
    pub pinned: Vec<MediaID>,
    pub excluded: Vec<MediaID>,
    pub members: Vec<MediaID>,
    pub archived: bool,
    pub next_refresh_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveCollectionReceipt {
    pub request_id: Uuid,
    pub collection_id: CollectionId,
    pub version: LiveCollectionVersion,
    pub added: Vec<MediaID>,
    pub removed: Vec<MediaID>,
    pub withheld_pins: usize,
    pub reason: String,
    pub replayed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveCollectionHistoryEntry {
    pub at: DateTime<Utc>,
    pub receipt: LiveCollectionReceipt,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshLiveCollectionRequest {
    pub request_id: Uuid,
    pub expected: LiveCollectionVersion,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveRefreshJob {
    pub request_id: Uuid,
    pub collection_id: CollectionId,
    pub expected: LiveCollectionVersion,
    pub proposal_id: Uuid,
    pub run_id: Uuid,
    pub lease_id: Option<Uuid>,
    pub status: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveHistoryCursor {
    pub at: DateTime<Utc>,
    pub request_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveCollectionHistoryPage {
    pub entries: Vec<LiveCollectionHistoryEntry>,
    pub next_cursor: Option<LiveHistoryCursor>,
}
