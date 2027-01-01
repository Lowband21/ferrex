//! Use the same authorized download client, encrypted store, quality and
//! cancellation path as an individual item. Publish only a complete order.
use super::*;
use ferrex_core::api::types::{
    catalog::{ItemRef, MAX_QUEUE_ITEMS},
    collections::{CollectionId, CollectionTarget, OrderedCollectionPage},
};
use ferrex_player_api::collection_authoring::CollectionAuthoringSession;
use std::collections::HashMap;

pub(super) struct Snapshot {
    session: CollectionAuthoringSession,
    id: CollectionId,
    revision: u64,
    observation: String,
}

fn can_pin(page: &OrderedCollectionPage) -> bool {
    !page.entries.is_empty()
        && page.total == page.entries.len()
        && page.entries.iter().all(|item| {
            item.available
                && matches!(item.target, Some(CollectionTarget::Catalog { .. }))
                && matches!(
                    item.catalog_kind.as_deref(),
                    Some(
                        "music.recording"
                            | "music.release"
                            | "tv.season"
                            | "tv.episode"
                            | "film.movie"
                    )
                )
        })
}

pub(crate) fn days(state: &State, page: &OrderedCollectionPage) -> Option<u8> {
    let connection = network(state)?;
    let days = connection
        .directory
        .controls(&connection.grant)
        .ok()?
        .offline_days;
    (days > 0 && can_pin(page)).then_some(days)
}

pub(crate) fn from_order(
    state: &mut State,
    session: CollectionAuthoringSession,
    id: CollectionId,
    revision: u64,
    observation: String,
) -> Task<DomainMessage> {
    let rate = state.catalog.surface.as_ref().and_then(|s| s.audio_kbps);
    begin(
        state,
        Selection::Order(Box::new(Snapshot {
            session,
            id,
            revision,
            observation,
        })),
        rate,
    )
}

impl Snapshot {
    async fn read(&self) -> Option<OrderedCollectionPage> {
        self.session.ordered(self.id).await.ok().filter(|p| {
            p.collection_id == self.id
                && p.revision == self.revision
                && p.observation == self.observation
                && can_pin(p)
        })
    }

    pub(super) async fn save(
        self,
        net: &Network,
        store: &Arc<SavedLibrary>,
        kbps: Option<u16>,
        job: &Transfer,
    ) -> Option<()> {
        let page = self.read().await?;
        let mut keys = Vec::with_capacity(page.total);
        let mut downloaded = HashMap::<ItemRef, String>::new();
        let mut expanded = HashMap::<ItemRef, Vec<ItemRef>>::new();
        for row in &page.entries {
            if job.cancelled() || !net.current() {
                return None;
            }
            let CollectionTarget::Catalog { target } = row.target? else {
                return None;
            };
            let sequence = if matches!(
                row.catalog_kind.as_deref(),
                Some("music.release" | "tv.season")
            ) {
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    expanded.entry(target)
                {
                    let scheme = if row.catalog_kind.as_deref()
                        == Some("music.release")
                    {
                        Some("album")
                    } else {
                        None
                    };
                    let batch = super::super::order_bridge::expand(
                        net.directory.clone(),
                        net.connection.clone(),
                        target,
                        scheme,
                        None,
                    )
                    .await?;
                    slot.insert(
                        batch
                            .entries
                            .into_iter()
                            .map(|e| e.target.reference)
                            .collect(),
                    );
                }
                expanded.get(&target)?.as_slice()
            } else {
                std::slice::from_ref(&target)
            };
            if sequence.is_empty()
                || sequence.len() > MAX_QUEUE_ITEMS - keys.len()
            {
                return None;
            }
            for &item in sequence {
                if job.cancelled()
                    || !net.current()
                    || item.library != target.library
                {
                    return None;
                }
                let key = match downloaded.entry(item) {
                    std::collections::hash_map::Entry::Occupied(slot) => {
                        slot.get().clone()
                    }
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        let subject = CatalogTarget {
                            library: item.library.0.to_string(),
                            item: item.item.0.to_string(),
                        };
                        let key =
                            net.save_item(store, &subject, kbps, job).await?;
                        slot.insert(key.clone());
                        key
                    }
                };
                keys.push(key);
            }
        }
        // Reject a concurrent edit, smart refresh, audience or history change.
        // A failed renewal leaves the last committed playlist and slot intact.
        let checked = self.read().await?;
        if checked.record_listens != page.record_listens
            || checked.library_playlist != page.library_playlist
            || job.cancelled()
            || !net.current()
        {
            return None;
        }
        let name = page.title;
        let id = self.id.0.to_string();
        let record = page.record_listens;
        let origin = page.library_playlist;
        transfer::access(store, move |s| match origin {
            Some(list) => {
                s.save_order(list.library.0.to_string(), id, name, keys, record)
            }
            None => s.save_collection(id, name, keys, record),
        })
        .await
    }
}
