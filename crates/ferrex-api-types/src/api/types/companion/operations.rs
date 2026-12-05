//! C2a operation receipts are facts, never executable historical directives.
use crate::api::types::channels::{
    ChannelPlaybackObservation, ChannelPlaybackTicket,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PauseIntent {
    Pause,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiverProtocol {
    pub version: u16,
    pub actions: Vec<PauseIntent>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseGrantRequest {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub selection_grant_id: Uuid,
    pub expected_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PauseContext {
    pub control_epoch: i64,
    pub mode_revision: u64,
    pub session_revision: u64,
    pub ticket: ChannelPlaybackTicket,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitPause {
    pub operation_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub grant_id: Uuid,
    pub grant_revision: i64,
    pub incarnation: Uuid,
    pub context: PauseContext,
    pub intent: PauseIntent,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Acceptance {
    Accepted,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    Pending,
    Received,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Execution {
    NotAuthorized,
    Authorized,
    Observed,
    Failed,
    Unknown,
    CancelledBeforeAuthorization,
    Superseded,
    Expired,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PauseReceipt {
    pub operation_id: Uuid,
    pub sequence: i64,
    pub accepted_at: DateTime<Utc>,
    pub authorized_at: Option<DateTime<Utc>>,
    pub observed_at: Option<DateTime<Utc>>,
    pub acceptance: Acceptance,
    pub delivery: Delivery,
    pub execution: Execution,
    pub execution_id: Option<Uuid>,
    pub expires_at: DateTime<Utc>,
    pub context: PauseContext,
    pub context_current: bool,
    pub reason: Option<String>,
    pub observation: Option<ChannelPlaybackObservation>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PauseDelivery {
    pub event_sequence: i64,
    pub receipt: PauseReceipt,
    pub payload_digest: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryAck {
    pub payload_digest: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizePause {
    pub observation: ChannelPlaybackObservation,
}
/// Returned once by authorization POST, never by receipt or polling GET.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PauseAuthorization {
    pub execution_id: Uuid,
    pub operation_id: Uuid,
    pub incarnation: Uuid,
    pub expires_at: DateTime<Utc>,
    pub context: PauseContext,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedPause {
    pub execution_id: Uuid,
    pub observed_at: DateTime<Utc>,
    pub observation: ChannelPlaybackObservation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalSupersession {
    pub expected_control_epoch: i64,
    pub local_sequence: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PauseServiceCapabilities {
    pub protocol_version: u16,
    pub pause_lifecycle: bool,
    pub native_pause_verified: bool,
    pub authorization_seconds: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseFailure {
    pub execution_id: Uuid,
}

/// Cursor advances across inaccessible events without exposing their identities.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PauseEventPage {
    pub next_sequence: i64,
    pub events: Vec<PauseDelivery>,
}
