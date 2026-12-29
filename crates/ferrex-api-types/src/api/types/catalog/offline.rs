//! A playback lease is never a portable credential. Acquiring a copy
//! requires separate authorization for an exact part and installation.
//! Media is still fetched using the ordinary, short-lived resource request.
use super::{ItemRef, ResourceRequest, Scope};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfflineRequest {
    pub expected: Scope,
    pub installation: Uuid,
    pub resource: ResourceRequest,
    pub audio_kbps: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfflinePermit {
    pub id: Uuid,
    pub installation: Uuid,
    pub target: ItemRef,
    pub issued_ms: i64,
    pub expires_ms: i64,
    pub byte_len: u64,
    pub media_type: String,
    pub audio_kbps: Option<u16>,
}

/// One settled local playback. Retry verbatim under current authorization.
/// A device must never claim time outside the issued window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfflineEvent {
    pub operation_id: Uuid,
    pub installation: Uuid,
    pub permit: Uuid,
    pub target: ItemRef,
    pub observed_ms: i64,
    pub played_ms: u64,
    pub source_ms: u64,
    pub expected_revision: i64,
    pub write_position: bool,
    pub finished: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfflineReport {
    pub expected: Scope,
    pub event: OfflineEvent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineReceipt {
    pub operation_id: Uuid,
    /// None means the server retained a more recent resume point.
    pub revision: Option<i64>,
}
