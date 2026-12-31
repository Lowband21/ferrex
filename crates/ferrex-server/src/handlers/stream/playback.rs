//! Asking how to play a film, and delivering what the server made of it.

use super::stream_handlers::{
    PlaybackHttpError, asset_bytes_response, ensure_playback_source_available,
    load_playback_source, playback_defaults,
};
use crate::infra::{
    app_state::AppState,
    middleware::PLAYLIST_TYPE,
    origins::{GetError, is_remote},
    playback::service::{AssetError, OpenError, Viewing},
};
use axum::{
    Extension, Json,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use ferrex_core::{
    api::types::ApiResponse,
    database::repositories::playbacks::Viewer,
    domain::{
        content_access::AuthorizedCorpus,
        users::{
            rbac::{UserPermissions, permissions::MEDIA_STREAM},
            user::User,
        },
    },
};
use ferrex_model::playback::{
    device::SubtitleFormat,
    plan::{PlaybackRequest, Reason, SubtitleChoice},
};
use ferrex_transcode::{
    answer::refusal,
    engine::{Asset, Piece, TrackError},
};
use futures_util::{StreamExt, stream};
use serde::Serialize;
use std::sync::Arc;
use uuid::Uuid;

pub(super) const STOPPED: &str = "An administrator of this server stopped this \
     film. You can start it again in a minute.";

/// Why a film cannot be played, for apps that want more than the sentence.
#[derive(Debug, Serialize)]
struct Refusal {
    reasons: Vec<Reason>,
}

/// An account can be left to look through the libraries without playing.
pub(super) fn may_play(
    permissions: &UserPermissions,
) -> Result<(), PlaybackHttpError> {
    if permissions.allows(MEDIA_STREAM) {
        return Ok(());
    }
    Err(PlaybackHttpError::typed(
        StatusCode::FORBIDDEN,
        "playback-not-allowed",
        "This account may not play films. An administrator of this server \
         can allow it.",
    ))
}

#[derive(Debug, serde::Deserialize)]
pub struct CueQuery {
    session: Option<Uuid>,
    #[serde(default)]
    scenes: bool,
}

// An administrator can stop an Original load while its database session
// still exists. Use the same device fence as the file delivery route.
fn check_cue_playback(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    device: Option<Uuid>,
    file: Uuid,
) -> Result<(), PlaybackHttpError> {
    if state.playbacks().is_stopped(&Viewer {
        user_id: corpus.account_id(),
        device_session_id: device,
        media_file_id: file,
    }) {
        return Err(PlaybackHttpError::typed(
            StatusCode::FORBIDDEN,
            "stopped",
            STOPPED,
        ));
    }
    Ok(())
}

pub async fn cues(
    State(state): State<AppState>,
    Extension(permissions): Extension<UserPermissions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(device): Extension<Option<Uuid>>,
    Path(file): Path<Uuid>,
    Query(query): Query<CueQuery>,
) -> Result<Response, PlaybackHttpError> {
    use ferrex_core::database::repositories::playback_markers::PlaybackMarkers;
    may_play(&permissions)?;
    ensure_access(&state, &corpus, file).await?;
    if query.session.is_some() {
        check_cue_playback(&state, &corpus, device, file)?;
    }
    let markers = PlaybackMarkers::new(state.postgres().pool().clone());
    let answer = markers
        .cues(&corpus, file, query.session, device, query.scenes)
        .await
        .map_err(|_| PlaybackHttpError::internal())?;
    let mut response = match answer {
        Some(value) => Json(ApiResponse::success(value)).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

/// Only a viewer of this actual playback can flag an offered interval.
/// Nothing here changes watch state or shares it with the reviewer.
pub async fn report_cue(
    State(state): State<AppState>,
    Extension(permissions): Extension<UserPermissions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(device): Extension<Option<Uuid>>,
    Path(file): Path<Uuid>,
    Json(report): Json<ferrex_model::playback::cues::CueReport>,
) -> Result<StatusCode, PlaybackHttpError> {
    use ferrex_core::database::repositories::playback_markers::PlaybackMarkers;
    may_play(&permissions)?;
    if !state.playbacks().allow_cue_report(corpus.account_id()) {
        return Err(PlaybackHttpError::typed(
            StatusCode::TOO_MANY_REQUESTS,
            "too-many-timing-reports",
            "Please wait a minute before sending another timing report.",
        ));
    }
    ensure_access(&state, &corpus, file).await?;
    check_cue_playback(&state, &corpus, device, file)?;
    let markers = PlaybackMarkers::new(state.postgres().pool().clone());
    if !markers
        .report(&corpus, file, device, report)
        .await
        .map_err(|_| PlaybackHttpError::internal())?
    {
        return Err(PlaybackHttpError::typed(
            StatusCode::CONFLICT,
            "timing-changed",
            "This jump is no longer available for review.",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn open(
    State(state): State<AppState>,
    Extension(permissions): Extension<UserPermissions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(user): Extension<User>,
    Extension(device): Extension<Option<Uuid>>,
    Path(media): Path<Uuid>,
    Json(request): Json<PlaybackRequest>,
) -> Result<Response, PlaybackHttpError> {
    may_play(&permissions)?;
    ensure_access(&state, &corpus, media).await?;
    let source = load_playback_source(&state, media).await?;
    ensure_playback_source_available(&state, &source).await?;
    let from = match is_remote(&source.path) {
        true => Some(super::remote::find(&state, &source).await?),
        false => None,
    };
    let name = from.as_ref().map(|file| file.origin_name.clone());
    let viewing = Viewing {
        user: user.id,
        device,
        media,
        path: source.path,
        from,
        defaults: playback_defaults(&user, &state.settings()),
    };
    match state.playbacks().open(viewing, request).await {
        Ok(playback) => {
            Ok(Json(ApiResponse::success(playback)).into_response())
        }
        Err(OpenError::Unplayable(reasons)) => {
            let mut body = ApiResponse::success(Refusal {
                reasons: reasons.clone(),
            });
            body.status = "error".into();
            body.error = Some(refusal(&reasons));
            Ok((
                StatusCode::UNPROCESSABLE_ENTITY,
                [("x-media-error", "unplayable")],
                Json(body),
            )
                .into_response())
        }
        // Every app shows the sentence of an answer like this one.
        Err(OpenError::Stopped) => Ok((
            StatusCode::UNPROCESSABLE_ENTITY,
            [("x-media-error", "stopped")],
            Json(ApiResponse::<()>::error(STOPPED.into())),
        )
            .into_response()),
        Err(OpenError::Source(GetError::Store(error))) => {
            tracing::error!(%media, %error, "cannot find out who has a title");
            Err(PlaybackHttpError::internal())
        }
        Err(OpenError::Source(GetError::Vault(error))) => {
            tracing::error!(%media, %error, "cannot get at a source");
            Err(PlaybackHttpError::internal())
        }
        Err(OpenError::Source(error)) => {
            tracing::info!(%media, %error, "a source cannot play a title");
            Ok(super::remote::trouble(&name.unwrap_or_default(), &error))
        }
        Err(OpenError::NoPlayer) => Err(PlaybackHttpError::plain(
            StatusCode::BAD_REQUEST,
            "The request names no player.",
        )),
        Err(OpenError::Unavailable(error)) => {
            Err(PlaybackHttpError::from_open_error(&error))
        }
        Err(OpenError::Busy) => Err(PlaybackHttpError::typed(
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
            "The server is looking at too many files right now.",
        )),
        Err(OpenError::Store(error)) => {
            tracing::error!(%media, %error, "a playback was not opened");
            Err(PlaybackHttpError::internal())
        }
    }
}

pub async fn close(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path((_, playback)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, PlaybackHttpError> {
    match state.playbacks().close(user.id, playback).await {
        Ok(_) => Ok(StatusCode::NO_CONTENT),
        Err(error) => {
            tracing::error!(%playback, %error, "a playback was not closed");
            Err(PlaybackHttpError::internal())
        }
    }
}

async fn ensure_access(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    media: Uuid,
) -> Result<(), PlaybackHttpError> {
    let access = &state.unit_of_work().content_access;
    match access.ensure_file_access(corpus, media).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(PlaybackHttpError::media_not_found()),
        Err(_) => Err(PlaybackHttpError::internal()),
    }
}

/// A part of a converted stream. The caller has checked that `user` may watch
/// `media`.
pub(super) async fn asset(
    state: &AppState,
    user: Uuid,
    media: Uuid,
    playback: Uuid,
    name: &str,
    range: Option<&str>,
) -> Result<Response, PlaybackHttpError> {
    let found = state.playbacks().asset(user, media, playback, name).await;
    let asset = found.map_err(|error| match error {
        AssetError::Ended => PlaybackHttpError::typed(
            StatusCode::GONE,
            "playback-ended",
            "This playback has ended.",
        ),
        AssetError::NotFound => PlaybackHttpError::plain(
            StatusCode::NOT_FOUND,
            "There is no such part.",
        ),
        AssetError::Failed(error) => failed(playback, &error),
        AssetError::Store(error) => {
            tracing::error!(%playback, %error, "a stream was not found");
            PlaybackHttpError::internal()
        }
    })?;
    match asset {
        Asset::Playlist(text) => {
            Ok(asset_bytes_response(text.into(), PLAYLIST_TYPE, range))
        }
        Asset::Text(text) => Ok(asset_bytes_response(text, WEBVTT, range)),
        Asset::Head(bytes) => Ok(asset_bytes_response(bytes, TYPE, range)),
        Asset::Piece(piece) => {
            // FFmpeg asks for everything in these words.
            let range = range.filter(|range| *range != "bytes=0-");
            if !piece.has_sent(range.and_then(first_byte).unwrap_or(0)) {
                return Err(PlaybackHttpError::typed(
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    "conversion-changed",
                    "The server has made this part anew.",
                ));
            }
            piece_response(state, piece, range)
                .await
                .map_err(|error| failed(playback, &error))
        }
    }
}

/// A subtitle track of `media` as a file: its index, or the name of a file
/// beside the film. The caller has checked that the film may be watched.
pub(super) async fn subtitles(
    state: &AppState,
    media: Uuid,
    name: String,
    format: SubtitleFormat,
    range: Option<&str>,
) -> Result<Response, PlaybackHttpError> {
    let source = load_playback_source(state, media).await?;
    ensure_playback_source_available(state, &source).await?;
    let choice = match name.parse() {
        Ok(index) => SubtitleChoice::Track(index),
        Err(_) => SubtitleChoice::File(name),
    };
    let playbacks = state.playbacks();
    let text = playbacks
        .subtitles(media, source.path, choice, format)
        .await;
    let text = text.ok_or(PlaybackHttpError::plain(
        StatusCode::NOT_FOUND,
        "There are no such subtitles.",
    ))?;
    let kind = match format {
        SubtitleFormat::Ass => "text/x-ssa; charset=utf-8",
        SubtitleFormat::Srt => "application/x-subrip; charset=utf-8",
        SubtitleFormat::WebVtt | SubtitleFormat::Unknown => WEBVTT,
    };
    Ok(asset_bytes_response(text.into(), kind, range))
}

const WEBVTT: &str = "text/vtt; charset=utf-8";

/// Where the part of something that is asked for starts.
fn first_byte(range: &str) -> Option<usize> {
    range
        .strip_prefix("bytes=")?
        .split_once('-')?
        .0
        .parse()
        .ok()
}

const TYPE: &str = "video/mp4";

/// Sends a piece while it is still being made, unless only a part of it was
/// asked for. An error before the first of it still gets a proper answer.
async fn piece_response(
    state: &AppState,
    piece: Arc<Piece>,
    range: Option<&str>,
) -> Result<Response, TrackError> {
    if range.is_some() {
        let bytes = Bytes::from(piece.whole().await?.concat());
        return Ok(asset_bytes_response(bytes, TYPE, range));
    }
    let mut media = Box::pin(Arc::clone(&piece).read());
    let first = media.next().await.transpose()?;
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, TYPE)
        .header(header::CACHE_CONTROL, "private, no-store")
        .header(header::ACCEPT_RANGES, "bytes");
    if let Some(size) = piece.final_size() {
        response = response.header(header::CONTENT_LENGTH, size);
    }
    let shutdown = state.context().shutdown_token();
    let stopped = shutdown.clone();
    let cut_short = stream::once(async move {
        stopped.is_cancelled().then_some(Err(TrackError::Abandoned))
    });
    let body = stream::iter(first.map(Ok))
        .chain(media)
        .take_until(shutdown.cancelled_owned())
        // A body that merely ended would pass for the whole piece.
        .chain(cut_short.filter_map(std::future::ready));
    Ok(response
        .body(Body::from_stream(body))
        .expect("the headers are valid"))
}

/// The app opens the film again and goes on where it was.
fn failed(playback: Uuid, error: &TrackError) -> PlaybackHttpError {
    tracing::warn!(%playback, %error, "a part of a stream was not delivered");
    PlaybackHttpError::typed(
        StatusCode::SERVICE_UNAVAILABLE,
        "conversion-failed",
        "The server could not convert this part.",
    )
}
