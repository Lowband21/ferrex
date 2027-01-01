//! First-paint metadata for fixed playlists. Work on one authorized directory
//! page in one snapshot. No per-playlist request and no evaluation of a
//! publisher's listening rules simply because someone opened Music.
use super::*;

fn include(
    card: &mut PlaylistCard,
    entry: Option<&OrderedCollectionEntry>,
    id: Uuid,
) {
    let music = entry.and_then(|row| row.music.as_ref());
    let duration = entry
        .filter(|row| {
            row.available
                && row.catalog_kind.as_deref() == Some("music.recording")
        })
        .and_then(|_| music?.duration_ms);
    card.total += 1;
    card.duration_ms = card
        .duration_ms
        .zip(duration)
        .and_then(|(a, b)| a.checked_add(b));
    if let Some(entry) = entry
        && let Some(music) = music
        && (card.lead.is_none()
            || (music.cover_revision.is_some()
                && card
                    .lead
                    .as_ref()
                    .and_then(|e| e.music.as_ref()?.cover_revision)
                    .is_none()))
    {
        card.lead = Some(OrderedCollectionEntry {
            id,
            ..entry.clone()
        });
    }
}

pub(super) async fn fill(
    tx: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    features: CatalogFeatures,
    page: &mut [OrderedCollectionSummary],
) -> Result<()> {
    let (lists, legacy): (Vec<_>, Vec<_>) = page
        .iter()
        .filter(|list| list.playlist && !list.smart)
        .map(|list| (list.collection_id.0, list.library_playlist.map(|l| l.0)))
        .unzip();
    if lists.is_empty() {
        return Ok(());
    }
    // Bound the aggregate work even for an account with hundreds of long
    // imports. Never publish a prefix as a complete count or duration.
    let mut rows = sqlx::query_file!(
        "src/database/repositories/collections/ordered/cards.sql",
        &lists,
        &legacy as &[Option<Uuid>],
        ORDERED_COLLECTION_LIMIT as i64 + 1
    )
    .fetch_all(&mut *tx)
    .await?;
    let cutoff = (rows.len() > ORDERED_COLLECTION_LIMIT)
        .then(|| rows.pop().unwrap().list);
    let mut cards = page
        .iter_mut()
        .filter(|v| {
            v.playlist
                && !v.smart
                && cutoff.is_none_or(|limit| v.collection_id.0 < limit)
        })
        .map(|v| {
            let card = v.card.insert(PlaylistCard {
                total: 0,
                duration_ms: Some(0),
                lead: None,
            });
            (v.collection_id.0, (v.owned == Some(true), card))
        })
        .collect::<HashMap<_, _>>();

    for chunk in rows.chunks(ORDERED_BATCH) {
        let mut items = Vec::with_capacity(chunk.len());
        let mut targets = HashMap::new();
        for row in chunk {
            if !cards.contains_key(&row.list) {
                continue;
            }
            let target = match row.library.map(LibraryId) {
                None => None,
                Some(library) if row.kind == "catalog" => {
                    Some(CollectionTarget::Catalog {
                        target: ItemRef {
                            library,
                            item: ItemId(row.item),
                        },
                    })
                }
                Some(library) => Some(CollectionTarget::Video {
                    library,
                    media_id: channel_source::media_id(&row.kind, row.item)?,
                }),
            };
            items.push((row.list, row.entry, target));
            if let Some(t) = target {
                targets.entry(t).or_insert(row.entry);
            }
        }
        // This is the editor's resolver, including feature gates, user scope,
        // title masks and availability. A hidden occurrence contributes
        // neither to a guest's total nor to their choice of artwork.
        let labels =
            resolve(tx, corpus, features, targets.keys().copied().collect())
                .await?;
        let mut entries = labels
            .into_iter()
            .map(|(target, label)| OrderedCollectionEntry {
                id: targets[&target],
                target: Some(target),
                title: label.title,
                available: label.available,
                catalog_kind: label.catalog_kind,
                music: None,
            })
            .collect::<Vec<_>>();
        super::super::listening::describe(tx, &mut entries).await?;
        let entries = entries
            .into_iter()
            .filter_map(|entry| Some((entry.target?, entry)))
            .collect::<HashMap<_, _>>();
        for (list, id, target) in items {
            let Some((owner, card)) = cards.get_mut(&list) else {
                continue;
            };
            let shown = target.and_then(|t| entries.get(&t));
            if *owner || shown.is_some() {
                include(card, shown, id);
            }
        }
    }
    for (_, card) in cards.into_values() {
        if card.total == 0 {
            card.duration_ms = None;
        }
    }
    Ok(())
}
