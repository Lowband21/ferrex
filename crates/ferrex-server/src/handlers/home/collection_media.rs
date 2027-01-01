//! Ordered collection projections are opt-in. Keep ordinary video cards
//! in discovery, and the qualified catalog targets in their original slots.
use super::*;
use ferrex_core::{
    api::types::collections::{CollectionId, CollectionTarget},
    database::repositories::{
        catalog::PostgresCatalogRepository,
        collections::PostgresCollectionRepository,
    },
};

type Window = (Vec<CollectionMember>, Vec<HomeCatalogEntry>);

pub(super) async fn window(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    id: CollectionId,
    revision: u64,
    ordinary: Vec<CollectionMember>,
    limit: usize,
) -> AppResult<Window> {
    let features = crate::infra::config::catalog_features(state.config());
    // Repeated ordinary videos use the same position space even when
    // both catalog families are off. the repository applies their gates.
    let db = state.postgres();
    let pool = db.pool();
    let collections = PostgresCollectionRepository::new(pool.clone());
    let window = collections
        .ordered_home_window(corpus.account_id(), id, revision, features, limit)
        .await?;
    let mut members = Vec::new();
    let mut catalog = Vec::new();
    let mut positions = Vec::new();
    for (target, title) in window {
        let position = members.len() + catalog.len();
        match target {
            CollectionTarget::Video { library, media_id }
                if corpus.permits_library(library) =>
            {
                members.push(CollectionMember::new(
                    media_id,
                    title,
                    position as u32,
                ));
            }
            CollectionTarget::Catalog { target }
                if corpus.permits_library(target.library) =>
            {
                positions.push(position as u16);
                catalog.push(target);
            }
            _ => return Err(AppError::conflict("home_authority_changed")),
        }
    }
    if catalog.is_empty() {
        // Preserve the original evaluator's richer fields for ordinary
        // rule and Browse collections when the two projections coincide.
        if members
            .iter()
            .map(|m| m.media_id)
            .eq(ordinary.iter().map(|m| m.media_id))
        {
            return Ok((ordinary, Vec::new()));
        }
        return Ok((members, Vec::new()));
    }
    let entries = PostgresCatalogRepository::new(pool.clone())
        .with_features(features)
        .collection_window(corpus, &catalog)
        .await?;
    let qualified = positions
        .into_iter()
        .zip(entries)
        .map(|(position, summary)| HomeCatalogEntry { position, summary })
        .collect();
    Ok((members, qualified))
}
