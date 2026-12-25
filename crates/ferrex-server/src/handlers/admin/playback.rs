//! What the server's owner can see about playback.

use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
    settings,
};
use axum::{
    Extension, Json,
    extract::{Path, State},
};
use ferrex_core::{
    api::types::{
        ApiResponse,
        playback::{
            ConversionLimits, PlaybackActivity, PlaybackCoverage,
            PlaybackDevice, WatchingKey,
        },
    },
    domain::users::user::User,
};
use ferrex_model::playback::defaults::PlaybackDefaults;
use ferrex_settings::catalog::metadata;
use uuid::Uuid;

/// Who watches what, what the server does for them, and with what.
pub async fn activity(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<PlaybackActivity>>> {
    let activity = state.playbacks().activity(user.id).await?;
    Ok(Json(ApiResponse::success(activity)))
}

/// Limits what is converted from now on. Films that play go on as they are.
pub async fn limit(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(limits): Json<ConversionLimits>,
) -> AppResult<Json<ApiResponse<PlaybackActivity>>> {
    if !limits.is_valid() {
        return Err(AppError::bad_request("These limits make no sense"));
    }
    let changes = settings::conversion_changes(&limits);
    settings::change(&state, None, &changes, &user)?;
    activity(State(state), Extension(user)).await
}

/// Ends what someone watches. Their app says why, and they can start it again
/// a minute later.
pub async fn stop(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(key): Json<WatchingKey>,
) -> AppResult<Json<ApiResponse<PlaybackActivity>>> {
    let stopped = state.playbacks().stop(user.id, key).await?;
    let Some((viewer, title)) = stopped else {
        return Err(AppError::not_found("Nobody is watching this any more"));
    };
    tracing::info!(viewer, title, by = user.display_name, "stopped a film");
    activity(State(state), Extension(user)).await
}

/// Tries once more what this machine can convert with.
pub async fn test(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<PlaybackActivity>>> {
    if !state.playbacks().test_again() {
        return Err(AppError::conflict(
            "A film is being converted. Test again when it is over.",
        ));
    }
    activity(State(state), Extension(user)).await
}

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
    let settings = state.settings();
    let defaults = PlaybackDefaults {
        language: settings.get(&metadata::LANGUAGE),
        region: settings.get(&metadata::REGION),
        ..PlaybackDefaults::default()
    };
    let coverage = state.playbacks().coverage(device, defaults).await?;
    let coverage = coverage.ok_or_else(|| {
        AppError::not_found("This device has not played anything yet")
    })?;
    Ok(Json(ApiResponse::success(coverage)))
}
