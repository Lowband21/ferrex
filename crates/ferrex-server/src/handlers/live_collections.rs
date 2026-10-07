//! Owner-scoped accepted live policies and recoverable refresh operations.
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
};
use ferrex_core::{
    api::{
        ApiResponse,
        types::{
            collections::CollectionId, lab::ProposalStatus, live_collections::*,
        },
    },
    database::repositories::{
        live_collections::LiveCollectionRepository,
        semantic_discovery::SemanticDiscoveryRepository,
    },
    domain::content_access::AuthorizedCorpus,
    error::MediaError,
};
use ferrex_model::MediaID;
use serde::Deserialize;
use std::sync::Arc;
use uuid::Uuid;

fn repository(state: &AppState) -> LiveCollectionRepository {
    LiveCollectionRepository::new(state.postgres().pool().clone())
}

pub async fn create_from_proposal(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<CreateLiveCollectionFromProposalRequest>,
) -> AppResult<Json<ApiResponse<CreatedLiveCollectionReceipt>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .create_from_proposal(&corpus, request)
            .await?,
    )))
}

pub async fn creation_operation(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(request_id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<CreatedLiveCollectionReceipt>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .read_creation(&corpus, request_id)
            .await?,
    )))
}
async fn visible_ids(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    ids: Vec<MediaID>,
) -> Result<Vec<MediaID>, AppError> {
    let access = state.unit_of_work().content_access.clone();
    let mut visible = Vec::new();
    for id in ids {
        if access.ensure_media_access(corpus, id).await? {
            visible.push(id);
        }
    }
    Ok(visible)
}
async fn visible_receipt(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    mut receipt: LiveCollectionReceipt,
) -> Result<LiveCollectionReceipt, AppError> {
    receipt.added = visible_ids(state, corpus, receipt.added).await?;
    receipt.removed = visible_ids(state, corpus, receipt.removed).await?;
    Ok(receipt)
}

pub async fn get_live(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<LiveCollectionState>>, AppError> {
    let mut live = repository(&state)
        .state(corpus.account_id(), CollectionId(id))
        .await?;
    live.pinned = visible_ids(&state, &corpus, live.pinned).await?;
    live.excluded = visible_ids(&state, &corpus, live.excluded).await?;
    live.members = visible_ids(&state, &corpus, live.members).await?;
    if let LiveCollectionPolicyState::Configured { policy } = &live.policy {
        let request = &policy.discovery;
        let mut policy_visible = request
            .library_ids
            .iter()
            .all(|id| corpus.permits_library(*id));
        for id in request
            .reference_media_ids
            .iter()
            .chain(request.filters.exclude_media_ids.iter())
        {
            policy_visible &= state
                .unit_of_work()
                .content_access
                .ensure_media_access(&corpus, *id)
                .await?;
        }
        if !policy_visible {
            live.policy = LiveCollectionPolicyState::ReconfigurationRequired;
        }
    }
    Ok(Json(ApiResponse::success(live)))
}

pub async fn accept_policy(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(request): Json<AcceptLivePolicyRequest>,
) -> Result<Json<ApiResponse<LiveCollectionReceipt>>, AppError> {
    for media in request
        .policy
        .discovery
        .reference_media_ids
        .iter()
        .chain(request.policy.discovery.filters.exclude_media_ids.iter())
    {
        if !state
            .unit_of_work()
            .content_access
            .ensure_media_access(&corpus, *media)
            .await?
        {
            return Err(AppError::not_found("Media"));
        }
    }
    let receipt = repository(&state)
        .accept_policy(&corpus, CollectionId(id), request)
        .await?;
    Ok(Json(ApiResponse::success(
        visible_receipt(&state, &corpus, receipt).await?,
    )))
}

pub async fn overlay(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(request): Json<UpdateLiveOverlayRequest>,
) -> Result<Json<ApiResponse<LiveCollectionReceipt>>, AppError> {
    let receipt = repository(&state)
        .update_overlay(&corpus, CollectionId(id), request)
        .await?;
    Ok(Json(ApiResponse::success(
        visible_receipt(&state, &corpus, receipt).await?,
    )))
}

#[derive(Debug, Deserialize)]
pub struct HistoryQuery {
    pub before: Option<chrono::DateTime<chrono::Utc>>,
    pub before_request_id: Option<Uuid>,
}
pub async fn history(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<ApiResponse<LiveCollectionHistoryPage>>, AppError> {
    let cursor =
        match (query.before, query.before_request_id) {
            (Some(at), Some(request_id)) => {
                Some(LiveHistoryCursor { at, request_id })
            }
            (None, None) => None,
            _ => return Err(AppError::from(MediaError::InvalidMedia(
                "History cursor requires both timestamp and request identity"
                    .into(),
            ))),
        };
    let page = repository(&state)
        .history(corpus.account_id(), CollectionId(id), cursor)
        .await?;
    let mut visible = Vec::with_capacity(page.entries.len());
    for entry in page.entries {
        visible.push(LiveCollectionHistoryEntry {
            at: entry.at,
            receipt: visible_receipt(&state, &corpus, entry.receipt).await?,
        });
    }
    Ok(Json(ApiResponse::success(LiveCollectionHistoryPage {
        entries: visible,
        next_cursor: page.next_cursor,
    })))
}

pub async fn refresh(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(request): Json<RefreshLiveCollectionRequest>,
) -> Result<Json<ApiResponse<LiveRefreshJob>>, AppError> {
    Ok(Json(ApiResponse::success(
        start_refresh(state, corpus, CollectionId(id), request, None).await?,
    )))
}

pub async fn job(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path((id, request)): Path<(Uuid, Uuid)>,
) -> Result<Json<ApiResponse<LiveRefreshJob>>, AppError> {
    let job = repository(&state)
        .refresh_job(corpus.account_id(), request)
        .await?
        .filter(|job| job.collection_id.0 == id)
        .ok_or_else(|| AppError::not_found("Refresh operation"))?;
    Ok(Json(ApiResponse::success(job)))
}

async fn start_refresh(
    state: AppState,
    corpus: AuthorizedCorpus,
    id: CollectionId,
    request: RefreshLiveCollectionRequest,
    lease: Option<Uuid>,
) -> Result<LiveRefreshJob, AppError> {
    let repo = repository(&state);
    if let Some(job) = repo
        .refresh_job(corpus.account_id(), request.request_id)
        .await?
    {
        if job.collection_id != id || job.expected != request.expected {
            return Err(AppError::from(MediaError::Conflict(
                "Refresh request identity has a different payload".into(),
            )));
        }
        return Ok(job);
    }
    let discovery = repo.refresh_request(&corpus, id, request.clone()).await?;
    let runtime = state.discovery_runtime().ok_or_else(|| {
        AppError::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "Discovery is not configured",
        )
    })?;
    let discovery_repo = Arc::new(SemanticDiscoveryRepository::new(
        state.postgres().pool().clone(),
    ));
    let existing = discovery_repo
        .lookup_request(&corpus, &discovery, lease.is_some())
        .await?;
    let prepared = if existing.is_none() {
        match runtime
            .prepare_discovery(
                corpus.clone(),
                discovery.clone(),
                discovery_repo.clone(),
                state.unit_of_work().content_access.clone(),
                state.discovery_tmdb(),
                lease.is_some(),
            )
            .await
        {
            Ok(prepared) => Some(prepared),
            Err(error) => {
                if let Some(record) = discovery_repo
                    .lookup_request(&corpus, &discovery, lease.is_some())
                    .await?
                {
                    return adopt_refresh(
                        &state,
                        &corpus,
                        id,
                        &request,
                        lease,
                        record.proposal_id,
                        record.run_id,
                    )
                    .await;
                }
                return Err(error.into());
            }
        }
    } else {
        None
    };
    if let Some(record) = existing {
        return adopt_refresh(
            &state,
            &corpus,
            id,
            &request,
            lease,
            record.proposal_id,
            record.run_id,
        )
        .await;
    }
    let prepared =
        prepared.ok_or_else(|| AppError::not_found("Discovery reservation"))?;
    let job = LiveRefreshJob {
        request_id: request.request_id,
        collection_id: id,
        expected: request.expected,
        proposal_id: prepared.proposal_id,
        run_id: prepared.run_id,
        lease_id: lease,
        status: "running".into(),
        error: None,
    };
    if let Err(error) = repo.record_job(corpus.account_id(), &job).await {
        let _ = runtime.abandon_discovery(prepared).await;
        return Err(error.into());
    }
    let owned_job = job.clone();
    tokio::spawn(async move {
        let _ = runtime.execute_discovery(prepared).await;
        // Durable discovery state is authoritative, including a lost completion
        // acknowledgement or an audit failure after the proposal was persisted.
        let _ = reconcile_job(&state, corpus.account_id(), &owned_job).await;
        if let Some(lease) = lease {
            let _ = repo.defer_lease(id, lease).await;
        }
    });
    Ok(job)
}

async fn adopt_refresh(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    id: CollectionId,
    request: &RefreshLiveCollectionRequest,
    lease: Option<Uuid>,
    proposal_id: Uuid,
    run_id: Uuid,
) -> Result<LiveRefreshJob, AppError> {
    let repo = repository(state);
    let job = LiveRefreshJob {
        request_id: request.request_id,
        collection_id: id,
        expected: request.expected,
        proposal_id,
        run_id,
        lease_id: lease,
        status: "running".into(),
        error: None,
    };
    repo.record_job(corpus.account_id(), &job).await?;
    reconcile_job(state, corpus.account_id(), &job).await?;
    Ok(repo
        .refresh_job(corpus.account_id(), request.request_id)
        .await?
        .unwrap_or(job))
}

async fn reconcile_job(
    state: &AppState,
    owner: Uuid,
    job: &LiveRefreshJob,
) -> Result<(), AppError> {
    let repo = repository(state);
    let corpus = match state
        .unit_of_work()
        .content_access
        .resolve_corpus(owner)
        .await
    {
        Ok(corpus) => corpus,
        Err(MediaError::Database(error)) => {
            return Err(MediaError::Database(error).into());
        }
        Err(_) => {
            repo.finish_job(owner, job.request_id, false).await?;
            return Ok(());
        }
    };
    let record =
        SemanticDiscoveryRepository::new(state.postgres().pool().clone())
            .read(&corpus, job.proposal_id)
            .await;
    match record {
        Ok(record) if record.status == ProposalStatus::Succeeded => {
            let success = if let Some(proposal) = record.proposal {
                match repo
                    .commit_refresh(
                        &corpus,
                        job.collection_id,
                        job.request_id,
                        job.expected,
                        &proposal,
                        job.lease_id,
                    )
                    .await
                {
                    Ok(_) => true,
                    Err(MediaError::Database(error)) => {
                        return Err(MediaError::Database(error).into());
                    }
                    Err(_) => false,
                }
            } else {
                false
            };
            repo.finish_job(owner, job.request_id, success).await?;
        }
        Ok(record)
            if matches!(
                record.status,
                ProposalStatus::Failed | ProposalStatus::Cancelled
            ) =>
        {
            repo.finish_job(owner, job.request_id, false).await?;
        }
        Err(MediaError::Database(error)) => {
            return Err(MediaError::Database(error).into());
        }
        Err(_) => {
            repo.finish_job(owner, job.request_id, false).await?;
        }
        _ => {}
    }
    Ok(())
}

/// Start after ordinary runtime restart recovery. No provider work is performed
/// until discovery is configured and an administrator enables background budget.
pub fn spawn_live_refresh_worker(state: AppState) {
    tokio::spawn(async move {
        let mut interval =
            tokio::time::interval(std::time::Duration::from_secs(60));
        interval
            .set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let repo = repository(&state);
            if let Ok(pending) = repo.pending_jobs().await {
                for (owner, request) in pending {
                    if let Ok(Some(job)) =
                        repo.refresh_job(owner, request).await
                    {
                        let _ = reconcile_job(&state, owner, &job).await;
                    }
                }
            }
            if state.discovery_runtime().is_none() {
                continue;
            }
            let discovery = SemanticDiscoveryRepository::new(
                state.postgres().pool().clone(),
            );
            if !discovery.budget().await.is_ok_and(|p| p.background_enabled) {
                continue;
            }
            if let Ok(Some((owner, id, lease))) = repo.claim_due().await {
                let result = async {
                    let corpus = state
                        .unit_of_work()
                        .content_access
                        .resolve_corpus(owner)
                        .await?;
                    let current = repo.state(owner, id).await?;
                    start_refresh(
                        state.clone(),
                        corpus,
                        id,
                        RefreshLiveCollectionRequest {
                            request_id: lease,
                            expected: current.version,
                        },
                        Some(lease),
                    )
                    .await
                }
                .await;
                if result.is_err() {
                    let _ = repo.defer_lease(id, lease).await;
                }
            }
        }
    });
}
