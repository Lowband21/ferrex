//! Thin transport for private immutable Lab authoring; no channel/playback writes.
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use ferrex_core::{
    api::ApiResponse,
    api::types::{intelligence::IntelligenceRunStatus, lab::*},
    application::lab_selection::*,
    database::repositories::lab::LabRepository,
    error::MediaError,
    player_prelude::User,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

fn repository(state: &AppState) -> LabRepository {
    LabRepository::new(state.postgres().pool().clone())
}
#[derive(Debug, Default, Deserialize)]
pub struct Page {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}
impl Page {
    fn bounds(&self) -> (i64, i64) {
        (
            self.limit.unwrap_or(50).clamp(1, 100),
            self.offset.unwrap_or(0).max(0),
        )
    }
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureSnapshot {
    pub library_id: ferrex_model::LibraryId,
    pub title: String,
}

pub async fn capabilities(
    State(state): State<AppState>,
) -> Json<ApiResponse<Value>> {
    Json(ApiResponse::success(
        json!({"schema_version":1,"deterministic":true,
        "model_choice":state.intelligence_runtime().is_some_and(|runtime|runtime.checkpoint_selection_enabled()),
        "snapshot_limit":SNAPSHOT_LIMIT,"candidate_limit":CANDIDATE_LIMIT,"max_alternates":ALTERNATE_LIMIT,
        "filters":["media_kinds","genres_any","min_year","max_year","max_runtime_minutes","exclude_media_ids","available_only"],
        "channels_url":"/api/v1/channels"}),
    ))
}
pub async fn capture_snapshot(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<CaptureSnapshot>,
) -> AppResult<Json<ApiResponse<Snapshot>>> {
    let snapshot = repository(&state)
        .capture_snapshot(user.id, request.library_id, request.title)
        .await?;
    Ok(Json(ApiResponse::success(snapshot)))
}
pub async fn snapshots(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(page): Query<Page>,
) -> AppResult<Json<ApiResponse<Vec<Snapshot>>>> {
    let (limit, offset) = page.bounds();
    Ok(Json(ApiResponse::success(
        repository(&state)
            .list_snapshots(user.id, limit, offset)
            .await?,
    )))
}
pub async fn snapshot(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<Snapshot>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).get_snapshot(user.id, id).await?,
    )))
}
fn recipe_from_request(
    owner: Uuid,
    id: Uuid,
    revision: u64,
    request: RecipeCreateRequest,
) -> Recipe {
    Recipe {
        id,
        owner_id: owner,
        revision,
        snapshot_id: request.snapshot_id,
        title: request.title,
        intent: request.intent,
        filters: request.filters,
        target_count: request.target_count,
        alternate_count: request.alternate_count,
        exact_movie_count: request.exact_movie_count,
        policy: if request.policy.is_null() {
            default_policy()
        } else {
            request.policy
        },
    }
}
pub async fn create_recipe(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<RecipeCreateRequest>,
) -> AppResult<Json<ApiResponse<Recipe>>> {
    let value = recipe_from_request(user.id, Uuid::now_v7(), 1, request);
    validate_recipe(&value)?;
    repository(&state).create_recipe(user.id, &value).await?;
    Ok(Json(ApiResponse::success(value)))
}
pub async fn update_recipe(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    Json(request): Json<RecipeUpdateRequest>,
) -> AppResult<Json<ApiResponse<Recipe>>> {
    let revision = request
        .expected_revision
        .checked_add(1)
        .ok_or_else(|| AppError::bad_request("recipe revision overflow"))?;
    let value = recipe_from_request(user.id, id, revision, request.recipe);
    validate_recipe(&value)?;
    repository(&state)
        .update_recipe(user.id, request.expected_revision, &value)
        .await?;
    Ok(Json(ApiResponse::success(value)))
}
pub async fn recipes(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(page): Query<Page>,
) -> AppResult<Json<ApiResponse<Vec<Recipe>>>> {
    let (limit, offset) = page.bounds();
    Ok(Json(ApiResponse::success(
        repository(&state)
            .list_recipes(user.id, limit, offset)
            .await?,
    )))
}
pub async fn recipe(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<Recipe>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).get_recipe(user.id, id).await?,
    )))
}
pub async fn create_candidates(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<CandidateCreateRequest>,
) -> AppResult<Json<ApiResponse<CandidateCheckpoint>>> {
    let repo = repository(&state);
    let recipe = repo.get_recipe(user.id, request.recipe_id).await?;
    let snapshot = repo.get_snapshot(user.id, recipe.snapshot_id).await?;
    let candidates = build_candidates(user.id, &recipe, &snapshot)?;
    repo.create_candidates(user.id, &candidates).await?;
    Ok(Json(ApiResponse::success(candidates)))
}
pub async fn candidates(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<CandidateCheckpoint>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).get_candidates(user.id, id).await?,
    )))
}
pub async fn create_proposal(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<ProposalCreateRequest>,
) -> AppResult<Json<ApiResponse<Proposal>>> {
    if request.mode == ProposalMode::Manual {
        return Err(AppError::bad_request(
            "manual selection requires an explicit proposal fork",
        ));
    }
    let repo = repository(&state);
    let recipe = repo.get_recipe(user.id, request.recipe_id).await?;
    dispatch(&state, user.id, recipe, request, None, None)
        .await
        .map(|p| Json(ApiResponse::success(p)))
}
async fn dispatch(
    state: &AppState,
    owner: Uuid,
    recipe: Recipe,
    request: ProposalCreateRequest,
    parent: Option<Uuid>,
    manual: Option<Selection>,
) -> AppResult<Proposal> {
    let repo = repository(state);
    let candidate = repo.get_candidates(owner, request.candidate_id).await?;
    validate_checkpoint(owner, &recipe, &candidate)?;
    let snapshot = repo.get_snapshot(owner, recipe.snapshot_id).await?;
    let rebuilt = build_candidates(owner, &recipe, &snapshot)?;
    if candidate.content_hash != rebuilt.content_hash {
        return Err(AppError::bad_request(
            "checkpoint differs from frozen snapshot",
        ));
    }
    let baseline = deterministic_selection(
        owner,
        &recipe,
        &candidate,
        &request.locked_refs,
        &request.excluded_refs,
    )?;
    if request.mode != ProposalMode::ModelChoice {
        let value = materialize_proposal(
            owner,
            &recipe,
            &candidate,
            &request,
            parent,
            &manual.unwrap_or(baseline),
        )?;
        repo.insert_proposal(owner, &value).await?;
        return Ok(value);
    }
    let runtime = state.intelligence_runtime().ok_or_else(|| {
        AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "model choice is not configured",
        )
    })?;
    let prepared = runtime
        .prepare_checkpoint_selection(
            owner,
            snapshot.library_id,
            recipe.clone(),
            candidate.clone(),
            request.locked_refs.clone(),
            request.excluded_refs.clone(),
        )
        .await?;
    let value = Proposal {
        id: Uuid::now_v7(),
        owner_id: owner,
        recipe_id: recipe.id,
        recipe_revision: recipe.revision,
        candidate_id: candidate.id,
        candidate_hash: candidate.content_hash.clone(),
        snapshot_hash: candidate.snapshot_hash.clone(),
        parent_id: parent,
        mode: request.mode,
        status: ProposalStatus::Queued,
        run_id: Some(prepared.run_id),
        items: vec![],
        alternates: vec![],
        locked_refs: request.locked_refs.clone(),
        excluded_refs: request.excluded_refs.clone(),
        selection_hash: String::new(),
        error: None,
        policy: recipe.policy.clone(),
    };
    if let Err(error) = repo.insert_proposal(owner, &value).await {
        let _ = runtime.abandon_checkpoint_selection(prepared).await;
        return Err(error.into());
    }
    let queued = value.clone();
    tokio::spawn(async move {
        let outcome = runtime.execute_checkpoint_selection(prepared).await;
        let mut terminal = queued.clone();
        match outcome.and_then(|selection| {
            materialize_proposal(
                owner, &recipe, &candidate, &request, parent, &selection,
            )
        }) {
            Ok(mut proposal) => {
                proposal.id = queued.id;
                proposal.run_id = queued.run_id;
                terminal = proposal;
            }
            Err(error) => {
                terminal.status = if matches!(error, MediaError::Cancelled(_)) {
                    ProposalStatus::Cancelled
                } else {
                    ProposalStatus::Failed
                };
                terminal.error = Some(error.to_string());
            }
        }
        if let Err(error) = repo.finish_proposal(owner, &terminal).await {
            if !matches!(error, MediaError::Conflict(_)) {
                tracing::warn!(proposal_id=%terminal.id,error=%error,"could not persist Lab terminal proposal");
            }
        }
        if let Some(run_id) = queued.run_id {
            runtime.release_checkpoint_execution(run_id);
        }
    });
    Ok(value)
}
pub async fn proposals(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(page): Query<Page>,
) -> AppResult<Json<ApiResponse<Vec<Proposal>>>> {
    let (limit, offset) = page.bounds();
    Ok(Json(ApiResponse::success(
        repository(&state)
            .list_proposals(user.id, limit, offset)
            .await?,
    )))
}
async fn read_proposal(
    state: &AppState,
    owner: Uuid,
    id: Uuid,
) -> AppResult<Proposal> {
    let repo = repository(state);
    let mut proposal = repo.get_proposal(owner, id).await?;
    if matches!(
        proposal.status,
        ProposalStatus::Queued | ProposalStatus::Running
    ) && let (Some(runtime), Some(run_id)) =
        (state.intelligence_runtime(), proposal.run_id)
    {
        let run = runtime.run_status(run_id, Some(owner)).await?;
        if matches!(
            run.status,
            IntelligenceRunStatus::Failed | IntelligenceRunStatus::Cancelled
        ) || (run.status == IntelligenceRunStatus::Succeeded
            && !runtime.checkpoint_execution_active(run_id))
        {
            proposal.status = if run.status == IntelligenceRunStatus::Cancelled
            {
                ProposalStatus::Cancelled
            } else {
                ProposalStatus::Failed
            };
            proposal.error =
                Some(run.error.map(|e| e.message).unwrap_or_else(|| {
                    "selection interrupted before completion".into()
                }));
            let _ = repo.finish_proposal(owner, &proposal).await;
            proposal = repo.get_proposal(owner, id).await?;
        }
    }
    Ok(proposal)
}
pub async fn proposal(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<Proposal>>> {
    Ok(Json(ApiResponse::success(
        read_proposal(&state, user.id, id).await?,
    )))
}
pub async fn fork_proposal(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    Json(request): Json<ProposalForkRequest>,
) -> AppResult<Json<ApiResponse<Proposal>>> {
    let repo = repository(&state);
    let parent = repo.get_proposal(user.id, id).await?;
    validate_fork(user.id, &parent, &request)?;
    if parent.status != ProposalStatus::Succeeded
        || parent.selection_hash != request.expected_parent_hash
    {
        return Err(AppError::conflict(
            "parent proposal is not the accepted immutable version",
        ));
    }
    if parent
        .locked_refs
        .iter()
        .any(|r| !request.locked_refs.contains(r))
    {
        return Err(AppError::bad_request(
            "fork cannot silently omit inherited locks",
        ));
    }
    let recipe = repo
        .get_recipe_revision(user.id, parent.recipe_id, parent.recipe_revision)
        .await?;
    let candidate = repo.get_candidates(user.id, parent.candidate_id).await?;
    let manual = if request.mode == ProposalMode::Manual {
        let items = request.items.ok_or_else(|| {
            AppError::bad_request(
                "manual fork requires ordered item references",
            )
        })?;
        let alternates = candidate
            .rows
            .iter()
            .filter(|row| {
                !items.contains(&row.reference)
                    && !request.excluded_refs.contains(&row.reference)
            })
            .take(recipe.alternate_count)
            .map(|row| row.reference.clone())
            .collect();
        Some(Selection { items, alternates })
    } else {
        if request.items.is_some() {
            return Err(AppError::bad_request(
                "item overrides require manual mode",
            ));
        }
        None
    };
    let create = ProposalCreateRequest {
        recipe_id: recipe.id,
        candidate_id: parent.candidate_id,
        mode: request.mode,
        locked_refs: request.locked_refs,
        excluded_refs: request.excluded_refs,
    };
    dispatch(&state, user.id, recipe, create, Some(id), manual)
        .await
        .map(|p| Json(ApiResponse::success(p)))
}
pub async fn cancel_proposal(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<Proposal>>> {
    let repo = repository(&state);
    let mut value = repo.get_proposal(user.id, id).await?;
    if matches!(
        value.status,
        ProposalStatus::Queued
            | ProposalStatus::Running
            | ProposalStatus::Cancelled
    ) {
        // Retrying cancellation still signals the runtime after an earlier audit failure.
        if let (Some(runtime), Some(run_id)) =
            (state.intelligence_runtime(), value.run_id)
        {
            runtime.cancel_checkpoint_execution(run_id, user.id).await?;
        }
        if value.status != ProposalStatus::Cancelled {
            value.status = ProposalStatus::Cancelled;
            value.error = Some("cancelled by owner".into());
            if let Err(error) = repo.finish_proposal(user.id, &value).await {
                if !matches!(error, MediaError::Conflict(_)) {
                    return Err(error.into());
                }
            }
            value = repo.get_proposal(user.id, id).await?;
        }
    }
    Ok(Json(ApiResponse::success(value)))
}
pub async fn feedback(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<FeedbackRequest>,
) -> AppResult<Json<ApiResponse<Feedback>>> {
    let value = Feedback {
        id: Uuid::now_v7(),
        owner_id: user.id,
        request,
    };
    repository(&state).insert_feedback(user.id, &value).await?;
    Ok(Json(ApiResponse::success(value)))
}
#[derive(Debug, Deserialize)]
pub struct FeedbackQuery {
    pub proposal_id: Uuid,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}
pub async fn feedback_list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(query): Query<FeedbackQuery>,
) -> AppResult<Json<ApiResponse<Vec<Feedback>>>> {
    let (limit, offset) = Page {
        limit: query.limit,
        offset: query.offset,
    }
    .bounds();
    Ok(Json(ApiResponse::success(
        repository(&state)
            .list_feedback(user.id, query.proposal_id, limit, offset)
            .await?,
    )))
}
