use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::fmt;

use ferrex_core::{
    api::types::{
        ApiErrorBody,
        catalog_indices::{
            CATALOG_INDEX_PREPARING, CATALOG_INDEX_RETRY_AFTER_SECONDS,
        },
    },
    domain::intelligence::{
        IntelligenceProviderError, ProviderFailureCategory,
    },
    error::MediaError,
};

pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug)]
pub struct AppError {
    pub status: StatusCode,
    /// Lets a client do something about it. Only some have one.
    pub code: Option<&'static str>,
    pub message: String,
}

impl AppError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            code: None,
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }

    /// Log `err` and answer 500 with the fixed `public` message, so storage
    /// and driver text never reaches the caller.
    pub fn internal_logged(
        public: &'static str,
        err: impl std::fmt::Debug,
    ) -> Self {
        tracing::error!(error = ?err, "{public}");
        Self::internal(public)
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }

    pub fn rate_limited(message: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, message)
    }

    pub fn gone(message: impl Into<String>) -> Self {
        Self::new(StatusCode::GONE, message)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for AppError {}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if self.status == StatusCode::CONFLICT
            && self.message == CATALOG_INDEX_PREPARING
        {
            return (
                self.status,
                [(
                    axum::http::header::RETRY_AFTER,
                    CATALOG_INDEX_RETRY_AFTER_SECONDS.to_string(),
                )],
                Json(ApiErrorBody::catalog_index_preparing()),
            )
                .into_response();
        }
        let mut body = ApiErrorBody::new(self.status.as_u16(), self.message);
        body.error.code = self.code.map(str::to_owned);

        (self.status, Json(body)).into_response()
    }
}

// Convert from various error types
impl From<MediaError> for AppError {
    fn from(err: MediaError) -> Self {
        match err {
            MediaError::NotFound(msg) => Self::not_found(msg),
            MediaError::InvalidMedia(msg) => Self::bad_request(msg),
            MediaError::Conflict(msg) => Self::conflict(msg),
            MediaError::DiscoveryRetired(msg) => {
                Self::new(StatusCode::GONE, msg)
            }
            MediaError::DiscoveryFailed(failure) => {
                Self::new(StatusCode::BAD_GATEWAY, failure.to_string())
            }
            MediaError::ConcurrencyLimit(msg) => Self::rate_limited(msg),
            MediaError::RetryableTransaction(code) => {
                Self::new(StatusCode::SERVICE_UNAVAILABLE, code)
            }
            MediaError::Cancelled(msg) => {
                Self::new(StatusCode::REQUEST_TIMEOUT, msg)
            }
            MediaError::Internal(msg) => Self::internal(msg),
            MediaError::Database(err) => {
                tracing::error!(error = ?err, "database operation failed");
                Self::internal("Database operation failed")
            }
            _ => Self::internal(err.to_string()),
        }
    }
}

impl From<IntelligenceProviderError> for AppError {
    fn from(err: IntelligenceProviderError) -> Self {
        let message = err.to_string();
        match err {
            IntelligenceProviderError::ProviderFailure { failure } => {
                let status = match failure.category {
                    ProviderFailureCategory::RateLimited => {
                        StatusCode::TOO_MANY_REQUESTS
                    }
                    ProviderFailureCategory::Timeout => {
                        StatusCode::GATEWAY_TIMEOUT
                    }
                    ProviderFailureCategory::Unavailable => {
                        StatusCode::SERVICE_UNAVAILABLE
                    }
                    _ => StatusCode::BAD_GATEWAY,
                };
                Self::new(status, message)
            }
            IntelligenceProviderError::NotConfigured { .. } => {
                Self::new(StatusCode::SERVICE_UNAVAILABLE, message)
            }
            IntelligenceProviderError::Unavailable { .. } => {
                Self::new(StatusCode::SERVICE_UNAVAILABLE, message)
            }
            IntelligenceProviderError::Unauthorized { .. } => {
                Self::new(StatusCode::BAD_GATEWAY, message)
            }
            IntelligenceProviderError::RateLimited { .. } => {
                Self::rate_limited(message)
            }
            IntelligenceProviderError::Timeout { .. } => {
                Self::new(StatusCode::GATEWAY_TIMEOUT, message)
            }
            IntelligenceProviderError::Cancelled { .. } => {
                Self::new(StatusCode::REQUEST_TIMEOUT, message)
            }
            IntelligenceProviderError::ModelUnavailable { .. } => {
                Self::new(StatusCode::SERVICE_UNAVAILABLE, message)
            }
            IntelligenceProviderError::InvalidRequest { .. } => {
                Self::bad_request(message)
            }
            IntelligenceProviderError::IncompleteOutput { .. }
            | IntelligenceProviderError::ToolContractViolation { .. }
            | IntelligenceProviderError::PlanningDraftRejected { .. }
            | IntelligenceProviderError::MalformedOutput { .. }
            | IntelligenceProviderError::SchemaViolation { .. }
            | IntelligenceProviderError::RetryExhausted { .. }
            | IntelligenceProviderError::ProviderRejectedOptions { .. }
            | IntelligenceProviderError::ProviderStatus { .. } => {
                Self::new(StatusCode::BAD_GATEWAY, message)
            }
            IntelligenceProviderError::Internal { .. } => {
                Self::internal(message)
            }
        }
    }
}

impl From<anyhow::Error> for AppError {
    fn from(err: anyhow::Error) -> Self {
        Self::internal(err.to_string())
    }
}

impl From<ferrex_core::domain::users::user::ValidationError> for AppError {
    fn from(err: ferrex_core::domain::users::user::ValidationError) -> Self {
        Self::bad_request(err.to_string())
    }
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        tracing::error!(error = ?err, "database operation failed");
        Self::internal("Database operation failed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{
        HeaderMap,
        header::{CONTENT_TYPE, RETRY_AFTER},
    };
    use ferrex_core::domain::intelligence::{
        ProviderFailure, ProviderFailurePhase, ProviderFailureProvider,
        ProviderFailureStage, ProviderFailureType, ProviderMessageCategory,
    };

    async fn rendered(error: AppError) -> (StatusCode, HeaderMap, String) {
        let response = error.into_response();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("error body");
        (
            status,
            headers,
            String::from_utf8(bytes.to_vec()).expect("utf-8"),
        )
    }

    /// Clients decode these exact bytes. The keys are in the order the
    /// server's serde_json writes them (sorted: the server build does not
    /// enable `preserve_order`).
    #[tokio::test]
    async fn error_bodies_keep_their_wire_bytes() {
        for (error, status, body) in [
            (
                AppError::not_found("Media not found"),
                StatusCode::NOT_FOUND,
                r#"{"error":{"message":"Media not found","status":404}}"#,
            ),
            (
                AppError::bad_request("quote \" slash \\ é"),
                StatusCode::BAD_REQUEST,
                r#"{"error":{"message":"quote \" slash \\ é","status":400}}"#,
            ),
            (
                AppError::from(MediaError::RetryableTransaction(
                    "serialization_failure",
                )),
                StatusCode::SERVICE_UNAVAILABLE,
                r#"{"error":{"message":"serialization_failure","status":503}}"#,
            ),
            (
                AppError::conflict("Revision changed"),
                StatusCode::CONFLICT,
                r#"{"error":{"message":"Revision changed","status":409}}"#,
            ),
            (
                AppError::new(StatusCode::OK, ""),
                StatusCode::OK,
                r#"{"error":{"message":"","status":200}}"#,
            ),
        ] {
            let (actual_status, headers, actual_body) = rendered(error).await;
            assert_eq!(actual_status, status);
            assert_eq!(headers[CONTENT_TYPE], "application/json");
            assert!(headers.get(RETRY_AFTER).is_none());
            assert_eq!(actual_body, body);
        }
    }

    #[tokio::test]
    async fn preparing_catalog_index_conflict_keeps_its_code_and_retry_bytes() {
        let (status, headers, body) =
            rendered(AppError::conflict(CATALOG_INDEX_PREPARING)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(headers[CONTENT_TYPE], "application/json");
        assert_eq!(headers[RETRY_AFTER], "1");
        assert_eq!(
            body,
            r#"{"error":{"code":"catalog_index_preparing","message":"catalog_index_preparing","retry_after_seconds":1,"status":409}}"#
        );

        // Only a 409 carries the code; the same text under another status is
        // an ordinary error.
        let (status, headers, body) =
            rendered(AppError::bad_request(CATALOG_INDEX_PREPARING)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(headers.get(RETRY_AFTER).is_none());
        assert_eq!(
            body,
            r#"{"error":{"message":"catalog_index_preparing","status":400}}"#
        );
    }

    /// The server's refusals, classified by the decoder the native clients
    /// link (ferrex-client-core). client-core's tests rebuild these bodies
    /// from the same api-types constructors (its `server.rs`); this checks
    /// that mirror against what `AppError` and the watch handlers write.
    /// The test gate leaves ferrex-server out, so this runs by hand:
    /// `cargo test -p ferrex-server --lib client_core`.
    #[tokio::test]
    async fn client_core_classifies_what_app_error_writes() {
        use ferrex_client_core::{ResponseError, response::classify};
        let conflict = |code: &str| ResponseError::Conflict {
            code: Some(code.into()),
        };
        let preparing = ResponseError::Preparing {
            retry_after_seconds: CATALOG_INDEX_RETRY_AFTER_SECONDS,
        };
        let mut cases = vec![
            (
                AppError::conflict(CATALOG_INDEX_PREPARING).into_response(),
                preparing.clone(),
            ),
            (
                AppError::from(MediaError::Conflict(
                    CATALOG_INDEX_PREPARING.into(),
                ))
                .into_response(),
                preparing,
            ),
            (
                AppError::not_found("index_scope_unavailable").into_response(),
                ResponseError::NotFound {
                    code: Some("index_scope_unavailable".into()),
                },
            ),
            (
                AppError::bad_request("nil index request id").into_response(),
                ResponseError::Rejected {
                    status: 400,
                    code: None,
                },
            ),
            (
                AppError::bad_request(
                    "media_reference_response_too_large; request fewer identities",
                )
                .into_response(),
                ResponseError::Rejected {
                    status: 400,
                    code: None,
                },
            ),
            (
                AppError::unauthorized("session_unavailable").into_response(),
                ResponseError::Unauthorized,
            ),
            (
                AppError::forbidden(
                    "device_registration_required_or_ineligible",
                )
                .into_response(),
                ResponseError::Forbidden,
            ),
            (
                AppError::from(MediaError::RetryableTransaction(
                    "serialization_failure",
                ))
                .into_response(),
                ResponseError::Busy {
                    retry_after_seconds: None,
                },
            ),
            (
                AppError::from(MediaError::ConcurrencyLimit(
                    "capacity_exceeded".into(),
                ))
                .into_response(),
                ResponseError::Busy {
                    retry_after_seconds: None,
                },
            ),
            (
                AppError::from(MediaError::Database(sqlx::Error::PoolTimedOut))
                    .into_response(),
                ResponseError::ServerFailure { status: 500 },
            ),
            (
                AppError::from(MediaError::DiscoveryRetired(
                    "Discovery retired".into(),
                ))
                .into_response(),
                ResponseError::Rejected {
                    status: 410,
                    code: None,
                },
            ),
            (
                AppError::not_found("Media not found").into_response(),
                ResponseError::NotFound { code: None },
            ),
            // The Home read's refusals (handlers/home.rs).
            (
                AppError::conflict("home_authority_changed").into_response(),
                conflict("home_authority_changed"),
            ),
            (
                AppError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "home_unsupported_sources_version",
                )
                .into_response(),
                ResponseError::Rejected {
                    status: 422,
                    code: Some("home_unsupported_sources_version".into()),
                },
            ),
            (
                AppError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "home_source_timeout",
                )
                .into_response(),
                ResponseError::Busy {
                    retry_after_seconds: None,
                },
            ),
            // The watch handlers answer plain text, judged by status alone.
            (
                (StatusCode::NOT_FOUND, "Media not found".to_string())
                    .into_response(),
                ResponseError::NotFound { code: None },
            ),
            (
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Failed to get watch state".to_string(),
                )
                    .into_response(),
                ResponseError::ServerFailure { status: 500 },
            ),
        ];
        // Every conflict the catalog index endpoint answers keeps its code.
        for code in [
            "index_upgrade_required",
            "index_changed",
            "index_account_changed",
            "catalog_authority_changed",
            "catalog_index_changed",
            "catalog_index_changed_or_timeout",
            "catalog_index_timeout",
        ] {
            cases.push((
                AppError::from(MediaError::Conflict(code.into()))
                    .into_response(),
                conflict(code),
            ));
        }
        for (response, expected) in cases {
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .map(|value| value.to_str().expect("ASCII").to_owned());
            let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .expect("error body");
            assert_eq!(
                classify(status, retry_after.as_deref(), &body),
                expected,
                "HTTP {status} {}",
                String::from_utf8_lossy(&body)
            );
        }
    }

    #[test]
    fn media_database_errors_do_not_expose_sqlx_text() {
        let result =
            AppError::from(MediaError::Database(sqlx::Error::PoolTimedOut));
        assert_eq!(result.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(result.message, "Database operation failed");
    }

    #[test]
    fn typed_provider_envelopes_surface_failure_instead_of_outer_http_status() {
        for (category, kind, effective_status, expected) in [
            (
                ProviderFailureCategory::RateLimited,
                ProviderFailureType::RateLimitExceeded,
                429,
                StatusCode::TOO_MANY_REQUESTS,
            ),
            (
                ProviderFailureCategory::Timeout,
                ProviderFailureType::Timeout,
                504,
                StatusCode::GATEWAY_TIMEOUT,
            ),
            (
                ProviderFailureCategory::Unavailable,
                ProviderFailureType::ProviderUnavailable,
                503,
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                ProviderFailureCategory::ContextLimit,
                ProviderFailureType::ContextLengthExceeded,
                400,
                StatusCode::BAD_GATEWAY,
            ),
            (
                ProviderFailureCategory::Authentication,
                ProviderFailureType::Authentication,
                401,
                StatusCode::BAD_GATEWAY,
            ),
            (
                ProviderFailureCategory::Unknown,
                ProviderFailureType::Unknown,
                400,
                StatusCode::BAD_GATEWAY,
            ),
        ] {
            for http_status in [200, 400] {
                let failure = ProviderFailure {
                    provider: ProviderFailureProvider::OpenRouter,
                    upstream_provider: ProviderFailureProvider::Other,
                    phase: ProviderFailurePhase::InferenceDispatch,
                    stage: ProviderFailureStage::Selection,
                    category,
                    http_status,
                    effective_status,
                    error_code: Some(effective_status),
                    error_type: kind,
                    message_category: ProviderMessageCategory::Unknown,
                    attempts: 2,
                    usage_present: false,
                    cost_present: false,
                };
                let expected_message = failure.to_string();
                let result = AppError::from(
                    IntelligenceProviderError::ProviderFailure { failure },
                );
                assert_eq!(result.status, expected);
                assert_eq!(result.message, expected_message);
                assert!(result.message.contains("after 2 attempts"));
            }
        }
    }
}
