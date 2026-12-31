//! Asking how to play a film, and delivering what the server made of it.

use super::stream_handlers::{
    PlaybackHttpError, asset_bytes_response, ensure_playback_source_available,
    load_playback_source, playback_defaults,
};
use crate::infra::{
    app_state::AppState,
    middleware::PLAYLIST_TYPE,
    origins::{GetError, is_remote},
    playback::{
        service::{AssetError, OpenError, Viewing},
        sources::{Choosing, Step},
    },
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
    database::repositories::{
        playbacks::Viewer,
        title_sources::{self, Watched},
    },
    domain::{
        content_access::AuthorizedCorpus,
        users::{
            rbac::{UserPermissions, permissions::MEDIA_STREAM},
            user::User,
        },
    },
    error::MediaError,
};
use ferrex_model::playback::{
    device::SubtitleFormat,
    facts::MediaFacts,
    plan::{Playback, PlaybackRequest, Reason, SubtitleChoice, TitleSource},
};
use ferrex_sources::SourceError;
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
#[derive(Debug, Default, Serialize)]
struct Refusal {
    reasons: Vec<Reason>,
    /// Another file that can play it, if the viewer picks that.
    #[serde(skip_serializing_if = "Option::is_none")]
    offer: Option<Uuid>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sources: Vec<TitleSource>,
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

/// Whether something else could play the title of a file that is not where it
/// was.
pub(super) async fn has_others(
    state: &AppState,
    user: Uuid,
    file: Uuid,
) -> Result<bool, PlaybackHttpError> {
    let pool = state.postgres().pool().clone();
    let title = title_sources::of_file(&pool, file, user).await;
    let title = title.map_err(|error| {
        tracing::error!(%file, %error, "the sources of a title are unknown");
        PlaybackHttpError::internal()
    })?;
    Ok(title
        .is_some_and(|title| title.sources.iter().any(|one| one.file != file)))
}

/// Whether another file plays for this viewer than the one that their app
/// asks for. What is known about the times in one says nothing about another.
async fn stands_in(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    device: Option<Uuid>,
    file: Uuid,
) -> Result<bool, PlaybackHttpError> {
    let plays = state.playbacks().plays(Viewer {
        user_id: corpus.account_id(),
        device_session_id: device,
        media_file_id: file,
    });
    let plays = plays.await.map_err(|error| {
        tracing::error!(%file, %error, "nobody knows which file plays");
        PlaybackHttpError::internal()
    })?;
    Ok(plays != file)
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
    if stands_in(&state, &corpus, device, file).await? {
        return Ok(StatusCode::NO_CONTENT.into_response());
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
    let viewer = Viewer {
        user_id: user.id,
        device_session_id: device,
        media_file_id: media,
    };
    let before = state.playbacks().plays(viewer).await.map_err(|error| {
        tracing::error!(%media, %error, "nobody knows which file plays");
        PlaybackHttpError::internal()
    })?;
    let opening = Opening {
        state: &state,
        user: &user,
        device,
        media,
        before: if request.replaces.is_some() {
            before
        } else {
            media
        },
        request: &request,
    };
    let mut choosing = opening.choosing().await.map_err(|error| {
        tracing::error!(%media, %error, "the sources of a title are unknown");
        PlaybackHttpError::internal()
    })?;
    // What went wrong with the file that the viewer expects says more than
    // what went wrong with those after it.
    let mut first_trouble: Option<Refused> = None;
    loop {
        let rests = |origin| state.origins().rests(origin);
        let step = match &choosing {
            Some(one) if one.is_choice() => one.next(rests),
            one => Step::Play(one.as_ref().map_or(media, Choosing::only)),
        };
        let file = match step {
            Step::Play(file) => file,
            Step::LookInto(file) => {
                let found = opening.look_into(file).await;
                if let Some(choosing) = &mut choosing {
                    match &found {
                        Err(Refused::Source(_, error)) => {
                            choosing.failed(file, Some(error));
                        }
                        Err(Refused::Missing(_)) => choosing.failed(file, None),
                        _ => {}
                    }
                    choosing.found(file, found.as_ref().ok());
                }
                continue;
            }
            Step::Offer { file, why } => {
                let sources = choosing.map(|one| one.list(None));
                return Ok(offer(why, file, sources.unwrap_or_default()));
            }
            Step::Nothing(_) => {
                let gone = PlaybackHttpError::media_unavailable;
                return Ok(first_trouble.map_or_else(
                    || gone().into_response(),
                    IntoResponse::into_response,
                ));
            }
        };
        let starts_at = choosing.as_ref().and_then(|one| one.starts_at(file));
        // An app in the middle of a file knows better where it is. And whoever
        // starts over means it, whichever cut that is.
        let goes_on = match request.replaces {
            Some(_) => file == opening.before,
            None => request.position.is_some_and(|at| at < 1.0),
        };
        let starts_at = starts_at.filter(|_| !goes_on);
        let refused = match opening.play(file, starts_at).await {
            Ok(mut playback) => {
                if let Some(choosing) = &mut choosing {
                    // Only now is it known for sure which cut it is.
                    choosing.found(file, playback.source.as_ref());
                    playback.sources = choosing.list(Some(file));
                    let stands_in = choosing.stands_in(file);
                    playback.note = playback.note.or(stands_in);
                    let starts_at = choosing.starts_at(file);
                    playback.starts_at = starts_at.filter(|_| !goes_on);
                    opening.remember(choosing, file).await;
                }
                return Ok(Json(ApiResponse::success(playback)).into_response());
            }
            Err(refused) => refused,
        };
        let is_choice = choosing.as_ref().is_some_and(Choosing::is_choice);
        let why = match &refused {
            Refused::Source(_, error) => Some(error),
            Refused::Missing(_) => None,
            Refused::Final(_) => return Ok(refused.into_response()),
        };
        match &mut choosing {
            Some(choosing) if is_choice => choosing.failed(file, why),
            _ => return Ok(refused.into_response()),
        }
        first_trouble.get_or_insert(refused);
    }
}

/// An app that asks for a film.
struct Opening<'a> {
    state: &'a AppState,
    user: &'a User,
    device: Option<Uuid>,
    media: Uuid,
    /// The file that the app has in mind when it speaks of tracks.
    before: Uuid,
    request: &'a PlaybackRequest,
}

/// Why a file does not play.
enum Refused {
    /// Its origin does not send it.
    Source(Response, SourceError),
    /// It is not where it was on this server.
    Missing(PlaybackHttpError),
    /// Another file would not change that.
    Final(Response),
}

impl From<PlaybackHttpError> for Refused {
    fn from(error: PlaybackHttpError) -> Self {
        Self::Final(error.into_response())
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        match self {
            Self::Source(answer, _) | Self::Final(answer) => answer,
            Self::Missing(error) => error.into_response(),
        }
    }
}

impl Opening<'_> {
    /// Everything that can play the title. `None` for a file without one.
    async fn choosing(&self) -> Result<Option<Choosing>, MediaError> {
        let pool = &self.state.postgres().pool().clone();
        let title =
            title_sources::of_file(pool, self.media, self.user.id).await?;
        let Some(title) = title else {
            return Ok(None);
        };
        if self.request.together {
            return Ok(Some(Choosing::together(title, self.media)));
        }
        let watched = match title.sources.len() {
            0 | 1 => Watched::default(),
            _ => title_sources::watched(pool, self.user.id, title.id).await?,
        };
        let playing = self.request.replaces.map(|_| self.before);
        let picked = self.request.pick;
        let asked = self.media;
        Ok(Some(Choosing::new(title, watched, asked, picked, playing)))
    }

    /// What the viewer picked just now counts from now on.
    async fn remember(&self, choosing: &Choosing, plays: Uuid) {
        let is_pick = self.request.pick == Some(plays);
        if !is_pick || self.request.together || !choosing.is_choice() {
            return;
        }
        let pool = self.state.postgres().pool().clone();
        let title = choosing.title();
        let kept = title_sources::pick(&pool, self.user.id, title, plays);
        if let Err(error) = kept.await {
            tracing::warn!(%title, %error, "a choice was not remembered");
        }
    }

    async fn viewing(&self, plays: Uuid) -> Result<Viewing, Refused> {
        let source = load_playback_source(self.state, plays).await?;
        ensure_playback_source_available(self.state, &source)
            .await
            .map_err(Refused::Missing)?;
        let from = match is_remote(&source.path) {
            true => Some(super::remote::find(self.state, &source).await?),
            false => None,
        };
        Ok(Viewing {
            user: self.user.id,
            device: self.device,
            media: self.media,
            plays,
            path: source.path,
            from,
            defaults: playback_defaults(self.user, &self.state.settings()),
        })
    }

    async fn look_into(&self, file: Uuid) -> Result<MediaFacts, Refused> {
        let viewing = self.viewing(file).await?;
        let facts = self.state.playbacks().look_into(&viewing).await;
        facts.map_err(|error| {
            tracing::info!(%file, %error, "nobody can look into a source");
            self.refused(&viewing, error)
        })
    }

    /// `starts_at` is where the viewer goes on in this file, if that is not
    /// where the app wants to.
    async fn play(
        &self,
        file: Uuid,
        starts_at: Option<f64>,
    ) -> Result<Playback, Refused> {
        let viewing = self.viewing(file).await?;
        let playbacks = self.state.playbacks();
        let mut request = self.request.clone();
        request.position = starts_at.or(request.position);
        if file != self.before {
            // Tracks are counted in each file on their own, and what failed
            // with one can play with another. Languages still count.
            request.audio = None;
            request.subtitle = None;
            request.failed.clear();
        }
        let opened = playbacks.open(&viewing, &request).await;
        opened.map_err(|error| self.refused(&viewing, error))
    }

    fn refused(&self, viewing: &Viewing, error: OpenError) -> Refused {
        let media = viewing.plays;
        let error = match error {
            OpenError::Unplayable(reasons) => {
                let mut body = ApiResponse::success(Refusal {
                    reasons: reasons.clone(),
                    ..Refusal::default()
                });
                body.status = "error".into();
                body.error = Some(refusal(&reasons));
                let status = StatusCode::UNPROCESSABLE_ENTITY;
                let kind = [("x-media-error", "unplayable")];
                return Refused::Final(
                    (status, kind, Json(body)).into_response(),
                );
            }
            // Every app shows the sentence of an answer like this one.
            OpenError::Stopped => {
                let body = ApiResponse::<()>::error(STOPPED.into());
                let status = StatusCode::UNPROCESSABLE_ENTITY;
                let kind = [("x-media-error", "stopped")];
                return Refused::Final(
                    (status, kind, Json(body)).into_response(),
                );
            }
            OpenError::Source(error) => {
                tracing::info!(%media, %error, "a source does not play a title");
                let Some(from) = &viewing.from else {
                    return PlaybackHttpError::internal().into();
                };
                let answer = super::remote::trouble(&from.origin_name, &error);
                return match error {
                    GetError::Source(error) => Refused::Source(answer, error),
                    GetError::Unknown => {
                        Refused::Source(answer, SourceError::Gone)
                    }
                    GetError::Off
                    | GetError::NoLogin
                    | GetError::NotAllowed => {
                        Refused::Source(answer, SourceError::Ended)
                    }
                    GetError::Store(_) | GetError::Vault(_) => {
                        tracing::error!(%media, %error, "cannot get at a source");
                        PlaybackHttpError::internal().into()
                    }
                };
            }
            OpenError::NoPlayer => PlaybackHttpError::plain(
                StatusCode::BAD_REQUEST,
                "The request names no player.",
            ),
            OpenError::Unavailable(error) => {
                return Refused::Missing(PlaybackHttpError::from_open_error(
                    &error,
                ));
            }
            OpenError::Busy => PlaybackHttpError::typed(
                StatusCode::SERVICE_UNAVAILABLE,
                "busy",
                "The server is looking at too many files right now.",
            ),
            OpenError::Store(error) => {
                tracing::error!(%media, %error, "a playback was not opened");
                PlaybackHttpError::internal()
            }
        };
        error.into()
    }
}

/// Nothing plays unless the viewer agrees to another file. Apps that know no
/// better show the sentence.
fn offer(why: String, file: Uuid, sources: Vec<TitleSource>) -> Response {
    let mut body = ApiResponse::success(Refusal {
        reasons: Vec::new(),
        offer: Some(file),
        sources,
    });
    body.status = "error".into();
    body.error = Some(why);
    let status = StatusCode::UNPROCESSABLE_ENTITY;
    let kind = [("x-media-error", "other-source")];
    (status, kind, Json(body)).into_response()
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

/// A subtitle track of the file `media` as a file: its index, or the name of a
/// file beside the film. The caller has checked that it may be watched.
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
