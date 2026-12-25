//! Explicit discovery transport. Ordinary search never calls these endpoints.
pub mod plan_edit;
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
    domain::{content_access::AuthorizedCorpus, server_changes::Author},
    error::MediaError,
};
use std::sync::Arc;
use uuid::Uuid;

fn repository(state: &AppState) -> Arc<SemanticDiscoveryRepository> {
    Arc::new(SemanticDiscoveryRepository::new(
        state.postgres().pool().clone(),
    ))
}
/// Log only server-owned categories and identifiers, never provider output or
/// user prompts. Identifiers let an operator correlate a failed run's audit.
fn log_discovery_failure(run_id: Uuid, proposal_id: Uuid, error: &MediaError) {
    if let MediaError::DiscoveryFailed(failure) = error {
        tracing::warn!(
            %run_id,
            %proposal_id,
            failure_kind = ?failure.kind,
            stage = ?failure.stage,
            reason = ?failure.reason,
            attempts = failure.details.attempts,
            max_output_tokens = failure.details.max_output_tokens,
            validation_repairs = failure.details.validation_repairs,
            model_dispatches = failure.details.model_dispatches,
            missing_clause_mappings = failure.details.missing_clause_mappings,
            unused_predicates = failure.details.unused_predicates,
            unknown_predicates = failure.details.unknown_predicates,
            unresolved_entities = failure.details.unresolved_entities,
            unbound_filters = failure.details.unbound_filters,
            "Discovery stopped"
        );
    } else {
        tracing::warn!(
            %run_id,
            %proposal_id,
            error_kind = ?std::mem::discriminant(error),
            "Discovery ended without a proposal"
        );
    }
}

pub async fn start(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<DiscoveryRequest>,
) -> AppResult<Json<ApiResponse<DiscoveryStartResponse>>> {
    let repository = repository(&state);
    if let Some(record) =
        repository.lookup_request(&corpus, &request, false).await?
    {
        return Ok(Json(ApiResponse::success(start_response(record))));
    }
    let runtime = state.discovery_runtime().ok_or_else(|| {
        AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Discovery is disabled; the server administrator must configure it",
        )
    })?;
    let prepared = runtime
        .prepare_discovery(
            corpus.clone(),
            request.clone(),
            repository.clone(),
            state.unit_of_work().content_access.clone(),
            state.discovery_tmdb(),
            false,
        )
        .await;
    let mut prepared = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            // A racing request can win the reservation while this caller waits.
            if let Some(record) =
                repository.lookup_request(&corpus, &request, false).await?
            {
                return Ok(Json(ApiResponse::success(start_response(record))));
            }
            return Err(error.into());
        }
    };
    prepared.admit_diagnostics(&request);
    let response = DiscoveryStartResponse {
        proposal_id: prepared.proposal_id,
        run_id: prepared.run_id,
    };
    let run_id = prepared.run_id;
    let proposal_id = prepared.proposal_id;
    tokio::spawn(async move {
        if let Err(error) = runtime.execute_discovery(prepared).await {
            log_discovery_failure(run_id, proposal_id, &error);
        }
    });
    Ok(Json(ApiResponse::success(response)))
}

fn start_response(record: DiscoveryRunRecord) -> DiscoveryStartResponse {
    DiscoveryStartResponse {
        proposal_id: record.proposal_id,
        run_id: record.run_id,
    }
}

pub async fn operation(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(request_id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<DiscoveryOperation>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).operation(&corpus, request_id).await?,
    )))
}

/// Accept a short text adjustment without making a second storage or replay
/// contract. The short form rejects all extra fields, including decisions
/// which would otherwise be silently lost during normalization.
#[derive(serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum RefinementInput {
    Reviewed(DiscoveryRefinementRequest),
    FollowUp {
        request_id: Uuid,
        base_proposal_id: Uuid,
        base_revision: String,
        instruction: String,
    },
}

impl RefinementInput {
    fn into_request(self) -> DiscoveryRefinementRequest {
        match self {
            Self::Reviewed(request) => request,
            Self::FollowUp {
                request_id,
                base_proposal_id,
                base_revision,
                instruction,
            } => DiscoveryRefinementRequest::follow_up(
                request_id,
                base_proposal_id,
                base_revision,
                instruction,
            ),
        }
    }
}

pub async fn refine(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<RefinementInput>,
) -> AppResult<Json<ApiResponse<DiscoveryStartResponse>>> {
    let request = request.into_request();
    let repository = repository(&state);
    if let Some(record) =
        repository.lookup_refinement(&corpus, &request).await?
    {
        return Ok(Json(ApiResponse::success(start_response(record))));
    }
    let (effective, context) = repository
        .prepare_refinement_request(&corpus, request.clone())
        .await?;
    let runtime = state.discovery_runtime().ok_or_else(|| {
        AppError::new(StatusCode::SERVICE_UNAVAILABLE, "Discovery is disabled")
    })?;
    let prepared = runtime
        .prepare_discovery_with_refinement(
            corpus.clone(),
            effective,
            repository.clone(),
            state.unit_of_work().content_access.clone(),
            state.discovery_tmdb(),
            false,
            Some(context),
        )
        .await;
    let mut prepared = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            if let Some(record) =
                repository.lookup_refinement(&corpus, &request).await?
            {
                return Ok(Json(ApiResponse::success(start_response(record))));
            }
            return Err(error.into());
        }
    };
    prepared.admit_diagnostics(&request);
    let response = DiscoveryStartResponse {
        proposal_id: prepared.proposal_id,
        run_id: prepared.run_id,
    };
    let run_id = prepared.run_id;
    let proposal_id = prepared.proposal_id;
    tokio::spawn(async move {
        if let Err(error) = runtime.execute_discovery(prepared).await {
            log_discovery_failure(run_id, proposal_id, &error);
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

pub async fn profiles(
    State(state): State<AppState>,
) -> AppResult<Json<ApiResponse<Vec<DiscoveryProviderProfile>>>> {
    let mut profiles = Vec::new();
    if let Some(runtime) = state.discovery_runtime() {
        profiles.extend(runtime.discovery_provider_profiles());
    }
    if let Some(profile) = state
        .local_discovery_runtime()
        .and_then(|runtime| runtime.local_discovery_profile())
    {
        profiles.push(profile);
    }
    Ok(Json(ApiResponse::success(profiles)))
}

pub async fn compare(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<DiscoveryComparisonRequest>,
) -> AppResult<Json<ApiResponse<DiscoveryStartResponse>>> {
    let repository = repository(&state);
    if let Some(record) =
        repository.lookup_comparison(&corpus, &request).await?
    {
        return Ok(Json(ApiResponse::success(start_response(record))));
    }
    let runtime = match request.profile {
        DiscoveryComparisonProfile::Local => state.local_discovery_runtime(),
        DiscoveryComparisonProfile::Hosted => state.discovery_runtime(),
    }
    .ok_or_else(|| {
        AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The requested comparison profile is not configured",
        )
    })?;
    let prepared = runtime
        .prepare_discovery_comparison(
            corpus.clone(),
            request.clone(),
            repository.clone(),
            state.unit_of_work().content_access.clone(),
        )
        .await;
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            if let Some(record) =
                repository.lookup_comparison(&corpus, &request).await?
            {
                return Ok(Json(ApiResponse::success(start_response(record))));
            }
            return Err(error.into());
        }
    };
    let response = DiscoveryStartResponse {
        proposal_id: prepared.proposal_id,
        run_id: prepared.run_id,
    };
    let run_id = prepared.run_id;
    let proposal_id = prepared.proposal_id;
    tokio::spawn(async move {
        if let Err(error) = runtime.execute_discovery(prepared).await {
            log_discovery_failure(run_id, proposal_id, &error);
        }
    });
    Ok(Json(ApiResponse::success(response)))
}
pub async fn cancel(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(request): Json<IntelligenceRunCancelRequest>,
) -> AppResult<Json<ApiResponse<IntelligenceRunCancelResponse>>> {
    let operation = repository(&state)
        .operation_for_proposal(&corpus, id)
        .await?;
    let runtime = match operation
        .comparison
        .as_ref()
        .map(|comparison| comparison.request.profile)
    {
        Some(DiscoveryComparisonProfile::Local) => {
            state.local_discovery_runtime()
        }
        Some(DiscoveryComparisonProfile::Hosted) | None => {
            state.discovery_runtime()
        }
    }
    .ok_or_else(|| {
        AppError::new(StatusCode::SERVICE_UNAVAILABLE, "Discovery is disabled")
    })?;
    Ok(Json(ApiResponse::success(
        runtime
            .cancel_run(
                operation.record.run_id,
                Some(corpus.account_id()),
                request,
            )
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
    Extension(author): Extension<Author>,
    Json(policy): Json<DiscoveryBudgetPolicy>,
) -> AppResult<Json<ApiResponse<DiscoveryBudgetPolicy>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).update_budget(policy, &author).await?,
    )))
}

/// Reuses only immutable server-owned results; browsing makes no provider call.
pub async fn considered(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Query(request): Query<DiscoveryConsideredPageRequest>,
) -> AppResult<Json<ApiResponse<DiscoveryConsideredPage>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .considered_page(&corpus, id, request)
            .await?,
    )))
}
pub async fn pipeline_capabilities(
    State(state): State<AppState>,
) -> AppResult<Json<ApiResponse<DiscoveryPipelineCapabilities>>> {
    let profiles = state
        .discovery_runtime()
        .map(|runtime| runtime.discovery_pipeline_profiles())
        .unwrap_or_default();
    let enabled = !profiles.is_empty();
    Ok(Json(ApiResponse::success(DiscoveryPipelineCapabilities {
        version: 3,
        enabled,
        profiles,
        classifier_available: enabled,
        max_evaluated_candidates: 100_000,
        max_requested_count: 10_000,
        // Held until shared routes and the complete compatible slice are reviewed.
        plan_edit_v1: false,
    })))
}

pub async fn considered_identities(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(request): Json<DiscoveryConsideredIdentitiesRequest>,
) -> AppResult<Json<ApiResponse<DiscoveryConsideredPage>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .considered_identities(&corpus, id, &request.media_ids)
            .await?,
    )))
}

/// Diagnostic-only original evidence; a fresh local admission is additional to auth.
#[cfg(feature = "discovery-diagnostics")]
pub async fn evaluated_evidence(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Query(query): Query<DiscoveryEvidenceExportRequest>,
) -> AppResult<Json<ApiResponse<DiscoveryEvidenceExportPage>>> {
    if !ferrex_core::application::intelligence_runtime::semantic_discovery::diagnostic_evidence_export_admitted(corpus.account_id(), id, &query) {
        return Err(AppError::new(StatusCode::FORBIDDEN, "Diagnostic evidence export is not admitted"));
    }
    Ok(Json(ApiResponse::success(
        repository(&state)
            .diagnostic_evidence_export(&corpus, id, &query)
            .await?,
    )))
}

#[cfg(test)]
#[test]
fn plain_follow_up_has_one_replay_identity_and_cannot_discard_review_decisions()
{
    let mut text = serde_json::json!({"request_id":Uuid::now_v7(),"base_proposal_id":Uuid::now_v7(),
        "base_revision":"reviewed","instruction":"Only the shorter ones"});
    let input =
        serde_json::from_value::<RefinementInput>(text.clone()).unwrap();
    let reviewed = serde_json::to_value(input.into_request()).unwrap();
    assert_eq!(reviewed["steering"]["target"]["kind"], "results");
    assert_eq!(reviewed["scope"]["kind"], "remaining");
    assert_eq!(reviewed["steering"]["instruction"], text["instruction"]);
    let existing = serde_json::from_value::<RefinementInput>(reviewed.clone())
        .unwrap()
        .into_request();
    assert_eq!(serde_json::to_value(existing).unwrap(), reviewed);
    for field in [
        "keep_media_ids",
        "exclude_media_ids",
        "reviewed_media_ids",
        "scope",
        "continue_evaluation",
        "steering",
    ] {
        text[field] = serde_json::json!([]);
        assert!(
            serde_json::from_value::<RefinementInput>(text.clone()).is_err()
        );
        text.as_object_mut().unwrap().remove(field);
    }
}
