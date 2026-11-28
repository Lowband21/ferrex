use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::fmt;

use ferrex_core::{
    domain::intelligence::{
        IntelligenceProviderError, ProviderFailureCategory,
    },
    error::MediaError,
};

pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug)]
pub struct AppError {
    pub status: StatusCode,
    pub message: String,
}

impl AppError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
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
        use ferrex_core::api::types::catalog_indices::{
            CATALOG_INDEX_PREPARING, CATALOG_INDEX_RETRY_AFTER_SECONDS,
        };
        if self.status == StatusCode::CONFLICT
            && self.message == CATALOG_INDEX_PREPARING
        {
            return (
                self.status,
                [(
                    axum::http::header::RETRY_AFTER,
                    CATALOG_INDEX_RETRY_AFTER_SECONDS.to_string(),
                )],
                Json(json!({"error": {
                    "message": CATALOG_INDEX_PREPARING,
                    "code": CATALOG_INDEX_PREPARING,
                    "status": 409,
                    "retry_after_seconds": CATALOG_INDEX_RETRY_AFTER_SECONDS,
                }})),
            )
                .into_response();
        }
        let body = Json(json!({
            "error": {
                "message": self.message,
                "status": self.status.as_u16(),
            }
        }));

        (self.status, body).into_response()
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
    use ferrex_core::domain::intelligence::{
        ProviderFailure, ProviderFailurePhase, ProviderFailureProvider,
        ProviderFailureStage, ProviderFailureType, ProviderMessageCategory,
    };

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
