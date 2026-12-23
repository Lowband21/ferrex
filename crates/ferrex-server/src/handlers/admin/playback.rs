//! What the server's owner can see about playback.

use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{
    Json,
    extract::{Path, State},
};
use ferrex_core::api::types::{
    ApiResponse,
    playback::{PlaybackCoverage, PlaybackDevice},
};
use uuid::Uuid;

/// Devices whose abilities are known, the last seen first.
pub async fn devices(
    State(state): State<AppState>,
) -> AppResult<Json<ApiResponse<Vec<PlaybackDevice>>>> {
    let devices = state.playbacks().devices().await?;
    let devices = devices.into_iter().map(|device| PlaybackDevice {
        id: device.id,
        name: device.name,
        platform: device.platform,
        seen_at: device.seen_at,
    });
    Ok(Json(ApiResponse::success(devices.collect())))
}

/// How the whole library would play on one of them.
pub async fn coverage(
    State(state): State<AppState>,
    Path(device): Path<Uuid>,
) -> AppResult<Json<ApiResponse<PlaybackCoverage>>> {
    let coverage = state.playbacks().coverage(device).await?;
    let coverage = coverage.ok_or_else(|| {
        AppError::not_found("This device has not played anything yet")
    })?;
    Ok(Json(ApiResponse::success(coverage)))
}
