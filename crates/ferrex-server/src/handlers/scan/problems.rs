//! Files and folders that scans could not use, and why.
use axum::{
    Extension, Json,
    extract::{Query, State},
    http::StatusCode,
};
use ferrex_core::{
    api::types::{ApiResponse, MediaProblemKind, MediaProblemsResponse},
    database::repositories::media_problems::{
        MediaProblemFilter, MediaProblems,
    },
    domain::{
        content_access::AuthorizedCorpus,
        users::rbac::{UserPermissions, permissions::LIBRARIES_SCAN},
    },
    types::LibraryId,
};
use serde::Deserialize;
use uuid::Uuid;

use super::{handle_scan::ScanHttpError, recovery::require_scan_library};
use crate::infra::{app_state::AppState, demo_mode};

const DEFAULT_PAGE: u32 = 50;
const MAX_PAGE: u32 = 200;

#[derive(Debug, Deserialize)]
pub struct ProblemsQuery {
    pub library: Option<Uuid>,
    pub kind: Option<MediaProblemKind>,
    /// Leaves out what has been solved.
    #[serde(default)]
    pub unresolved: bool,
    pub limit: Option<u32>,
    /// `next_cursor` of the page before.
    pub cursor: Option<String>,
}

/// Everybody who may scan can read this, for the libraries they can see.
pub async fn list(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Query(query): Query<ProblemsQuery>,
) -> Result<Json<ApiResponse<MediaProblemsResponse>>, ScanHttpError> {
    if !permissions.allows(LIBRARIES_SCAN) {
        return Err(ScanHttpError::new(
            StatusCode::FORBIDDEN,
            "scan_permission_required",
        ));
    }
    let libraries = match query.library.map(LibraryId) {
        Some(library) => {
            require_scan_library(&state, &corpus, &permissions, library)
                .await?;
            vec![library]
        }
        None => corpus
            .library_ids()
            .iter()
            .copied()
            .filter(|library| {
                !demo_mode::is_demo_mode(&state)
                    || demo_mode::is_demo_library(library)
            })
            .collect(),
    };
    let page = MediaProblems::new(state.postgres().pool().clone())
        .list(
            &MediaProblemFilter {
                libraries,
                kind: query.kind,
                unresolved: query.unresolved,
            },
            query.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE),
            query.cursor.as_deref(),
        )
        .await?;
    Ok(Json(ApiResponse::success(page)))
}
