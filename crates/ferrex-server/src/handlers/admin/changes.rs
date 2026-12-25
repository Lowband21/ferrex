//! What people changed on this server, and who it was.

use axum::{
    Extension, Json,
    extract::{Query, State},
};
use ferrex_core::{
    api::types::{
        ApiResponse,
        server_changes::{ServerChangesPage, ServerChangesQuery},
    },
    database::repositories::server_changes::ServerChanges,
    domain::users::user::User,
};

use crate::infra::{app_state::AppState, errors::AppResult};

pub async fn list(
    State(state): State<AppState>,
    Extension(reader): Extension<User>,
    Query(query): Query<ServerChangesQuery>,
) -> AppResult<Json<ApiResponse<ServerChangesPage>>> {
    let changes = ServerChanges::new(state.postgres().pool().clone());
    let page = changes.page(reader.id, &query).await?;
    Ok(Json(ApiResponse::success(page)))
}
