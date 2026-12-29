//! Separate approval from online reads. A permit cannot be sent to a
//! resource endpoint. Even a resumed transfer must reopen the source.
use super::*;
use crate::handlers::users::auth::middleware::ValidatedAuthSessionContext;

pub(super) fn days(
    state: &AppState,
    session: SessionScope,
    rights: &UserPermissions,
) -> u8 {
    let enabled = catalog_features(state.config());
    if session != SessionScope::Full
        || !(enabled.music || enabled.anime)
        || demo_mode::is_demo_mode(state)
        || require(rights, permissions::MEDIA_DOWNLOAD).is_err()
        || require(rights, permissions::MEDIA_STREAM).is_err()
    {
        return 0;
    }
    state
        .config()
        .settings
        .get(&ferrex_settings::catalog::experimental::OFFLINE_DAYS)
        .min(30) as u8
}

pub(super) async fn issue(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(auth): Extension<ValidatedAuthSessionContext>,
    Extension(session): Extension<SessionScope>,
    Extension(rights): Extension<UserPermissions>,
    Extension(conversions): Extension<audio::Conversions>,
    Json(request): Json<OfflineRequest>,
) -> Result<Response, StatusCode> {
    let window = days(&state, session, &rights);
    if window == 0 {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let repo = repository(&state);
    let resource = repo
        .resource(&corpus, &request.resource)
        .await
        .map_err(status)?;
    let resource = if let Some(kbps) = request.audio_kbps {
        if !resource.music || !resource.media_type.starts_with("audio/") {
            return Err(StatusCode::NOT_FOUND);
        }
        conversions
            .listen(&state, &request.resource, kbps, resource)
            .await?
    } else {
        resource
    };
    repo.lease_deadline(&corpus, &request.resource, auth.session_id)
        .await
        .map_err(status)?;
    let permit = repo
        .offline_permit(
            &corpus,
            &request,
            window,
            resource.byte_len,
            &resource.media_type,
        )
        .await
        .map_err(status)?;
    success(&corpus, permit, MAX_PAGE_BYTES)
}

pub(super) async fn event(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Extension(rights): Extension<UserPermissions>,
    Json(request): Json<OfflineReport>,
) -> Result<Response, StatusCode> {
    if days(&state, session, &rights) == 0 {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let receipt = repository(&state)
        .offline_event(&corpus, &request.event)
        .await
        .map_err(status)?;
    let event = request.event;
    super::listens::dispatch(
        &state,
        &corpus,
        event.target.library,
        Some((event.target, event.operation_id, true)),
    );
    success(&corpus, receipt, MAX_PAGE_BYTES)
}
