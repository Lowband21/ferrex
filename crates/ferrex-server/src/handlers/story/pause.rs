//! Read-only, position-specific context. This path never calls the compiler,
//! allocates media, advances viewing state, or joins a party.
use super::*;

fn quote(quote: story::Quote, evidence: &Evidence) -> Option<StoryQuote> {
    let cut = evidence.cut(quote.file)?;
    let (season, episode) = cut.episode_numbers().unzip();
    Some(StoryQuote {
        source_ms: quote.start_ms,
        season,
        episode,
        text: quote.text,
    })
}

pub(super) async fn context(
    State(state): State<AppState>,
    auth: Access,
    Json(request): Json<StoryPreview>,
) -> AppResult<Json<ApiResponse<StoryContext>>> {
    if request.mode != StoryMode::Callback
        || request.query.is_some()
        || request.offset != 0
    {
        return Err(AppError::bad_request("Choose a position to see Story."));
    }
    let job = state
        .playbacks()
        .stories
        .context(auth.viewer)
        .ok_or_else(busy)?;
    let (mut played, dialogue) = tokio::select! {
        _ = job.stop.cancelled() => return Err(error(StoryError::Changed)),
        result = playhead(&state, &auth, &request) => result?,
    };
    let current = request.file_id;
    let position = request.position_ms;
    let cut = played
        .evidence
        .cut(current)
        .ok_or_else(|| error(StoryError::Changed))?;
    let (season, episode) = cut.episode_numbers().unzip();
    let includes_earlier = played.evidence.has_familiar();
    // Don't invite someone to confirm an opening they already watched. A
    // few missing frames between the last report and pause don't count.
    let can_recap_movie = auth.full
        && cut.is_movie()
        && season.is_none()
        && played.can_extend(current, position);
    let available = if auth.full
        && !includes_earlier
        && matches!(cut.episode_numbers(), Some((s,e)) if s > 0 && e > 0)
    {
        familiar::available(&state, &auth, cut, &played).await?
    } else {
        Some(includes_earlier)
    };
    let can_include_earlier = available.unwrap_or(false);
    let authored = !request.include_earlier
        && repository(&state)
            .authored_callback(&auth.corpus, current, position, &mut played)
            .await
            .map_err(error)?
            .is_some();
    if job.stop.is_cancelled() {
        return Err(error(StoryError::Changed));
    }
    let guard = job.clone();
    let (plan, evidence) = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        (
            story::pause(&played.spans, current, position),
            played.evidence,
        )
    })
    .await
    .map_err(|_| busy())?;
    // Quotes and even the presence of a recurring phrase describe a viewer.
    // Check every contributing source again, including index and consent.
    verify(&state, &auth.corpus, auth.device, &evidence).await?;
    if job.stop.is_cancelled() {
        return Err(error(StoryError::Changed));
    }
    let mut result = StoryContext {
        season,
        episode,
        dialogue: dialogue.current,
        earlier_unavailable: dialogue.earlier_unavailable
            || available.is_none(),
        authored,
        can_include_earlier,
        includes_earlier,
        can_recap_movie,
        line: plan.line.and_then(|q| quote(q, &evidence)),
        earlier: plan.earlier.and_then(|q| quote(q, &evidence)),
        recent_ms: plan.recent_ms,
        can_search: plan.can_search,
        callback: plan.callback,
        recap: plan.recap,
        thread: plan.thread,
        threads: plan.threads,
        pause_thread: None,
        suggestions: plan.suggestions,
    };
    if authored {
        result.callback = None;
        result.earlier = None;
        result.suggestions = None;
    }
    if !request.include_earlier && plan.earlier_adds_detail {
        result.pause_thread = story::recommended_thread(&result);
    }
    if !result.valid_for(&request) {
        return Err(error(StoryError::Changed));
    }
    Ok(Json(ApiResponse::success(result)))
}
