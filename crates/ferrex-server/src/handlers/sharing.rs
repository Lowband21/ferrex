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

use ferrex_core::{
    api::types::catalog::LibraryId,
    domain::{
        content_access::AuthorizedCorpus,
        users::auth::domain::value_objects::SessionScope,
    },
};

fn music_editor(
    state: &AppState,
    session: SessionScope,
) -> Result<(), AppError> {
    if !crate::infra::config::catalog_features(state.config()).music
        || crate::infra::demo_mode::is_demo_mode(state)
    {
        return Err(AppError::not_found("Playlist unavailable"));
    }
    if session != SessionScope::Full {
        return Err(AppError::forbidden("A full session is required"));
    }
    Ok(())
}

pub async fn playlist(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Extension(permissions): Extension<UserPermissions>,
    Path((library, id)): Path<(Uuid, Uuid)>,
) -> Result<PrivateJson<SharingSettings>, AppError> {
    music_editor(&state, session)?;
    let mut settings = super::catalog::repository(&state)
        .playlist_sharing(&corpus, &permissions, LibraryId(library), id, None)
        .await?;
    if !super::catalog::subsonic::enabled(&state) {
        settings.music_assistant = None;
    }
    Ok(private(settings))
}

pub async fn set_playlist(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Extension(permissions): Extension<UserPermissions>,
    Path((library, id)): Path<(Uuid, Uuid)>,
    Json(request): Json<SetVisibilityRequest>,
) -> Result<PrivateJson<SharingSettings>, AppError> {
    music_editor(&state, session)?;
    if request.visibility == SharingVisibility::Shared {
        require_sharing(&permissions)?;
    }
    let bridge = super::catalog::subsonic::enabled(&state);
    if !bridge && request.music_assistant == Some(true) {
        return Err(AppError::forbidden("Music Assistant is disabled"));
    }
    let (mut settings, channel, reset, retired) =
        super::catalog::repository(&state)
            .playlist_audience(
                &corpus,
                &permissions,
                LibraryId(library),
                id,
                Some(&request),
            )
            .await?;
    if !bridge {
        settings.music_assistant = None;
    }
    let audience = if reset || settings.visibility == SharingVisibility::Private
    {
        Some(vec![])
    } else if settings.visibility == SharingVisibility::Shared {
        let mut accounts = settings.shared_user_ids.clone();
        accounts.push(corpus.account_id());
        Some(accounts)
    } else {
        None
    };
    let shared = settings.visibility != SharingVisibility::Private
        && settings.channel_progress == Some(ChannelProgress::Shared);
    state
        .context()
        .remote()
        .event(ferrex_remote_core::hub::Event::ChannelChanged {
            channel,
            shared,
            audience,
        })
        .await;
    for channel in retired {
        state
            .context()
            .remote()
            .event(ferrex_remote_core::hub::Event::ChannelChanged {
                channel,
                shared: false,
                audience: Some(vec![]),
            })
            .await;
    }
    Ok(private(settings))
}

pub async fn listening(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Path(id): Path<Uuid>,
    Json(action): Json<
        ferrex_core::api::types::collections::CollectionListeningAction,
    >,
) -> Result<
    PrivateJson<ferrex_core::api::types::collections::ListeningPreview>,
    AppError,
> {
    use ferrex_core::{
        api::types::collections::CollectionId,
        database::repositories::collections::PostgresCollectionRepository,
    };
    music_editor(&state, session)?;
    let bridge = super::catalog::subsonic::enabled(&state);
    let repo =
        PostgresCollectionRepository::new(state.postgres().pool().clone());
    Ok(private(
        repo.listening(&corpus, CollectionId(id), action, bridge)
            .await?,
    ))
}
