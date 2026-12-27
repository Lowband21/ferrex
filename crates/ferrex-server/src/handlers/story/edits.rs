//! Portable, data-only edits. Reading a manifest cannot fetch media or
//! change progress. Full edits require an explicit action on a separate path.
use super::*;
use axum::extract::Query;
use ferrex_core::api::types::story::edit::*;
use ferrex_transcode::alignment;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::{fs::File, io::AsyncReadExt};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(route::DRAFT, post(draft))
        .route(route::INSPECT, post(inspect))
        .route(route::ALIGN, post(align))
        .route(route::EDITS, get(list).post(save))
        .route(route::EDIT, get(export).delete(remove))
        .route(route::SCENES, get(scenes))
        .route(route::FROM_REPLAY, get(from_replay))
        .route(route::WINDOW, post(window))
        .route(route::CHECKPOINT, put(checkpoint))
        .layer(DefaultBodyLimit::max(MAX_DOCUMENT + 16 * 1024))
}

fn invalid() -> AppError {
    AppError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "The instructions or their source files do not match this edit.",
    )
}

fn changed() -> AppError {
    AppError::new(
        StatusCode::CONFLICT,
        "The edit or its position changed. Open it again.",
    )
}

fn begin(state: &AppState, auth: &Access) -> AppResult<Preparation> {
    state
        .playbacks()
        .stories
        .begin(auth.viewer)
        .ok_or_else(busy)
}

/// Hashing is limited to explicit authoring and import. Use a bounded read
/// buffer, observe cancellation and check identity on both sides of the read.
async fn sha256(cut: &Cut) -> AppResult<String> {
    let mut file = File::open(cut.path()).await.map_err(|_| changed())?;
    let mut remaining = cut.stamp().size;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    while remaining != 0 {
        let length = remaining.min(buffer.len() as u64) as usize;
        let count = file
            .read(&mut buffer[..length])
            .await
            .map_err(|_| changed())?;
        if count == 0 {
            return Err(changed());
        }
        hash.update(&buffer[..count]);
        remaining -= count as u64;
    }
    Ok(format!("{:x}", hash.finalize()))
}

async fn edition(
    state: &AppState,
    auth: &Access,
    job: &Preparation,
    cut: &Cut,
) -> AppResult<Edition> {
    let duration_ms = edition_length(state, auth, cut).await?;
    let sha256 = edition_digest(state, auth, job, cut).await?;
    Ok(Edition {
        work: cut.work(),
        sha256,
        duration_ms,
    })
}

async fn edition_length(
    state: &AppState,
    auth: &Access,
    cut: &Cut,
) -> AppResult<u64> {
    check_stop(state, &auth.corpus, auth.device, cut.file())?;
    cut.require(&cut.binding().revision).map_err(error)?;
    duration(state, cut).await
}

async fn edition_digest(
    state: &AppState,
    auth: &Access,
    job: &Preparation,
    cut: &Cut,
) -> AppResult<String> {
    let binding = cut.binding();
    let digest = match job.digest(&binding.revision) {
        Some(digest) => digest,
        None => {
            let digest = tokio::select! {
                _ = job.stop.cancelled() => return Err(changed()),
                result = tokio::time::timeout(Duration::from_secs(300),sha256(cut)) =>
                    result.map_err(|_|busy())??,
            };
            let after = repository(state)
                .source(&auth.corpus, cut.file())
                .await
                .map_err(error)?;
            if after != *cut {
                return Err(changed());
            }
            job.remember(binding.revision, digest.clone());
            digest
        }
    };
    Ok(digest)
}

async fn editions(
    state: &AppState,
    auth: &Access,
    job: &Preparation,
    files: &[Binding],
) -> AppResult<Vec<Edition>> {
    let proof = repository(state)
        .bind(&auth.corpus, files)
        .await
        .map_err(error)?;
    let mut result = Vec::with_capacity(files.len());
    for file in files {
        let cut = proof.cut(file.file_id).ok_or_else(invalid)?;
        result.push(edition(state, auth, job, cut).await?);
    }
    verify(state, &auth.corpus, auth.device, &proof).await?;
    Ok(result)
}

async fn draft(
    State(state): State<AppState>,
    auth: Access,
    Json(request): Json<Draft>,
) -> AppResult<Json<ApiResponse<Manifest>>> {
    if !request.well_formed() {
        return Err(invalid());
    }
    let job = begin(&state, &auth)?;
    let editions = editions(&state, &auth, &job, &request.sources).await?;
    let manifest = Manifest {
        version: VERSION,
        editions,
        instructions: request.instructions,
    };
    manifest.duration_ms().ok_or_else(invalid)?;
    Ok(Json(ApiResponse::success(manifest)))
}

async fn inspect(
    State(state): State<AppState>,
    auth: Access,
    Json(request): Json<Inspection>,
) -> AppResult<Json<ApiResponse<Matching>>> {
    request.manifest.duration_ms().ok_or_else(invalid)?;
    let wanted = &request.manifest.editions;
    if !request.files.is_empty() && request.files.len() != wanted.len() {
        return Err(invalid());
    }
    let job = begin(&state, &auth)?;
    let repo = repository(&state);
    let mut sources = vec![];
    for (index, expected) in wanted.iter().enumerate() {
        let files = match request.files.get(index).copied().flatten() {
            Some(file) => vec![file],
            None => repo
                .candidates(&auth.corpus, expected.work)
                .await
                .map_err(error)?,
        };
        // A multi-episode import may find both broadcast and extended
        // versions. Resolve a unique exact copy without guessing which
        // file owns the viewer's history. The query stops at three, so
        // that result is not a complete candidate set.
        let inspect_file = async |file| -> AppResult<Match> {
            let local = match repo.source(&auth.corpus, file).await {
                Ok(cut) => cut,
                Err(StoryError::Missing) => return Ok(Match::Missing),
                Err(err) => return Err(error(err)),
            };
            // Don't stream a whole movie through the hasher when the
            // duration alone has already ruled it out.
            if edition_length(&state, &auth, &local).await?
                != expected.duration_ms
                || edition_digest(&state, &auth, &job, &local).await?
                    != expected.sha256
            {
                return Ok(Match::OtherCut);
            }
            Ok(Match::Exact {
                binding: local.binding(),
            })
        };
        sources.push(match files.as_slice() {
            [] => Match::Missing,
            [file] => inspect_file(*file).await?,
            [a, b] => {
                match (inspect_file(*a).await?, inspect_file(*b).await?) {
                    (found @ Match::Exact { .. }, Match::OtherCut)
                    | (Match::OtherCut, found @ Match::Exact { .. }) => found,
                    _ => Match::Ambiguous,
                }
            }
            _ => Match::Ambiguous,
        });
    }
    Ok(Json(ApiResponse::success(Matching { sources })))
}

/// The catalogue work narrows a search. Only identical content on the same
/// timebase is an exact match, even if the local catalogue uses another id.
fn same_cut(a: &Edition, b: &Edition) -> bool {
    a.sha256 == b.sha256 && a.duration_ms == b.duration_ms
}

async fn save(
    State(state): State<AppState>,
    auth: Access,
    Json(mut request): Json<Save>,
) -> AppResult<Json<ApiResponse<Saved>>> {
    request.manifest.duration_ms().ok_or_else(invalid)?;
    let name = request.name.trim();
    if name.is_empty()
        || name.len() > MAX_NAME
        || name.chars().any(char::is_control)
        || request.sources.len() != request.manifest.editions.len()
    {
        return Err(invalid());
    }
    let job = begin(&state, &auth)?;
    let actual = editions(&state, &auth, &job, &request.sources).await?;
    if !actual
        .iter()
        .zip(&request.manifest.editions)
        .all(|(a, b)| same_cut(a, b))
    {
        return Err(invalid());
    }
    request.manifest.editions = actual;
    let saved = repository(&state)
        .save_edit(&auth.corpus, &request)
        .await
        .map_err(error)?;
    Ok(Json(ApiResponse::success(saved)))
}

async fn list(
    State(state): State<AppState>,
    auth: Access,
    Query(request): Query<List>,
) -> AppResult<Json<ApiResponse<Library>>> {
    let edits = repository(&state)
        .list(&auth.corpus, request.file_id)
        .await
        .map_err(error)?;
    Ok(Json(ApiResponse::success(Library { edits })))
}

async fn export(
    State(state): State<AppState>,
    auth: Access,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<Manifest>>> {
    let edit = repository(&state)
        .edit(&auth.corpus, id)
        .await
        .map_err(error)?;
    Ok(Json(ApiResponse::success(edit.manifest)))
}

/// Local bindings are returned only for creating a new draft on this
/// server. Never include them in the export route or copy prior links.
async fn scenes(
    State(state): State<AppState>,
    auth: Access,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<Draft>>> {
    let repo = repository(&state);
    let edit = repo.edit(&auth.corpus, id).await.map_err(error)?;
    let proof = repo
        .bind(&auth.corpus, &edit.sources)
        .await
        .map_err(error)?;
    verify(&state, &auth.corpus, auth.device, &proof).await?;
    let mut instructions = edit.manifest.instructions;
    if instructions.order.is_empty() {
        return Err(invalid());
    }
    instructions.links.clear();
    Ok(Json(ApiResponse::success(Draft {
        sources: edit.sources,
        instructions,
    })))
}

/// An explicit copy of one personal replay. Do not run the planner again,
/// widen short excerpts or expose the line that triggered the replay.
/// Group reels are in a separate store and have no personal draft.
async fn from_replay(
    State(state): State<AppState>,
    auth: Access,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<Draft>>> {
    let cache = &state.playbacks().stories;
    let replay = cache
        .get(auth.viewer, id)
        .filter(|r| {
            r.clock.is_none()
                && !r.intervals.is_empty()
                && !r.evidence.has_familiar()
        })
        .ok_or_else(|| error(StoryError::Missing))?;
    verify(&state, &auth.corpus, auth.device, &replay.evidence).await?;
    let mut sources = Vec::new();
    let mut scenes = Vec::with_capacity(replay.intervals.len());
    for clip in &replay.intervals {
        let binding = replay
            .evidence
            .cut(clip.file)
            .ok_or_else(invalid)?
            .binding();
        let index =
            sources
                .iter()
                .position(|b| *b == binding)
                .unwrap_or_else(|| {
                    sources.push(binding);
                    sources.len() - 1
                });
        scenes.push(Scene {
            source: index as u16,
            start_ms: clip.start_ms,
            end_ms: clip.end_ms,
        });
    }
    let order = (0..scenes.len() as u16).collect();
    let draft = Draft {
        sources,
        instructions: Instructions {
            scenes,
            order,
            links: vec![],
        },
    };
    if !draft.well_formed() {
        return Err(invalid());
    }
    if cache.get(auth.viewer, id).is_none() {
        return Err(error(StoryError::Missing));
    }
    Ok(Json(ApiResponse::success(draft)))
}

async fn remove(
    State(state): State<AppState>,
    auth: Access,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<Uuid>>> {
    repository(&state)
        .remove_edit(&auth.corpus, id)
        .await
        .map_err(error)?;
    state.playbacks().stories.remove(auth.viewer.account, id);
    Ok(Json(ApiResponse::success(id)))
}

async fn window(
    State(state): State<AppState>,
    auth: Access,
    Path(id): Path<Uuid>,
    Json(request): Json<Play>,
) -> AppResult<Json<ApiResponse<Window>>> {
    if !request.include_unseen {
        return Err(AppError::bad_request(
            "Choose to play the full edit first.",
        ));
    }
    languages(
        request.audio_language.as_deref(),
        request.language.as_deref(),
    )?;
    let job = begin(&state, &auth)?;
    let repo = repository(&state);
    let edit = repo.edit(&auth.corpus, id).await.map_err(error)?;
    if request.expected_revision != edit.summary.revision {
        return Err(changed());
    }
    let page =
        story::edit::page(&edit.manifest, &edit.sources, request.start_ms)
            .ok_or_else(invalid)?;
    let played = repo
        .explicit_page(
            &auth.corpus,
            &edit,
            &page,
            state.settings().get(&subtitles::INDEX),
            request.language.as_deref(),
        )
        .await
        .map_err(error)?;
    let clock = Clock {
        edit: id,
        start_ms: page.start_ms,
        end_ms: page.next_ms.unwrap_or(page.total_ms),
    };
    let reel = render(
        &state,
        &auth,
        job,
        played,
        page.reel,
        Some(clock),
        request.audio_language.as_deref(),
    )
    .await?
    .ok_or_else(|| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "The selected audio language is unavailable in this edit.",
        )
    })?;
    Ok(Json(ApiResponse::success(Window {
        start_ms: page.start_ms,
        total_ms: page.total_ms,
        next_ms: page.next_ms,
        reel,
    })))
}

async fn checkpoint(
    State(state): State<AppState>,
    auth: Access,
    Path(id): Path<Uuid>,
    Json(request): Json<Checkpoint>,
) -> AppResult<Json<ApiResponse<u64>>> {
    let reel = state
        .playbacks()
        .stories
        .get(auth.viewer, request.reel_id)
        .ok_or_else(changed)?;
    let clock = reel
        .clock
        .filter(|clock| clock.edit == id)
        .ok_or_else(invalid)?;
    if !(clock.start_ms..=clock.end_ms).contains(&request.position_ms) {
        return Err(invalid());
    }
    verify(&state, &auth.corpus, auth.device, &reel.evidence).await?;
    let revision = repository(&state)
        .checkpoint(
            &auth.corpus,
            id,
            request.expected_revision,
            request.position_ms,
        )
        .await
        .map_err(error)?;
    Ok(Json(ApiResponse::success(revision)))
}

async fn align(
    State(state): State<AppState>,
    auth: Access,
    Json(request): Json<Align>,
) -> AppResult<Json<ApiResponse<Proposal>>> {
    request.manifest.duration_ms().ok_or_else(invalid)?;
    let expected = request
        .manifest
        .editions
        .get(request.source as usize)
        .ok_or_else(invalid)?;
    if !expected.work.has_catalog_id() {
        return Err(invalid());
    }
    let intervals: Vec<_> = request
        .manifest
        .instructions
        .scenes
        .iter()
        .filter(|s| s.source == request.source)
        .map(|s| alignment::Interval {
            start_ms: s.start_ms,
            end_ms: s.end_ms,
        })
        .collect();
    if intervals.is_empty() || intervals.len() > alignment::MAX_INTERVALS {
        return Err(invalid());
    }
    let job = begin(&state, &auth)?;
    let repo = repository(&state);
    let target = repo
        .source(&auth.corpus, request.target.file_id)
        .await
        .map_err(error)?;
    target.require(&request.target.revision).map_err(error)?;
    if target.work() != expected.work {
        return Err(invalid());
    }
    let original = if let Some(file) = request.original {
        file
    } else {
        let candidates = repo
            .candidates(&auth.corpus, expected.work)
            .await
            .map_err(error)?;
        let mut others =
            candidates.into_iter().filter(|id| *id != target.file());
        let file = others.next().ok_or_else(invalid)?;
        if others.next().is_some() {
            return Err(invalid());
        }
        file
    };
    let other = repo.source(&auth.corpus, original).await.map_err(error)?;
    if original == target.file() || other.work() != expected.work {
        return Err(invalid());
    }
    if !same_cut(expected, &edition(&state, &auth, &job, &other).await?) {
        return Err(invalid());
    }
    let edition = edition(&state, &auth, &job, &target).await?;
    if same_cut(expected, &edition) {
        return Err(invalid());
    }
    let proof = repo
        .bind(&auth.corpus, &[other.binding(), target.binding()])
        .await
        .map_err(error)?;
    let a = alignment::Source::new(other.path().to_owned(), other.stamp());
    let b = alignment::Source::new(target.path().to_owned(), target.stamp());
    let projections = tokio::select! {
        _ = job.stop.cancelled() => return Err(changed()),
        result = alignment::project(state.playbacks().story_routes(),&a,&b,&intervals) =>
            result.map_err(|err|match err {
                alignment::Error::Busy | alignment::Error::Timeout => busy(),
                alignment::Error::Changed => changed(),
                _ => invalid(),
            })?,
    };
    verify(&state, &auth.corpus, auth.device, &proof).await?;
    let proposal =
        propose(request.manifest, request.source, edition, projections)?;
    Ok(Json(ApiResponse::success(proposal)))
}

fn propose(
    mut manifest: Manifest,
    source: u16,
    target: Edition,
    projections: Vec<alignment::Projection>,
) -> AppResult<Proposal> {
    *manifest
        .editions
        .get_mut(source as usize)
        .ok_or_else(invalid)? = target;
    let mut suggestions = vec![];
    let mut projections = projections.into_iter();
    for (index, scene) in manifest.instructions.scenes.iter_mut().enumerate() {
        if scene.source != source {
            continue;
        }
        let projection = projections.next().ok_or_else(invalid)?;
        let status = match projection.status {
            alignment::Status::Matched => Confidence::Matched,
            alignment::Status::VisualOnly => Confidence::VisualOnly,
            alignment::Status::Gap => Confidence::Gap,
            alignment::Status::Ambiguous => Confidence::Ambiguous,
        };
        let candidate = projection
            .start_ms
            .zip(projection.end_ms)
            .map(|(start_ms, end_ms)| StoryRange { start_ms, end_ms });
        if status == Confidence::Matched
            && let Some(matched) = candidate
        {
            scene.start_ms = matched.start_ms;
            scene.end_ms = matched.end_ms;
        }
        suggestions.push(Suggestion {
            scene: index as u16,
            status,
            candidate,
        });
    }
    if projections.next().is_some() || suggestions.is_empty() {
        return Err(invalid());
    }
    let ready = suggestions
        .iter()
        .all(|s| s.status == Confidence::Matched && s.candidate.is_some())
        && manifest.duration_ms().is_some();
    Ok(Proposal {
        suggestions,
        revised: ready.then_some(manifest),
    })
}
