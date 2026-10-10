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
    api::{ApiResponse, types::history::*},
    database::repositories::history::{HistoryError, HistoryRepository},
    domain::content_access::AuthorizedCorpus,
};
use uuid::Uuid;
fn repository(state: &AppState) -> HistoryRepository {
    HistoryRepository::new(state.postgres().pool().clone())
}
fn error(e: HistoryError) -> AppError {
    let status = match &e {
        HistoryError::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
        HistoryError::Conflict(_) => StatusCode::CONFLICT,
        HistoryError::NotFound => StatusCode::NOT_FOUND,
        HistoryError::Deleted => StatusCode::GONE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    // Display contains only server-owned categories, no SQL or user input.
    AppError::new(status, e.to_string())
}
pub async fn list(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Query(q): Query<HistoryListQuery>,
) -> AppResult<Json<ApiResponse<HistoryPage>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).list(&c, q).await.map_err(error)?,
    )))
}
pub async fn reopen(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<HistoryReopen>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).reopen(&c, id).await.map_err(error)?,
    )))
}
pub async fn put(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(r): Json<HistoryPut>,
) -> AppResult<Json<ApiResponse<HistoryMutationResponse>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).put(&c, id, r).await.map_err(error)?,
    )))
}
pub async fn delete(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(r): Json<HistoryDelete>,
) -> AppResult<Json<ApiResponse<HistoryMutationResponse>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).delete(&c, id, r).await.map_err(error)?,
    )))
}
pub async fn clear(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Json(r): Json<HistoryClear>,
) -> AppResult<Json<ApiResponse<HistoryMutationResponse>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).clear(&c, r).await.map_err(error)?,
    )))
}
pub async fn import(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Json(r): Json<HistoryImport>,
) -> AppResult<Json<ApiResponse<HistoryMutationResponse>>> {
    Ok(Json(ApiResponse::success(
        repository(&state).import(&c, r).await.map_err(error)?,
    )))
}
