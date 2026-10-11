//! Authenticated channel transport; owner identity never comes from a payload.
use crate::infra::{app_state::AppState, errors::AppError};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
};
use ferrex_core::{
    api::{ApiResponse, types::channels::*},
    database::repositories::{
        channels::PostgresChannelRepository, lab::LabRepository,
    },
    domain::users::user::User,
};
use uuid::Uuid;
fn repo(state: &AppState) -> PostgresChannelRepository {
    PostgresChannelRepository::new(state.postgres().pool().clone())
}
pub async fn capabilities() -> Json<ApiResponse<ChannelCapabilities>> {
    Json(ApiResponse::success(ChannelCapabilities {
        proposal_authoring: true,
        collection_source: Some(CollectionSourceCapability::default()),
        ..ChannelCapabilities::default()
    }))
}
pub async fn list(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(negotiation): Query<CollectionSourceNegotiation>,
) -> Result<Json<ApiResponse<Vec<ChannelDefinition>>>, AppError> {
    Ok(Json(ApiResponse::success(
        repo(&state)
            .list_qualified(user.id, negotiation.collection_source_version)
            .await?,
    )))
}
pub async fn get(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(negotiation): Query<CollectionSourceNegotiation>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<ChannelDefinition>>, AppError> {
    Ok(Json(ApiResponse::success(
        repo(&state)
            .get_qualified(user.id, id, negotiation.collection_source_version)
            .await?,
    )))
}
pub async fn preview(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<ChannelPreviewRequest>,
) -> Result<Json<ApiResponse<ChannelPreview>>, AppError> {
    let repository = repo(&state);
    let preview = if let ChannelSource::Proposal { proposal_id } =
        &request.source
    {
        let accepted = LabRepository::new(state.postgres().pool().clone())
            .accepted_selection(user.id, *proposal_id)
            .await?;
        let policy: ChannelPolicy =
            serde_json::from_value(accepted.policy.clone()).map_err(|_| {
                AppError::bad_request(
                    "Proposal policy is unsupported by channels",
                )
            })?;
        if request.library_id != accepted.library_id
            || !request.additional_library_ids.is_empty()
            || request.policy != policy
        {
            return Err(AppError::bad_request(
                "Channel library and policy must match the accepted proposal",
            ));
        }
        // Bind the immutable proposal/recipe/candidate/snapshot hashes as well
        // as provider provenance into the durable preview and its content hash.
        let provenance = serde_json::to_value(&accepted)
            .map_err(|error| AppError::internal(error.to_string()))?;
        repository
            .preview_resolved(
                user.id,
                request,
                accepted.media_ids,
                accepted.locked_media_ids,
                Some(provenance),
            )
            .await?
    } else {
        repository.preview(user.id, request).await?
    };
    Ok(Json(ApiResponse::success(preview)))
}
pub async fn save(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(negotiation): Query<CollectionSourceNegotiation>,
    Json(request): Json<SaveChannelRequest>,
) -> Result<Json<ApiResponse<ChannelDefinition>>, AppError> {
    Ok(Json(ApiResponse::success(
        repo(&state)
            .save_qualified(
                user.id,
                request,
                negotiation.collection_source_version,
            )
            .await?,
    )))
}
pub async fn update(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(negotiation): Query<CollectionSourceNegotiation>,
    Path(id): Path<Uuid>,
    Json(request): Json<UpdateChannelRequest>,
) -> Result<Json<ApiResponse<ChannelDefinition>>, AppError> {
    Ok(Json(ApiResponse::success(
        repo(&state)
            .update_qualified(
                user.id,
                id,
                request,
                negotiation.collection_source_version,
            )
            .await?,
    )))
}
pub async fn archive(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(negotiation): Query<CollectionSourceNegotiation>,
    Path(id): Path<Uuid>,
    Json(request): Json<ArchiveChannelRequest>,
) -> Result<Json<ApiResponse<serde_json::Value>>, AppError> {
    let value = if negotiation.collection_source_version.is_some() {
        serde_json::to_value(
            repo(&state)
                .archive_qualified(
                    user.id,
                    id,
                    request,
                    negotiation.collection_source_version,
                )
                .await?,
        )
    } else {
        serde_json::to_value(repo(&state).archive(user.id, id, request).await?)
    }
    .map_err(|e| AppError::internal(e.to_string()))?;
    Ok(Json(ApiResponse::success(value)))
}
pub async fn mode(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<Json<ApiResponse<ChannelModeResponse>>, AppError> {
    Ok(Json(ApiResponse::success(
        repo(&state).mode(user.id).await?,
    )))
}
pub async fn session(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<ChannelSession>>, AppError> {
    Ok(Json(ApiResponse::success(
        repo(&state).session(user.id, id).await?,
    )))
}
pub async fn command(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(negotiation): Query<CollectionSourceNegotiation>,
    Extension(device_session_id): Extension<Option<Uuid>>,
    Json(request): Json<ChannelCommandRequest>,
) -> Result<Json<ApiResponse<ChannelCommandResponse>>, AppError> {
    let session_id = device_session_id.ok_or_else(|| AppError::bad_request(
        "Channel playback requires a registered device; sign in again on this device."))?;
    let device = state
        .auth_facade()
        .get_device_by_id(session_id)
        .await
        .map_err(crate::handlers::users::map_auth_facade_error)?;
    if device.user_id() != user.id {
        return Err(AppError::forbidden("device belongs to another user"));
    }
    let client_device_id = device.metadata().get("device_id").and_then(|v| v.as_str())
        .and_then(|value| Uuid::parse_str(value).ok()).ok_or_else(|| AppError::bad_request(
            "Channel playback requires current device registration; sign in again on this device."))?;
    if client_device_id != request.device_id {
        return Err(AppError::forbidden(
            "channel command device does not match the authenticated device",
        ));
    }
    Ok(Json(ApiResponse::success(
        repo(&state)
            .command_qualified(
                user.id,
                request,
                negotiation.collection_source_version,
            )
            .await?,
    )))
}

pub async fn collection_preview(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(negotiation): Query<CollectionSourceNegotiation>,
    Json(request): Json<CollectionChannelPreviewRequest>,
) -> Result<Json<ApiResponse<ChannelPreview>>, AppError> {
    Ok(Json(ApiResponse::success(
        repo(&state)
            .collection_preview(
                user.id,
                request,
                negotiation.collection_source_version,
            )
            .await?,
    )))
}
