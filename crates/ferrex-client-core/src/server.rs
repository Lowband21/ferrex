//! The server's refusals, built the way the server builds them, for tests.
//!
//! Each function restates one branch of ferrex-server over the same
//! api-types constructors and the same serialiser (axum's `Json` writes
//! `serde_json::to_vec`), so a test decodes the status, `Retry-After` and
//! bytes the server sends instead of a body written by hand. It mirrors the
//! server rather than calling it: ferrex-server is no dependency of this
//! crate. The server pins the same bytes in its own tests (`infra/errors.rs`:
//! `error_bodies_keep_their_wire_bytes` and
//! `preparing_catalog_index_conflict_keeps_its_code_and_retry_bytes`).
//!
//! A family's tests build its refusals with [`app_error`] and the reason
//! strings its handlers pass to `AppError`, and decode them through the
//! family's own `decode`.
use crate::response::{self, ResponseError};
use ferrex_api_types::api::types::{
    ApiErrorBody,
    catalog_indices::{
        CATALOG_INDEX_PREPARING, CATALOG_INDEX_RETRY_AFTER_SECONDS,
    },
};

/// One HTTP answer as a host hands it to a decoder.
#[derive(Debug, Clone)]
pub(crate) struct Answer {
    pub status: u16,
    /// The `Retry-After` header, as sent.
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn classify(&self) -> ResponseError {
        response::classify(self.status, self.retry_after.as_deref(), &self.body)
    }

    /// Decode as any endpoint whose `data` is JSON.
    pub fn decode(&self) -> Result<serde_json::Value, ResponseError> {
        response::decode(
            self.status,
            self.retry_after.as_deref(),
            &self.body,
            1 << 20,
        )
    }
}

/// `AppError::new(status, message).into_response()` (ferrex-server
/// `infra/errors.rs`): `ApiErrorBody::new(status, message)`, except the 409
/// `catalog_index_preparing`, which is `ApiErrorBody::catalog_index_preparing()`
/// with `Retry-After`.
pub(crate) fn app_error(status: u16, message: &str) -> Answer {
    if status == 409 && message == CATALOG_INDEX_PREPARING {
        return Answer {
            status,
            retry_after: Some(CATALOG_INDEX_RETRY_AFTER_SECONDS.to_string()),
            body: json(&ApiErrorBody::catalog_index_preparing()),
        };
    }
    Answer {
        status,
        retry_after: None,
        body: json(&ApiErrorBody::new(status, message)),
    }
}

/// The rate limiter's 429 (ferrex-server `infra/http_app.rs`): an empty
/// body, with `Retry-After` in whole seconds when the limit names a wait.
pub(crate) fn rate_limited(retry_after_seconds: Option<u64>) -> Answer {
    Answer {
        status: 429,
        retry_after: retry_after_seconds.map(|seconds| seconds.to_string()),
        body: Vec::new(),
    }
}

fn json(body: &ApiErrorBody) -> Vec<u8> {
    serde_json::to_vec(body).expect("an ApiErrorBody serialises")
}
