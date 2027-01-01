//! Only canonical native collection data crosses the listing boundary.
//! A WorkingOrder, even with the same source and revision, is never input.
use super::*;
use ferrex_core::{
    api::types::catalog::{
        ChildrenRequest, ItemRef, MAX_QUEUE_ITEMS, PAGE_LIMIT,
    },
    api::types::collections::{
        CollectionId, CollectionTarget, OrderedCollectionEntry,
    },
    database::repositories::collections::PostgresCollectionRepository,
};
use ferrex_remote_core::hub::{OrderItem, OrderPlan, OrderSource};

fn selector(entry: OrderedCollectionEntry) -> Option<OrderItem> {
    let (library, item, episode) = match entry.target? {
        CollectionTarget::Video { library, media_id } => {
            let episode = match media_id {
                MediaID::Movie(_) => false,
                MediaID::Episode(_) => true,
                _ => return None,
            };
            (library.0, *media_id.as_uuid(), Some(episode))
        }
        CollectionTarget::Catalog { target } => {
            if !matches!(
                entry.catalog_kind.as_deref(),
                Some(
                    "music.recording"
                        | "film.movie"
                        | "tv.episode"
                        | "personal.video"
                        | "creator.video"
                )
            ) {
                return None;
            }
            (target.library.0, target.item.0, None)
        }
    };
    Some(OrderItem {
        library,
        item,
        episode,
        position_us: 0,
        version: None,
    })
}

/// Reuse the same paged catalog_play_order read as the album view. Its
/// cursor binds the library revision and preserves unavailable placements.
async fn recordings(
    state: &AppState,
    user: &Viewer,
    parent: ItemRef,
    scheme: &str,
    items: &mut Vec<OrderItem>,
) -> Option<()> {
    let repo = crate::handlers::catalog::repository(state);
    let mut request = ChildrenRequest {
        parent,
        scheme: scheme.into(),
        cursor: None,
        limit: PAGE_LIMIT,
    };
    loop {
        let children = repo.children(&user.corpus, &request).await.ok()?;
        if children.entries.is_empty()
            || items.len() + children.entries.len() > MAX_QUEUE_ITEMS
        {
            return None;
        }
        for entry in children.entries {
            items.push(OrderItem {
                library: entry.child.library.0,
                item: entry.child.item.0,
                episode: None,
                version: None,
                position_us: 0,
            });
        }
        request.cursor = children.next;
        if request.cursor.is_none() {
            return Some(());
        }
    }
}

pub(super) async fn eligible(
    state: &AppState,
    user: &Viewer,
    source: OrderSource,
) -> Look<bool> {
    let Some((owner, public)) = source.listed else {
        return Ok(true);
    };
    let collection = source.collection.ok_or(No::Refused)?;
    let grant = crate::handlers::catalog::repository(state)
        .group_listing(&user.corpus, source.owner, collection, None)
        .await?;
    Ok(grant == (source.record_history, owner, public))
}

pub(super) async fn start(
    state: &AppState,
    user: &Viewer,
    collection: Uuid,
    revision: u64,
) -> Option<OrderPlan> {
    if !user.can_host {
        return None;
    }
    let owner = user.corpus.account_id();
    let version = i64::try_from(revision).ok()?;
    let (record_history, author, public) =
        crate::handlers::catalog::repository(state)
            .group_listing(&user.corpus, owner, collection, Some(version))
            .await
            .ok()?;
    let source = OrderSource {
        programme: None,
        owner,
        collection: Some(collection),
        revision: Some(version),
        station: None,
        listed: Some((author, public)),
        record_history,
    };
    let repo =
        PostgresCollectionRepository::new(state.postgres().pool().clone());
    let features = crate::infra::config::catalog_features(state.config());
    let mut items = Vec::new();
    let mut observation = None;
    let mut offset = 0;
    loop {
        let page = repo
            .ordered_page(owner, CollectionId(collection), offset, features)
            .await
            .ok()?;
        if page.access.is_some()
            || !page.shared_source
            || page.record_listens != record_history
            || page.revision != revision
            || page.entries.is_empty()
            || observation.get_or_insert(page.observation.clone())
                != &page.observation
        {
            return None;
        }
        offset += page.entries.len();
        for entry in page.entries {
            if items.len() >= MAX_QUEUE_ITEMS {
                return None;
            }
            match (entry.target?, entry.catalog_kind.as_deref()) {
                (
                    CollectionTarget::Catalog { target },
                    Some("music.release"),
                ) => {
                    recordings(state, user, target, "album", &mut items).await?
                }
                (
                    CollectionTarget::Catalog { target },
                    Some("music.artist"),
                ) => {
                    recordings(state, user, target, "songs", &mut items).await?
                }
                (CollectionTarget::Video { library, media_id }, _)
                    if matches!(
                        media_id,
                        MediaID::Season(_) | MediaID::Series(_)
                    ) =>
                {
                    let episodes = crate::handlers::catalog::repository(state)
                        .group_episodes(&user.corpus, library, media_id)
                        .await
                        .ok()?;
                    if items.len() + episodes.len() > MAX_QUEUE_ITEMS {
                        return None;
                    }
                    for (item, file) in episodes {
                        items.push(OrderItem {
                            library: library.0,
                            item,
                            episode: Some(true),
                            version: Some(file),
                            position_us: 0,
                        });
                    }
                }
                _ => items.push(selector(entry)?),
            }
        }
        match page.next {
            Some(n) if n == offset && n < page.total => continue,
            None if offset == page.total => break,
            _ => return None,
        }
    }
    if !eligible(state, user, source).await.ok()? {
        return None;
    }
    Some(OrderPlan {
        programme: None,
        prior_session: None,
        index: 0,
        items: items.into(),
        source,
        wrap: false,
        repeat_one: false,
    })
}
