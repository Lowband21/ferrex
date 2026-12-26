//! Never include the account directory in an ordinary resource read.
use crate::infra::{app_state::AppState, errors::AppError};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{HeaderName, header::CACHE_CONTROL},
};
use ferrex_core::{
    api::{ApiResponse, types::sharing::*},
    database::repositories::sharing::SharingRepository,
    domain::users::rbac::{UserPermissions, permissions::USERS_SHARE_WITH},
};
use uuid::Uuid;

type PrivateJson<T> = ([(HeaderName, &'static str); 1], Json<ApiResponse<T>>);

fn private<T>(value: T) -> PrivateJson<T> {
    (
        [(CACHE_CONTROL, "private, no-store")],
        Json(ApiResponse::success(value)),
    )
}

fn require_sharing(permissions: &UserPermissions) -> Result<(), AppError> {
    if !permissions.allows(USERS_SHARE_WITH) {
        return Err(AppError::forbidden(
            "Permission to share with specific users is required",
        ));
    }
    Ok(())
}

pub async fn users(
    State(state): State<AppState>,
    Extension(permissions): Extension<UserPermissions>,
) -> Result<PrivateJson<Vec<SharingUser>>, AppError> {
    require_sharing(&permissions)?;
    let repo = SharingRepository::new(state.postgres().pool(), &permissions);
    Ok(private(repo.users().await?))
}

pub async fn collection(
    State(state): State<AppState>,
    Extension(permissions): Extension<UserPermissions>,
    Path(id): Path<Uuid>,
) -> Result<PrivateJson<SharingSettings>, AppError> {
    let repo = SharingRepository::new(state.postgres().pool(), &permissions);
    Ok(private(repo.collection(id).await?))
}

pub async fn set_collection(
    State(state): State<AppState>,
    Extension(permissions): Extension<UserPermissions>,
    Path(id): Path<Uuid>,
    Json(request): Json<SetVisibilityRequest>,
) -> Result<PrivateJson<SharingSettings>, AppError> {
    if request.visibility == SharingVisibility::Shared {
        require_sharing(&permissions)?;
    }
    let repo = SharingRepository::new(state.postgres().pool(), &permissions);
    Ok(private(repo.set_collection(id, request).await?))
}

pub async fn channel(
    State(state): State<AppState>,
    Extension(permissions): Extension<UserPermissions>,
    Path(id): Path<Uuid>,
) -> Result<PrivateJson<SharingSettings>, AppError> {
    let repo = SharingRepository::new(state.postgres().pool(), &permissions);
    Ok(private(repo.channel(id).await?))
}

pub async fn set_channel(
    State(state): State<AppState>,
    Extension(permissions): Extension<UserPermissions>,
    Path(id): Path<Uuid>,
    Json(request): Json<SetVisibilityRequest>,
) -> Result<PrivateJson<SharingSettings>, AppError> {
    if request.visibility == SharingVisibility::Shared {
        require_sharing(&permissions)?;
    }
    let repo = SharingRepository::new(state.postgres().pool(), &permissions);
    let settings = repo.set_channel(id, request).await?;
    let audience =
        (settings.visibility != SharingVisibility::Public).then(|| {
            let mut readers = settings.shared_user_ids.clone();
            readers.push(permissions.user_id);
            readers
        });
    let shared = settings.visibility != SharingVisibility::Private
        && settings.channel_progress == Some(ChannelProgress::Shared);
    state
        .context()
        .remote()
        .event(ferrex_remote_core::hub::Event::ChannelChanged {
            channel: id,
            shared,
            audience,
        })
        .await;
    Ok(private(settings))
}
