use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{Extension, Json, extract::State};
use ferrex_core::{
    api::{
        ApiResponse,
        types::search::{GlobalSearchRequest, GlobalSearchResponse},
    },
    domain::content_access::AuthorizedCorpus,
    player_prelude::{MediaID, MediaQuery, MediaWithStatus, User},
};

const DEFAULT_SEARCH_LIMIT: usize = 50;
const MAX_SEARCH_LIMIT: usize = 100;

pub async fn global_search_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<GlobalSearchRequest>,
) -> AppResult<Json<ApiResponse<GlobalSearchResponse>>> {
    let page = state
        .unit_of_work()
        .query
        .global_search(&request, &corpus)
        .await?;
    check_search_authority(&state, &corpus).await?;
    Ok(Json(ApiResponse::success(page)))
}

/// Compatibility adapter. Request scope may narrow the server authority only.
pub async fn query_media_handler(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(mut query): Json<MediaQuery>,
) -> AppResult<Json<ApiResponse<Vec<MediaWithStatus>>>> {
    query.user_context = Some(user.id);
    clamp_query_limit(&mut query);
    let requested = query
        .filters
        .library_ids
        .iter()
        .copied()
        .map(ferrex_core::types::LibraryId)
        .collect::<Vec<_>>();
    query.filters.library_ids = corpus
        .intersect_libraries(&requested)
        .iter()
        .map(|id| id.0)
        .collect();
    if query.filters.library_ids.is_empty() {
        return Ok(Json(ApiResponse::success(Vec::new())));
    }
    if query.expression.is_some() {
        let results = state
            .unit_of_work()
            .query
            .query_media_authorized(&query, &corpus)
            .await?;
        check_search_authority(&state, &corpus).await?;
        return Ok(Json(ApiResponse::success(results)));
    }
    if let Some(search) = &query.search {
        // Search-specific projection applies every filter before grouping and
        // pagination. Preserve this legacy endpoint's flat matched-ID shape.
        let mut request = GlobalSearchRequest::new(&search.text);
        request.fields = search.fields.clone();
        request.fuzzy = search.fuzzy;
        request.filters = query.filters.clone();
        request.page_size = MAX_SEARCH_LIMIT;
        let ids = state
            .unit_of_work()
            .query
            .global_search_media_ids(
                &request,
                &corpus,
                query.pagination.offset,
                query.pagination.limit,
            )
            .await?;
        let mut results = Vec::new();
        for id in ids {
            let watch_status = match id {
                MediaID::Movie(id) => {
                    state
                        .unit_of_work()
                        .query
                        .get_movie_watch_status(user.id, &id)
                        .await?
                }
                MediaID::Episode(id) => {
                    state
                        .unit_of_work()
                        .query
                        .get_episode_watch_status(user.id, &id)
                        .await?
                }
                _ => None,
            };
            results.push(MediaWithStatus { id, watch_status });
        }
        check_search_authority(&state, &corpus).await?;
        return Ok(Json(ApiResponse::success(results)));
    }
    let results = state.unit_of_work().query.query_media(&query).await?;
    check_search_authority(&state, &corpus).await?;
    Ok(Json(ApiResponse::success(results)))
}

/// Public search is not an authorized catalog entry point.
pub async fn query_media_public_handler(
    State(_state): State<AppState>,
    Json(_query): Json<MediaQuery>,
) -> AppResult<Json<ApiResponse<Vec<MediaWithStatus>>>> {
    Err(AppError::unauthorized("Sign in to search the catalog"))
}

fn clamp_query_limit(query: &mut MediaQuery) {
    query.pagination.limit = if query.pagination.limit == 0 {
        DEFAULT_SEARCH_LIMIT
    } else {
        query.pagination.limit.min(MAX_SEARCH_LIMIT)
    };
}

async fn check_search_authority(
    state: &AppState,
    captured: &AuthorizedCorpus,
) -> AppResult<()> {
    let current = state
        .unit_of_work()
        .content_access
        .resolve_corpus(captured.account_id())
        .await?;
    if current.server_id() != captured.server_id()
        || current.policy_revision() != captured.policy_revision()
        || current.corpus_revision() != captured.corpus_revision()
    {
        return Err(ferrex_core::error::MediaError::Conflict(
            "Search access changed; retry the search".into(),
        )
        .into());
    }
    Ok(())
}
