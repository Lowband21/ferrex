//! A story replay is an authenticated, finite detour from ordinary playback.
//! No play ticket, EOF, heartbeat or activity mutation is issued for a replay.

use crate::{
    handlers::users::auth::middleware::{
        ValidatedAuthSessionContext, auth_middleware,
    },
    infra::{
        app_state::AppState,
        author::to_the_end,
        errors::{AppError, AppResult},
        playback::story::{Clock, Preparation, Viewer},
    },
};
use axum::{
    Extension, Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode, header},
    middleware,
    response::Response,
    routing::{get, post, put},
};
use ferrex_core::{
    api::{ApiResponse, routes::v1::story as route, types::story::*},
    application::story::{self, Mode},
    database::repositories::{
        playbacks::Viewer as Playing,
        story::{Cut, Evidence, Played, StoryError, StoryRepository},
    },
    domain::{
        content_access::AuthorizedCorpus,
        users::{
            auth::domain::value_objects::SessionScope,
            rbac::{UserPermissions, permissions::MEDIA_STREAM},
        },
    },
};
use ferrex_settings::catalog::{experimental, subtitles};
use ferrex_transcode::story as compiler;
use sha2::{Digest, Sha256};
use uuid::Uuid;

mod dialogue;
mod edits;
mod familiar;
mod navigation;
mod party;
mod pause;

pub fn routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route(route::SOURCE, get(source))
        .route(
            route::SETTINGS,
            put(settings)
                .layer(middleware::from_fn(to_the_end))
                .get(enrollment),
        )
        .route(route::COVERAGE, post(coverage))
        .route(route::CONTEXT, post(pause::context))
        .route(route::PREVIEW, post(preview))
        .route(route::EXCHANGE, post(navigation::exchange))
        .route(route::PLACES, post(navigation::places))
        .route(route::STILL, post(navigation::still))
        .route(route::ANCHOR, post(navigation::input))
        .route(route::READ_ANCHOR, get(navigation::anchor))
        .route(route::RECOVER, post(navigation::recover))
        .route(route::THREADS, post(threads))
        .route(route::TOGETHER, post(party::together))
        .route(route::REEL, get(reel))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .merge(edits::routes())
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        .route_layer(middleware::from_fn_with_state(state, server_opt_in))
        .layer(middleware::map_response(private))
}

// One switch for the entire surface, including saved edits and previously
// issued reel IDs. Turning it off never changes an account's enrollment.
async fn server_opt_in(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: middleware::Next,
) -> AppResult<Response> {
    if !state.settings().get(&experimental::STORY) {
        return Err(AppError::not_found("Story is unavailable."));
    }
    Ok(next.run(request).await)
}

async fn private(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store"),
    );
    response
}

fn repository(state: &AppState) -> StoryRepository {
    StoryRepository::new(state.postgres().pool().clone())
}

fn error(err: StoryError) -> AppError {
    let status = match err {
        StoryError::Missing => StatusCode::NOT_FOUND,
        StoryError::Changed => StatusCode::CONFLICT,
        StoryError::Invalid => StatusCode::UNPROCESSABLE_ENTITY,
        StoryError::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    AppError::new(status, err.to_string())
}

fn busy() -> AppError {
    AppError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "The story replay is busy. Try again shortly.",
    )
}

fn playback(permissions: &UserPermissions) -> AppResult<()> {
    if !permissions.allows(MEDIA_STREAM) {
        return Err(AppError::forbidden(
            "Playback is unavailable for this account.",
        ));
    }
    Ok(())
}

struct Access {
    corpus: AuthorizedCorpus,
    viewer: Viewer,
    device: Option<Uuid>,
    full: bool,
}

impl axum::extract::FromRequestParts<AppState> for Access {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _: &AppState,
    ) -> AppResult<Self> {
        let missing =
            || AppError::unauthorized("Sign in to use story playback.");
        let extensions = &parts.extensions;
        playback(extensions.get::<UserPermissions>().ok_or_else(missing)?)?;
        let corpus = extensions
            .get::<AuthorizedCorpus>()
            .cloned()
            .ok_or_else(missing)?;
        let session = extensions
            .get::<ValidatedAuthSessionContext>()
            .ok_or_else(missing)?;
        let viewer = Viewer {
            account: corpus.account_id(),
            login: session.session_id,
        };
        let device = *extensions.get::<Option<Uuid>>().ok_or_else(missing)?;
        Ok(Self {
            corpus,
            viewer,
            device,
            full: extensions.get::<SessionScope>() == Some(&SessionScope::Full),
        })
    }
}

fn check_stop(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    device: Option<Uuid>,
    file: Uuid,
) -> AppResult<()> {
    if state.playbacks().is_stopped(&Playing {
        user_id: corpus.account_id(),
        device_session_id: device,
        media_file_id: file,
    }) {
        return Err(AppError::gone("Playback was stopped."));
    }
    Ok(())
}

async fn duration(state: &AppState, cut: &Cut) -> AppResult<u64> {
    let facts = state
        .inspector()
        .facts(cut.file(), cut.path())
        .await
        .map_err(|_| error(StoryError::Missing))?;
    duration_ms(facts.facts.duration).ok_or_else(|| error(StoryError::Missing))
}

fn duration_ms(seconds: Option<f64>) -> Option<u64> {
    seconds
        .filter(|s| s.is_finite() && *s > 0.0 && *s <= 7.0 * 86400.0)
        .map(|s| (s * 1000.0).ceil() as u64)
}

async fn source(
    State(state): State<AppState>,
    Access { corpus, .. }: Access,
    Extension(scope): Extension<SessionScope>,
    Path(file): Path<Uuid>,
) -> AppResult<Json<ApiResponse<StorySource>>> {
    let cut = repository(&state)
        .source(&corpus, file)
        .await
        .map_err(error)?;
    Ok(Json(ApiResponse::success(
        cut.describe(scope == SessionScope::Full),
    )))
}

// An account can check or erase its Story data after losing access to
// streaming or its last movie. Only opting in requires streaming rights.
async fn enrollment(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(_session): Extension<ValidatedAuthSessionContext>,
) -> AppResult<Json<ApiResponse<StorySettings>>> {
    let enabled = repository(&state).enabled(&corpus).await.map_err(error)?;
    Ok(Json(ApiResponse::success(StorySettings { enabled })))
}

async fn settings(
    State(state): State<AppState>,
    Extension(permissions): Extension<UserPermissions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(_session): Extension<ValidatedAuthSessionContext>,
    Json(request): Json<StorySettings>,
) -> AppResult<Json<ApiResponse<StorySettings>>> {
    if request.enabled {
        playback(&permissions)?;
    }
    repository(&state)
        .set_enabled(&corpus, request.enabled)
        .await
        .map_err(error)?;
    if !request.enabled {
        state.playbacks().stories.forget(corpus.account_id());
    }
    Ok(Json(ApiResponse::success(request)))
}

async fn coverage(
    State(state): State<AppState>,
    Access { corpus, device, .. }: Access,
    Extension(scope): Extension<SessionScope>,
    Json(request): Json<StoryCoverage>,
) -> AppResult<Json<ApiResponse<StorySource>>> {
    let store = repository(&state);
    let cut = store
        .source(&corpus, request.file_id)
        .await
        .map_err(error)?;
    cut.require(&request.revision).map_err(error)?;
    check_stop(&state, &corpus, device, cut.file())?;
    let length = duration(&state, &cut).await?;
    store
        .record(&corpus, &cut, &request, length)
        .await
        .map_err(error)?;
    Ok(Json(ApiResponse::success(
        cut.describe(scope == SessionScope::Full),
    )))
}

fn languages(sound: Option<&str>, text: Option<&str>) -> AppResult<()> {
    if [sound, text].into_iter().flatten().any(|s| {
        s.len() > 32
            || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return Err(AppError::bad_request("Invalid story language."));
    }
    Ok(())
}

fn mode(request: &StoryPreview) -> AppResult<Option<Mode<'_>>> {
    let query = request.query.as_deref().unwrap_or_default();
    if query.len() > MAX_QUERY_BYTES
        || request.offset as usize > story::MAX_CUES
        || (request.mode != StoryMode::Thread
            && (!query.is_empty() || request.offset != 0))
    {
        return Err(AppError::bad_request("Invalid story selection."));
    }
    Ok(Some(match request.mode {
        StoryMode::Recent => return Ok(None),
        StoryMode::Callback => Mode::Callback,
        StoryMode::Recap | StoryMode::MovieSoFar => Mode::Recap,
        StoryMode::Thread => Mode::Thread {
            query,
            offset: request.offset as usize,
        },
    }))
}

async fn verify(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    device: Option<Uuid>,
    evidence: &Evidence,
) -> AppResult<()> {
    if evidence
        .dialogue_revision
        .is_some_and(|revision| revision != state.settings_store().revision())
    {
        return Err(error(StoryError::Changed));
    }
    for file in evidence.files() {
        check_stop(state, corpus, device, file)?;
    }
    repository(state)
        .verify(corpus, evidence, state.settings().get(&subtitles::INDEX))
        .await
        .map_err(error)
}

struct RenderInput {
    clips: Vec<compiler::Clip>,
    content: [u8; 32],
}

/// Recheck the planner's output against a single uninterrupted interval
/// before resolving filesystem paths or passing anything to FFmpeg. None
/// means the requested audio couldn't be matched across the entire plan.
async fn clips(
    state: &AppState,
    played: &Played,
    reel: &story::Reel,
    audio_language: Option<&str>,
) -> AppResult<Option<RenderInput>> {
    let mut clips = Vec::with_capacity(reel.clips.len());
    let mut key = Sha256::new();
    let language = audio_language.unwrap_or_default();
    key.update([u8::from(audio_language.is_some())]);
    key.update(language.len().to_be_bytes());
    key.update(language.as_bytes());
    let mut bytes_left = story::MAX_TEXT_BYTES;
    let mut lines_left = story::MAX_CUES;
    for selected in &reel.clips {
        let cut = played
            .evidence
            .cut(selected.file)
            .ok_or_else(|| error(StoryError::Missing))?;
        let span = played
            .spans
            .iter()
            .find(|span| {
                span.file == selected.file
                    && span.start_ms <= selected.start_ms
                    && selected.start_ms < selected.end_ms
                    && selected.end_ms <= span.end_ms
            })
            .ok_or_else(|| error(StoryError::Invalid))?;
        let facts = state
            .inspector()
            .facts(cut.file(), cut.path())
            .await
            .map_err(|_| error(StoryError::Missing))?;
        let mut cues = Vec::new();
        key.update(selected.file.as_bytes());
        key.update(selected.start_ms.to_be_bytes());
        key.update(selected.end_ms.to_be_bytes());
        // Count repeated scenes against the output budget as well. Frame
        // the fields so changes of caption boundaries cannot alias.
        for c in span.cues.iter().filter(|c| {
            c.start_ms >= selected.start_ms && c.end_ms <= selected.end_ms
        }) {
            if lines_left == 0 || c.text.len() > bytes_left {
                continue;
            }
            lines_left -= 1;
            bytes_left -= c.text.len();
            key.update([1]);
            key.update(c.start_ms.to_be_bytes());
            key.update(c.end_ms.to_be_bytes());
            key.update(c.text.len().to_be_bytes());
            key.update(c.text.as_bytes());
            cues.push(compiler::Cue {
                start_ms: c.start_ms,
                end_ms: c.end_ms,
                text: c.text.clone(),
            });
        }
        key.update([0]);
        let mut clip = compiler::Clip::new(
            cut.path().to_owned(),
            cut.stamp(),
            selected.start_ms,
            selected.end_ms,
        )
        .with_captions(cues);
        if let Some(language) = audio_language {
            // Stream numbers are local to each file. Resolve before the
            // cache lookup so a missing dub never starts a partial recap.
            let Some(index) = ferrex_transcode::plan::program_audio_index(
                &facts.facts,
                language,
            ) else {
                return Ok(None);
            };
            key.update(index.to_be_bytes());
            clip = clip.with_audio(index);
        }
        clips.push(clip.with_facts(facts.facts));
    }
    Ok(Some(RenderInput {
        clips,
        content: key.finalize().into(),
    }))
}

async fn playhead(
    state: &AppState,
    auth: &Access,
    request: &StoryPreview,
) -> AppResult<(Played, dialogue::Report)> {
    if (request.include_earlier || request.mode == StoryMode::MovieSoFar)
        && !auth.full
    {
        return Err(AppError::forbidden(
            "Sign in with full access to include unrecorded scenes.",
        ));
    }
    languages(
        request.audio_language.as_deref(),
        request.language.as_deref(),
    )?;
    mode(request)?;
    let store = repository(state);
    check_stop(state, &auth.corpus, auth.device, request.file_id)?;
    let cut = store
        .source(&auth.corpus, request.file_id)
        .await
        .map_err(error)?;
    cut.require(&request.revision).map_err(error)?;
    if request.position_ms > duration(state, &cut).await? {
        return Err(error(StoryError::Invalid));
    }
    let revision = state.settings_store().revision();
    let recent = request.mode == StoryMode::Recent;
    let mut played = if request.mode == StoryMode::MovieSoFar {
        if request.include_earlier || request.position_ms == 0 {
            return Err(error(StoryError::Invalid));
        }
        store
            .movie_so_far(
                &auth.corpus,
                &cut,
                request.position_ms,
                request.language.as_deref(),
                state.settings().get(&subtitles::INDEX),
            )
            .await
            .map_err(error)?
    } else if request.include_earlier {
        if recent || !matches!(cut.episode_numbers(), Some((s,e)) if s>0 && e>0)
        {
            return Err(error(StoryError::Invalid));
        }
        familiar::played(state, auth, &cut, request).await?
    } else if recent {
        store
            .played_current(&auth.corpus, &cut, request.position_ms)
            .await
            .map_err(error)?
    } else {
        store
            .played(
                &auth.corpus,
                &cut,
                request.position_ms,
                request.language.as_deref(),
                state.settings().get(&subtitles::INDEX),
            )
            .await
            .map_err(error)?
    };
    // An immediate repeat must work even without a readable subtitle track.
    let dialogue = if recent {
        dialogue::Report::new(StoryDialogue::Unknown)
    } else {
        dialogue::supply_for(
            state,
            &mut played,
            request.language.as_deref(),
            revision,
            cut.file(),
        )
        .await?
    };
    if request.mode == StoryMode::Recap {
        familiar::prefer_late_scenes(state, &mut played, cut.file()).await;
    }
    Ok((played, dialogue))
}

async fn threads(
    State(state): State<AppState>,
    auth: Access,
    Json(request): Json<StoryPreview>,
) -> AppResult<Json<ApiResponse<StoryThreads>>> {
    if request.mode != StoryMode::Thread
        || request.query.is_some()
        || request.offset != 0
    {
        return Err(AppError::bad_request(
            "Choose a position to explore story threads.",
        ));
    }
    let job = state
        .playbacks()
        .stories
        .begin(auth.viewer)
        .ok_or_else(busy)?;
    let (played, _) = playhead(&state, &auth, &request).await?;
    let phrases = tokio::task::spawn_blocking(move || {
        story::threads(&played.spans, request.file_id, request.position_ms)
    })
    .await
    .map_err(|_| busy())?;
    verify(&state, &auth.corpus, auth.device, &played.evidence).await?;
    if job.stop.is_cancelled() {
        return Err(error(StoryError::Changed));
    }
    Ok(Json(ApiResponse::success(StoryThreads { phrases })))
}

async fn preview(
    State(state): State<AppState>,
    auth: Access,
    Json(request): Json<StoryPreview>,
) -> AppResult<Json<ApiResponse<StoryResult>>> {
    let preparation = state
        .playbacks()
        .stories
        .begin(auth.viewer)
        .ok_or_else(busy)?;
    let (mut played, _) = playhead(&state, &auth, &request).await?;
    let audio_language = request.audio_language.clone();
    let current = request.file_id;
    let linked =
        if request.mode == StoryMode::Callback && !request.include_earlier {
            repository(&state)
                .authored_callback(
                    &auth.corpus,
                    current,
                    request.position_ms,
                    &mut played,
                )
                .await
                .map_err(error)?
        } else {
            None
        };
    let (mut played, plan) = tokio::task::spawn_blocking(move || {
        let plan = match (linked, mode(&request)?) {
            (Some(plan), _) => Ok(plan),
            (None, Some(mode)) => story::personal_preview(
                &played.spans,
                current,
                request.position_ms,
                mode,
            ),
            (None, None) => {
                story::recent(&played.spans, current, request.position_ms)
                    .map_err(|reason| story::Unmatched {
                        reason,
                        suggestions: None,
                    })
            }
        };
        Ok::<_, AppError>((played, plan))
    })
    .await
    .map_err(|_| busy())??;
    let plan = match plan {
        Ok(plan) => plan,
        Err(story::Unmatched {
            reason,
            suggestions,
        }) => {
            verify(&state, &auth.corpus, auth.device, &played.evidence).await?;
            if preparation.stop.is_cancelled() {
                return Err(error(StoryError::Changed));
            }
            return Ok(Json(ApiResponse::success(StoryResult {
                reel: None,
                reason: Some(reason),
                suggestions,
            })));
        }
    };

    let mut files = vec![current];
    files.extend(plan.clips.iter().map(|clip| clip.file));
    if played.evidence.edit().is_none() {
        played.evidence.retain(&files);
    }
    let reel = render(
        &state,
        &auth,
        preparation,
        played,
        plan,
        None,
        audio_language.as_deref(),
    )
    .await?;
    Ok(Json(ApiResponse::success(StoryResult {
        reason: reel.is_none().then_some(StoryMiss::AudioUnavailable),
        reel,
        suggestions: None,
    })))
}

async fn render(
    state: &AppState,
    auth: &Access,
    preparation: Preparation,
    played: Played,
    plan: story::Reel,
    clock: Option<Clock>,
    audio_language: Option<&str>,
) -> AppResult<Option<StoryReel>> {
    let input = clips(state, &played, &plan, audio_language).await?;
    verify(state, &auth.corpus, auth.device, &played.evidence).await?;
    if preparation.stop.is_cancelled() {
        return Err(error(StoryError::Changed));
    }
    let Some(RenderInput { clips, content }) = input else {
        return Ok(None);
    };
    let bytes = match preparation.rendered(&played.evidence, content) {
        Some(bytes) => bytes,
        None => encode(state, &clips, &preparation.stop).await?,
    };
    verify(state, &auth.corpus, auth.device, &played.evidence).await?;
    let length = bytes.len() as u64;
    let mut moments = Vec::new();
    let mut duration_ms = 0;
    for (index, clip) in plan.clips.iter().enumerate() {
        duration_ms += clip.end_ms - clip.start_ms;
        if clock.is_none() {
            let cut = played
                .evidence
                .cut(clip.file)
                .ok_or_else(|| error(StoryError::Missing))?;
            let (season, episode) = cut.episode_numbers().unzip();
            let until_ms = if index + 1 < plan.clips.len() {
                compiler::scene_start_ms(duration_ms)
                    .ok_or_else(|| error(StoryError::Invalid))?
            } else {
                duration_ms
            };
            moments.push(StoryMoment {
                until_ms,
                source_ms: clip.start_ms,
                season,
                episode,
            });
        }
    }
    let clips = plan.clips.len() as u16;
    // An explicit seek into the current file never establishes permission
    // to use a moment in a persistent edit.
    let intervals = if clock.is_none() && !played.evidence.one_shot() {
        plan.clips
    } else {
        vec![]
    };
    let id = preparation
        .publish(played.evidence, bytes, clock, intervals, content)
        .ok_or_else(busy)?;
    let reel = StoryReel {
        id,
        bytes: length,
        duration_ms,
        moments,
        clips,
        next_offset: plan.next_offset.map(|n| n as u32),
    };
    Ok(Some(reel))
}

async fn encode(
    state: &AppState,
    clips: &[compiler::Clip],
    stop: &tokio_util::sync::CancellationToken,
) -> AppResult<Bytes> {
    tokio::select! {
        _ = stop.cancelled() => return Err(error(StoryError::Changed)),
        bytes = compiler::compile(state.playbacks().story_routes(), clips) => bytes,
    }.map_err(|err| match err {
        compiler::Error::Changed => error(StoryError::Changed),
        compiler::Error::Busy | compiler::Error::Timeout => busy(),
        _ => AppError::new(StatusCode::UNPROCESSABLE_ENTITY,
            "A replay could not be made from this file."),
    })
}

fn range(headers: &HeaderMap, length: u64) -> Option<(u64, u64)> {
    let mut fields = headers.get_all(header::RANGE).iter();
    let text = fields.next()?.to_str().ok()?.strip_prefix("bytes=")?;
    if fields.next().is_some() {
        return None;
    }
    let (first, last) = text.split_once('-')?;
    if !first.bytes().all(|b| b.is_ascii_digit())
        || !last.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let start = first.parse::<u64>().ok()?;
    let end = last.parse::<u64>().ok()?;
    (start <= end && end < length && end - start < MAX_RANGE_BYTES)
        .then_some((start, end))
}

/// Typed clients read bounded slices. No cookie or query-string ticket and
/// no fallback to a complete media response on malformed ranges.
async fn reel(
    State(state): State<AppState>,
    Access {
        corpus,
        viewer,
        device,
        full,
        ..
    }: Access,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> AppResult<Response> {
    // A malformed request must not force reauthorization of every participant.
    // No file or size information is needed to reject it.
    let Some((start, end)) = range(&headers, MAX_REEL_BYTES) else {
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::ACCEPT_RANGES, "bytes")
            .body(Body::empty())
            .map_err(|_| AppError::internal("Could not read this replay."));
    };
    let cache = &state.playbacks().stories;
    let data = if let Some(replay) = cache.get(viewer, id) {
        if !full && replay.evidence.has_familiar() {
            return Err(AppError::forbidden(
                "Sign in with full access to include unrecorded scenes.",
            ));
        }
        verify(&state, &corpus, device, &replay.evidence).await?;
        cache
            .get(viewer, id)
            .ok_or_else(|| AppError::gone("This replay has ended."))?
            .bytes
            .clone()
    } else {
        party::read(&state, viewer, id).await?
    };
    reel_response(&data, start, end)
}

fn reel_response(data: &Bytes, start: u64, end: u64) -> AppResult<Response> {
    let length = data.len() as u64;
    let builder = Response::builder().header(header::ACCEPT_RANGES, "bytes");
    let result = if end < length {
        // A stalled response can outlive the lease. Give it only the
        // requested chunk so it cannot keep an entire evicted MP4 alive.
        let chunk = &data[start as usize..=end as usize];
        let bytes = Bytes::copy_from_slice(chunk);
        builder
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_TYPE, "video/mp4")
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{length}"),
            )
            .header(header::CONTENT_LENGTH, bytes.len())
            .body(Body::from(bytes))
    } else {
        builder
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{length}"))
            .body(Body::empty())
    };
    result.map_err(|_| AppError::internal("Could not read this replay."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unread_range_does_not_retain_a_retired_reel() {
        let mut video = vec![0; 2 << 20];
        video[512..515].copy_from_slice(b"abc");
        let data = Bytes::from(video);
        let response = reel_response(&data, 512, 514).unwrap();
        assert!(data.is_unique());
        drop(data);
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "3");
        let body = response.into_body();
        let body = axum::body::to_bytes(body, 3).await.unwrap();
        assert_eq!(&body[..], b"abc");
    }

    #[test]
    fn one_bounded_read_never_becomes_a_whole_file() {
        let mut headers = HeaderMap::new();
        assert_eq!(range(&headers, 1024), None);
        for value in [
            "bytes=+1-3",
            "bytes=1-",
            "bytes=-5",
            "bytes=7-4",
            "bytes=0-524288",
            "bytes=0-1,3-4",
            "bytes=0-9999999",
        ] {
            headers.insert(header::RANGE, value.parse().unwrap());
            assert_eq!(range(&headers, 1_000_000), None);
        }
        headers.insert(header::RANGE, "bytes=0-524287".parse().unwrap());
        assert_eq!(range(&headers, 524288), Some((0, 524287)));
        assert_eq!(range(&headers, 524287), None);
        headers.append(header::RANGE, "bytes=0-0".parse().unwrap());
        assert_eq!(range(&headers, 524288), None);
    }
}
