//! What the machine under the server is doing.

use crate::infra::app_state::AppState;
use axum::{
    Json,
    extract::{Query, State},
};
use ferrex_console::machine::Measurements;
use ferrex_core::api::types::ApiResponse;
use serde::Deserialize;

/// What the console knows already.
#[derive(Debug, Deserialize)]
pub struct Known {
    #[serde(default)]
    after: u64,
}

/// The measurements that the console does not know yet.
pub async fn read(
    State(state): State<AppState>,
    Query(known): Query<Known>,
) -> Json<ApiResponse<Measurements>> {
    let news = state.machine().after(known.after, state.started_at());
    Json(ApiResponse::success(news))
}
