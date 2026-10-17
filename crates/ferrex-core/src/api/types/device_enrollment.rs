//! Password-session device enrollment. PIN proofs are ephemeral request values.
use crate::domain::users::auth::policy::{
    DeviceTrustPolicy, PinSecurityPolicy,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentPurpose {
    VerifyExisting,
    CreateIfAbsent,
}
impl EnrollmentPurpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VerifyExisting => "verify_existing",
            Self::CreateIfAbsent => "create_if_absent",
        }
    }
}
#[derive(Debug, Deserialize)]
pub struct EnrollmentQuery {
    pub device_id: Uuid,
    pub challenge_id: Option<Uuid>,
}
#[derive(Debug, Deserialize)]
pub struct EnrollmentChallengeRequest {
    pub device_id: Uuid,
    pub purpose: EnrollmentPurpose,
}
#[derive(Deserialize)]
pub struct EnrollmentRequest {
    pub device_id: Uuid,
    pub challenge_id: Uuid,
    pub client_proof: String,
    pub device_signature: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollmentOperation {
    pub challenge_id: Uuid,
    /// pending, succeeded, pin_invalid, locked, pin_state_changed, expired,
    /// or proof_invalid. Terminal results never authorize a replay.
    pub state: String,
    pub purpose: EnrollmentPurpose,
    pub expires_at: DateTime<Utc>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollmentStatus {
    pub server_id: Uuid,
    pub user_id: Uuid,
    pub session_id: Uuid,
    pub device_id: Uuid,
    pub account_has_pin: bool,
    pub trusted: bool,
    pub remaining_attempts: u8,
    pub locked_until: Option<DateTime<Utc>>,
    pub pin_policy: PinSecurityPolicy,
    pub device_trust_policy: DeviceTrustPolicy,
    pub operation: Option<EnrollmentOperation>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct EnrollmentChallenge {
    pub challenge_id: Uuid,
    pub nonce: String,
    pub pin_salt: String,
    pub expires_at: DateTime<Utc>,
    pub status: EnrollmentStatus,
}
