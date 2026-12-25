//! What the server wrote down, for its administrators.

use crate::infra::{
    app_state::AppState,
    log::{keep::keeper, report as text},
};
use axum::{
    Json,
    extract::{Query, State},
    http::header::{CONTENT_DISPOSITION, CONTENT_TYPE},
    response::{IntoResponse, Response},
};
use chrono::Utc;
use ferrex_console::log::{Page, Question};
use ferrex_core::api::types::ApiResponse;

/// The lines that somebody asks for.
pub async fn read(Query(question): Query<Question>) -> Json<ApiResponse<Page>> {
    Json(ApiResponse::success(keeper().page(&question)))
}

/// A text about the server that can be shown to others.
pub async fn report(State(state): State<AppState>) -> Response {
    let day = Utc::now().format("%Y-%m-%d");
    let name = format!("attachment; filename=\"ferrex-report-{day}.txt\"");
    let headers = [
        (CONTENT_TYPE, "text/plain; charset=utf-8".to_owned()),
        (CONTENT_DISPOSITION, name),
    ];
    (headers, text::write(&state).await).into_response()
}
