use crate::infra::{app_state::AppState, errors::AppResult};
use axum::{
    Extension, Json,
    extract::{Path, State},
};
use chrono::Utc;
use ferrex_core::{
    api::types::{
        ApiResponse,
        content_access::{
            AccountContentPolicy, ContentAccessSnapshot,
            UpdateContentAccessRequest,
        },
    },
    domain::{content_access::AuthorizedCorpus, users::user::User},
};
use uuid::Uuid;

pub async fn current_snapshot(
    Extension(corpus): Extension<AuthorizedCorpus>,
) -> Json<ApiResponse<ContentAccessSnapshot>> {
    Json(ApiResponse::success(
        corpus.verification_snapshot(Utc::now()),
    ))
}

pub async fn verify_snapshot(
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(snapshot): Json<ContentAccessSnapshot>,
) -> Json<ApiResponse<bool>> {
    Json(ApiResponse::success(
        corpus.verifies_snapshot(&snapshot, Utc::now()),
    ))
}

/// Route is behind full-session administrator middleware; account identity in
/// the path is the *target*, never the authority used to grant access.
pub async fn get_policy(
    State(state): State<AppState>,
    Path(account_id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<AccountContentPolicy>>> {
    Ok(Json(ApiResponse::success(
        state
            .unit_of_work()
            .content_access
            .get_policy(account_id)
            .await?,
    )))
}
pub async fn update_policy(
    State(state): State<AppState>,
    Extension(admin): Extension<User>,
    Path(account_id): Path<Uuid>,
    Json(request): Json<UpdateContentAccessRequest>,
) -> AppResult<Json<ApiResponse<AccountContentPolicy>>> {
    Ok(Json(ApiResponse::success(
        state
            .unit_of_work()
            .content_access
            .update_policy(account_id, admin.id, request)
            .await?,
    )))
}
