use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::catalog_indices::{
    CATALOG_INDEX_PREPARING, CATALOG_INDEX_RETRY_AFTER_SECONDS,
};

/// Standard API envelope used by the legacy REST server
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiResponse<T> {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl<T> ApiResponse<T> {
    pub fn success(data: T) -> Self {
        Self {
            status: "success".to_string(),
            data: Some(data),
            error: None,
            message: None,
        }
    }

    pub fn error(error: String) -> Self {
        Self {
            status: "error".to_string(),
            data: None,
            error: Some(error),
            message: None,
        }
    }

    pub fn with_message(mut self, message: String) -> Self {
        self.message = Some(message);
        self
    }
}

/// Request payload for metadata refresh operations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetadataRequest {
    pub path: String,
}

/// High-level stats returned by admin endpoints
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaStats {
    pub total_files: u64,
    pub total_size: u64,
    pub by_type: HashMap<String, u64>,
}

/// Body of every error the server answers through its `AppError`:
/// `{"error": {...}}`. It is a response type, so decoding ignores unknown
/// fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorBody {
    pub error: ApiErrorDetail,
}

/// The `error` object of an [`ApiErrorBody`].
///
/// The fields are declared in the order the server has always written them
/// (serde_json's sorted map), so the typed body keeps the same bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorDetail {
    /// Stable reason a client may branch on. Only errors that define one
    /// carry it, such as [`CATALOG_INDEX_PREPARING`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
    /// Seconds to wait before retrying, the same value as `Retry-After`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
    /// The HTTP status code of the response.
    pub status: u16,
}

impl ApiErrorBody {
    /// An error that carries only its status and message.
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            error: ApiErrorDetail {
                code: None,
                message: message.into(),
                retry_after_seconds: None,
                status,
            },
        }
    }

    /// The 409 answered while a library's catalog index is still preparing.
    pub fn catalog_index_preparing() -> Self {
        Self {
            error: ApiErrorDetail {
                code: Some(CATALOG_INDEX_PREPARING.to_string()),
                message: CATALOG_INDEX_PREPARING.to_string(),
                retry_after_seconds: Some(CATALOG_INDEX_RETRY_AFTER_SECONDS),
                status: 409,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_bodies_round_trip_the_server_bytes() {
        for (body, wire) in [
            (
                ApiErrorBody::new(404, "Media not found"),
                r#"{"error":{"message":"Media not found","status":404}}"#,
            ),
            (
                ApiErrorBody::catalog_index_preparing(),
                r#"{"error":{"code":"catalog_index_preparing","message":"catalog_index_preparing","retry_after_seconds":1,"status":409}}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&body).unwrap(), wire);
            assert_eq!(
                serde_json::from_str::<ApiErrorBody>(wire).unwrap(),
                body
            );
        }
        let newer: ApiErrorBody = serde_json::from_str(
            r#"{"error":{"message":"m","status":500,"trace":"x"},"extra":1}"#,
        )
        .unwrap();
        assert_eq!(newer, ApiErrorBody::new(500, "m"));
    }
}
