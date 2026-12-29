//! Authenticated transfer of a profile video. No streaming URL, bearer
//! grant, or file path is retained by the offline player.
use super::*;
use crate::handlers::{
    stream::{playback_cookie::bounded_body, stream_handlers::FileDelivery},
    users::auth::middleware::ValidatedAuthSessionContext,
};
use axum::http::HeaderMap;
use delivery::ResourcePath;

fn window(
    state: &AppState,
    session: SessionScope,
    rights: &UserPermissions,
) -> Result<u8, StatusCode> {
    let days = offline::days(state, session, rights);
    if days == 0 || !catalog_features(state.config()).anime {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(days)
}

pub(super) async fn open(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Extension(rights): Extension<UserPermissions>,
    Json(request): Json<OpenRequest>,
) -> Result<Response, StatusCode> {
    window(&state, session, &rights)?;
    let plan = repository(&state)
        .open_profile_transfer(&corpus, &request, |id, path| {
            let inspector = state.inspector().clone();
            async move {
                use crate::infra::playback::inspector::InspectorError;
                let facts =
                    inspector.facts(id, &path).await.map_err(|e| match e {
                        InspectorError::Store(error) => error,
                        InspectorError::Busy => {
                            MediaError::RetryableTransaction(
                                "profile_inspector_busy",
                            )
                        }
                        _ => MediaError::InvalidMedia(
                            "profile_video_inspection_failed".into(),
                        ),
                    })?;
                facts
                    .facts
                    .duration
                    .map(|s| (s * 1000.).round())
                    .filter(|ms| *ms >= 1. && *ms < i64::MAX as f64)
                    .map(|ms| ms as u64)
                    .ok_or_else(|| {
                        MediaError::InvalidMedia(
                            "profile_video_length_unknown".into(),
                        )
                    })
            }
        })
        .await
        .map_err(status)?;
    success(&corpus, plan, MAX_MANIFEST_BYTES)
}

pub(super) async fn permit(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(auth): Extension<ValidatedAuthSessionContext>,
    Extension(session): Extension<SessionScope>,
    Extension(rights): Extension<UserPermissions>,
    Json(request): Json<OfflineRequest>,
) -> Result<Response, StatusCode> {
    let days = window(&state, session, &rights)?;
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let repo = repository(&state);
    repo.profile_deadline(&corpus, &request.resource, auth.session_id)
        .await
        .map_err(status)?;
    let permit = repo
        .issue_profile_permit(&corpus, &request, days)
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
    window(&state, session, &rights)?;
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let receipt = repository(&state)
        .profile_event(&corpus, &request.event)
        .await
        .map_err(status)?;
    if receipt.revision.is_some() {
        use crate::handlers::users::watch_status_handlers::stale_after_identified_commit;
        stale_after_identified_commit(&state, corpus.account_id()).await;
    }
    success(&corpus, receipt, MAX_PAGE_BYTES)
}

pub(super) async fn file(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(auth): Extension<ValidatedAuthSessionContext>,
    Extension(session): Extension<SessionScope>,
    Extension(rights): Extension<UserPermissions>,
    Path(path): Path<ResourcePath>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    window(&state, session, &rights)?;
    let request = path.request(&headers)?;
    let repo = repository(&state);
    let resource = repo
        .profile_resource(&corpus, &request)
        .await
        .map_err(status)?;
    let session = auth.session_id;
    let deadline = repo
        .profile_deadline(&corpus, &request, session)
        .await
        .map_err(status)?;
    let delivery = FileDelivery {
        media_id: request.part.0,
        file: resource.file,
        content_type: &resource.media_type,
        expected_size: resource.byte_len,
    };
    let guard = move |body| {
        bounded_body(
            body,
            deadline,
            std::time::Duration::from_secs(5),
            move || {
                let (repo, corpus, request) =
                    (repo.clone(), corpus.clone(), request.clone());
                async move {
                    repo.profile_deadline(&corpus, &request, session).await.ok()
                }
            },
        )
    };
    delivery
        .respond(&state, &headers, guard)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

pub(super) async fn subtitles(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(auth): Extension<ValidatedAuthSessionContext>,
    Extension(session): Extension<SessionScope>,
    Extension(rights): Extension<UserPermissions>,
    Path(path): Path<ResourcePath>,
    Path(selection): Path<super::subtitles::Selection>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    window(&state, session, &rights)?;
    let request = path.request(&headers)?;
    let repo = repository(&state);
    let (_, source) = repo
        .profile_video_resource(&corpus, &request)
        .await
        .map_err(status)?;
    repo.profile_deadline(&corpus, &request, auth.session_id)
        .await
        .map_err(status)?;
    let response = super::subtitles::render(source, selection).await?;
    repo.profile_deadline(&corpus, &request, auth.session_id)
        .await
        .map_err(status)?;
    Ok(response)
}
