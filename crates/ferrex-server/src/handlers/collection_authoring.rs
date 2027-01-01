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
        live_order_intent_v1: true,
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

use ferrex_core::api::types::collections::{
    EditOrderedCollection, OrderedCollectionPage, OrderedCollectionReceipt,
};
use ferrex_core::domain::users::auth::domain::value_objects::SessionScope;

#[derive(Debug, serde::Deserialize)]
pub struct OrderedQuery {
    #[serde(default)]
    offset: usize,
}

pub async fn ordered(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    axum::extract::Query(query): axum::extract::Query<OrderedQuery>,
) -> AppResult<Json<ApiResponse<OrderedCollectionPage>>> {
    if crate::infra::demo_mode::is_demo_mode(&state) {
        return Err(crate::infra::errors::AppError::not_found(
            "Collection not found",
        ));
    }
    Ok(Json(ApiResponse::success(
        repository(&state)
            .ordered_page(
                user.id,
                CollectionId(id),
                query.offset,
                crate::infra::config::catalog_features(state.config()),
            )
            .await?,
    )))
}

pub async fn edit_ordered(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(scope): Extension<SessionScope>,
    Path(id): Path<Uuid>,
    Json(request): Json<EditOrderedCollection>,
) -> AppResult<Json<ApiResponse<OrderedCollectionReceipt>>> {
    if crate::infra::demo_mode::is_demo_mode(&state) {
        return Err(crate::infra::errors::AppError::not_found(
            "Collection not found",
        ));
    }
    if scope != SessionScope::Full {
        return Err(crate::infra::errors::AppError::forbidden(
            "Full session required",
        ));
    }
    Ok(Json(ApiResponse::success(
        repository(&state)
            .edit_ordered(
                user.id,
                CollectionId(id),
                request,
                crate::infra::config::catalog_features(state.config()),
            )
            .await?,
    )))
}

#[derive(Debug, serde::Deserialize)]
pub struct DirectoryQuery {
    #[serde(default)]
    cards: bool,
    after: Option<Uuid>,
}

pub async fn ordered_directory(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    axum::extract::Query(query): axum::extract::Query<DirectoryQuery>,
) -> AppResult<
    Json<
        ApiResponse<
            Vec<ferrex_core::api::types::collections::OrderedCollectionSummary>,
        >,
    >,
> {
    if crate::infra::demo_mode::is_demo_mode(&state) {
        return Err(crate::infra::errors::AppError::not_found(
            "Collection not found",
        ));
    }
    Ok(Json(ApiResponse::success(
        repository(&state)
            .ordered_directory_page(
                user.id,
                query.after,
                crate::infra::config::catalog_features(state.config()),
                query.cards,
            )
            .await?,
    )))
}
