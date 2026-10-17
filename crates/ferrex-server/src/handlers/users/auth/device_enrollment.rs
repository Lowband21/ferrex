//! Narrow password-authenticated device enrollment and authoritative readback.
use crate::{
    handlers::users::auth::{
        device_handlers::load_security_settings,
        middleware::ValidatedAuthSessionContext,
    },
    infra::{
        app_state::AppState,
        errors::{AppError, AppResult},
    },
};
use axum::{
    Extension, Json,
    extract::{Query, State},
    http::StatusCode,
};
use ferrex_core::{
    api::types::{ApiResponse, device_enrollment::*},
    domain::users::{
        auth::domain::services::{EnrollmentActor, EnrollmentError},
        user::User,
    },
};
fn actor(user: User, session: ValidatedAuthSessionContext) -> EnrollmentActor {
    EnrollmentActor {
        user_id: user.id,
        session_id: session.session_id,
    }
}
fn error(e: EnrollmentError) -> AppError {
    let status = match e {
        EnrollmentError::Invalid => StatusCode::BAD_REQUEST,
        EnrollmentError::Forbidden => StatusCode::FORBIDDEN,
        EnrollmentError::NotFound => StatusCode::NOT_FOUND,
        EnrollmentError::PinStateChanged => StatusCode::CONFLICT,
        EnrollmentError::Limited => StatusCode::TOO_MANY_REQUESTS,
        EnrollmentError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    };
    AppError::new(status, e.to_string())
}
pub async fn status(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Query(q): Query<EnrollmentQuery>,
) -> AppResult<Json<ApiResponse<EnrollmentStatus>>> {
    let settings = load_security_settings(&s).await?;
    Ok(Json(ApiResponse::success(
        s.auth_service()
            .device_enrollment_status(actor(u, c), q, &settings)
            .await
            .map_err(error)?,
    )))
}
pub async fn challenge(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Json(r): Json<EnrollmentChallengeRequest>,
) -> AppResult<Json<ApiResponse<EnrollmentChallenge>>> {
    let settings = load_security_settings(&s).await?;
    Ok(Json(ApiResponse::success(
        s.auth_service()
            .create_device_enrollment_challenge(actor(u, c), r, &settings)
            .await
            .map_err(error)?,
    )))
}
pub async fn enroll(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Json(r): Json<EnrollmentRequest>,
) -> AppResult<Json<ApiResponse<EnrollmentStatus>>> {
    let settings = load_security_settings(&s).await?;
    Ok(Json(ApiResponse::success(
        s.auth_service()
            .enroll_device(actor(u, c), r, &settings)
            .await
            .map_err(error)?,
    )))
}
