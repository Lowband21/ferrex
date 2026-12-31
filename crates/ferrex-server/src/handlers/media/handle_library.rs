use anyhow::Context;
use axum::{
    body::Bytes,
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    http::header,
    response::{IntoResponse, Json, Response},
};
use ferrex_core::database::{
    repositories::{known_titles, library::PostgresLibraryRepository},
    repository_ports::library::LibraryRepository,
};
use ferrex_core::domain::content_access::AuthorizedCorpus;
use ferrex_core::domain::server_changes::{Author, Change, Target};
use ferrex_core::domain::users::{rbac, user::User};
use ferrex_core::error::MediaError;
use ferrex_core::query::types::{SortBy, SortOrder};
use ferrex_core::types::{
    Library, LibraryId, LibraryReference, Media, MediaID,
};
use ferrex_core::{
    api::types::{
        ApiResponse, CreateLibraryRequest, FetchMediaRequest,
        FilterIndicesRequest, IndicesResponse, LibraryMediaResponse,
        ResetLibraryRequest, ResetLibraryResult, ScanCommandAcceptedResponse,
        ScanRunMode, ScanStartDisposition, UpdateLibraryRequest,
    },
    types::LibraryType,
};
use ferrex_flatbuffers::{
    FLATBUFFERS_MIME,
    conversions::{batch_data::MOVIE_BATCH_MAX_MOVIES, library as fb_library},
};
use rkyv::rancor::Error as RkyvError;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::handlers::scan::record::{ScanCommand, record_scan};
use crate::infra::{
    app_state::AppState,
    content_negotiation::{AcceptedFormat, RKYV_OCTET_STREAM_MIME, WireFormat},
    demo_mode,
    errors::AppError,
    folders,
};

use ferrex_core::domain::scan::orchestration::LibraryActorConfig;
use futures::{StreamExt, TryStreamExt, stream};
use once_cell::sync::Lazy;
use sqlx::PgPool;

const MIN_SCAN_INTERVAL_MINUTES: u32 = 1;

static LIBRARY_MAINTENANCE_LOCK: Lazy<tokio::sync::Mutex<()>> =
    Lazy::new(|| tokio::sync::Mutex::new(()));

async fn require_library_permission(
    state: &AppState,
    user: &User,
    permission: &str,
) -> Result<(), StatusCode> {
    let permissions = state
        .unit_of_work()
        .rbac
        .get_user_permissions(user.id)
        .await
        .map_err(|err| {
            error!(user_id = %user.id, error = %err, "failed to load library permissions");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    if permissions.has_permission(permission) || permissions.has_role("admin") {
        Ok(())
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

/// For changes that `author` goes on record for.
fn libraries_by(state: &AppState, author: Author) -> PostgresLibraryRepository {
    PostgresLibraryRepository::new(state.postgres().pool().clone()).by(author)
}

/// The scan runs whether or not it could be recorded.
fn warn_unrecorded(recorded: Result<(), MediaError>) {
    if let Err(err) = recorded {
        warn!("A scan was started, but not recorded: {err}");
    }
}

fn actor_config_for_library(
    state: &AppState,
    library: &Library,
) -> LibraryActorConfig {
    LibraryActorConfig {
        library: LibraryReference {
            id: library.id,
            name: library.name.clone(),
            library_type: library.library_type,
            paths: library.paths.clone(),
        },
        root_paths: library.paths.clone(),
        max_outstanding_jobs: state
            .config()
            .scanner
            .library_actor_max_outstanding_jobs,
    }
}

/// Stop runtime producers before deleting library-owned data. If persistence
/// rejects the delete, restore the actor/watch configuration so the library is
/// not left present-but-inert.
pub(crate) async fn delete_library_with_runtime_cleanup(
    state: &AppState,
    author: &Author,
    library_id: LibraryId,
) -> Result<(), String> {
    let _maintenance_guard = LIBRARY_MAINTENANCE_LOCK.lock().await;
    let libraries = libraries_by(state, author.clone());
    let library = libraries
        .get_library(library_id)
        .await
        .map_err(|err| {
            format!("Failed to load library before deletion: {err}")
        })?
        .ok_or_else(|| "Library not found".to_string())?;
    let orchestrator = state.scan_control().orchestrator();
    let actor_config = actor_config_for_library(state, &library);

    orchestrator
        .unregister_library(&actor_config, library.watch_for_changes)
        .await
        .map_err(|err| format!("Failed to stop library scan runtime: {err}"))?;

    if let Err(delete_error) = libraries.delete_library(library_id).await {
        let restore_result = orchestrator
            .register_library(actor_config, library.watch_for_changes)
            .await;

        return match restore_result {
            Ok(()) => Err(format!("Delete failed: {delete_error}")),
            Err(restore_error) => Err(format!(
                "Delete failed: {delete_error}; scan runtime restoration also failed: {restore_error}"
            )),
        };
    }

    state.scan_control().forget_library(library_id).await;
    Ok(())
}

/// Ends all scans and watchers, and has `work` done, which deletes every
/// library. If it fails, they are looked after again.
pub(crate) async fn with_libraries_at_rest(
    state: &AppState,
    work: impl Future<Output = anyhow::Result<()>>,
) -> anyhow::Result<()> {
    let _maintenance_guard = LIBRARY_MAINTENANCE_LOCK.lock().await;
    let libraries = state.unit_of_work().libraries.list_libraries().await?;
    let orchestrator = state.scan_control().orchestrator();
    let mut resting = Vec::new();
    let mut done = Ok(());
    for library in &libraries {
        let config = actor_config_for_library(state, library);
        let watch = library.watch_for_changes;
        done = orchestrator.unregister_library(&config, watch).await;
        if done.is_err() {
            break;
        }
        resting.push((config, watch));
    }
    let done = match done {
        Ok(()) => work.await,
        Err(error) => Err(error).context("a scan cannot be stopped"),
    };
    for (config, watch) in resting {
        let id = config.library.id;
        if done.is_ok() {
            state.scan_control().forget_library(id).await;
        } else if let Err(error) =
            orchestrator.register_library(config, watch).await
        {
            error!(%id, %error, "cannot look after the library again");
        }
    }
    done
}

async fn completed_reset_library(
    pool: &PgPool,
    operation_id: Uuid,
) -> Result<Option<LibraryId>, String> {
    sqlx::query_scalar!(
        r#"
        SELECT library_id
        FROM library_maintenance_operations
        WHERE operation_id = $1
          AND operation = 'reset'
        "#,
        operation_id,
    )
    .fetch_optional(pool)
    .await
    .map(|library_id| library_id.map(LibraryId))
    .map_err(|err| format!("Failed to load reset operation: {err}"))
}

async fn reset_library_data(
    pool: &PgPool,
    author: &Author,
    library_id: LibraryId,
    operation_id: Uuid,
) -> Result<bool, String> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| format!("Failed to begin library reset: {err}"))?;

    sqlx::query!(
        r#"SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text, 0))"#,
        library_id.0,
    )
    .execute(&mut *tx)
    .await
    .map_err(|err| format!("Failed to lock library reset operation: {err}"))?;

    if let Some(existing_library_id) = sqlx::query_scalar!(
        r#"
        SELECT library_id
        FROM library_maintenance_operations
        WHERE operation_id = $1
          AND operation = 'reset'
        "#,
        operation_id,
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| format!("Failed to replay library reset: {err}"))?
    {
        if existing_library_id != library_id.0 {
            return Err(format!(
                "Reset operation {operation_id} belongs to another library"
            ));
        }
        tx.commit()
            .await
            .map_err(|err| format!("Failed to finish reset replay: {err}"))?;
        return Ok(false);
    }

    let found = known_titles::start_over(&mut tx, library_id)
        .await
        .map_err(|err| format!("Failed to empty the library: {err}"))?;
    if !found {
        return Err("Library not found".to_string());
    }

    sqlx::query!(
        r#"
        INSERT INTO library_maintenance_operations (
            operation_id,
            library_id,
            operation
        )
        VALUES ($1, $2, 'reset')
        "#,
        operation_id,
        library_id.0,
    )
    .execute(&mut *tx)
    .await
    .map_err(|err| format!("Failed to record library reset: {err}"))?;
    let name = sqlx::query_scalar!(
        "SELECT name FROM libraries WHERE id = $1 FOR UPDATE",
        library_id.0,
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| format!("Failed to record library reset: {err}"))?;
    let change = Change::new(
        "library.reset",
        Target::library(library_id, &name),
        format!("Erased what was known about the files in {name}"),
    );
    author
        .record(&mut *tx, change)
        .await
        .map_err(|err| format!("Failed to record library reset: {err}"))?;

    tx.commit()
        .await
        .map_err(|err| format!("Failed to commit library reset: {err}"))?;
    Ok(true)
}

pub(crate) async fn reset_library_with_runtime_cleanup(
    state: &AppState,
    author: &Author,
    library_id: LibraryId,
    operation_id: Uuid,
) -> Result<ResetLibraryResult, String> {
    let _maintenance_guard = LIBRARY_MAINTENANCE_LOCK.lock().await;
    let postgres = state.postgres();
    let pool = postgres.pool();
    let libraries = state.unit_of_work().libraries.clone();

    if let Some(existing_library_id) =
        completed_reset_library(pool, operation_id).await?
        && existing_library_id != library_id
    {
        return Err(format!(
            "Reset operation {operation_id} belongs to another library"
        ));
    }

    let library = libraries
        .get_library(library_id)
        .await
        .map_err(|err| format!("Failed to load library before reset: {err}"))?
        .ok_or_else(|| "Library not found".to_string())?;
    let actor_config = actor_config_for_library(state, &library);
    let reset_already_completed =
        completed_reset_library(pool, operation_id).await?.is_some();

    if !reset_already_completed {
        state
            .scan_control()
            .orchestrator()
            .unregister_library(&actor_config, library.watch_for_changes)
            .await
            .map_err(|err| {
                format!("Failed to stop library scan runtime: {err}")
            })?;
    }

    let applied = match reset_library_data(
        pool,
        author,
        library_id,
        operation_id,
    )
    .await
    {
        Ok(applied) => applied,
        Err(reset_error) => {
            if !reset_already_completed {
                let restore_result = state
                    .scan_control()
                    .orchestrator()
                    .register_library(actor_config, library.watch_for_changes)
                    .await;
                return match restore_result {
                    Ok(()) => Err(reset_error),
                    Err(restore_error) => Err(format!(
                        "{reset_error}; scan runtime restoration also failed: {restore_error}"
                    )),
                };
            }
            return Err(reset_error);
        }
    };

    if applied {
        state.scan_control().forget_library(library_id).await;
        // What sources have of it comes back as well.
        state.origins().changed();
    }

    let restored_library = libraries
        .get_library(library_id)
        .await
        .map_err(|err| format!("Failed to load reset library: {err}"))?
        .ok_or_else(|| "Reset library was not restored".to_string())?;
    state
        .scan_control()
        .orchestrator()
        .register_library(
            actor_config_for_library(state, &restored_library),
            restored_library.watch_for_changes,
        )
        .await
        .map_err(|err| {
            format!("Failed to restore library scan runtime: {err}")
        })?;

    let scan = if restored_library.enabled {
        let accepted = state
            .scan_control()
            .start_library_scan(
                library_id,
                Some(operation_id),
                ScanRunMode::Manual,
            )
            .await
            .map_err(|err| {
                format!(
                    "Library data reset completed, but the fresh scan could not be started: {err}"
                )
            })?;
        if accepted.disposition == ScanStartDisposition::Created {
            let command = ScanCommand::Start;
            warn_unrecorded(
                record_scan(
                    state,
                    author,
                    library_id,
                    command,
                    Some(&accepted),
                )
                .await,
            );
        }
        Some(ScanCommandAcceptedResponse {
            scan_id: accepted.scan_id,
            correlation_id: accepted.correlation_id,
            status: accepted.status.into(),
            mode: accepted.mode,
            idempotency_key: accepted.idempotency_key,
            run_key: accepted.run_key,
            disposition: accepted.disposition,
        })
    } else {
        None
    };

    Ok(ResetLibraryResult { library_id, scan })
}

pub async fn get_library_media_util(
    state: &AppState,
    library: LibraryReference,
) -> Result<LibraryMediaResponse, StatusCode> {
    let media = match state
        .unit_of_work()
        .media_refs
        .get_library_media_references(library.id, library.library_type)
        .await
    {
        Ok(media) => media,
        Err(e) => {
            warn!("Failed to get library movies: {}", e);
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };
    Ok(LibraryMediaResponse { library, media })
}

/// Get all references for a library (lightweight, no TMDB metadata)
pub async fn get_library_media_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(library_id): Path<Uuid>,
) -> impl IntoResponse {
    if !corpus.permits_library(LibraryId(library_id)) {
        return Err(StatusCode::NOT_FOUND);
    }

    if demo_mode::is_demo_mode(&state)
        && !demo_mode::is_demo_library(&LibraryId(library_id))
    {
        return Err(StatusCode::NOT_FOUND);
    }

    info!("Getting media references for library: {}", library_id);

    // Get library reference
    let library = match state
        .unit_of_work()
        .libraries
        .get_library_reference(library_id)
        .await
    {
        Ok(lib) => lib,
        Err(e) => {
            error!("Failed to get library reference: {}", e);
            return Err(StatusCode::NOT_FOUND);
        }
    };

    let response = get_library_media_util(&state, library).await?;

    info!(
        "Found {} media items for library {}",
        response.media.len(),
        library_id
    );

    // Serialize to rkyv format
    match rkyv::to_bytes::<rkyv::rancor::Error>(&response) {
        Ok(bytes) => Ok::<_, StatusCode>(Bytes::from(bytes.into_vec())),
        Err(e) => {
            error!("Failed to serialize response with rkyv: {:?}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

pub async fn get_libraries_with_media_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    AcceptedFormat(response_format): AcceptedFormat,
) -> Result<Response, StatusCode> {
    let request_started = Instant::now();
    let uow = state.unit_of_work();

    let refs_started = Instant::now();
    let libraries = uow
        .libraries
        .video_references_in(&corpus)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let libraries = demo_mode::filter_library_references(&state, libraries);
    let refs_elapsed = refs_started.elapsed();

    // Library snapshots can be expensive: each library has a potentially large
    // media reference list. Previously this handler performed sequential I/O
    // which can easily exceed the player's 30s reqwest timeout.
    //
    // Fetch in limited parallelism to reduce tail latency without stampeding
    // the database.
    let fetch_started = Instant::now();
    let parallelism: usize = 4;
    let results: Result<Vec<Option<Library>>, StatusCode> =
        stream::iter(libraries.into_iter())
            .map(|library_ref| {
                let uow = Arc::clone(&uow);
                async move {
                    let library = uow
                        .libraries
                        .get_library(library_ref.id)
                        .await
                        .map_err(|e| {
                            error!(
                                "Failed to get library {}: {}",
                                library_ref.id, e
                            );
                            StatusCode::INTERNAL_SERVER_ERROR
                        })?;

                    // Movie and series libraries are bootstrapped via dedicated
                    // snapshot endpoints (`movie-batches` and `series-bundles`).
                    // Keep `/libraries` focused on library metadata so the
                    // snapshot stays small and fast to fetch.
                    if matches!(
                        library_ref.library_type,
                        LibraryType::Movies | LibraryType::Series
                    ) {
                        return Ok::<_, StatusCode>(library.map(|mut l| {
                            l.media = None;
                            l
                        }));
                    }

                    let media = uow
                        .media_refs
                        .get_library_media_references(
                            library_ref.id,
                            library_ref.library_type,
                        )
                        .await
                        .map_err(|e| {
                            error!(
                                "Failed to get library media {}: {}",
                                library_ref.id, e
                            );
                            StatusCode::INTERNAL_SERVER_ERROR
                        })?;

                    Ok::<_, StatusCode>(library.map(|mut l| {
                        l.media = Some(media);
                        l
                    }))
                }
            })
            .buffer_unordered(parallelism)
            .try_collect()
            .await;

    let fetch_elapsed = fetch_started.elapsed();
    let mut library_responses =
        results?.into_iter().flatten().collect::<Vec<_>>();

    // Stable ordering helps caching/consumers and improves debuggability.
    library_responses.sort_by_key(|l| l.id);

    let library_count = library_responses.len();
    let media_count: usize = library_responses
        .iter()
        .map(|l| l.media.as_ref().map(|m| m.len()).unwrap_or(0))
        .sum();

    let serialize_started = Instant::now();
    let (payload_len, response) = match response_format {
        WireFormat::FlatBuffers => {
            let bytes = fb_library::serialize_library_list(&library_responses);
            let payload_len = bytes.len();
            (
                payload_len,
                (
                    [(header::CONTENT_TYPE, FLATBUFFERS_MIME)],
                    Bytes::from(bytes),
                )
                    .into_response(),
            )
        }
        WireFormat::RkyvOctetStream => {
            let bytes =
                match rkyv::to_bytes::<rkyv::rancor::Error>(&library_responses)
                {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        error!(
                            "Failed to serialize response with rkyv: {:?}",
                            e
                        );
                        return Err(StatusCode::INTERNAL_SERVER_ERROR);
                    }
                };
            let payload_len = bytes.len();
            (
                payload_len,
                (
                    [(header::CONTENT_TYPE, RKYV_OCTET_STREAM_MIME)],
                    Bytes::from(bytes.into_vec()),
                )
                    .into_response(),
            )
        }
        WireFormat::Json => (
            0,
            Json(ApiResponse::success(library_responses)).into_response(),
        ),
    };
    let serialize_elapsed = serialize_started.elapsed();

    let total_elapsed = request_started.elapsed();
    info!(
        "Libraries snapshot built: libraries={} media_items={} bytes={} format={:?} refs_elapsed={:?} fetch_elapsed={:?} serialize_elapsed={:?} total_elapsed={:?}",
        library_count,
        media_count,
        payload_len,
        response_format,
        refs_elapsed,
        fetch_elapsed,
        serialize_elapsed,
        total_elapsed
    );

    Ok(response)
}

#[derive(Debug, Deserialize)]
pub struct SortedIdsQuery {
    pub sort: Option<String>,
    pub order: Option<String>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

fn parse_sort_field(s: &str) -> Option<SortBy> {
    match s.to_lowercase().as_str() {
        "title" => Some(SortBy::Title),
        "date_added" | "added" => Some(SortBy::DateAdded),
        "created_at" | "created" => Some(SortBy::CreatedAt),
        "release_date" | "year" => Some(SortBy::ReleaseDate),
        "rating" => Some(SortBy::Rating),
        "popularity" => Some(SortBy::Popularity),
        "runtime" | "duration" => Some(SortBy::Runtime),
        "file_size" | "size" => Some(SortBy::FileSize),
        "resolution" => Some(SortBy::Resolution),
        "bitrate" => Some(SortBy::Bitrate),
        "content_rating" => Some(SortBy::ContentRating),
        _ => None,
    }
}

fn parse_sort_order(s: &str) -> Option<SortOrder> {
    match s.to_lowercase().as_str() {
        "asc" | "ascending" => Some(SortOrder::Ascending),
        "desc" | "descending" => Some(SortOrder::Descending),
        _ => None,
    }
}

/// OFFSET and LIMIT are bound as Postgres bigint, so a value above
/// `i64::MAX` would wrap negative and fail the query.
fn sorted_indices_bounds_fit(
    offset: Option<usize>,
    limit: Option<usize>,
) -> bool {
    offset
        .into_iter()
        .chain(limit)
        .all(|value| i64::try_from(value).is_ok())
}

/// Get presorted media indices for a library (movie libraries supported)
pub async fn get_library_sorted_indices_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(_user): Extension<User>,
    Path(library_id): Path<Uuid>,
    Query(params): Query<SortedIdsQuery>,
) -> impl IntoResponse {
    if !corpus.permits_library(LibraryId(library_id)) {
        return Err(StatusCode::NOT_FOUND);
    }

    info!("Getting presorted IDs for library: {}", library_id);

    // Lookup library reference to get library type
    let library_ref = match state
        .unit_of_work()
        .libraries
        .get_library_reference(library_id)
        .await
    {
        Ok(lib) => lib,
        Err(e) => {
            error!("Failed to get library reference: {}", e);
            return Err(StatusCode::NOT_FOUND);
        }
    };

    // Map sort and order with sensible defaults (default: title asc)
    let sort_field = params
        .sort
        .as_deref()
        .and_then(parse_sort_field)
        .unwrap_or(SortBy::Title);
    let sort_order = params
        .order
        .as_deref()
        .and_then(parse_sort_order)
        .unwrap_or(SortOrder::Ascending);

    if !sorted_indices_bounds_fit(params.offset, params.limit) {
        return Err(StatusCode::BAD_REQUEST);
    }

    // Use the same series video maxima and classification order as Browse.
    if sort_field == SortBy::ContentRating
        || (library_ref.library_type == LibraryType::Series
            && matches!(sort_field, SortBy::Bitrate | SortBy::Resolution))
    {
        use ferrex_core::query::types::MediaTypeFilter;
        let kind = match library_ref.library_type {
            LibraryType::Movies => MediaTypeFilter::Movie,
            LibraryType::Series => MediaTypeFilter::Series,
        };
        let spec = FilterIndicesRequest {
            media_type: Some(kind),
            genres: vec![],
            content_ratings: vec![],
            year_range: None,
            rating_range: None,
            resolution_range: None,
            watch_status: None,
            search: None,
            sort: Some(sort_field),
            order: Some(sort_order),
        };
        let positions = state
            .unit_of_work()
            .indices
            .fetch_filtered_indices_authorized(
                &corpus,
                library_ref.id,
                kind,
                &spec,
            )
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        return respond_with_indices(
            positions
                .into_iter()
                .skip(params.offset.unwrap_or(0))
                .take(params.limit.unwrap_or(usize::MAX))
                .collect(),
        );
    }

    // Only support Movie libraries initially; return 501 for others
    let lib_type = library_ref.library_type;
    if lib_type != LibraryType::Movies {
        warn!(
            "Sorted IDs endpoint currently supports movies only; library {:?} not supported",
            lib_type
        );
        return Err(StatusCode::NOT_IMPLEMENTED);
    }

    let indices = match state
        .unit_of_work()
        .indices
        .fetch_sorted_movie_indices(
            library_ref.id,
            sort_field,
            sort_order,
            params.offset,
            params.limit,
        )
        .await
    {
        Ok(indices) => indices,
        Err(err) => {
            error!(
                "Failed to fetch precomputed positions for library {}: {}",
                library_id, err
            );
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };

    respond_with_indices(indices)
}

pub async fn post_library_filtered_indices_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(user): Extension<User>,
    Path(library_id): Path<Uuid>,
    Json(spec): Json<FilterIndicesRequest>,
) -> impl IntoResponse {
    if !corpus.permits_library(LibraryId(library_id)) {
        return Err(StatusCode::NOT_FOUND);
    }

    info!("Getting filtered indices for library: {}", library_id);

    let library_ref = match state
        .unit_of_work()
        .libraries
        .get_library_reference(library_id)
        .await
    {
        Ok(lib) => lib,
        Err(e) => {
            error!("Failed to get library reference: {}", e);
            return Err(StatusCode::NOT_FOUND);
        }
    };

    let kind = match library_ref.library_type {
        LibraryType::Movies => {
            ferrex_core::query::types::MediaTypeFilter::Movie
        }
        LibraryType::Series => {
            ferrex_core::query::types::MediaTypeFilter::Series
        }
    };

    let indices = match state
        .unit_of_work()
        .indices
        .fetch_filtered_indices_authorized(&corpus, library_ref.id, kind, &spec)
        .await
    {
        Ok(indices) => indices,
        Err(MediaError::InvalidMedia(msg)) => {
            warn!("Rejected filtered indices request: {}", msg);
            if msg.contains("unsupported media type") {
                return Err(StatusCode::NOT_IMPLEMENTED);
            }
            return Err(StatusCode::BAD_REQUEST);
        }
        Err(err) => {
            error!("Failed to execute filtered indices query: {}", err);
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };

    let current = state
        .unit_of_work()
        .content_access
        .resolve_corpus(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if current.server_id() != corpus.server_id()
        || current.policy_revision() != corpus.policy_revision()
        || current.corpus_revision() != corpus.corpus_revision()
    {
        return Err(StatusCode::CONFLICT);
    }
    respond_with_indices(indices)
}

fn respond_with_indices(
    indices: Vec<u32>,
) -> Result<
    ([(axum::http::header::HeaderName, &'static str); 1], Bytes),
    StatusCode,
> {
    let response = IndicesResponse {
        content_version: 1,
        indices,
    };

    match rkyv::to_bytes::<RkyvError>(&response) {
        Ok(bytes) => Ok((
            [(axum::http::header::CONTENT_TYPE, "application/octet-stream")],
            Bytes::from(bytes.into_vec()),
        )),
        Err(e) => {
            error!("Failed to serialize indices response: {:?}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

fn validate_scan_interval(scan_interval_minutes: u32) -> Option<String> {
    (scan_interval_minutes < MIN_SCAN_INTERVAL_MINUTES).then(|| {
        format!(
            "scan_interval_minutes must be at least {MIN_SCAN_INTERVAL_MINUTES} minute"
        )
    })
}

/// A library's movie batch size: above zero and at most
/// [`MOVIE_BATCH_MAX_MOVIES`], so one batch's answer fits iOS's 32 MiB limit.
/// A larger size is refused, not lowered, because Android compares the stored
/// value with what it saved.
fn parse_movie_ref_batch_size(
    value: u32,
) -> Result<ferrex_core::types::ids::MovieReferenceBatchSize, String> {
    if value > MOVIE_BATCH_MAX_MOVIES {
        return Err(format!(
            "Invalid movie_ref_batch_size: must be at most {MOVIE_BATCH_MAX_MOVIES}"
        ));
    }
    ferrex_core::types::ids::MovieReferenceBatchSize::new(value)
        .map_err(|e| format!("Invalid movie_ref_batch_size: {e}"))
}

/// Fetch a specific media item with full metadata from database
/// If metadata is missing (MediaDetailsOption::Endpoint), fetches from TMDB on-demand
pub async fn fetch_media_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<FetchMediaRequest>,
) -> Result<Json<ApiResponse<Media>>, StatusCode> {
    if !corpus.permits_library(request.library_id)
        || !state
            .unit_of_work()
            .content_access
            .ensure_media_access(&corpus, request.media_id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        return Err(StatusCode::NOT_FOUND);
    }

    info!(
        "Fetching media: {:?} from library {}",
        request.media_id, request.library_id
    );

    match request.media_id {
        MediaID::Movie(id) => {
            match state
                .unit_of_work()
                .media_refs
                .get_movie_reference(&id)
                .await
            {
                Ok(movie) => Ok(Json(ApiResponse::success(Media::Movie(
                    Box::new(movie),
                )))),
                Err(e) => {
                    error!("Failed to get movie reference: {}", e);
                    Ok(Json(ApiResponse::error(e.to_string())))
                }
            }
        }
        MediaID::Series(id) => match state
            .unit_of_work()
            .media_refs
            .get_series_reference(&id)
            .await
        {
            Ok(series) => {
                Ok(Json(ApiResponse::success(Media::Series(Box::new(series)))))
            }
            Err(e) => {
                error!("Failed to get series reference: {}", e);
                Ok(Json(ApiResponse::error(e.to_string())))
            }
        },
        MediaID::Season(id) => {
            match state
                .unit_of_work()
                .media_refs
                .get_season_reference(&id)
                .await
            {
                Ok(season) => {
                    // TODO: Implement on-demand season metadata fetching if needed
                    Ok(Json(ApiResponse::success(Media::Season(Box::new(
                        season,
                    )))))
                }
                Err(e) => {
                    error!("Failed to get season reference: {}", e);
                    Ok(Json(ApiResponse::error(e.to_string())))
                }
            }
        }
        MediaID::Episode(id) => {
            match state
                .unit_of_work()
                .media_refs
                .get_episode_reference(&id)
                .await
            {
                Ok(episode) => {
                    // TODO: Implement on-demand episode metadata fetching if needed
                    Ok(Json(ApiResponse::success(Media::Episode(Box::new(
                        episode,
                    )))))
                }
                Err(e) => {
                    error!("Failed to get episode reference: {}", e);
                    Ok(Json(ApiResponse::error(e.to_string())))
                }
            }
        }
    }
}

// Manual TMDB matching for media items
/*
pub async fn manual_match_media_handler(
    State(state): State<AppState>,
    Json(request): Json<ManualMatchRequest>,
) -> Result<Json<ApiResponse<String>>, StatusCode> {
    info!(
        "Manual match request: {:?} to TMDB ID {}",
        request.media_id, request.tmdb_id
    );

    match request.media_id {
        MediaID::Movie(id) => {
            match state.unit_of_work()
                .media_refs
                .update_movie_tmdb_id(&id, request.tmdb_id)
                .await
            {
                Ok(_) => {
                    // Send update event
                    if let Ok(movie) = state.unit_of_work().media_refs.get_movie_reference(&id).await {
                        state.scan_control().publish_media_event(MediaEvent::MovieUpdated { movie });
                    }
                    Ok(Json(ApiResponse::success(
                        "Movie TMDB ID updated".to_string(),
                    )))
                }
                Err(e) => {
                    error!("Failed to update movie TMDB ID: {}", e);
                    Ok(Json(ApiResponse::error(e.to_string())))
                }
            }
        }
        MediaID::Series(id) => {
            match state.unit_of_work()
                .media_refs
                .update_series_tmdb_id(&id, request.tmdb_id)
                .await
            {
                Ok(_) => {
                    // Update all episodes in this series
                    // TODO: This should cascade to seasons and episodes

                    // Send update event
                    if let Ok(series) = state.unit_of_work().media_refs.get_series_reference(&id).await {
                        state.scan_control().publish_media_event(MediaEvent::SeriesUpdated { series });
                    }
                    Ok(Json(ApiResponse::success(
                        "Series TMDB ID updated".to_string(),
                    )))
                }
                Err(e) => {
                    error!("Failed to update series TMDB ID: {}", e);
                    Ok(Json(ApiResponse::error(e.to_string())))
                }
            }
        }
        _ => Ok(Json(ApiResponse::error(
            "Manual matching only supported for movies and series".to_string(),
        ))),
    }
}
*/

/// Get all libraries (without media references)
pub async fn list_libraries_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
) -> Result<Json<ApiResponse<Vec<LibraryReference>>>, StatusCode> {
    info!("Listing all libraries");

    let libraries = state
        .unit_of_work()
        .libraries
        .video_references_in(&corpus)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(ApiResponse::success(
        demo_mode::filter_library_references(&state, libraries),
    )))
}

/// Get a specific library (without media references)
pub async fn get_library_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<LibraryReference>>, StatusCode> {
    if !corpus.permits_library(LibraryId(id)) {
        return Err(StatusCode::NOT_FOUND);
    }

    info!("Getting library: {}", id);

    if demo_mode::is_demo_mode(&state)
        && !demo_mode::is_demo_library(&LibraryId(id))
    {
        return Ok(Json(ApiResponse::error("Library not found".to_string())));
    }

    match state
        .unit_of_work()
        .libraries
        .get_library_reference(id)
        .await
    {
        Ok(library) => Ok(Json(ApiResponse::success(library))),
        Err(e) => {
            error!("Failed to get library: {}", e);
            Ok(Json(ApiResponse::error(e.to_string())))
        }
    }
}

/// The overlap guard compares canonical paths, including for a film root
/// introduced after a private library. Resolve before registering a watcher.
async fn configured_roots(
    state: &AppState,
    paths: Vec<String>,
) -> Result<Vec<PathBuf>, StatusCode> {
    let mut resolved = Vec::with_capacity(paths.len());
    for path in paths {
        let root =
            ferrex_core::infra::media::catalog_file::resolve_configured_root(
                std::path::Path::new(&path),
            )
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        if state
            .broadcast
            .get()
            .await
            .is_some_and(|live| live.overlaps(&root))
        {
            return Err(StatusCode::CONFLICT);
        }
        resolved.push(root);
    }
    Ok(resolved)
}

/// What speaks against the folders of a library if another one has them too. A
/// file can only be in one.
async fn belongs_to_another(
    state: &AppState,
    library: &Library,
) -> Option<String> {
    let all = state.unit_of_work().libraries.list_libraries().await;
    let all = match all {
        Ok(all) => all,
        Err(error) => return Some(error.to_string()),
    };
    let others = all.iter().filter(|other| other.id != library.id);
    let (_, _, mine) = folders::shared(others, &library.paths).await?;
    let folder = mine.display();
    Some(format!("Files in {folder} belong to another library"))
}

/// Create a new library
pub async fn create_library_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Json(request): Json<CreateLibraryRequest>,
) -> Result<Json<ApiResponse<String>>, StatusCode> {
    require_library_permission(
        &state,
        &user,
        rbac::permissions::LIBRARIES_CREATE,
    )
    .await?;
    if demo_mode::is_demo_mode(&state) {
        return Ok(Json(ApiResponse::error(
            "Library creation is disabled in demo mode".to_string(),
        )));
    }

    info!("Creating new library: {}", request.name);

    if let Some(message) = validate_scan_interval(request.scan_interval_minutes)
    {
        return Ok(Json(ApiResponse::error(message)));
    }

    let movie_ref_batch_size =
        match parse_movie_ref_batch_size(request.movie_ref_batch_size) {
            Ok(value) => value,
            Err(message) => return Ok(Json(ApiResponse::error(message))),
        };

    let library = Library {
        id: LibraryId::new(),
        name: request.name,
        library_type: request.library_type,
        paths: configured_roots(&state, request.paths).await?,
        scan_interval_minutes: request.scan_interval_minutes,
        enabled: request.enabled,
        last_scan: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        media: None,
        auto_scan: request.auto_scan,
        watch_for_changes: request.watch_for_changes,
        analyze_on_scan: request.analyze_on_scan,
        max_retry_attempts: request.max_retry_attempts,
        movie_ref_batch_size,
    };
    if let Some(message) = belongs_to_another(&state, &library).await {
        return Ok(Json(ApiResponse::error(message)));
    }

    match add_library(&state, &author, library, request.start_scan, None).await
    {
        Ok(id) => Ok(Json(ApiResponse::success(id.to_string()))),
        Err(error) => Ok(Json(ApiResponse::error(error.message))),
    }
}

/// Stores a new library and starts to look after it. If that fails, nothing
/// is left of it. Returns the id that it has.
pub(crate) async fn add_library(
    state: &AppState,
    author: &Author,
    mut library: Library,
    start_scan: bool,
    anime: Option<bool>,
) -> Result<LibraryId, AppError> {
    let libraries = libraries_by(state, author.clone())
        .with_anime(anime.map(|on| (false, on)));
    let id = libraries.create_library(library.clone()).await?;
    library.id = id;
    let watch = library.watch_for_changes;
    let scan = start_scan && library.enabled;
    let actor_config = actor_config_for_library(state, &library);

    let scans = state.scan_control();
    let registered = scans
        .orchestrator()
        .register_library(actor_config, watch)
        .await;
    if let Err(error) = registered {
        error!(%id, %error, "cannot look after the new library");
        if let Err(error) = libraries.delete_library(id).await {
            error!(%id, %error, "cannot take the new library back");
        }
        return Err(AppError::internal(
            "The server cannot look after these folders. Its log says why",
        ));
    }
    info!(%id, name = library.name, scan, "library created");
    state.connections().look_soon();
    if scan {
        scan_folders(state, author, id).await;
    }
    Ok(id)
}

/// Scans a library that has other folders than before. It has them even if
/// nobody can scan it yet.
async fn scan_folders(state: &AppState, author: &Author, id: LibraryId) {
    match state.scan_control().scan_anew(id).await {
        Ok(scan) if scan.disposition == ScanStartDisposition::Created => {
            let start = ScanCommand::Start;
            warn_unrecorded(
                record_scan(state, author, id, start, Some(&scan)).await,
            );
        }
        // Somebody else has just started one.
        Ok(_) => {}
        Err(error) => warn!(%id, %error, "cannot scan the library yet"),
    }
}

/// Update an existing library
pub async fn update_library_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path(id): Path<String>, // TODO: Use LibraryID directly
    Json(request): Json<UpdateLibraryRequest>,
) -> Result<Json<ApiResponse<String>>, StatusCode> {
    require_library_permission(
        &state,
        &user,
        rbac::permissions::LIBRARIES_UPDATE,
    )
    .await?;

    info!("Updating library: {}", id);

    // Get the existing library
    let uuid = Uuid::parse_str(&id).map_err(|_| StatusCode::BAD_REQUEST)?;
    if state
        .broadcast
        .get()
        .await
        .is_some_and(|live| live.manages(uuid))
    {
        return Err(StatusCode::CONFLICT);
    }

    if demo_mode::is_demo_mode(&state)
        && !demo_mode::is_demo_library(&LibraryId(uuid))
    {
        return Ok(Json(ApiResponse::error("Library not found".to_string())));
    }
    let libraries_repo = state.unit_of_work().libraries.clone();

    let mut library = match libraries_repo.get_library(LibraryId(uuid)).await {
        Ok(Some(lib)) => lib,
        Ok(None) => {
            return Ok(Json(ApiResponse::error(
                "Library not found".to_string(),
            )));
        }
        Err(e) => {
            error!("Failed to get library: {}", e);
            return Ok(Json(ApiResponse::error(e.to_string())));
        }
    };

    let was = library.clone();

    // Update fields if provided
    if let Some(name) = request.name {
        library.name = name;
    }
    if let Some(paths) = request.paths {
        if !paths
            .iter()
            .map(std::path::Path::new)
            .eq(was.paths.iter().map(PathBuf::as_path))
        {
            library.paths = configured_roots(&state, paths).await?;
            if let Some(message) = belongs_to_another(&state, &library).await {
                return Ok(Json(ApiResponse::error(message)));
            }
        }
    }
    if let Some(scan_interval) = request.scan_interval_minutes {
        if let Some(message) = validate_scan_interval(scan_interval) {
            return Ok(Json(ApiResponse::error(message)));
        }
        library.scan_interval_minutes = scan_interval;
    }
    if let Some(enabled) = request.enabled {
        library.enabled = enabled;
    }
    if let Some(auto_scan) = request.auto_scan {
        library.auto_scan = auto_scan;
    }
    if let Some(watch_for_changes) = request.watch_for_changes {
        library.watch_for_changes = watch_for_changes;
    }
    if let Some(analyze_on_scan) = request.analyze_on_scan {
        library.analyze_on_scan = analyze_on_scan;
    }
    if let Some(max_retry_attempts) = request.max_retry_attempts {
        library.max_retry_attempts = max_retry_attempts;
    }
    if let Some(size) = request.movie_ref_batch_size {
        match parse_movie_ref_batch_size(size) {
            Ok(value) => {
                library.movie_ref_batch_size = value;
            }
            Err(message) => return Ok(Json(ApiResponse::error(message))),
        }
    }
    library.updated_at = chrono::Utc::now();

    match change_library(&state, &author, &was, library, None).await {
        Ok(()) => Ok(Json(ApiResponse::success("Library updated".into()))),
        Err(error) => Ok(Json(ApiResponse::error(error.message))),
    }
}

/// Stores a changed library, unless it is no longer as it `was`, and looks
/// after it as it is now.
pub(crate) async fn change_library(
    state: &AppState,
    author: &Author,
    was: &Library,
    library: Library,
    anime: Option<(bool, bool)>,
) -> Result<(), AppError> {
    let (id, watch) = (library.id, library.watch_for_changes);
    let moved = was.paths != library.paths;
    // Its folders can also have changed while it was off.
    let scan = library.enabled && (moved || !was.enabled);
    let actor_config = actor_config_for_library(state, &library);
    let orchestrator = state.scan_control().orchestrator();
    libraries_by(state, author.clone())
        .with_anime(anime)
        .update_library(was, library)
        .await?;
    if moved || was.watch_for_changes != watch {
        orchestrator.unregister_library_watch(id).await;
    }
    if let Err(error) = orchestrator.register_library(actor_config, watch).await
    {
        error!(%id, %error, "cannot look after the changed library");
        return Err(AppError::internal(
            "It is saved, but the server cannot look after its folders. Its \
             log says why",
        ));
    }
    info!(%id, "library changed");
    state.connections().look_soon();
    if scan {
        // Whoever adds a folder waits for what is in it, and what is only in
        // one that is left out has to leave.
        scan_folders(state, author, id).await;
    }
    Ok(())
}

/// Delete a library
pub async fn delete_library_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path(id): Path<String>,
) -> Result<Json<ApiResponse<String>>, StatusCode> {
    require_library_permission(
        &state,
        &user,
        rbac::permissions::LIBRARIES_DELETE,
    )
    .await?;

    info!("Deleting library: {}", id);

    let library_uuid =
        Uuid::parse_str(&id).map_err(|_| StatusCode::BAD_REQUEST)?;

    if demo_mode::is_demo_mode(&state)
        && !demo_mode::is_demo_library(&LibraryId(library_uuid))
    {
        return Ok(Json(ApiResponse::error("Library not found".to_string())));
    }

    if state
        .broadcast
        .get()
        .await
        .is_some_and(|live| live.manages(library_uuid))
    {
        return Err(StatusCode::CONFLICT);
    }
    match delete_library_with_runtime_cleanup(
        &state,
        &author,
        LibraryId(library_uuid),
    )
    .await
    {
        Ok(_) => {
            info!("Library deleted: {}", id);
            Ok(Json(ApiResponse::success("Library deleted".to_string())))
        }
        Err(e) => {
            error!("Failed to delete library: {}", e);
            Ok(Json(ApiResponse::error(e.to_string())))
        }
    }
}

/// Atomically clear what scans found in a library, then start an idempotent
/// fresh scan. The library and what people made with it stay.
pub async fn reset_library_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path(id): Path<String>,
    Json(request): Json<ResetLibraryRequest>,
) -> Result<Json<ApiResponse<ResetLibraryResult>>, StatusCode> {
    require_library_permission(
        &state,
        &user,
        rbac::permissions::LIBRARIES_DELETE,
    )
    .await?;
    require_library_permission(
        &state,
        &user,
        rbac::permissions::LIBRARIES_CREATE,
    )
    .await?;
    require_library_permission(
        &state,
        &user,
        rbac::permissions::LIBRARIES_SCAN,
    )
    .await?;

    let library_id =
        LibraryId(Uuid::parse_str(&id).map_err(|_| StatusCode::BAD_REQUEST)?);
    if demo_mode::is_demo_mode(&state)
        && !demo_mode::is_demo_library(&library_id)
    {
        return Ok(Json(ApiResponse::error("Library not found".to_string())));
    }

    match reset_library_with_runtime_cleanup(
        &state,
        &author,
        library_id,
        request.operation_id,
    )
    .await
    {
        Ok(result) => Ok(Json(ApiResponse::success(result))),
        Err(err) => {
            error!(library_id = %library_id, error = %err, "failed to reset library");
            Ok(Json(ApiResponse::error(err)))
        }
    }
}

#[cfg(test)]
mod reset_tests {
    use super::*;
    use sqlx::Row;

    #[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
    async fn reset_is_idempotent_and_preserves_library_configuration(
        pool: PgPool,
    ) {
        let library_id = Uuid::now_v7();
        let operation_id = Uuid::now_v7();
        let author = Author::default();
        sqlx::query(
            r#"
            INSERT INTO libraries (
                id, name, library_type, paths, scan_interval_minutes, enabled,
                auto_scan, watch_for_changes, analyze_on_scan,
                max_retry_attempts, movie_ref_batch_size
            )
            VALUES ($1, 'Reset Me', 'movies', ARRAY['/media/reset']::varchar[],
                    137, true, false, true, true, 9, 222)
            "#,
        )
        .bind(library_id)
        .execute(&pool)
        .await
        .expect("seed library");
        sqlx::query(
            r#"
            INSERT INTO library_scan_runs (
                scan_id, library_id, mode, correlation_id, status
            )
            VALUES ($1, $2, 'manual', $3, 'running')
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(library_id)
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await
        .expect("seed owned scan data");

        assert!(
            reset_library_data(
                &pool,
                &author,
                LibraryId(library_id),
                operation_id
            )
            .await
            .expect("apply reset")
        );
        assert!(
            !reset_library_data(
                &pool,
                &author,
                LibraryId(library_id),
                operation_id
            )
            .await
            .expect("replay reset")
        );

        let library = sqlx::query(
            r#"
            SELECT name, paths, scan_interval_minutes, enabled, auto_scan,
                   watch_for_changes, analyze_on_scan, max_retry_attempts,
                   movie_ref_batch_size, last_scan
            FROM libraries
            WHERE id = $1
            "#,
        )
        .bind(library_id)
        .fetch_one(&pool)
        .await
        .expect("load restored library");
        assert_eq!(library.get::<String, _>("name"), "Reset Me");
        assert_eq!(
            library.get::<Vec<String>, _>("paths"),
            vec!["/media/reset".to_string()]
        );
        assert_eq!(library.get::<i32, _>("scan_interval_minutes"), 137);
        assert!(library.get::<bool, _>("enabled"));
        assert!(!library.get::<bool, _>("auto_scan"));
        assert!(library.get::<bool, _>("watch_for_changes"));
        assert!(library.get::<bool, _>("analyze_on_scan"));
        assert_eq!(library.get::<i32, _>("max_retry_attempts"), 9);
        assert_eq!(library.get::<i32, _>("movie_ref_batch_size"), 222);
        assert!(
            library
                .get::<Option<chrono::DateTime<chrono::Utc>>, _>("last_scan")
                .is_none()
        );

        let owned_scan_count = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM library_scan_runs WHERE library_id = $1",
        )
        .bind(library_id)
        .fetch_one(&pool)
        .await
        .expect("count reset scan rows");
        assert_eq!(owned_scan_count, 0);

        let recorded = sqlx::query_scalar::<_, String>(
            "SELECT summary FROM server_changes WHERE action = 'library.reset'",
        )
        .fetch_all(&pool)
        .await
        .expect("load recorded resets");
        assert_eq!(
            recorded,
            ["Erased what was known about the files in Reset Me"]
        );
    }
}

#[cfg(test)]
mod movie_ref_batch_size_tests {
    use super::{MOVIE_BATCH_MAX_MOVIES, parse_movie_ref_batch_size};

    /// Android and the API default new libraries to 250, so the cap accepts
    /// it; anything above is refused at create and update.
    #[test]
    fn accepts_sizes_up_to_the_cap_and_refuses_above_it() {
        assert_eq!(
            parse_movie_ref_batch_size(MOVIE_BATCH_MAX_MOVIES)
                .map(|size| size.get()),
            Ok(250)
        );
        assert!(parse_movie_ref_batch_size(1).is_ok());
        assert!(parse_movie_ref_batch_size(0).is_err());
        assert!(
            parse_movie_ref_batch_size(MOVIE_BATCH_MAX_MOVIES + 1).is_err()
        );
    }
}

#[cfg(all(test, target_pointer_width = "64"))]
mod sorted_indices_bounds_tests {
    use super::sorted_indices_bounds_fit;

    #[test]
    fn accepts_bigint_range_and_rejects_values_past_i64_max() {
        let max = i64::MAX as usize;
        assert!(sorted_indices_bounds_fit(None, None));
        assert!(sorted_indices_bounds_fit(Some(0), Some(500)));
        assert!(sorted_indices_bounds_fit(None, Some(max)));
        assert!(!sorted_indices_bounds_fit(Some(max + 1), None));
        assert!(!sorted_indices_bounds_fit(None, Some(usize::MAX)));
    }
}
