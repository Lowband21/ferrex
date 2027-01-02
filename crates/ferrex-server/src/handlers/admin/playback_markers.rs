//! Review and background work share the library-management permission.
//! The repository also scopes every request to the reader's live libraries.
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
};
use ferrex_core::{
    api::types::{
        ApiResponse,
        playback::markers::{
            EditMarkers, MarkerLibrary, MarkerMaintenance, MarkerReview,
            MarkerStatus,
        },
    },
    database::repositories::playback_markers::PlaybackMarkers,
    domain::users::user::User,
    error::MediaError,
};
use serde::Deserialize;
use uuid::Uuid;

type Answer<T> = AppResult<Json<ApiResponse<T>>>;

#[derive(Debug, Deserialize)]
pub struct Page {
    q: Option<String>,
    after: Option<Uuid>,
    #[serde(default)]
    failed: bool,
}

fn store(state: &AppState) -> PlaybackMarkers {
    PlaybackMarkers::new(state.postgres().pool().clone())
}

fn answer<T>(r: Result<T, MediaError>) -> Answer<T> {
    match r {
        Ok(value) => Ok(Json(ApiResponse::success(value))),
        Err(MediaError::NotFound(_)) => {
            Err(AppError::not_found("The video or library is unavailable."))
        }
        Err(MediaError::Conflict(_)) => Err(AppError::conflict(
            "The video or its markers changed. Refresh before editing.",
        )),
        Err(MediaError::InvalidMedia(_)) => Err(AppError::bad_request(
            "Check the marker times, selected example or library settings.",
        )),
        Err(error) => Err(AppError::internal_logged(
            "The playback markers cannot be accessed.",
            error,
        )),
    }
}

#[derive(Debug, Deserialize)]
pub struct Visible {
    files: Option<String>,
}

fn visible(files: Option<String>) -> Result<Vec<Uuid>, MediaError> {
    let Some(files) = files.filter(|f| !f.is_empty()) else {
        return Ok(Vec::new());
    };
    let invalid = || MediaError::InvalidMedia("marker_page_size".into());
    if files.len() > 50 * 37 {
        return Err(invalid());
    }
    files
        .split(',')
        .enumerate()
        .map(|(i, s)| {
            if i >= 50 {
                return Err(invalid());
            }
            Uuid::parse_str(s).map_err(|_| invalid())
        })
        .collect()
}

pub async fn status(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(library): Path<Uuid>,
    Query(page): Query<Visible>,
) -> Answer<MarkerStatus> {
    let files = match visible(page.files) {
        Ok(files) => files,
        Err(e) => return answer(Err(e)),
    };
    let (worker, current) = state.playbacks().marker_worker.snapshot();
    answer(
        store(&state)
            .status(user.id, library, &files, worker, current)
            .await,
    )
}

async fn overview(
    state: &AppState,
    account: Uuid,
    library: Uuid,
    page: Page,
) -> Result<MarkerLibrary, MediaError> {
    let store = store(state);
    let mut data = store
        .library_page(
            account,
            library,
            page.q.as_deref(),
            page.after,
            page.failed,
        )
        .await?;
    let files = data.files.iter().map(|f| f.file_id).collect::<Vec<_>>();
    let (worker, current) = state.playbacks().marker_worker.snapshot();
    let status = store
        .status(account, library, &files, worker, current)
        .await?;
    // A fast scan or another console may have updated the queue while
    // the catalog counts were being read. Prefer the later snapshot.
    data.policy = status.policy.clone();
    data.queued = status.pending();
    data.failed = status.failed;
    data.status = Some(status);
    Ok(data)
}

pub async fn library(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(library): Path<Uuid>,
    Query(page): Query<Page>,
) -> Answer<MarkerLibrary> {
    answer(overview(&state, user.id, library, page).await)
}

pub async fn maintain(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(library): Path<Uuid>,
    Query(page): Query<Page>,
    Json(request): Json<MarkerMaintenance>,
) -> Answer<MarkerLibrary> {
    if let Err(e) = PlaybackMarkers::validate_search(page.q.as_deref()) {
        return answer(Err(e));
    }
    let store = store(&state);
    if let Err(e) = store.maintain(user.id, library, request).await {
        return answer(Err(e));
    }
    state.playbacks().marker_worker.wake.notify_one();
    answer(overview(&state, user.id, library, page).await)
}

pub async fn file(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(file): Path<Uuid>,
) -> Answer<MarkerReview> {
    answer(store(&state).review(user.id, file, None).await)
}

pub async fn edit(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(file): Path<Uuid>,
    Json(change): Json<EditMarkers>,
) -> Answer<MarkerReview> {
    answer(store(&state).review(user.id, file, Some(change)).await)
}

pub async fn edge(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(file): Path<Uuid>,
    Json(request): Json<
        ferrex_core::api::types::playback::markers::EdgeRequest,
    >,
) -> AppResult<axum::response::Response> {
    use axum::response::IntoResponse;
    #[cfg(target_os = "linux")]
    {
        let edge = audition::read(&state, user.id, file, request).await?;
        Ok((
            [(axum::http::header::CACHE_CONTROL, "private, no-store")],
            Json(ApiResponse::success(edge)),
        )
            .into_response())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (state, user, file, request);
        Err(AppError::not_found(
            "Marker previews are unavailable on this server.",
        ))
    }
}

#[cfg(target_os = "linux")]
mod audition {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use ferrex_core::{
        api::types::playback::markers::{EdgeRequest, MarkerEdge},
        database::repositories::playback_markers::{
            ReviewSource, source_stamp,
        },
        domain::users::rbac::permissions::{LIBRARIES_UPDATE, MEDIA_STREAM},
        infra::media::catalog_file,
    };
    use ferrex_transcode::alignment::markers::{Audition, audition};
    use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};

    fn unavailable() -> AppError {
        AppError::not_found(
            "This boundary is unavailable. Check the selected file.",
        )
    }

    async fn source(
        state: &AppState,
        account: Uuid,
        file: Uuid,
        revision: Uuid,
    ) -> AppResult<ReviewSource> {
        let rights = state
            .unit_of_work()
            .rbac
            .get_user_permissions(account)
            .await
            .map_err(|_| unavailable())?;
        if !rights.allows(LIBRARIES_UPDATE) || !rights.allows(MEDIA_STREAM) {
            return Err(AppError::forbidden(
                "You need permission to stream and edit this library.",
            ));
        }
        store(state)
            .review_source(account, file, revision)
            .await
            .map_err(|_| unavailable())
    }

    fn pack(
        file_id: Uuid,
        request: EdgeRequest,
        sample: Audition,
    ) -> AppResult<MarkerEdge> {
        if sample.frames.len() > 9
            || sample.audio.as_ref().is_some_and(|s| s.len() > 512_000)
            || sample.to_ms.saturating_sub(sample.from_ms) > 4000
        {
            return Err(unavailable());
        }
        let mut frames = Vec::with_capacity(sample.frames.len());
        for (position, rgb) in sample.frames {
            if rgb.len() != 192 * 108 * 3 {
                return Err(unavailable());
            }
            let mut jpeg = Vec::new();
            JpegEncoder::new_with_quality(&mut jpeg, 84)
                .encode(&rgb, 192, 108, ExtendedColorType::Rgb8)
                .map_err(|_| unavailable())?;
            frames.push((position, STANDARD.encode(jpeg)));
        }
        Ok(MarkerEdge {
            file_id,
            revision: request.revision,
            at_ms: request.at_ms,
            from_ms: sample.from_ms,
            to_ms: sample.to_ms,
            frames,
            audio: sample.audio.map(|wave| STANDARD.encode(wave)),
        })
    }

    pub(super) async fn read(
        state: &AppState,
        account: Uuid,
        file: Uuid,
        request: EdgeRequest,
    ) -> AppResult<MarkerEdge> {
        let input = source(state, account, file, request.revision).await?;
        if request.at_ms > input.duration_ms {
            return Err(unavailable());
        }
        let mut checked = None;
        for root in &input.roots {
            let Ok(root) = tokio::fs::canonicalize(root).await else {
                continue;
            };
            let Ok(relative) = input.path.strip_prefix(&root) else {
                continue;
            };
            let observed = catalog_file::observe(&root, relative)
                .await
                .map_err(|_| unavailable())?;
            checked = Some(
                catalog_file::open_checked(&root, relative, &observed)
                    .await
                    .map_err(|_| unavailable())?
                    .into_std()
                    .await,
            );
            break;
        }
        let checked = checked.ok_or_else(unavailable)?;
        let metadata = checked.metadata().map_err(|_| unavailable())?;
        if source_stamp(&input.path, &metadata) != input.stamp {
            return Err(unavailable());
        }
        let sample = audition(
            state.inspector().marker_tools(),
            &checked,
            input.duration_ms,
            request.at_ms,
        )
        .await
        .map_err(|_| unavailable())?;
        let result =
            tokio::task::spawn_blocking(move || pack(file, request, sample))
                .await
                .map_err(|_| unavailable())??;
        let verified = source(state, account, file, request.revision).await?;
        if verified.stamp != input.stamp || verified.roots != input.roots {
            return Err(unavailable());
        }
        Ok(result)
    }
}
