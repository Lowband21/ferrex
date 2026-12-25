//! Authenticated catalog protocol. The schema handshake applies to JSON,
//! artwork, and range delivery. The latter two never enter the gzip layer.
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

mod delivery;
mod management;

pub fn routes(state: AppState) -> Router<AppState> {
    let orders = middleware::from_fn(to_the_end);
    Router::new()
        .route(
            route::LIBRARIES,
            get(directory).post(register).layer(orders.clone()),
        )
        .route(
            route::MANAGE,
            post(management::manage).layer(orders.clone()),
        )
        .route(route::MEMBERSHIP, put(membership))
        .route(route::SCAN, post(scan).layer(orders))
        .route(route::PAGE, post(page))
        .route(route::CHANGES, post(changes))
        .route(route::CHILDREN, post(children))
        .route(route::DETAIL, post(detail))
        .route(route::OPEN, post(open))
        .route(route::POSITION, post(save_position))
        .route(route::ARTWORK, get(delivery::artwork))
        .route(route::RESOURCE, get(delivery::resource))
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
    let mut response = if !state.config().media.catalog_rehearsal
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

fn repository(state: &AppState) -> PostgresCatalogRepository {
    PostgresCatalogRepository::new(state.postgres().pool().clone())
}
fn tools(state: &AppState) -> MediaTools {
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
    let libraries = state
        .unit_of_work()
        .libraries
        .catalog_directory(&corpus)
        .await
        .map_err(status)?;
    let controls =
        management::controls(&state, &corpus, &permissions, session).await?;
    let value = Directory {
        controls: Some(controls),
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
    Json(request): Json<RegisterLibrary>,
) -> Result<Response, StatusCode> {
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
    let base = state
        .config()
        .media
        .root
        .as_deref()
        .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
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
    Json(request): Json<SetMembership>,
) -> Result<StatusCode, StatusCode> {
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
) -> Result<Response, StatusCode> {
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
async fn save_position(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<ScopedPosition>,
) -> Result<Response, StatusCode> {
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let value = repository(&state)
        .save_position(&corpus, &request.command)
        .await
        .map_err(status)?;
    success(&corpus, value, MAX_PAGE_BYTES)
}

async fn detail(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(target): Json<ItemRef>,
) -> Result<Response, StatusCode> {
    let value = repository(&state)
        .detail(&corpus, target)
        .await
        .map_err(status)?;
    success(&corpus, value, MAX_PAGE_BYTES)
}
