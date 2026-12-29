//! Explicit player controls are available without a personal Story history.
//! They never enroll the viewer or count a preview as watched.
use super::*;
use compiler::places::PictureIndex;
use std::time::Duration;

async fn selected(
    state: &AppState,
    auth: &Access,
    file: Uuid,
) -> AppResult<Cut> {
    check_stop(state, &auth.corpus, auth.device, file)?;
    repository(state)
        .source(&auth.corpus, file)
        .await
        .map_err(error)
}

async fn current(state: &AppState, auth: &Access, cut: &Cut) -> AppResult<()> {
    if !state.settings().get(&experimental::STORY)
        || selected(state, auth, cut.file()).await? != *cut
    {
        return Err(error(StoryError::Changed));
    }
    Ok(())
}

fn matches(cut: &Cut, point: &StoryPoint) -> AppResult<()> {
    if cut.position(point.position_ms) != *point {
        return Err(error(StoryError::Changed));
    }
    Ok(())
}

async fn window(
    state: &AppState,
    auth: &Access,
    cut: &Cut,
    range: std::ops::Range<u64>,
    language: Option<&str>,
) -> AppResult<(Played, StoryDialogue)> {
    let revision = state.settings_store().revision();
    let mut played = repository(state)
        .navigation_window(
            &auth.corpus,
            cut,
            range,
            language,
            state.settings().get(&subtitles::INDEX),
        )
        .await
        .map_err(error)?;
    let report = dialogue::supply_for(
        state,
        &mut played,
        language,
        revision,
        cut.file(),
    )
    .await?;
    Ok((played, report.current))
}

pub(super) async fn exchange(
    State(state): State<AppState>,
    auth: Access,
    Json(request): Json<StoryExchange>,
) -> AppResult<Json<ApiResponse<StoryResult>>> {
    if !request.valid() {
        return Err(error(StoryError::Invalid));
    }
    languages(
        request.audio_language.as_deref(),
        request.language.as_deref(),
    )?;
    let prep = state
        .playbacks()
        .stories
        .begin(auth.viewer)
        .ok_or_else(busy)?;
    let cut = selected(&state, &auth, request.file_id).await?;
    // Deliberate replay uses a single file with its current enrollment
    // generation, including an unenrolled generation. It cannot grant any
    // rights over earlier titles.
    if cut.describe(false).revision != request.revision {
        return Err(error(StoryError::Changed));
    }
    if request.position_ms > duration(&state, &cut).await? {
        return Err(error(StoryError::Invalid));
    }
    let preferred = request
        .language
        .as_deref()
        .or(request.audio_language.as_deref());
    let (played, status) = window(
        &state,
        &auth,
        &cut,
        request.from_ms..request.position_ms,
        preferred,
    )
    .await?;
    verify(&state, &auth.corpus, auth.device, &played.evidence).await?;
    if status == StoryDialogue::Unavailable || prep.stop.is_cancelled() {
        return Err(busy());
    }
    let plan = match status {
        _ if played.evidence.subtitle_mismatch() => {
            Err(StoryMiss::SubtitleUnavailable)
        }
        StoryDialogue::NoTrack | StoryDialogue::Unsupported => {
            Err(StoryMiss::NoTextTrack)
        }
        StoryDialogue::Disabled => Err(StoryMiss::DialogueDisabled),
        StoryDialogue::Restricted if preferred.is_some() => {
            Err(StoryMiss::SubtitleUnavailable)
        }
        StoryDialogue::Restricted => Err(StoryMiss::DialogueDisabled),
        _ => story::exchange(&played.spans[0]),
    };
    let (reel, reason) = match plan {
        Err(reason) => (None, Some(reason)),
        Ok(plan) => {
            let reel = render(
                &state,
                &auth,
                prep,
                played,
                plan,
                None,
                request.audio_language.as_deref(),
            )
            .await?;
            let reason = reel.is_none().then_some(StoryMiss::AudioUnavailable);
            (reel, reason)
        }
    };
    Ok(Json(ApiResponse::success(StoryResult {
        reel,
        reason,
        suggestions: None,
    })))
}

fn media_error(e: compiler::Error) -> AppError {
    match e {
        compiler::Error::Changed => error(StoryError::Changed),
        compiler::Error::Busy | compiler::Error::Timeout => busy(),
        _ => AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "A picture is unavailable at this time.",
        ),
    }
}

async fn source_media(
    state: &AppState,
    cut: &Cut,
) -> AppResult<(compiler::Source, u64, PictureIndex)> {
    let data = state
        .inspector()
        .facts(cut.file(), cut.path())
        .await
        .map_err(|_| error(StoryError::Missing))?;
    let duration = duration_ms(data.facts.duration)
        .ok_or_else(|| error(StoryError::Missing))?;
    let index = PictureIndex::new(data.keyframes, data.facts.start);
    Ok((
        compiler::Source::new(cut.path().to_owned(), cut.stamp())
            .with_facts(data.facts),
        duration,
        index,
    ))
}

pub(super) async fn places(
    State(state): State<AppState>,
    auth: Access,
    Json(request): Json<StoryPlacesRequest>,
) -> AppResult<Json<ApiResponse<StoryPlaces>>> {
    languages(None, request.language.as_deref())?;
    if request
        .limit_ms
        .is_some_and(|ms| !(1..=MAX_PLACE_MS).contains(&ms))
    {
        return Err(error(StoryError::Invalid));
    }
    let job = state
        .playbacks()
        .stories
        .context(auth.viewer)
        .ok_or_else(busy)?;
    let cut = selected(&state, &auth, request.file_id).await?;
    let (source, duration_ms, index) = source_media(&state, &cut).await?;
    let end = request.limit_ms.unwrap_or(duration_ms).min(duration_ms);
    // Timing is optional. On a slow disk, fall back to plain time marks
    // instead of waiting on a conversion or a library scan. No chapter
    // labels, caption text, synopsis or inference leaves this endpoint.
    // Episode browsing needs an opening even if reading its subtitle
    // track would mean demuxing the entire file. Bound both optional
    // reads together so one episode can fit in a scan step.
    let timing_budget = Duration::from_millis(400);
    let read = tokio::time::timeout(
        timing_budget,
        window(&state, &auth, &cut, 0..end, request.language.as_deref()),
    );
    let chapters = tokio::time::timeout(
        timing_budget,
        compiler::places::chapters(state.playbacks().story_routes(), &source),
    );
    let (read, chapters) = tokio::join!(read, chapters);
    let chapters = match chapters {
        Ok(Ok(times)) => times,
        Ok(Err(compiler::Error::Changed)) => {
            return Err(error(StoryError::Changed));
        }
        _ => vec![],
    };
    let cues = match read {
        Ok(result) => {
            let (mut played, status) = result?;
            verify(&state, &auth.corpus, auth.device, &played.evidence).await?;
            if status == StoryDialogue::Available {
                std::mem::take(&mut played.spans[0].cues)
            } else {
                vec![]
            }
        }
        Err(_) => vec![],
    };
    let mut marks = story::places(end, &chapters, &cues);
    let mut until = end;
    for mark in marks.iter_mut().rev() {
        mark.still_ms = index.choose(mark.start_ms, mark.still_ms, until);
        until = mark.start_ms;
    }
    current(&state, &auth, &cut).await?;
    let places = StoryPlaces {
        file_id: cut.file(),
        file_revision: cut.position(0).file_revision,
        duration_ms,
        marks,
    };
    if !places.valid_for(&request) || job.stop.is_cancelled() {
        return Err(error(StoryError::Changed));
    }
    Ok(Json(ApiResponse::success(places)))
}

pub(super) async fn still(
    State(state): State<AppState>,
    auth: Access,
    Json(point): Json<StoryPoint>,
) -> AppResult<Response> {
    let cut = selected(&state, &auth, point.file_id).await?;
    matches(&cut, &point)?;
    let (source, duration, index) = source_media(&state, &cut).await?;
    if point.position_ms >= duration {
        return Err(error(StoryError::Invalid));
    }
    let bytes = compiler::places::indexed_still(
        state.playbacks().story_routes(),
        &source,
        point.position_ms,
        &index,
    )
    .await
    .map_err(media_error)?;
    current(&state, &auth, &cut).await?;
    if bytes.is_empty() || bytes.len() > MAX_STILL_BYTES {
        return Err(error(StoryError::Invalid));
    }
    Response::builder()
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(bytes))
        .map_err(|_| AppError::internal("Could not return this picture."))
}

pub(super) async fn anchor(
    State(state): State<AppState>,
    auth: Access,
    Path(file): Path<Uuid>,
) -> AppResult<Json<ApiResponse<StoryAnchor>>> {
    let cut = selected(&state, &auth, file).await?;
    let anchor = repository(&state)
        .anchor(&auth.corpus, &cut)
        .await
        .map_err(error)?
        .filter(|p| {
            check_stop(&state, &auth.corpus, auth.device, p.file_id).is_ok()
        });
    Ok(Json(ApiResponse::success(StoryAnchor { anchor })))
}

pub(super) async fn input(
    State(state): State<AppState>,
    auth: Access,
    Json(request): Json<StoryInput>,
) -> AppResult<Json<ApiResponse<StoryAnchor>>> {
    let cut = selected(&state, &auth, request.file_id).await?;
    cut.require(&request.revision).map_err(error)?;
    if request.position_ms >= duration(&state, &cut).await? {
        return Err(error(StoryError::Invalid));
    }
    repository(&state)
        .remember_position(&auth.corpus, &cut, request.position_ms, false)
        .await
        .map_err(error)?;
    Ok(Json(ApiResponse::success(StoryAnchor {
        anchor: Some(cut.position(request.position_ms)),
    })))
}

pub(super) async fn recover(
    State(state): State<AppState>,
    auth: Access,
    Json(point): Json<StoryPoint>,
) -> AppResult<Json<ApiResponse<StoryPoint>>> {
    let cut = selected(&state, &auth, point.file_id).await?;
    matches(&cut, &point)?;
    if point.position_ms >= duration(&state, &cut).await? {
        return Err(error(StoryError::Invalid));
    }
    current(&state, &auth, &cut).await?;
    if cut.describe(false).enabled {
        repository(&state)
            .remember_position(&auth.corpus, &cut, point.position_ms, true)
            .await
            .map_err(error)?;
        // Retire in-flight reminders from the now uncertain stretch.
        state.playbacks().stories.forget(auth.viewer.account);
    }
    Ok(Json(ApiResponse::success(point)))
}
