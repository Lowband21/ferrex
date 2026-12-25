//! What the server's owner can see about playback.

use crate::infra::{
    app_state::AppState,
    author::{recorded, unrecorded},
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
    database::repositories::playbacks::Watched,
    domain::{
        content_access::AuthorizedCorpus,
        server_changes::{Author, Change, Target},
        users::{
            rbac::{UserPermissions, permissions::SERVER_READ_SETTINGS},
            user::User,
        },
    },
    error::MediaError,
};
use ferrex_model::playback::defaults::PlaybackDefaults;
use ferrex_settings::catalog::metadata;
use serde_json::json;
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
    Extension(author): Extension<Author>,
    Extension(permissions): Extension<UserPermissions>,
    Json(limits): Json<ConversionLimits>,
) -> AppResult<Json<ApiResponse<PlaybackActivity>>> {
    if !limits.is_valid() {
        return Err(AppError::bad_request("These limits make no sense"));
    }
    let changes = settings::conversion_changes(&limits);
    settings::change(&state, None, &changes, &user, &author).await??;
    outcome(&state, &user, &permissions).await
}

/// Whoever may change something here need not know who is watching.
async fn outcome(
    state: &AppState,
    user: &User,
    permissions: &UserPermissions,
) -> AppResult<Json<ApiResponse<PlaybackActivity>>> {
    let mut activity = state.playbacks().activity(user.id).await?;
    if !permissions.allows(SERVER_READ_SETTINGS) {
        activity.watching.clear();
    }
    Ok(Json(ApiResponse::success(activity)))
}

/// Ends what someone watches. Their app says why, and they can start it again
/// a minute later.
pub async fn stop(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(permissions): Extension<UserPermissions>,
    Json(key): Json<WatchingKey>,
) -> AppResult<Json<ApiResponse<PlaybackActivity>>> {
    let stopped = state.playbacks().stop(user.id, key).await?;
    let Some(watched) = stopped else {
        return Err(AppError::not_found("Nobody is watching this any more"));
    };
    let (viewer, title) = (&watched.user, &watched.title);
    tracing::info!(viewer, title, by = user.display_name, "stopped a film");
    record_stop(&state, &author, key.user, &watched)
        .await
        .map_err(unrecorded)?;
    outcome(&state, &user, &permissions).await
}

async fn record_stop(
    state: &AppState,
    author: &Author,
    viewer: Uuid,
    watched: &Watched,
) -> Result<(), MediaError> {
    let postgres = state.postgres();
    let viewer = Target::find_user(postgres.pool(), viewer).await?;
    // The title is only for those who may see its library.
    let summary = format!("Stopped what {} was watching", viewer.name());
    let change = Change::new("playback.stop", viewer, summary)
        .before(json!({"title": watched.title, "device": watched.device}))
        .naming([watched.library]);
    author.record(postgres.pool(), change).await
}

/// Tries once more what this machine can convert with.
pub async fn test(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(permissions): Extension<UserPermissions>,
) -> AppResult<Json<ApiResponse<PlaybackActivity>>> {
    let change = Change::new(
        "server.test_hardware",
        Target::server(),
        "Tested again what this machine can convert with",
    );
    let test = recorded(&state, &author, [change], async {
        let busy = "A film is being converted. Test again when it is over.";
        let tests = state.playbacks().test_again();
        tests.then_some(()).ok_or_else(|| AppError::conflict(busy))
    });
    test.await??;
    outcome(&state, &user, &permissions).await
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
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(device): Path<Uuid>,
) -> AppResult<Json<ApiResponse<PlaybackCoverage>>> {
    let settings = state.settings();
    let defaults = PlaybackDefaults {
        language: settings.get(&metadata::LANGUAGE),
        region: settings.get(&metadata::REGION),
        ..PlaybackDefaults::default()
    };
    let coverage = state.playbacks().coverage(device, defaults, &corpus);
    let coverage = coverage.await?;
    let coverage = coverage.ok_or_else(|| {
        AppError::not_found("This device has not played anything yet")
    })?;
    Ok(Json(ApiResponse::success(coverage)))
}
