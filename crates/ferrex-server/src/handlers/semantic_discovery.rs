//! Explicit discovery transport. Ordinary search never calls these endpoints.
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use ferrex_core::{
    api::{
        ApiResponse,
        types::{
            intelligence::{
                IntelligenceRunCancelRequest, IntelligenceRunCancelResponse,
            },
            semantic_discovery::*,
        },
    },
    database::repositories::semantic_discovery::SemanticDiscoveryRepository,
    domain::content_access::AuthorizedCorpus,
};
use std::sync::Arc;
use uuid::Uuid;

fn repository(state: &AppState) -> Arc<SemanticDiscoveryRepository> {
    Arc::new(SemanticDiscoveryRepository::new(
        state.postgres().pool().clone(),
    ))
}
pub async fn start(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<DiscoveryRequest>,
) -> AppResult<Json<ApiResponse<DiscoveryStartResponse>>> {
    let runtime = state.discovery_runtime().ok_or_else(|| {
        AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Discovery is disabled; the server administrator must configure it",
        )
    })?;
    let prepared = runtime
        .prepare_discovery(
            corpus,
            request,
            repository(&state),
            state.unit_of_work().content_access.clone(),
            state.discovery_tmdb(),
            false,
        )
        .await?;
    let response = DiscoveryStartResponse {
        proposal_id: prepared.proposal_id,
        run_id: prepared.run_id,
    };
    tokio::spawn(async move {
        if let Err(error) = runtime.execute_discovery(prepared).await {
            // Provider text and prompts are kept out of server logs.
            tracing::warn!(error_kind = ?std::mem::discriminant(&error), "Discovery ended without a proposal");
        }
    });
    Ok(Json(ApiResponse::success(response)))
}
pub async fn read(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<DiscoveryRunRecord>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).read(&corpus, id).await?,
    )))
}
pub async fn cancel(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(request): Json<IntelligenceRunCancelRequest>,
) -> AppResult<Json<ApiResponse<IntelligenceRunCancelResponse>>> {
    let record = repository(&state).read(&corpus, id).await?;
    let runtime = state.discovery_runtime().ok_or_else(|| {
        AppError::new(StatusCode::SERVICE_UNAVAILABLE, "Discovery is disabled")
    })?;
    Ok(Json(ApiResponse::success(
        runtime
            .cancel_run(record.run_id, Some(corpus.account_id()), request)
            .await?,
    )))
}
/// Mounted only inside the authenticated administrator router.
pub async fn budget(
    State(state): State<AppState>,
) -> AppResult<Json<ApiResponse<DiscoveryBudgetPolicy>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).budget().await?,
    )))
}
pub async fn update_budget(
    State(state): State<AppState>,
    Json(policy): Json<DiscoveryBudgetPolicy>,
) -> AppResult<Json<ApiResponse<DiscoveryBudgetPolicy>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).update_budget(policy).await?,
    )))
}
