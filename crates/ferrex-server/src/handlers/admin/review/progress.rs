//! Resolve a title once for an explicit progress preview. Authorization
//! and the current items are checked before an ID can leave the server.
use super::*;
use ferrex_core::{
    api::types::catalog::{
        ProgressChange, ProgressPreview, ProgressReview, ProgressSource,
    },
    database::repositories::catalog::progress_links::{
        MAX_PROGRESS_LOOKUPS, Verified, Verify,
    },
    domain::{
        content_access::AuthorizedCorpus,
        scan::actors::provider::evidence::Subject,
    },
    error::MediaError,
    infra::media::providers::{ProviderError, TmdbApiProvider},
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn rejected(e: MediaError) -> AppError {
    match e {
        MediaError::NotFound(_) => gone(),
        MediaError::InvalidMedia(_) => {
            AppError::bad_request("Select published releases in one library.")
        }
        MediaError::Conflict(ref why)
            if why == "watch_state_initialization_required" =>
        {
            AppError::conflict(
                "An account still needs watch history initialization. Keep its history separate for now.",
            )
        }
        MediaError::Database(sqlx::Error::Database(db))
            if matches!(db.code().as_deref(), Some("40001" | "40P01")) =>
        {
            AppError::conflict(
                "Watch progress changed while confirming. Preview again.",
            )
        }
        MediaError::Conflict(_) | MediaError::RetryableTransaction(_) => {
            AppError::conflict(
                "The preview expired or the selection, assignments or watch progress changed. Preview again.",
            )
        }
        _ => unrecorded(e),
    }
}

pub async fn handle(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(author): Extension<Author>,
    Json(request): Json<ProgressReview>,
) -> Answer<ProgressPreview> {
    if crate::infra::demo_mode::is_demo_mode(&state) {
        return Err(AppError::conflict(
            "Changes are unavailable on the demo server.",
        ));
    }
    if !crate::infra::config::catalog_features(state.config()).anime {
        return Err(gone());
    }
    let store = crate::handlers::catalog::repository(&state).by(author);
    let mut proofs = BTreeMap::new();
    if request.change == ProgressChange::Merge && request.confirm.is_none() {
        let queries = store
            .progress_lookups(&corpus, &request)
            .await
            .map_err(rejected)?;
        if !queries.is_empty() {
            let allowed =
                matches!(&request.source, ProgressSource::Profile { .. })
                    || metadata::lookup_choice(
                        &state,
                        request.library,
                        store
                            .anime_lookup(
                                &corpus,
                                ferrex_core::api::types::catalog::LibraryId(
                                    request.library,
                                ),
                            )
                            .await
                            .map_err(rejected)?,
                    )
                    .enabled();
            let unavailable = || {
                AppError::conflict(
                    "Could not verify the exact TMDB releases. Check the provider settings and preview again.",
                )
            };
            let provider = state
                .discovery_tmdb()
                .filter(|_| allowed)
                .ok_or_else(unavailable)?;
            proofs = tokio::time::timeout(
                std::time::Duration::from_secs(25),
                verify(&provider, queries),
            )
            .await
            .ok()
            .flatten()
            .ok_or_else(unavailable)?;
        }
    }
    let page = store
        .review_progress(&corpus, request, proofs)
        .await
        .map_err(rejected)?;
    Ok(Json(ApiResponse::success(page)))
}

async fn verify(
    service: &TmdbApiProvider,
    queries: BTreeSet<Verify>,
) -> Option<BTreeMap<Verify, Verified>> {
    let mut checked = BTreeMap::new();
    let mut seasons = HashMap::new();
    let mut calls = 0;
    // A preview is a finite, reviewer-directed request. Never crawl whole shows.
    for query in queries {
        match query {
            Verify::Movie { id } => {
                calls += 1;
                if calls > MAX_PROGRESS_LOOKUPS {
                    return None;
                }
                let (entry, _) =
                    match service.review_title(Subject::Film, id).await {
                        Ok(title) => title,
                        Err(ProviderError::NotFound) => continue,
                        Err(_) => return None,
                    };
                if entry.title.tmdb_id == id {
                    checked.insert(
                        query,
                        Verified {
                            title: entry.title.name,
                            episode: None,
                        },
                    );
                }
            }
            Verify::Episode {
                series,
                season,
                number,
                id,
            } => {
                let list = match seasons.entry((series, season)) {
                    std::collections::hash_map::Entry::Occupied(entry) => {
                        entry.into_mut()
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        calls += 1;
                        if calls > MAX_PROGRESS_LOOKUPS {
                            return None;
                        }
                        entry.insert(
                            match service.review_season(series, season).await {
                                Ok(found) => found,
                                Err(ProviderError::NotFound) => vec![],
                                Err(_) => return None,
                            },
                        )
                    }
                };
                let mut at = list.iter().filter(|e| {
                    e.season_number == season && e.episode_number == number
                });
                let Some(entry) = at.next() else {
                    continue;
                };
                if at.next().is_some()
                    || id.is_some_and(|wanted| entry.id != wanted)
                    || list.iter().filter(|e| e.id == entry.id).count() != 1
                {
                    continue;
                }
                checked.insert(
                    query,
                    Verified {
                        title: entry.name.clone(),
                        episode: Some(entry.id),
                    },
                );
            }
        }
    }
    Some(checked)
}
