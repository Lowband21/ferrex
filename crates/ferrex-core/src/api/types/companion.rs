//! Additive JSON-only companion C1 contract. No playback state or command DTOs.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompanionCapabilities {
    pub version: u16,
    /// Independent of the durable command and synchronized-room protocols.
    #[serde(default)]
    pub live_control_version: Option<u16>,
    pub target_presence: bool,
    pub selection_grants: bool,
    pub command_actions: Vec<String>,
    pub transfer: bool,
    pub tv_code_login: bool,
    pub heartbeat_seconds: i64,
    pub presence_seconds: i64,
    pub grant_seconds: i64,
    pub max_receivers: i64,
    pub max_grants: i64,
    pub request_window_seconds: i64,
    pub max_receipts: i64,
    pub server_time: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReceiverPlatform {
    Iced,
    AndroidTv,
    AndroidPhone,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterReceiver {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub expected_incarnation: Option<Uuid>,
    pub platform: ReceiverPlatform,
    pub protocol_version: u16,
    /// C1 requires this to be empty: it implements no command delivery.
    pub supported_actions: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiverHeartbeat {
    pub sequence: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReceiverPresence {
    pub incarnation: Uuid,
    pub device_session_id: Uuid,
    pub client_device_id: Uuid,
    pub device_name: String,
    pub platform: ReceiverPlatform,
    pub sequence: i64,
    pub expires_at: DateTime<Utc>,
    pub state: PresenceState,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PresenceState {
    Fresh,
    Stale,
    Withdrawn,
    Revoked,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectTarget {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub target_device_session_id: Uuid,
    pub expected_incarnation: Uuid,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenewSelection {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub expected_revision: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SelectionState {
    Active,
    Expired,
    Revoked,
    TargetUnavailable,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SelectionGrant {
    pub grant_id: Uuid,
    pub revision: i64,
    pub target: ReceiverPresence,
    pub allowed_actions: Vec<String>,
    pub expires_at: DateTime<Utc>,
    pub state: SelectionState,
}

pub mod operations;

pub mod connected;
pub mod live;
