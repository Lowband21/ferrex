//! Feature handlers only. Shared route registration is a coordinator owner patch.
use super::*;
use axum::{
    extract::rejection::JsonRejection,
    response::{IntoResponse, Response},
};
use serde::Serialize;

#[derive(Debug)]
pub struct PlanEditResponseError(DiscoveryPlanEditError);
impl From<DiscoveryPlanEditError> for PlanEditResponseError {
    fn from(error: DiscoveryPlanEditError) -> Self {
        Self(error)
    }
}
impl IntoResponse for PlanEditResponseError {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct Body {
            error: DiscoveryPlanEditError,
        }
        let status = StatusCode::from_u16(self.0.status)
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, Json(Body { error: self.0 })).into_response()
    }
}
fn decode<T>(
    json: std::result::Result<Json<T>, JsonRejection>,
) -> Result<T, PlanEditResponseError> {
    json.map(|Json(value)| value).map_err(|error| {
        DiscoveryPlanEditError::new(
            if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                DiscoveryPlanEditErrorCode::RequestTooLarge
            } else {
                DiscoveryPlanEditErrorCode::MalformedRequest
            },
        )
        .into()
    })
}

pub async fn preview(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    json: std::result::Result<
        Json<DiscoveryPlanEditPreviewRequest>,
        JsonRejection,
    >,
) -> Result<Json<ApiResponse<DiscoveryPlanEditPreview>>, PlanEditResponseError>
{
    let request = decode(json)?;
    Ok(Json(ApiResponse::success(
        repository(&state)
            .preview_plan_edit(&corpus, &request)
            .await?,
    )))
}

pub async fn commit(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    json: std::result::Result<
        Json<DiscoveryPlanEditCommitRequest>,
        JsonRejection,
    >,
) -> Result<Json<ApiResponse<DiscoveryStartResponse>>, PlanEditResponseError> {
    let request = decode(json)?;
    let repository = repository(&state);
    if let Some(response) =
        repository.lookup_plan_edit(&corpus, &request).await?
    {
        return Ok(Json(ApiResponse::success(response)));
    }
    let runtime = state.discovery_runtime().ok_or_else(|| {
        DiscoveryPlanEditError::new(
            DiscoveryPlanEditErrorCode::PlanEditUnavailable,
        )
    })?;
    let accepted = repository
        .prepare_plan_edit_commit(&corpus, request.clone())
        .await?;
    let prepared = runtime
        .prepare_discovery_plan_edit(
            corpus.clone(),
            accepted,
            repository.clone(),
            state.unit_of_work().content_access.clone(),
            state.discovery_tmdb(),
        )
        .await;
    let mut prepared = match prepared {
        Ok(run) => run,
        Err(error) => {
            if let Some(response) =
                repository.lookup_plan_edit(&corpus, &request).await?
            {
                return Ok(Json(ApiResponse::success(response)));
            }
            return Err(error.into());
        }
    };
    prepared.admit_diagnostics(&request);
    let response = DiscoveryStartResponse {
        proposal_id: prepared.proposal_id,
        run_id: prepared.run_id,
    };
    let (proposal_id, run_id) = (prepared.proposal_id, prepared.run_id);
    tokio::spawn(async move {
        if let Err(error) = runtime.execute_discovery(prepared).await {
            log_discovery_failure(run_id, proposal_id, &error);
        }
    });
    Ok(Json(ApiResponse::success(response)))
}
