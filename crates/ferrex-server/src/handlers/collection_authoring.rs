//! Protected, versioned collection authoring; no provider work on this surface.
use crate::infra::{app_state::AppState, errors::AppResult};
use axum::{
    Extension, Json,
    extract::{Path, State},
};
use ferrex_core::{
    api::{
        ApiResponse,
        types::{collection_authoring::*, collections::CollectionId},
    },
    database::repositories::collections::PostgresCollectionRepository,
    domain::users::user::User,
    query::types::{MediaTypeFilter, SortBy},
};
use uuid::Uuid;

pub async fn capabilities() -> Json<ApiResponse<CollectionAuthoringCapabilities>>
{
    Json(ApiResponse::success(CollectionAuthoringCapabilities {
        schema_version: COLLECTION_AUTHORING_VERSION,
        browse_query_v1: true,
        atomic_edit_v1: true,
        live_order_v1: true,
        live_order_intent_v1: false,
        terminal_operation_resolution_v1: resolution_enabled(),
        supported_media_types: vec![
            MediaTypeFilter::Movie,
            MediaTypeFilter::Series,
            MediaTypeFilter::Episode,
        ],
        supported_sorts: vec![
            SortBy::Title,
            SortBy::DateAdded,
            SortBy::CreatedAt,
            SortBy::ReleaseDate,
            SortBy::Rating,
            SortBy::Runtime,
            SortBy::Resolution,
            SortBy::FileSize,
            SortBy::LastWatched,
            SortBy::Popularity,
        ],
        supported_search_modes: vec!["exact_fields_v1".into()],
        max_query_members: BROWSE_MEMBER_LIMIT,
        max_batch_edits: COLLECTION_EDIT_LIMIT,
    }))
}
fn repository(state: &AppState) -> PostgresCollectionRepository {
    PostgresCollectionRepository::new(state.postgres().pool().clone())
}
pub async fn preview(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<PreviewBrowseCollectionRequest>,
) -> AppResult<Json<ApiResponse<BrowseCollectionPreview>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .preview_browse_collection(user.id, request)
            .await?,
    )))
}
pub async fn create(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<CreateBrowseCollectionRequest>,
) -> AppResult<Json<ApiResponse<CollectionAuthoringReceipt>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .create_browse_collection(user.id, request)
            .await?,
    )))
}
pub async fn update(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    Json(request): Json<UpdateBrowseCollectionRequest>,
) -> AppResult<Json<ApiResponse<CollectionAuthoringReceipt>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .update_browse_collection(user.id, CollectionId(id), request)
            .await?,
    )))
}
pub async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<CollectionAuthoringState>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .collection_authoring_state(user.id, CollectionId(id))
            .await?,
    )))
}
pub async fn operation(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<CollectionAuthoringReceipt>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .collection_authoring_operation(user.id, id)
            .await?,
    )))
}

pub async fn members(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<CollectionEditableSnapshot>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .collection_editable_snapshot(user.id, CollectionId(id))
            .await?,
    )))
}

pub async fn edits(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    Json(request): Json<SaveCollectionEditsRequest>,
) -> AppResult<Json<ApiResponse<CollectionAuthoringReceipt>>> {
    Ok(Json(ApiResponse::success(
        repository(&state)
            .save_collection_edits(user.id, CollectionId(id), request)
            .await?,
    )))
}


/// Deployment attestation, not a migration/schema inference. Set only after
/// every older S1/S2 writer has been drained. Default remains disabled.
fn resolution_enabled() -> bool {
    std::env::var("FERREX_COLLECTION_AUTHORING_RESOLUTION_WRITERS_DRAINED")
        .is_ok_and(|value| value == "true")
}
fn require_resolution() -> AppResult<()> {
    if !resolution_enabled() {
        return Err(crate::infra::errors::AppError::conflict(
            "collection_operation_resolution_unsupported",
        ));
    }
    Ok(())
}
pub async fn outcome(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<CollectionAuthoringOperationResult>>> {
    require_resolution()?;
    Ok(Json(ApiResponse::success(
        repository(&state)
            .collection_authoring_outcome(user.id, id)
            .await?,
    )))
}
pub async fn resolve(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    Json(request): Json<ResolveCollectionAuthoringOperationRequest>,
) -> AppResult<Json<ApiResponse<CollectionAuthoringOperationResult>>> {
    require_resolution()?;
    Ok(Json(ApiResponse::success(
        repository(&state)
            .resolve_collection_authoring_operation(user.id, id, request)
            .await?,
    )))
}
