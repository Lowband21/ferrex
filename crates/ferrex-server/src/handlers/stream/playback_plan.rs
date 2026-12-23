//! Experimental planning is opt-in and uses the same corpus authorization as tickets.
use crate::infra::{
    app_state::AppState,
    transcoding::{
        probe::{self, Description, Selection},
        renditions::negotiate,
    },
};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use ferrex_core::{api::ApiResponse, domain::content_access::AuthorizedCorpus};
use ferrex_model::playback_plan::{
    Capabilities, Plan, PlaybackEngine, Refusal,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct Request {
    pub capabilities: Capabilities,
    /// The local engine must apply the returned original-source track indexes.
    /// Omitted by existing clients, preserving their primary-only negotiation.
    #[serde(default)]
    pub local_capabilities: Option<Capabilities>,
    #[serde(default)]
    pub tracks: Selection,
}
#[derive(Debug, Serialize)]
pub struct Response {
    pub version: u32,
    pub source: Description,
    pub engine: Option<PlaybackEngine>,
    pub plan: Result<Plan, Refusal>,
}

pub async fn plan(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(media): Path<Uuid>,
    Json(request): Json<Request>,
) -> Result<Json<ApiResponse<Response>>, (StatusCode, &'static str)> {
    let config = state
        .transcoding_config
        .as_ref()
        .ok_or((StatusCode::NOT_FOUND, "Transcoding is disabled"))?;
    let access = &state.unit_of_work().content_access;
    if !access
        .ensure_file_access(&corpus, media)
        .await
        .map_err(|_| {
            (StatusCode::INTERNAL_SERVER_ERROR, "Access lookup failed")
        })?
    {
        return Err((StatusCode::NOT_FOUND, "Media not found"));
    }
    let file = state
        .unit_of_work()
        .media_files_read
        .get_playback_source_by_id(&media)
        .await
        .map_err(|_| {
            (StatusCode::INTERNAL_SERVER_ERROR, "Source lookup failed")
        })?
        .ok_or((StatusCode::NOT_FOUND, "Media not found"))?;
    if !file.is_available {
        return Err((StatusCode::GONE, "Media is unavailable"));
    }
    let source = probe::inspect(&config.ffprobe, &file.path, &request.tracks)
        .await
        .map_err(|error| {
            tracing::warn!(%media, %error,"playback source probe failed");
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                "Source metadata or selected tracks could not be validated",
            )
        })?;
    let mut capabilities = request.capabilities;
    // Explicit track choices must be realized by the server, not lost when the
    // client opens the original multi-track file.
    if request.tracks.video.is_some()
        || request.tracks.audio.is_some()
        || request.tracks.audio_disabled
        || request.tracks.subtitle.is_some()
        || request.tracks.subtitle_disabled
    {
        capabilities.containers.clear();
    }
    let mut plan = negotiate(&source, &capabilities, &[]);
    if plan == Err(Refusal::NoVideoEncoder) {
        let encoders = state.transcoding_sessions.capabilities(config).await;
        plan = negotiate(&source, &capabilities, encoders);
    }
    // Explicit selections are applied locally against returned source indexes;
    // original subtitle styling and HDR metadata stay in the original object.
    let choice = ferrex_model::playback_plan::with_local_fallback(
        &source.selected,
        plan,
        request.local_capabilities.as_ref(),
        true,
    );
    let engine = choice.as_ref().ok().map(|(engine, _)| *engine);
    let plan = choice.map(|(_, plan)| plan);
    Ok(Json(ApiResponse::success(Response {
        version: 1,
        source,
        engine,
        plan,
    })))
}

#[derive(Debug, Serialize)]
pub struct Started {
    pub version: u32,
    pub session_id: Option<Uuid>,
    pub engine: PlaybackEngine,
    pub plan: Plan,
    pub source: Description,
}

pub async fn start_session(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(user): Extension<ferrex_core::domain::users::user::User>,
    Path(media): Path<Uuid>,
    Json(request): Json<Request>,
) -> Result<Json<ApiResponse<Started>>, (StatusCode, &'static str)> {
    let capabilities = request.capabilities.clone();
    let result = plan(
        State(state.clone()),
        Extension(corpus),
        Path(media),
        Json(request),
    )
    .await?
    .0
    .data
    .ok_or((StatusCode::INTERNAL_SERVER_ERROR, "Missing plan"))?;
    let plan = result.plan.map_err(|_| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            "Requested conversion is not supported",
        )
    })?;
    let session_id = if plan.direct {
        None
    } else {
        let file = state
            .unit_of_work()
            .media_files_read
            .get_playback_source_by_id(&media)
            .await
            .map_err(|_| {
                (StatusCode::INTERNAL_SERVER_ERROR, "Source lookup failed")
            })?
            .ok_or((StatusCode::NOT_FOUND, "Media not found"))?;
        let config = state
            .transcoding_config
            .as_ref()
            .ok_or((StatusCode::NOT_FOUND, "Transcoding is disabled"))?;
        let session = state
            .transcoding_sessions
            .create(
                config,
                crate::infra::transcoding::session::NewSession {
                    capabilities,
                    source: file.path,
                    media,
                    owner: user.id,
                    plan: plan.clone(),
                    description: result.source.clone(),
                },
                state.context().shutdown_token(),
            )
            .await
            .map_err(|error| {
                tracing::warn!(%media,%error,"transcode start refused");
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Transcode capacity or worker unavailable",
                )
            })?;
        Some(session.id)
    };
    Ok(Json(ApiResponse::success(Started {
        version: 1,
        session_id,
        engine: result.engine.unwrap_or(PlaybackEngine::Primary),
        plan,
        source: result.source,
    })))
}

pub async fn cancel_session(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(user): Extension<ferrex_core::domain::users::user::User>,
    Path((media, session)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, (StatusCode, &'static str)> {
    if state.transcoding_config.is_none() {
        return Err((StatusCode::NOT_FOUND, "Transcoding is disabled"));
    }
    if !state
        .unit_of_work()
        .content_access
        .ensure_file_access(&corpus, media)
        .await
        .map_err(|_| {
            (StatusCode::INTERNAL_SERVER_ERROR, "Access lookup failed")
        })?
    {
        return Err((StatusCode::NOT_FOUND, "Media not found"));
    }
    state
        .transcoding_sessions
        .cancel(session, media, user.id)
        .await
        .map_err(|_| (StatusCode::NOT_FOUND, "Session not found"))?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn asset(
    state: &AppState,
    media: Uuid,
    owner: Uuid,
    session: Uuid,
    name: &str,
    range: Option<&str>,
) -> Result<axum::response::Response, (StatusCode, &'static str)> {
    use crate::infra::transcoding::session::valid_asset;
    if state.transcoding_config.is_none() || !valid_asset(name) {
        return Err((StatusCode::NOT_FOUND, "Asset not found"));
    }
    let session = state
        .transcoding_sessions
        .get(session, media, owner)
        .await
        .map_err(|_| (StatusCode::NOT_FOUND, "Session not found"))?;
    let (bytes, content_type) = if name.ends_with(".m3u8") {
        let text = session
            .measured_playlist(name, |asset| {
                // Query-relative references preserve configured URL prefixes and the
                // local direct-QUIC bridge's authority. Playback credentials remain
                // in bearer headers or scoped native cookies, never in a playlist or log.
                format!("?transcode_session={}&asset={asset}", session.id)
            })
            .await
            .map_err(|_| {
                (StatusCode::BAD_GATEWAY, "Playlist metadata unavailable")
            })?;
        (text.into_bytes(), "application/vnd.apple.mpegurl")
    } else {
        let bytes = session.asset(name).await.map_err(|error| {
            tracing::warn!(%media, %error, "transcode segment failed");
            (StatusCode::BAD_GATEWAY, "Transcode segment failed")
        })?;
        (bytes, "video/mp4")
    };
    Ok(super::stream_handlers::asset_bytes_response(
        bytes.into(),
        content_type,
        range,
    ))
}
