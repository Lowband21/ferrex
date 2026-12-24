//! The v2 content-access lease on the desktop (D6, user plan section 2.5).
//!
//! The shared connection lifecycle (`ferrex_presentation::connection_lifecycle`)
//! owns verification: it mints each request's nonce, tracks whether the login
//! already holds a lease, and judges the reply with the validator Android
//! shares. This module only sends the lease headers with the lifecycle's nonce
//! and decodes the envelope; its grant, counted on the suspend-inclusive
//! clock, then decides whether a receipt is current.

use crate::api_client::decode_api_response;
use ferrex_core::{
    api::types::{ApiResponse, native_capabilities::HomeServiceCapabilities},
    domain::content_access::ContentAccessSnapshot,
};
use ferrex_player_foundation::host_clock;
use ferrex_presentation::{
    Now,
    access_lease::{AccessReceipt, AccessSnapshot, LeaseReply},
};
use serde::Deserialize;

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

/// Why a verification response could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LeaseError {
    /// The body is not a successful snapshot envelope.
    #[error("content access response could not be decoded: {0}")]
    Decode(String),
}

#[derive(Deserialize)]
struct LeaseWire {
    version: i64,
    request_nonce: String,
    server_now: String,
}

/// A decoded verification reply, not yet judged: the lifecycle runs the
/// validator on it.
#[derive(Debug, Clone)]
pub struct VerifyReply {
    /// The typed snapshot.
    pub snapshot: ContentAccessSnapshot,
    /// The response's `lease` field.
    pub lease: LeaseReply,
    /// The suspend-inclusive clock just before the request was sent.
    pub started_mono_us: u64,
}

impl VerifyReply {
    /// The snapshot as the shared validator reads it.
    pub fn shared(&self) -> AccessSnapshot {
        shared(&self.snapshot)
    }
}

/// One verification request: the lifecycle's nonce and the request's start
/// on the suspend-inclusive clock.
#[derive(Debug)]
pub(crate) struct LeaseRequest {
    nonce: String,
    started_mono_us: u64,
}

impl LeaseRequest {
    /// Read the start just before sending.
    pub(crate) fn begin(nonce: String) -> Self {
        Self {
            nonce,
            started_mono_us: now().mono_us,
        }
    }

    /// The headers the server reads.
    pub(crate) fn headers(&self) -> [(&'static str, String); 2] {
        [
            ("x-ferrex-content-lease", "2".to_owned()),
            ("x-ferrex-verification-nonce", self.nonce.clone()),
        ]
    }

    /// Decode a successful response body.
    pub(crate) fn decode(
        &self,
        body: &[u8],
    ) -> Result<(VerifyReply, Option<HomeServiceCapabilities>), LeaseError>
    {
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
        // An unrecognized optional feature must have no effect on the
        // lifecycle's verdict. Only correlate it with this request here.
        let echoed = matches!(
            &lease,
            LeaseReply::Lease { version: 2, request_nonce, .. }
                if request_nonce == &self.nonce
        );
        let home = if echoed {
            value
                .as_object_mut()
                .and_then(|o| o.remove("first_home_v1"))
                .and_then(|v| {
                    serde_json::from_value::<HomeServiceCapabilities>(v).ok()
                })
                .filter(|h| {
                    h.version == 1
                        && h.row_sources
                            .as_ref()
                            .is_some_and(|r| r.supports_sources_v2())
                        && matches!(h.channel_resume_version, None | Some(1))
                })
        } else {
            None
        };
        let envelope: ApiResponse<ContentAccessSnapshot> =
            serde_json::from_value(value).map_err(decode)?;
        let snapshot = decode_api_response(envelope)
            .map_err(|error| LeaseError::Decode(error.to_string()))?;
        Ok((
            VerifyReply {
                snapshot,
                lease,
                started_mono_us: self.started_mono_us,
            },
            home,
        ))
    }
}

/// The snapshot as the shared validator reads it; date-times keep every
/// nanosecond the server sent.
pub fn shared(snapshot: &ContentAccessSnapshot) -> AccessSnapshot {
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
