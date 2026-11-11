//! The v2 content-access lease on the desktop (D6, user plan section 2.5).
//!
//! Every request for the content-access snapshot sends a fresh nonce with
//! `x-ferrex-content-lease: 2`, and every response is judged by the validator
//! Android shares (`ferrex_presentation::access_lease`). Its grant, counted on
//! the suspend-inclusive clock, decides whether a receipt is current, so a
//! client wall clock minutes off the server's cannot refuse or extend access.
//! Only a server without leases is judged by the wall clock, as on Android.

use crate::api_client::decode_api_response;
use ferrex_core::{
    api::types::ApiResponse, domain::content_access::ContentAccessSnapshot,
};
use ferrex_player_foundation::host_clock;
use ferrex_presentation::{
    Now,
    access_lease::{
        AccessReceipt, AccessSnapshot, AccessVerdict, LeaseReply,
        RequestReceipt, SessionCheck, VerificationFailure,
        validate_verification,
    },
};
use serde::Deserialize;
use uuid::Uuid;

/// The snapshot route.
pub const CONTENT_ACCESS_PATH: &str = "/api/v1/users/me/content-access";

/// A content-access snapshot with the grant its verification gave it.
pub type ContentAccessReceipt = AccessReceipt<ContentAccessSnapshot>;

/// Host time for the shared core: the suspend-inclusive clock and the wall.
pub fn now() -> Now {
    Now {
        mono_us: host_clock::suspend_inclusive_us(),
        unix_ms: host_clock::unix_ms(),
    }
}

/// Why a verification response admits nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LeaseError {
    /// The body is not a successful snapshot envelope.
    #[error("content access response could not be decoded: {0}")]
    Decode(String),
    /// The shared validator refused the response.
    #[error("content access verification rejected: {0:?}")]
    Rejected(VerificationFailure),
}

#[derive(Deserialize)]
struct LeaseWire {
    version: i64,
    request_nonce: String,
    server_now: String,
}

/// One verification request: its nonce, its start on the suspend-inclusive
/// clock, and whether its login already holds a lease.
#[derive(Debug)]
pub(crate) struct LeaseRequest(RequestReceipt);

impl LeaseRequest {
    /// Read the start just before sending.
    pub(crate) fn begin(requires_v2: bool) -> Self {
        Self(RequestReceipt {
            nonce: Uuid::new_v4().simple().to_string(),
            started_mono_us: now().mono_us,
            requires_v2,
        })
    }

    /// The request's nonce.
    pub(crate) fn nonce(&self) -> &str {
        &self.0.nonce
    }

    /// The headers the server reads.
    pub(crate) fn headers(&self) -> [(&'static str, String); 2] {
        [
            ("x-ferrex-content-lease", "2".to_owned()),
            ("x-ferrex-verification-nonce", self.0.nonce.clone()),
        ]
    }

    /// Decode a successful response body and judge it. `account` is the
    /// signed-in account when the session knows it (otherwise the snapshot's
    /// own is taken, as before leases); `current` reports whether the
    /// session's fences still hold and is read after decoding, beside `now`.
    pub(crate) fn finish(
        &self,
        body: &[u8],
        account: Option<Uuid>,
        current: impl FnOnce() -> bool,
    ) -> Result<ContentAccessReceipt, LeaseError> {
        let decode =
            |error: serde_json::Error| LeaseError::Decode(error.to_string());
        let mut value: serde_json::Value =
            serde_json::from_slice(body).map_err(decode)?;
        let lease = match value.as_object_mut().and_then(|o| o.remove("lease"))
        {
            None => LeaseReply::Absent,
            Some(serde_json::Value::Null) => LeaseReply::Null,
            Some(lease) => {
                let wire: LeaseWire =
                    serde_json::from_value(lease).map_err(decode)?;
                LeaseReply::Lease {
                    version: wire.version,
                    request_nonce: wire.request_nonce,
                    server_now: wire.server_now,
                }
            }
        };
        let envelope: ApiResponse<ContentAccessSnapshot> =
            serde_json::from_value(value).map_err(decode)?;
        let snapshot = decode_api_response(envelope)
            .map_err(|error| LeaseError::Decode(error.to_string()))?;
        let now = now();
        let session = SessionCheck {
            account_id: account.unwrap_or(snapshot.account_id).to_string(),
            current: current(),
        };
        match validate_verification(
            &shared(&snapshot),
            &lease,
            &self.0,
            &session,
            now,
        ) {
            AccessVerdict::Accepted { grant } => {
                Ok(AccessReceipt::new(snapshot, grant))
            }
            AccessVerdict::Rejected { reason } => {
                Err(LeaseError::Rejected(reason))
            }
        }
    }
}

/// The snapshot as the shared validator reads it; date-times keep every
/// nanosecond the server sent.
fn shared(snapshot: &ContentAccessSnapshot) -> AccessSnapshot {
    let at = |time: &chrono::DateTime<chrono::Utc>| {
        time.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
    };
    AccessSnapshot {
        account_id: snapshot.account_id.to_string(),
        server_id: snapshot.server_id.to_string(),
        policy_revision: snapshot.policy_revision,
        corpus_revision: snapshot.corpus_revision,
        permitted_library_ids: snapshot
            .permitted_library_ids
            .iter()
            .map(ToString::to_string)
            .collect(),
        verified_at: at(&snapshot.verified_at),
        expires_at: at(&snapshot.expires_at),
    }
}
