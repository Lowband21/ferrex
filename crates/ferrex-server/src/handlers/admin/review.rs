//! Looking at files without a title or with a doubtful one, and deciding
//! about them.

mod metadata;
pub(crate) use metadata::{MusicBrainz, anime_directory, lookup_choice};
pub mod progress;

use crate::infra::{
    app_state::AppState,
    author::unrecorded,
    errors::{AppError, AppResult},
    review::{self, art},
};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use ferrex_console::review::{
    Candidate, Case, Decided, Decision, Effect, Group, Review,
};
use ferrex_core::{
    api::types::ApiResponse,
    database::repositories::reviews::Reader,
    domain::{server_changes::Author, users::user::User},
};
use serde::Deserialize;
use uuid::Uuid;

type Answer<T> = AppResult<Json<ApiResponse<T>>>;

fn gone() -> AppError {
    AppError::not_found("It is not here any more")
}

#[derive(Debug, Deserialize)]
pub struct Page {
    #[serde(default)]
    group: Group,
    library: Option<Uuid>,
    after: Option<String>,
}

/// What waits in a group, and how much waits in all of them.
pub async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(page): Query<Page>,
) -> Answer<Review> {
    let reader = Reader {
        account: user.id,
        library: page.library,
    };
    let after = page.after.as_deref();
    let review = review::read(&state, reader, page.group, after).await;
    let review = review.map_err(|error| {
        AppError::internal_logged("The review cannot be read", error)
    })?;
    Ok(Json(ApiResponse::success(review)))
}

/// Everything about one of them.
pub async fn case(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
) -> Answer<Case> {
    one_case(&state, user.id, &id, None).await
}

/// The normal GET does not consult external services.
pub async fn compare_shoko(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    Json(version): Json<i64>,
) -> Answer<Case> {
    one_case(&state, user.id, &id, Some(version)).await
}

async fn one_case(
    state: &AppState,
    account: Uuid,
    id: &str,
    consult: Option<i64>,
) -> Answer<Case> {
    let case = review::case(state, account, id).await;
    let case = case.map_err(|error| {
        AppError::internal_logged("The file cannot be looked up", error)
    })?;
    let (mut case, release) = case.ok_or_else(gone)?;
    let release = release
        .filter(|one| metadata::comparison::configured(state, one.library));
    case.shoko = release.as_ref().map(|one| one.version);
    if let Some(observed) = consult {
        let release = release
            .filter(|one| one.version == observed)
            .ok_or_else(gone)?;
        let evidence =
            metadata::comparison::check(state, account, &release).await;
        case.story.push_str("\n\n");
        case.story.push_str(evidence.as_deref().unwrap_or("Shoko could not verify one accessible release. Check the managed folder, title and numbering before deciding."));
    }
    Ok(Json(ApiResponse::success(case)))
}

#[derive(Debug, Deserialize)]
pub struct Search {
    #[serde(rename = "for")]
    pub(super) text: String,
}

/// Titles that somebody could have in mind for it.
pub async fn search(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    Query(search): Query<Search>,
) -> Answer<Vec<Candidate>> {
    let found = review::search(&state, user.id, &id, &search.text).await;
    let found = found.map_err(|error| {
        AppError::internal_logged("TMDB does not answer", error)
    })?;
    Ok(Json(ApiResponse::success(found.ok_or_else(gone)?)))
}

#[derive(Debug, Deserialize)]
pub struct Chosen {
    tmdb: u64,
}

/// What it would change to choose a title.
pub async fn effect(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    Query(chosen): Query<Chosen>,
) -> Answer<Effect> {
    let effect = review::effect(&state, user.id, &id, chosen.tmdb).await;
    let effect = effect.map_err(|error| {
        AppError::internal_logged("The title cannot be looked up", error)
    })?;
    Ok(Json(ApiResponse::success(effect.ok_or_else(gone)?)))
}

/// Carries out what somebody decided about one or more of them.
pub async fn decide(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Json(decision): Json<Decision>,
) -> Answer<Decided> {
    let decided = review::decide(&state, &user, &author, decision).await;
    let decided = decided.map_err(unrecorded)?;
    Ok(Json(ApiResponse::success(decided)))
}

/// A picture of a title that somebody can choose.
pub async fn picture(
    State(state): State<AppState>,
    Path((size, name)): Path<(String, String)>,
) -> AppResult<Response> {
    let cache = state.config().cache.review();
    let picture = art::picture(&cache, &size, &name).await;
    let picture = picture
        .ok_or_else(|| AppError::not_found("There is no such picture"))?;
    // Another picture has another name.
    let forever = "private, max-age=31536000, immutable";
    let headers = [
        (header::CACHE_CONTROL, HeaderValue::from_static(forever)),
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static(art::kind(&name)),
        ),
    ];
    Ok((headers, picture).into_response())
}

/// Review overlays are authorized like the existing Decide action. The
/// library is checked again inside the transaction, including on preview.
pub async fn local(
    State(state): State<AppState>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Extension(author): Extension<Author>,
    Json(request): Json<ferrex_core::api::types::catalog::ReviewLocalRequest>,
) -> Answer<ferrex_core::api::types::catalog::LocalReviewPage> {
    use ferrex_core::error::MediaError;
    if crate::infra::demo_mode::is_demo_mode(&state) {
        return Err(AppError::conflict(
            "Changes are unavailable on the demo server.",
        ));
    }
    let store = crate::handlers::catalog::repository(&state).by(author);
    let result = metadata::review(&state,&store,&corpus,request).await.map_err(|e| match e {
            MediaError::NotFound(_) => gone(),
            MediaError::Conflict(ref why) if why=="separate_watch_history_first"=>
                AppError::conflict("Preview and confirm separation of the linked watch history before changing this match."),
            MediaError::Conflict(_) | MediaError::RetryableTransaction(_) =>
                AppError::conflict("The selection changed. Reload the files and preview again."),
            MediaError::InvalidMedia(_) => AppError::bad_request("Check the entered fields and selection."),
            _ => unrecorded(e),
        })?;
    Ok(Json(ApiResponse::success(result)))
}

/// List and decide cached comparisons. Review never contacts MusicBrainz.
pub async fn music(
    State(state): State<AppState>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Extension(author): Extension<Author>,
    Json(request): Json<ferrex_console::review::music::Request>,
) -> Answer<ferrex_console::review::music::Page> {
    use ferrex_core::error::MediaError;
    if crate::infra::demo_mode::is_demo_mode(&state) {
        return Err(AppError::conflict(
            "Music Review is unavailable on the demo server.",
        ));
    }
    let repo = crate::handlers::catalog::repository(&state).by(author);
    let mut page=repo.review_music(&corpus,&request).await.map_err(|e|match e {
        MediaError::NotFound(_)=>gone(),
        MediaError::InvalidMedia(_)=>AppError::bad_request("Check the album or artist filter."),
        MediaError::Conflict(_) | MediaError::RetryableTransaction(_) =>
            AppError::conflict("The album changed. Reload Music Review before choosing a release."),
        MediaError::Database(sqlx::Error::Database(db))
            if matches!(db.code().as_deref(), Some("40001" | "40P01")) =>
            AppError::conflict("The album changed. Reload Music Review before choosing a release."),
        _=>unrecorded(e)
    })?;
    if !crate::infra::config::music_cover_archive(state.config()) {
        for album in &mut page.items {
            album.cover = None;
        }
    }
    Ok(Json(ApiResponse::success(page)))
}

/// Admin-only route. Neither browsing nor deciding matches sends a probe.
pub async fn music_reference(
    State(state): State<AppState>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Json(request): Json<ferrex_console::review::music::Reference>,
) -> Answer<ferrex_console::review::albums::ReferenceReport> {
    if crate::infra::demo_mode::is_demo_mode(&state) {
        return Err(AppError::conflict(
            "Music checks are unavailable on the demo server.",
        ));
    }
    let repo = crate::handlers::catalog::repository(&state);
    let started = std::time::Instant::now();
    let report = metadata::reference(&repo, &corpus, request.library)
        .await
        .map_err(|e| match e {
            ferrex_core::error::MediaError::NotFound(_) => gone(),
            _ => unrecorded(e),
        })?;
    Ok(Json(ApiResponse::success(
        ferrex_console::review::albums::ReferenceReport {
            status: report,
            elapsed_ms: Some(
                started.elapsed().as_millis().min(u64::MAX as u128) as u64,
            ),
        },
    )))
}
