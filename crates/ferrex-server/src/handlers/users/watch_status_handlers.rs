use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use ferrex_core::domain::content_access::AuthorizedCorpus;
use ferrex_core::types::watch::{
    EpisodeKey, NextEpisode, SeasonWatchStatus, SeriesWatchStatus,
};
use ferrex_core::{
    api::types::{ApiResponse, MarkSystemCollectionsStaleRequest},
    domain::users::user::User,
    domain::watch::{
        ContinueWatchingItem, UserWatchState, WatchProgressInput,
        WatchProgressValidation,
    },
};
use ferrex_model::VideoMediaType;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    handlers::watch_target::{
        ResolvedWatchTarget, progress_write_error, resolve_watch_target,
    },
    infra::app_state::AppState,
};

#[derive(Debug, Deserialize)]
pub struct ContinueWatchingQuery {
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_limit() -> usize {
    20
}

#[derive(Debug, Serialize)]
pub struct ProgressResponse {
    pub media_id: Uuid,
    pub position: f32,
    pub duration: f32,
    pub percentage: f32,
    pub is_completed: bool,
}

/// Backward-compatible JSON payload for watch progress writes.
#[derive(Debug, Deserialize)]
pub struct UpdateProgressBody {
    pub media_id: Uuid,
    #[serde(default)]
    pub media_type: Option<VideoMediaType>,
    pub position: f32,
    pub duration: f32,
    #[serde(default)]
    pub episode: Option<EpisodeKey>,
    #[serde(default)]
    pub last_media_uuid: Option<Uuid>,
}

fn require_media_type(
    target: ResolvedWatchTarget,
    expected: VideoMediaType,
    route_label: &str,
) -> Result<ResolvedWatchTarget, (StatusCode, String)> {
    if target.media_type == expected {
        Ok(target)
    } else {
        Err((
            StatusCode::BAD_REQUEST,
            format!(
                "{route_label} route only supports {expected:?} targets, got {:?}",
                target.media_type
            ),
        ))
    }
}

async fn mark_system_discovery_watch_state_stale(
    state: &AppState,
    user_id: Uuid,
) -> Result<(), (StatusCode, String)> {
    state
        .unit_of_work()
        .collections
        .mark_system_collections_stale(
            MarkSystemCollectionsStaleRequest::watch_state(user_id, None),
        )
        .await
        .map(|_| ())
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!(
                    "Failed to mark system discovery collections stale: {}",
                    e
                ),
            )
        })
}

async fn resolve_episode_key_for_logical_media(
    state: &AppState,
    logical_media_id: Uuid,
) -> Result<EpisodeKey, (StatusCode, String)> {
    let postgres = state.postgres();
    let row = sqlx::query!(
        r#"
        SELECT tmdb_series_id, season_number, episode_number
        FROM episode_references
        WHERE id = $1
        "#,
        logical_media_id
    )
    .fetch_optional(postgres.pool())
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to resolve episode identity: {e}"),
        )
    })?
    .ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            format!(
                "Unable to resolve logical episode {} to an episode identity",
                logical_media_id
            ),
        )
    })?;

    Ok(EpisodeKey {
        tmdb_series_id: row.tmdb_series_id as u64,
        season_number: row.season_number as u16,
        episode_number: row.episode_number as u16,
    })
}

/// Update watch progress for a media item
///
/// Updates the user's viewing progress for a specific media item.
/// Progress updates are typically sent every 10-30 seconds during playback.
///
/// # Request
///
/// ```json
/// {
///   "media_id": "movie:550e8400-e29b-41d4-a716-446655440000",
///   "position": 1800.0,
///   "duration": 7200.0
/// }
/// ```
///
/// # Response
///
/// - `204 No Content` on success
/// - `400 Bad Request` if validation fails
///
/// # Behavior
///
/// - Progress >= 95% automatically marks the item as completed
/// - Position of 0 does not create a progress entry
/// - Limited to 50 in-progress items per user (oldest are removed)
pub async fn update_progress_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(body): Json<UpdateProgressBody>,
) -> Result<StatusCode, (StatusCode, String)> {
    state
        .unit_of_work()
        .watch_status
        .update_watch_progress_authorized(
            &corpus,
            &WatchProgressInput {
                media_id: body.media_id,
                media_type: body.media_type,
                position: body.position,
                duration: body.duration,
                last_media_uuid: body.last_media_uuid,
                validation: WatchProgressValidation::JsonBounds,
            },
        )
        .await
        .map_err(progress_write_error)?;
    mark_system_discovery_watch_state_stale(&state, user.id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Get the complete watch state for the current user
///
/// Retrieves the user's complete watch state including all in-progress
/// items and the count of completed items.
///
/// # Response
///
/// ```json
/// {
///   "in_progress": [
///     {
///       "media_id": "movie:550e8400-e29b-41d4-a716-446655440000",
///       "position": 3600.0,
///       "duration": 7200.0,
///       "last_watched": 1704067200
///     }
///   ],
///   "completed": ["movie:123e4567-e89b-12d3-a456-426614174000"]
/// }
/// ```
///
/// # Notes
///
/// - In-progress items are sorted by last_watched (most recent first)
/// - Completed items are returned as a set for efficient lookup
pub async fn get_watch_state_handler(
    State(state): State<AppState>,
    Extension(_user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
) -> Result<Json<ApiResponse<UserWatchState>>, (StatusCode, String)> {
    let watch_state = state
        .unit_of_work()
        .watch_status
        .get_user_watch_state_authorized(&corpus)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to get watch state: {}", e),
            )
        })?;

    Ok(Json(ApiResponse::success(watch_state)))
}

/// Get continue watching list for the current user
pub async fn get_continue_watching_handler(
    State(state): State<AppState>,
    Extension(_user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Query(params): Query<ContinueWatchingQuery>,
) -> Result<Json<ApiResponse<Vec<ContinueWatchingItem>>>, (StatusCode, String)>
{
    let items = state
        .unit_of_work()
        .watch_status
        .get_continue_watching_authorized(&corpus, params.limit.min(100), false)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to get continue watching: {}", e),
            )
        })?;

    Ok(Json(ApiResponse::success(items)))
}

/// Clear watch progress for a specific media item
pub async fn clear_progress_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(media_id): Path<Uuid>,
) -> Result<StatusCode, (StatusCode, String)> {
    authorize_watch_id(&state, &corpus, media_id).await?;
    let target = resolve_watch_target(&state, media_id, None, None).await?;

    state
        .unit_of_work()
        .watch_status
        .clear_watch_progress(user.id, &target.logical_media_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to clear progress: {}", e),
            )
        })?;
    mark_system_discovery_watch_state_stale(&state, user.id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Explicitly mark a movie as watched.
pub async fn mark_movie_watched_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(media_id): Path<Uuid>,
) -> Result<StatusCode, (StatusCode, String)> {
    authorize_watch_id(&state, &corpus, media_id).await?;
    let target = require_media_type(
        resolve_watch_target(&state, media_id, None, None).await?,
        VideoMediaType::Movie,
        "movie watched",
    )?;

    state
        .unit_of_work()
        .watch_status
        .mark_media_watched(
            user.id,
            target.logical_media_id,
            target.media_type,
            target.last_media_uuid,
        )
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to mark movie as watched: {}", e),
            )
        })?;
    mark_system_discovery_watch_state_stale(&state, user.id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Explicitly mark a movie as unwatched.
pub async fn mark_movie_unwatched_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(media_id): Path<Uuid>,
) -> Result<StatusCode, (StatusCode, String)> {
    authorize_watch_id(&state, &corpus, media_id).await?;
    let target = require_media_type(
        resolve_watch_target(&state, media_id, None, None).await?,
        VideoMediaType::Movie,
        "movie unwatched",
    )?;

    state
        .unit_of_work()
        .watch_status
        .mark_media_unwatched(
            user.id,
            target.logical_media_id,
            target.media_type,
        )
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to mark movie as unwatched: {}", e),
            )
        })?;
    mark_system_discovery_watch_state_stale(&state, user.id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Explicitly mark an episode as watched.
pub async fn mark_episode_watched_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(media_id): Path<Uuid>,
) -> Result<StatusCode, (StatusCode, String)> {
    authorize_watch_id(&state, &corpus, media_id).await?;
    let target = require_media_type(
        resolve_watch_target(&state, media_id, None, None).await?,
        VideoMediaType::Episode,
        "episode watched",
    )?;
    let _episode_key =
        resolve_episode_key_for_logical_media(&state, target.logical_media_id)
            .await?;

    state
        .unit_of_work()
        .watch_status
        .mark_media_watched(
            user.id,
            target.logical_media_id,
            target.media_type,
            target.last_media_uuid,
        )
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to mark episode as watched: {}", e),
            )
        })?;
    mark_system_discovery_watch_state_stale(&state, user.id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Explicitly mark an episode as unwatched.
pub async fn mark_episode_unwatched_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(media_id): Path<Uuid>,
) -> Result<StatusCode, (StatusCode, String)> {
    authorize_watch_id(&state, &corpus, media_id).await?;
    let target = require_media_type(
        resolve_watch_target(&state, media_id, None, None).await?,
        VideoMediaType::Episode,
        "episode unwatched",
    )?;
    let _episode_key =
        resolve_episode_key_for_logical_media(&state, target.logical_media_id)
            .await?;

    state
        .unit_of_work()
        .watch_status
        .mark_media_unwatched(
            user.id,
            target.logical_media_id,
            target.media_type,
        )
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to mark episode as unwatched: {}", e),
            )
        })?;
    mark_system_discovery_watch_state_stale(&state, user.id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Legacy entry points use the same atomic set resolver as identified bulk marks.
pub async fn mark_series_watched_handler(
    State(state): State<AppState>,
    Extension(_user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(tmdb_series_id): Path<u64>,
) -> Result<StatusCode, crate::handlers::channels::ChannelTransportError> {
    legacy_series_mark(&state, &corpus, tmdb_series_id, true).await
}
pub async fn mark_series_unwatched_handler(
    State(state): State<AppState>,
    Extension(_user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(tmdb_series_id): Path<u64>,
) -> Result<StatusCode, crate::handlers::channels::ChannelTransportError> {
    legacy_series_mark(&state, &corpus, tmdb_series_id, false).await
}
async fn legacy_series_mark(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    tmdb: u64,
    watched: bool,
) -> Result<StatusCode, crate::handlers::channels::ChannelTransportError> {
    use ferrex_core::{domain::watch::*, error::MediaError};
    let libraries =
        corpus.library_ids().iter().map(|l| l.0).collect::<Vec<_>>();
    let provider_id = i64::try_from(tmdb)
        .map_err(|_| MediaError::InvalidMedia("watch_invalid_series".into()))?;
    let id=sqlx::query_scalar!("SELECT id FROM series WHERE tmdb_id=$1 AND library_id=ANY($2) ORDER BY id LIMIT 1",provider_id,&libraries)
        .fetch_optional(state.postgres().pool()).await.map_err(MediaError::from)?
        .ok_or_else(||MediaError::NotFound("watch_bulk_target_unavailable".into()))?;
    state
        .postgres()
        .apply_bulk_watch_authorized(
            corpus,
            &BulkWatchRequest {
                version: BULK_WATCH_VERSION,
                command_id: Uuid::now_v7(),
                watched,
                scope: BulkWatchScope::Series { id },
                expected_resolved: None,
            },
        )
        .await?;
    stale_after_identified_commit(state, corpus.account_id()).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Get progress for a specific media item
pub async fn get_media_progress_handler(
    State(state): State<AppState>,
    Extension(_user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(media_id): Path<Uuid>,
) -> Result<Json<ApiResponse<Option<ProgressResponse>>>, (StatusCode, String)> {
    authorize_watch_id(&state, &corpus, media_id).await?;
    let target = resolve_watch_target(&state, media_id, None, None).await?;
    let logical_media_id = target.logical_media_id;

    let watch_state = state
        .unit_of_work()
        .watch_status
        .get_user_watch_state_authorized(&corpus)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to get watch state: {}", e),
            )
        })?;

    let is_completed = watch_state.completed.contains(&logical_media_id);

    let progress = watch_state.in_progress.get(&logical_media_id).map(|item| {
        ProgressResponse {
            media_id: logical_media_id,
            position: item.position,
            duration: item.duration,
            percentage: (item.position / item.duration) * 100.0,
            is_completed,
        }
    });

    // If not in progress but is completed, return full progress
    let progress = progress.or({
        if is_completed {
            Some(ProgressResponse {
                media_id: logical_media_id,
                position: 0.0,
                duration: 0.0,
                percentage: 100.0,
                is_completed: true,
            })
        } else {
            None
        }
    });

    Ok(Json(ApiResponse::success(progress)))
}

/// Mark a media item as completed
pub async fn mark_completed_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(media_id): Path<Uuid>,
) -> Result<StatusCode, (StatusCode, String)> {
    authorize_watch_id(&state, &corpus, media_id).await?;
    let target = resolve_watch_target(&state, media_id, None, None).await?;

    state
        .unit_of_work()
        .watch_status
        .mark_media_watched(
            user.id,
            target.logical_media_id,
            target.media_type,
            target.last_media_uuid,
        )
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to mark as completed: {}", e),
            )
        })?;
    mark_system_discovery_watch_state_stale(&state, user.id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Check if a media item is completed
pub async fn is_completed_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(media_id): Path<Uuid>,
) -> Result<Json<bool>, (StatusCode, String)> {
    authorize_watch_id(&state, &corpus, media_id).await?;
    let target = resolve_watch_target(&state, media_id, None, None).await?;

    let is_completed = state
        .unit_of_work()
        .watch_status
        .is_media_completed(user.id, &target.logical_media_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to check completion status: {}", e),
            )
        })?;

    Ok(Json(is_completed))
}

/// Get series watch state (identity-based aggregation)
pub async fn get_series_watch_state_handler(
    State(state): State<AppState>,
    Extension(_user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(tmdb_series_id): Path<u64>,
) -> Result<Json<ApiResponse<SeriesWatchStatus>>, (StatusCode, String)> {
    let status = state
        .unit_of_work()
        .watch_status
        .get_series_watch_status_authorized(&corpus, tmdb_series_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to get series watch state: {}", e),
            )
        })?;
    Ok(Json(ApiResponse::success(status)))
}

/// Get season watch state (identity-based aggregation)
pub async fn get_season_watch_state_handler(
    State(state): State<AppState>,
    Extension(_user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path((tmdb_series_id, season_number)): Path<(u64, u16)>,
) -> Result<Json<ApiResponse<SeasonWatchStatus>>, (StatusCode, String)> {
    let status = state
        .unit_of_work()
        .watch_status
        .get_series_watch_status_authorized(&corpus, tmdb_series_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to get season watch state: {}", e),
            )
        })?;
    let season = status
        .seasons
        .get(&season_number)
        .cloned()
        .ok_or((StatusCode::NOT_FOUND, "Season not found".to_string()))?;
    Ok(Json(ApiResponse::success(season)))
}

/// Get next episode for a series (identity-based)
pub async fn get_series_next_episode_handler(
    State(state): State<AppState>,
    Extension(_user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(tmdb_series_id): Path<u64>,
) -> Result<Json<ApiResponse<Option<NextEpisode>>>, (StatusCode, String)> {
    let next = state
        .unit_of_work()
        .watch_status
        .get_series_watch_status_authorized(&corpus, tmdb_series_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to get next episode: {}", e),
            )
        })?;
    Ok(Json(ApiResponse::success(next.next_episode)))
}

async fn authorize_watch_id(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    media_id: Uuid,
) -> Result<(), (StatusCode, String)> {
    if !state
        .unit_of_work()
        .content_access
        .ensure_file_access(corpus, media_id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Content access unavailable".to_string(),
            )
        })?
    {
        return Err((StatusCode::NOT_FOUND, "Media not found".to_string()));
    }
    Ok(())
}

/// Global badges/counts are never decoded into ordinary completed/progress.
pub async fn watch_global_query_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<ferrex_core::domain::watch::GlobalWatchQuery>,
) -> Result<
    Json<ApiResponse<ferrex_core::domain::watch::GlobalWatchResponse>>,
    crate::handlers::channels::ChannelTransportError,
> {
    Ok(Json(ApiResponse::success(
        state
            .postgres()
            .query_global_watch_authorized(&corpus, &request)
            .await?,
    )))
}
pub async fn watch_command_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<ferrex_core::domain::watch::WatchCommandRequest>,
) -> Result<
    Json<ApiResponse<ferrex_core::domain::watch::WatchCommandResponse>>,
    crate::handlers::channels::ChannelTransportError,
> {
    let response = state
        .postgres()
        .apply_watch_command_authorized(&corpus, &request)
        .await?;
    stale_after_identified_commit(&state, corpus.account_id()).await;
    Ok(Json(ApiResponse::success(response)))
}
/// A failed cache invalidation cannot change an already committed command into
/// a rejected write. The watch sequence also invalidates indexed readers.
async fn stale_after_identified_commit(state: &AppState, owner: Uuid) {
    if let Err((_, detail)) =
        mark_system_discovery_watch_state_stale(state, owner).await
    {
        tracing::error!(%owner,%detail,"Committed watch command: shelf invalidation failed");
    }
}
pub async fn bulk_watch_preview_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<ferrex_core::domain::watch::BulkWatchPreviewRequest>,
) -> Result<
    Json<ApiResponse<ferrex_core::domain::watch::BulkWatchResponse>>,
    crate::handlers::channels::ChannelTransportError,
> {
    Ok(Json(ApiResponse::success(
        state
            .postgres()
            .preview_bulk_watch_authorized(&corpus, &request)
            .await?,
    )))
}
pub async fn bulk_watch_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<ferrex_core::domain::watch::BulkWatchRequest>,
) -> Result<
    Json<ApiResponse<ferrex_core::domain::watch::BulkWatchResponse>>,
    crate::handlers::channels::ChannelTransportError,
> {
    let response = state
        .postgres()
        .apply_bulk_watch_authorized(&corpus, &request)
        .await?;
    stale_after_identified_commit(&state, corpus.account_id()).await;
    Ok(Json(ApiResponse::success(response)))
}

pub async fn ordinary_viewing_begin_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(device_session_id): Extension<Option<Uuid>>,
    Json(request): Json<
        ferrex_core::domain::watch::BeginOrdinaryViewingRequest,
    >,
) -> Result<
    Json<ApiResponse<ferrex_core::domain::watch::OrdinaryViewingBinding>>,
    crate::handlers::channels::ChannelTransportError,
> {
    let device = crate::handlers::channels::authenticated_client_device(
        &state,
        &user,
        device_session_id,
    )
    .await?;
    Ok(Json(ApiResponse::success(
        state
            .postgres()
            .begin_ordinary_viewing_authorized(&corpus, device, &request)
            .await?,
    )))
}
pub async fn ordinary_viewing_observation_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(device_session_id): Extension<Option<Uuid>>,
    Path(viewing): Path<Uuid>,
    Json(request): Json<
        ferrex_core::domain::watch::OrdinaryViewingObservationRequest,
    >,
) -> Result<
    Json<ApiResponse<ferrex_core::domain::watch::OrdinaryViewingReceipt>>,
    crate::handlers::channels::ChannelTransportError,
> {
    let device = crate::handlers::channels::authenticated_client_device(
        &state,
        &user,
        device_session_id,
    )
    .await?;
    Ok(Json(ApiResponse::success(
        state
            .postgres()
            .observe_ordinary_viewing_authorized(
                &corpus, device, viewing, &request,
            )
            .await?,
    )))
}
