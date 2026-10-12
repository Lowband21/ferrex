//! Authenticated bounded windows for the native Home screen.
use crate::infra::{app_state::AppState, errors::AppError};
use axum::{
    Extension, Json,
    extract::State,
    http::{StatusCode, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
};
use ferrex_core::{
    api::types::home_rows::*,
    database::repositories::indices::home_rows,
    domain::{content_access::AuthorizedCorpus, watch::WatchResumePolicy},
    error::MediaError,
};
use std::time::Duration;
use tokio::time::Instant;

pub(super) async fn read(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<ReadHomeRowsRequest>,
) -> Result<Response, AppError> {
    let deadline =
        Instant::now() + Duration::from_secs(HOME_ROWS_DEADLINE_SECONDS);
    let policy = WatchResumePolicy::from_env();
    let bytes = home_rows::prepare(
        state.postgres().pool(),
        &corpus,
        request,
        policy,
        deadline,
    )
    .await
    .map_err(error)?;
    Ok(([(CONTENT_TYPE, "application/json")], bytes).into_response())
}

fn error(error: MediaError) -> AppError {
    match &error {
        MediaError::Conflict(message) if message == HOME_ROWS_TIMEOUT => {
            AppError::new(StatusCode::SERVICE_UNAVAILABLE, HOME_ROWS_TIMEOUT)
        }
        MediaError::InvalidMedia(message)
            if message == HOME_ROWS_RESPONSE_TOO_LARGE =>
        {
            AppError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                HOME_ROWS_RESPONSE_TOO_LARGE,
            )
        }
        MediaError::Database(sqlx::Error::Database(db))
            if db.code().as_deref() == Some("57014") =>
        {
            AppError::new(StatusCode::SERVICE_UNAVAILABLE, HOME_ROWS_TIMEOUT)
        }
        MediaError::Database(sqlx::Error::Database(db))
            if matches!(db.code().as_deref(), Some("40001" | "40P01")) =>
        {
            AppError::conflict(HOME_ROWS_CHANGED)
        }
        MediaError::Conflict(message)
            if message != HOME_ROWS_UPGRADE_REQUIRED =>
        {
            AppError::conflict(HOME_ROWS_CHANGED)
        }
        _ => AppError::from(error),
    }
}
