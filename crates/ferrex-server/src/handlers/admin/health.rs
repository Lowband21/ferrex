//! How the server is, for the people who run it.

use crate::infra::{address, app_state::AppState, http_app::release_version};
use axum::{Extension, Json, extract::State};
use chrono::SecondsFormat;
use ferrex_console::health::Health;
use ferrex_core::{
    api::types::ApiResponse, domain::content_access::AuthorizedCorpus,
};

/// What needs someone.
pub async fn read(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
) -> Json<ApiResponse<Health>> {
    let started = state.started_at();
    Json(ApiResponse::success(Health {
        version: release_version(),
        started_at: started.to_rfc3339_opts(SecondsFormat::Secs, true),
        address: address::web(&state.settings()),
        needs: state
            .needs()
            .list(|library| corpus.permits_library(library)),
    }))
}

/// Looks again right now, for someone who just repaired something.
pub async fn look(
    state: State<AppState>,
    corpus: Extension<AuthorizedCorpus>,
) -> Json<ApiResponse<Health>> {
    state.needs().look_again().await;
    read(state, corpus).await
}
