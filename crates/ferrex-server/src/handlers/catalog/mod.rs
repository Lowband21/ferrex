//! Authenticated catalog protocol. The schema handshake applies to JSON,
//! artwork, and range delivery. The latter two never enter the gzip layer.
use crate::infra::config::catalog_features;
use crate::{
    handlers::{
        scan::record::{ScanCommand, record_scan},
        users::auth::middleware::auth_middleware,
    },
    infra::{app_state::AppState, author::to_the_end, demo_mode},
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use ferrex_core::domain::users::auth::domain::value_objects::SessionScope;
use ferrex_core::{
    api::{
        routes::v1::catalog as route,
        types::{ApiResponse, catalog::*},
    },
    database::repositories::catalog::PostgresCatalogRepository,
    domain::{
        content_access::AuthorizedCorpus,
        scan::catalog::MediaTools,
        server_changes::Author,
        users::rbac::{UserPermissions, permissions},
    },
    error::MediaError,
};
use serde::Serialize;
use uuid::Uuid;

pub(crate) mod audio;
mod delivery;
mod exchange;
mod listens;
pub(crate) mod management;
mod offline;
mod profile_downloads;
pub(crate) mod subsonic;
mod subtitles;
#[cfg(target_os = "linux")]
mod video;

pub fn routes(state: AppState) -> Router<AppState> {
    let orders = middleware::from_fn(to_the_end);
    let router = Router::new();
    #[cfg(target_os = "linux")]
    let router = if catalog_features(state.config()).anime
        || catalog_features(state.config()).music
    {
        router.merge(video::routes())
    } else {
        router
    };
    router
        .route(
            route::LIBRARIES,
            get(directory).post(register).layer(orders.clone()),
        )
        .route(
            route::MANAGE,
            post(management::manage).layer(orders.clone()),
        )
        .route(route::MUSIC_COVERS, post(music_covers))
        .route(route::MEMBERSHIP, put(membership))
        .route(route::SCAN, post(scan).layer(orders))
        .route(route::PAGE, post(page))
        .route(route::GRID, post(grid))
        .route(route::CHANGES, post(changes))
        .route(route::CHILDREN, post(children))
        .route(route::DETAIL, post(detail))
        .route(route::COLLECTION_VIDEO, post(collection_video))
        .route(route::VIDEO_SELECTION, post(video_selection))
        .route(route::VIEWER, post(edit_viewer))
        .route(route::VIDEO_WATCH, post(video_watch))
        .route(
            route::WORKING_ORDER,
            post(working_order).layer(DefaultBodyLimit::max(24 * 1024 * 1024)),
        )
        .route(
            route::PLAY_QUEUE,
            post(play_queue).layer(DefaultBodyLimit::max(2 * 1024 * 1024)),
        )
        .route(
            route::PLAYLISTS,
            post(playlists).layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route(route::LISTENING_TRANSFER, post(exchange::transfer))
        .route(route::OFFLINE, post(offline::issue))
        .route(route::PROFILE_OPEN, post(profile_downloads::open))
        .route(route::PROFILE_PERMIT, post(profile_downloads::permit))
        .route(route::PROFILE_EVENT, post(profile_downloads::event))
        .route(route::PROFILE_FILE, get(profile_downloads::file))
        .route(route::OFFLINE_EVENT, post(offline::event))
        .route(route::ROOM, post(subsonic::rooms::control))
        .route(route::DISCOVERY, post(discovery))
        .route(route::OPEN, post(open))
        .route(route::PLAYLIST_OPEN, post(open_playlist))
        .route(route::PERSONAL_OPEN, post(open_personal))
        .route(route::POSITION, post(save_position))
        .route(route::ARTWORK, get(delivery::artwork))
        .route(route::RESOURCE, get(delivery::resource))
        .route(route::LISTEN, get(delivery::resource))
        .merge(subtitles::routes())
        .layer(Extension(state.music_audio.clone()))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .route_layer(middleware::from_fn_with_state(state.clone(), protocol))
        .route_layer(middleware::from_fn_with_state(state, auth_middleware))
}

async fn protocol(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let mut versions = request.headers().get_all(VERSION_HEADER).iter();
    // Ordinary movie and episode queues also exist on servers without any
    // catalog previews. The repository still checks every referenced family.
    let preview = request.uri().path() != route::WORKING_ORDER;
    let mut response = if (preview && !catalog_features(state.config()).any())
        || demo_mode::is_demo_mode(&state)
    {
        StatusCode::NOT_FOUND.into_response()
    } else if versions.next().is_none_or(|v| v != VERSION)
        || versions.next().is_some()
    {
        StatusCode::UPGRADE_REQUIRED.into_response()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(VERSION_HEADER, HeaderValue::from_static(VERSION));
    response
}

pub(crate) fn repository(state: &AppState) -> PostgresCatalogRepository {
    PostgresCatalogRepository::new(state.postgres().pool().clone())
        .with_features(catalog_features(state.config()))
}
pub(crate) fn tools(state: &AppState) -> MediaTools {
    MediaTools {
        ffmpeg: state.config().ffmpeg.ffmpeg_path.clone().into(),
        ffprobe: state.config().ffmpeg.ffprobe_path.clone().into(),
    }
}
fn status(error: MediaError) -> StatusCode {
    match error {
        MediaError::NotFound(_) => StatusCode::NOT_FOUND,
        MediaError::Conflict(_) => StatusCode::CONFLICT,
        MediaError::InvalidMedia(_) => StatusCode::UNPROCESSABLE_ENTITY,
        MediaError::RetryableTransaction(_) => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn scope(corpus: &AuthorizedCorpus) -> Scope {
    Scope {
        server_id: corpus.server_id(),
        account_id: corpus.account_id(),
        policy_revision: corpus.policy_revision(),
        corpus_revision: corpus.corpus_revision(),
    }
}

fn success<T: Serialize>(
    corpus: &AuthorizedCorpus,
    value: T,
    max: usize,
) -> Result<Response, StatusCode> {
    let scope = scope(corpus);
    let bytes = serde_json::to_vec(&ApiResponse::success(CatalogReply {
        version: VERSION.into(),
        scope,
        value,
    }))
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if bytes.len() > max {
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    Ok(([(header::CONTENT_TYPE, "application/json")], bytes).into_response())
}

async fn directory(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Extension(session): Extension<
        ferrex_core::domain::users::auth::domain::value_objects::SessionScope,
    >,
) -> Result<Response, StatusCode> {
    let mut libraries = state
        .unit_of_work()
        .libraries
        .catalog_directory(&corpus)
        .await
        .map_err(status)?;
    let features = catalog_features(state.config());
    let mut withheld = Vec::new();
    libraries.retain(|library| {
        if features.permits(library.family) {
            return true;
        }
        withheld.push(library.id);
        false
    });
    let mut controls =
        management::controls(&state, &corpus, &permissions, session).await?;
    if features.anime {
        use ferrex_core::database::repositories::library::PostgresLibraryRepository;
        let profiles =
            PostgresLibraryRepository::new(state.postgres().pool().clone())
                .anime_libraries(corpus.account_id())
                .await
                .map_err(status)?
                .into_iter()
                .collect::<std::collections::HashSet<_>>();
        controls.anime_profiles = libraries
            .iter()
            .filter(|l| {
                l.enabled
                    && !l.private
                    && matches!(
                        l.family,
                        LibraryFamily::Movies | LibraryFamily::Series
                    )
                    && profiles.contains(&l.id.0)
            })
            .map(|l| l.id)
            .collect();
    }
    let value = Directory {
        controls: Some(controls),
        withheld,
        access: corpus.verification_snapshot(chrono::Utc::now()),
        libraries,
    };
    success(&corpus, value, MAX_DIRECTORY_BYTES)
}

fn require(
    permissions: &UserPermissions,
    permission: &str,
) -> Result<(), StatusCode> {
    if permissions.has_role("admin") || permissions.has_permission(permission) {
        Ok(())
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

async fn register(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Extension(author): Extension<Author>,
    Extension(session): Extension<SessionScope>,
    Json(request): Json<RegisterLibrary>,
) -> Result<Response, StatusCode> {
    if session != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }
    let (current, library) =
        create_library(&state, &corpus, &permissions, author, &request).await?;
    success(&current, library, MAX_PAGE_BYTES)
}

async fn create_library(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    permissions: &UserPermissions,
    author: Author,
    request: &RegisterLibrary,
) -> Result<(AuthorizedCorpus, CatalogLibrary), StatusCode> {
    require(permissions, permissions::LIBRARIES_CREATE)?;
    if request.watch_for_changes {
        require(permissions, permissions::LIBRARIES_SCAN)?;
    }
    let source = management::source(state, request.family)?;
    let base = source.validate(&request.roots)?;
    let repo = repository(state).by(author);
    let library = repo.register(corpus, base, request).await.map_err(status)?;
    // Creating a library advances the corpus generation even for an account
    // with access to all ordinary libraries.
    let current = state
        .unit_of_work()
        .content_access
        .resolve_corpus(corpus.account_id())
        .await
        .map_err(status)?;
    if request.watch_for_changes {
        let source = repo
            .scan_source(&current, library.id)
            .await
            .map_err(status)?;
        if state
            .scan_control()
            .orchestrator()
            .watch_catalog(source, tools(state))
            .await
            .is_err()
        {
            tracing::warn!(library_id=%library.id,"catalog watch pending restart");
        }
    }
    Ok((current, library))
}

async fn membership(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(author): Extension<Author>,
    Extension(session): Extension<SessionScope>,
    Json(request): Json<SetMembership>,
) -> Result<StatusCode, StatusCode> {
    if session != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }
    if !state.config().media.catalog_rehearsal {
        return Err(StatusCode::NOT_FOUND);
    }
    repository(&state)
        .by(author)
        .set_membership(&corpus, &request)
        .await
        .map_err(status)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn scan(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Extension(author): Extension<Author>,
    Path(id): Path<Uuid>,
    Extension(session): Extension<SessionScope>,
) -> Result<Response, StatusCode> {
    if session != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }
    require(&permissions, permissions::LIBRARIES_SCAN)?;
    let source = repository(&state)
        .scan_source(&corpus, LibraryId(id))
        .await
        .map_err(status)?;
    let report = state
        .scan_control()
        .orchestrator()
        .scan_catalog(&source, tools(&state))
        .await
        .map_err(status)?;
    record_scan(&state, &author, LibraryId(id), ScanCommand::Start, None)
        .await
        .map_err(status)?;
    success(&corpus, report, MAX_PAGE_BYTES)
}

macro_rules! operation {
    ($name:ident,$input:ty,$max:expr) => {
        async fn $name(
            State(state): State<AppState>,
            Extension(corpus): Extension<AuthorizedCorpus>,
            Json(request): Json<$input>,
        ) -> Result<Response, StatusCode> {
            let value = repository(&state)
                .$name(&corpus, &request)
                .await
                .map_err(status)?;
            success(&corpus, value, $max)
        }
    };
}
operation!(page, PageRequest, MAX_PAGE_BYTES);
operation!(grid, GridRequest, MAX_PAGE_BYTES);
operation!(changes, ChangesRequest, MAX_PAGE_BYTES);
operation!(children, ChildrenRequest, MAX_PAGE_BYTES);
async fn open(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Json(request): Json<OpenRequest>,
) -> Result<Response, StatusCode> {
    require(&permissions, permissions::MEDIA_STREAM)?;
    let value = repository(&state)
        .open(&corpus, &request)
        .await
        .map_err(status)?;
    success(&corpus, value, MAX_MANIFEST_BYTES)
}
async fn open_personal(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Json(request): Json<PersonalOpen>,
) -> Result<Response, StatusCode> {
    require(&permissions, permissions::MEDIA_STREAM)?;
    let plan = repository(&state)
        .open_personal(&corpus, &request)
        .await
        .map_err(status)?;
    success(&corpus, plan, MAX_MANIFEST_BYTES)
}

async fn open_playlist(
    State(state): State<AppState>,
    Extension(user): Extension<ferrex_core::domain::users::user::User>,
    Extension(device_session_id): Extension<Option<Uuid>>,
    Extension(auth): Extension<
        crate::handlers::users::auth::middleware::ValidatedAuthSessionContext,
    >,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Json(request): Json<PlaylistOpen>,
) -> Result<Response, StatusCode> {
    require(&permissions, permissions::MEDIA_STREAM)?;
    let device = super::channels::authenticated_client_device(
        &state,
        &user,
        device_session_id,
    )
    .await
    .map_err(|_| StatusCode::FORBIDDEN)?;
    let groups = state.context().remote().party_progress;
    if !groups
        .accepts_order(
            &state,
            corpus.account_id(),
            device,
            auth.session_id,
            Some(request.occurrence),
        )
        .await
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let seat = groups
        .listener(corpus.account_id(), device, auth.session_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let plan = repository(&state)
        .open_playlist(&corpus, &request, seat)
        .await
        .map_err(status)?;
    if !groups.listening_lease(
        corpus.account_id(),
        device,
        seat.occurrence,
        plan.lease.as_ref().ok_or(StatusCode::NOT_FOUND)?.id,
    ) {
        return Err(StatusCode::CONFLICT);
    }
    success(&corpus, plan, MAX_MANIFEST_BYTES)
}

async fn save_position(
    State(state): State<AppState>,
    Extension(auth): Extension<
        crate::handlers::users::auth::middleware::ValidatedAuthSessionContext,
    >,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Json(request): Json<ScopedPosition>,
) -> Result<Response, StatusCode> {
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let seat = request.evidence.as_ref().and_then(|event| {
        state.context().remote().party_progress.playlist_seat(
            corpus.account_id(),
            event.lease,
            auth.session_id,
        )
    });
    let value = repository(&state)
        .save_screen(&corpus, &request.command, request.evidence.as_ref(), seat)
        .await
        .map_err(status)?;
    if session == SessionScope::Full
        && let Some(evidence) = request.evidence
    {
        let target = request.command.bookmark.target;
        listens::dispatch(
            &state,
            &corpus,
            target.library,
            Some((target, evidence.lease, false)),
        );
    }
    success(&corpus, value, MAX_PAGE_BYTES)
}

async fn discovery(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<CatalogDiscoveryRequest>,
) -> Result<Response, StatusCode> {
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let entries = repository(&state)
        .discover(&corpus, &request)
        .await
        .map_err(status)?;
    success(&corpus, entries, MAX_PAGE_BYTES)
}

/// A previous player can still use its private lists and imported files.
/// It cannot prompt before joining or honor an independent history policy.
/// This is presentation negotiation. All authority checks are server-side.
#[derive(serde::Deserialize)]
struct PlaylistClient {
    listening: Option<u8>,
}

async fn working_order(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Json(request): Json<OrderRequest>,
) -> Result<Response, StatusCode> {
    if session != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let reply = repository(&state)
        .working_order(&corpus, request.action)
        .await
        .map_err(status)?;
    success(&corpus, reply, MAX_PAGE_BYTES)
}

async fn play_queue(
    axum::extract::Query(client): axum::extract::Query<PlaylistClient>,
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Json(request): Json<QueueRequest>,
) -> Result<Response, StatusCode> {
    if session != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let value = repository(&state)
        .play_queue(&corpus, request.library, &request.action)
        .await
        .map_err(status)?;
    if client.listening != Some(1)
        && let QueueResponse::Window(window) = &value
        && window.playlist.is_some_and(|p| !p.record_listens)
    {
        return success(&corpus, QueueResponse::Empty, MAX_PAGE_BYTES);
    }
    success(&corpus, value, MAX_PAGE_BYTES)
}

async fn playlists(
    axum::extract::Query(client): axum::extract::Query<PlaylistClient>,
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Json(request): Json<PlaylistRequest>,
) -> Result<Response, StatusCode> {
    if session != SessionScope::Full && !request.action.read_only() {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let (value, retired) = repository(&state)
        .playlist_update(
            &corpus,
            request.library,
            &request.action,
            client.listening == Some(1),
        )
        .await
        .map_err(status)?;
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
    success(&corpus, value, MAX_PAGE_BYTES)
}

async fn video_watch(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Json(request): Json<VideoWatchRequest>,
) -> Result<Response, StatusCode> {
    if session != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }
    let result = repository(&state)
        .video_watch(&corpus, &request)
        .await
        .map_err(status)?;
    if result.confirmation.is_none() && result.changed > 0 {
        crate::handlers::users::watch_status_handlers::stale_after_identified_commit(
            &state,
            corpus.account_id(),
        )
        .await;
    }
    success(&corpus, result, MAX_PAGE_BYTES)
}

async fn edit_viewer(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Extension(permissions): Extension<UserPermissions>,
    Json(request): Json<ViewerRequest>,
) -> Result<Response, StatusCode> {
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let mut value = repository(&state)
        .edit_viewer(&corpus, &request.edit)
        .await
        .map_err(status)?;
    subsonic::rooms::offer(&state, &corpus, session, &permissions, &mut value)
        .await;
    success(&corpus, value, MAX_PAGE_BYTES)
}

async fn music_covers(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Extension(permissions): Extension<UserPermissions>,
    Json(request): Json<MusicCoverRequest>,
) -> Result<Response, StatusCode> {
    if session != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }
    require(&permissions, permissions::LIBRARIES_UPDATE)?;
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let options = repository(&state)
        .music_covers(
            &corpus,
            &request,
            crate::infra::config::music_cover_archive(state.config()),
        )
        .await
        .map_err(status)?;
    success(&corpus, options, MAX_PAGE_BYTES)
}

async fn detail(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Extension(permissions): Extension<UserPermissions>,
    Json(target): Json<ItemRef>,
) -> Result<Response, StatusCode> {
    let mut value = repository(&state)
        .detail(&corpus, target)
        .await
        .map_err(status)?;
    subsonic::rooms::offer(&state, &corpus, session, &permissions, &mut value)
        .await;
    success(&corpus, value, MAX_PAGE_BYTES)
}

async fn collection_video(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(media): Json<ferrex_core::types::MediaID>,
) -> Result<Response, StatusCode> {
    let repo = repository(&state);
    let Some(target) = repo
        .collection_video(&corpus, media)
        .await
        .map_err(status)?
    else {
        return Err(StatusCode::NOT_FOUND);
    };
    let value = repo.detail(&corpus, target).await.map_err(status)?;
    if value.collection_video != Some(*media.as_uuid()) {
        return Err(StatusCode::NOT_FOUND);
    }
    success(&corpus, value, MAX_PAGE_BYTES)
}

async fn video_selection(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Json(request): Json<VideoSelection>,
) -> Result<Response, StatusCode> {
    require(&permissions, permissions::MEDIA_STREAM)?;
    let repo = repository(&state);
    let manifest = repo
        .selected_video(&corpus, request)
        .await
        .map_err(status)?;
    let mut detail = repo
        .detail(&corpus, manifest.target)
        .await
        .map_err(status)?;
    detail.renditions.retain(|r| {
        r.available
            && r.edition == manifest.edition
            && r.rendition == manifest.rendition
    });
    if detail.renditions.len() != 1
        || detail.summary.known_kind() != Some(request.kind())
    {
        return Err(StatusCode::NOT_FOUND);
    }
    // Open still mints an independent lease. Recheck the selection on that
    // returned manifest before the renderer takes over.
    success(&corpus, detail, MAX_PAGE_BYTES)
}
