//! T1 wire types. Secret-bearing inputs deliberately do not implement Debug.
use crate::domain::users::auth::device::Platform;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TvDevice {
    #[serde(deserialize_with = "canonical_uuid")]
    pub device_id: Uuid,
    pub key_algorithm: String,
    pub public_key: String,
    pub platform: Platform,
    pub app_version: String,
    pub device_name: String,
    pub hardware_id: Option<String>,
    pub user_agent: String,
    pub remember_device: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TvCreate {
    #[serde(deserialize_with = "canonical_uuid")]
    pub server_id: Uuid,
    #[serde(deserialize_with = "canonical_uuid")]
    pub create_id: Uuid,
    pub issued_at_ms: String,
    pub device: TvDevice,
    pub poll_secret: String,
    pub signature: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TvAction {
    #[serde(deserialize_with = "canonical_uuid")]
    pub server_id: Uuid,
    #[serde(deserialize_with = "canonical_uuid")]
    pub create_id: Uuid,
    #[serde(deserialize_with = "canonical_uuid")]
    pub action_id: Uuid,
    pub expected_revision: String,
    pub request_digest: String,
    pub poll_secret: String,
    pub signature: String,
    #[serde(default, deserialize_with = "canonical_optional_uuid")]
    pub original_redeem_id: Option<Uuid>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TvPoll {
    pub poll_secret: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TvReviewRequest {
    pub code: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TvDecision {
    #[serde(deserialize_with = "canonical_uuid")]
    pub decision_id: Uuid,
    pub expected_revision: String,
    pub request_digest: String,
    pub review_handle: String,
    pub approve: bool,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TvState {
    Pending,
    Approved,
    Issued,
    Denied,
    Cancelled,
    Expired,
    AuthorityUnavailable,
    Abandoned,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TvStatus {
    pub challenge_id: Uuid,
    pub state: TvState,
    pub revision: String,
    pub expires_at: DateTime<Utc>,
    pub recovery_until: Option<DateTime<Utc>>,
    pub poll_interval_seconds: u32,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct TvCreated {
    pub status: TvStatus,
    pub code: Option<String>,
    pub request_digest: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct TvReview {
    pub status: TvStatus,
    pub account_id: Uuid,
    pub device: TvDevice,
    pub request_digest: String,
    pub review_handle: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TvCapabilities {
    pub protocol_version: u16,
    pub enabled: bool,
    #[serde(deserialize_with = "canonical_uuid")]
    pub server_id: Uuid,
    pub proof_format: String,
    pub key_algorithm: String,
    pub challenge_ttl_seconds: u32,
    pub poll_interval_seconds: u32,
    pub native_client_verified: bool,
}

fn canonical_uuid<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Uuid, D::Error> {
    let s = String::deserialize(d)?;
    let id = Uuid::parse_str(&s).map_err(serde::de::Error::custom)?;
    if id.to_string() != s {
        return Err(serde::de::Error::custom("noncanonical UUID"));
    }
    Ok(id)
}
fn canonical_optional_uuid<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Uuid>, D::Error> {
    let s = Option::<String>::deserialize(d)?;
    s.map(|s| {
        let id = Uuid::parse_str(&s).map_err(serde::de::Error::custom)?;
        if id.to_string() != s {
            return Err(serde::de::Error::custom("noncanonical UUID"));
        }
        Ok(id)
    })
    .transpose()
}
