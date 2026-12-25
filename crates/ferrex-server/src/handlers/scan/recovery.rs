//! Durable scan recovery is a read, never registration, seeding or dispatch.
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use ferrex_core::{
    api::types::{
        ApiResponse, ScanActiveRunsResponse, ScanRecoveryCapabilities,
        ScanRunLookupResponse, ScanStartCommandLookupResponse,
    },
    domain::{
        content_access::AuthorizedCorpus,
        users::{
            rbac::{UserPermissions, permissions::LIBRARIES_SCAN},
            user::User,
        },
    },
    types::LibraryId,
};
use uuid::Uuid;

use super::handle_scan::ScanHttpError;
use crate::infra::{app_state::AppState, demo_mode};

pub(super) async fn require_scan_library(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    permissions: &UserPermissions,
    library_id: LibraryId,
) -> Result<(), ScanHttpError> {
    if !corpus.permits_library(library_id)
        || (demo_mode::is_demo_mode(state)
            && !demo_mode::is_demo_library(&library_id))
    {
        return Err(ScanHttpError::new(
            StatusCode::NOT_FOUND,
            "library_not_found",
        ));
    }
    if !permissions.allows(LIBRARIES_SCAN) {
        return Err(ScanHttpError::new(
            StatusCode::FORBIDDEN,
            "scan_permission_required",
        ));
    }
    // Disabled libraries remain readable so their prior outcomes can reconcile.
    if state
        .unit_of_work()
        .libraries
        .get_library(library_id)
        .await?
        .is_none()
    {
        return Err(ScanHttpError::new(
            StatusCode::NOT_FOUND,
            "library_not_found",
        ));
    }
    Ok(())
}

pub async fn capabilities(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Path(library_id): Path<Uuid>,
) -> Result<Json<ApiResponse<ScanRecoveryCapabilities>>, ScanHttpError> {
    require_scan_library(&state, &corpus, &permissions, LibraryId(library_id))
        .await?;
    Ok(Json(ApiResponse::success(ScanRecoveryCapabilities {
        version: 1,
        durable_run_status: true,
        durable_start_commands: true,
        start_command_replay: true,
        library_active_runs: true,
    })))
}

pub async fn active_runs(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Path(library_id): Path<Uuid>,
) -> Result<Json<ApiResponse<ScanActiveRunsResponse>>, ScanHttpError> {
    let library_id = LibraryId(library_id);
    require_scan_library(&state, &corpus, &permissions, library_id).await?;
    let runs = state
        .unit_of_work()
        .scan_runs
        .list_active_for_library(library_id)
        .await?
        .into_iter()
        .map(Into::into)
        .collect();
    Ok(Json(ApiResponse::success(ScanActiveRunsResponse {
        version: 1,
        runs,
    })))
}

pub async fn run_status(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Path((library_id, scan_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<ApiResponse<ScanRunLookupResponse>>, ScanHttpError> {
    let library_id = LibraryId(library_id);
    require_scan_library(&state, &corpus, &permissions, library_id).await?;
    let run = state
        .unit_of_work()
        .scan_runs
        .load_by_scan_id_for_library(scan_id, library_id)
        .await?
        .map(Into::into);
    Ok(Json(ApiResponse::success(ScanRunLookupResponse {
        version: 1,
        run,
    })))
}

pub async fn start_command(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Path((library_id, command_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<ApiResponse<ScanStartCommandLookupResponse>>, ScanHttpError> {
    let library_id = LibraryId(library_id);
    require_scan_library(&state, &corpus, &permissions, library_id).await?;
    let command = state
        .unit_of_work()
        .scan_runs
        .load_start_command(user.id, library_id, command_id)
        .await?
        .map(|record| record.status());
    Ok(Json(ApiResponse::success(ScanStartCommandLookupResponse {
        version: 1,
        command,
    })))
}
