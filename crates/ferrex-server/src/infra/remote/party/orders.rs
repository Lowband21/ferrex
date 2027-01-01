//! An invitation shares one clock and a sequence of authorized cuts. A
//! collection is read as its owner. Guests receive no collection capability.
use super::*;
use ferrex_core::api::types::catalog::{
    EntryStart, Extent, ItemId, ItemRef, LibraryId, Manifest, PlayTarget,
    QueueMedia, QueueRepeat, VideoSelection, WorkingOrder, playlist_file,
};
use ferrex_remote_core::{
    hub::{
        ChannelGrant, OrderCheck, OrderGrant, OrderItem, OrderPlan, OrderSource,
    },
    party::PlaylistLink,
};

fn plan(owner: Uuid, order: WorkingOrder, play: Uuid) -> Option<OrderPlan> {
    if !order.valid()
        || order
            .cursor
            .as_ref()
            .is_none_or(|c| c.finished || c.play != play)
    {
        return None;
    }
    let index = order.current_index()?;
    let source = order.source.as_ref();
    let source = OrderSource {
        listed: None,
        owner,
        collection: source.and_then(|s| s.collection),
        revision: source.and_then(|s| s.revision),
        station: source.and_then(|s| s.station),
        record_history: source.is_none_or(|s| s.record_history),
    };
    let items = order
        .entries
        .into_iter()
        .map(|e| OrderItem {
            library: e.target.reference.library.0,
            item: e.target.reference.item.0,
            version: e.target.version,
            episode: match e.target.kind {
                QueueMedia::Episode => Some(true),
                QueueMedia::Movie => Some(false),
                QueueMedia::Catalog => None,
            },
            position_us: match e.start {
                EntryStart::Beginning => 0,
                EntryStart::Resume(ms) => ms.saturating_mul(1000),
            },
        })
        .collect();
    Some(OrderPlan {
        prior_session: None,
        index,
        source,
        items,
        repeat_one: order.repeat == QueueRepeat::One,
        wrap: order.repeat == QueueRepeat::All,
    })
}

fn target(entry: OrderItem) -> PlayTarget {
    PlayTarget {
        reference: ItemRef {
            library: LibraryId(entry.library),
            item: ItemId(entry.item),
        },
        version: entry.version,
        kind: match entry.episode {
            None => QueueMedia::Catalog,
            Some(true) => QueueMedia::Episode,
            Some(false) => QueueMedia::Movie,
        },
    }
}

async fn source_access(state: &AppState, source: OrderSource) -> Look<()> {
    if source.collection.is_none() && source.station.is_none() {
        return Ok(());
    }
    let owner = viewer(state, source.owner).await?;
    if source.listed.is_some() {
        return (owner.can_host
            && listed::eligible(state, &owner, source).await?)
            .then_some(())
            .ok_or(No::Refused);
    }
    let source = ferrex_core::api::types::catalog::OrderSource {
        collection: source.collection,
        revision: source.revision,
        station: source.station,
        record_history: source.record_history,
    };
    crate::handlers::catalog::repository(state)
        .group_source(&owner.corpus, source)
        .await
        .map_err(No::from)
}

async fn cut(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    entry: OrderItem,
    record_history: bool,
    play: Uuid,
) -> Look<(PartyMedia, Option<PlaylistLink>)> {
    let repo = crate::handlers::catalog::repository(state);
    if !entry.library.is_nil() {
        repo.group_targets(corpus, &[target(entry)]).await?;
    }
    let target = if let Some(episode) = entry.episode {
        let id = media_id(entry.item, episode);
        match resolve(state, corpus, id).await {
            Err(No::Failed) => return Err(No::Failed),
            Err(No::Refused) => {}
            Ok(media) => {
                return entry
                    .version
                    .is_none_or(|v| v == media.file)
                    .then_some((media, None))
                    .ok_or(No::Refused);
            }
        }
        if entry.library.is_nil() {
            // The party picker supplies a library-local catalog selection.
            // A collection video instead carries a typed membership ID.
            let manifest = repo
                .selected_video(
                    corpus,
                    VideoSelection {
                        item: entry.item,
                        file: entry.version.ok_or(No::Refused)?,
                        episode,
                    },
                )
                .await?;
            return catalog_cut(manifest, String::new(), record_history, play)
                .ok_or(No::Refused);
        }
        repo.collection_video(corpus, id)
            .await?
            .ok_or(No::Refused)?
    } else {
        ItemRef {
            library: LibraryId(entry.library),
            item: ItemId(entry.item),
        }
    };
    if !entry.library.is_nil() && entry.library != target.library.0 {
        return Err(No::Refused);
    }
    let (manifest, title) =
        repo.group_cut(corpus, target, entry.version).await?;
    catalog_cut(manifest, title, record_history, play).ok_or(No::Refused)
}

fn catalog_cut(
    manifest: Manifest,
    title: String,
    record_history: bool,
    play: Uuid,
) -> Option<(PartyMedia, Option<PlaylistLink>)> {
    let target = manifest.target;
    let part = manifest.parts.first()?;
    let ms = match part.extent {
        Extent::Whole => part.duration_ms,
        Extent::Segment { start_ms, end_ms } => {
            Some(end_ms.checked_sub(start_ms)?)
        }
        Extent::Shared { .. } => return None,
    };
    let (file, episode, title) =
        if let Some(video) = VideoSelection::from_manifest(&manifest) {
            // A spoiler preference is account-specific.
            (
                video.file,
                video.episode,
                if video.episode {
                    "Episode".into()
                } else {
                    "Film".into()
                },
            )
        } else {
            (playlist_file(&manifest)?, false, title)
        };
    Some((
        PartyMedia {
            file,
            episode,
            item: target.item.0,
            title: label(title).ok()?,
            duration_us: ms.and_then(|ms| ms.checked_mul(1000)),
        },
        Some(PlaylistLink {
            library: target.library.0,
            entry: play,
            rendition: manifest.rendition.0,
            individual: true,
            record_listens: record_history,
            personal_queue: false,
        }),
    ))
}

pub(super) async fn authorize(
    state: &AppState,
    user: &Viewer,
    check: &OrderCheck,
    grant: &mut PartyGrant,
    play: Uuid,
) -> Look<()> {
    if crate::infra::demo_mode::is_demo_mode(state) {
        return Err(No::Refused);
    }
    let repo = crate::handlers::catalog::repository(state);
    let mut opening = None;
    let mut excluded = Vec::new();
    let (media, music) = match *check {
        OrderCheck::List {
            collection,
            revision,
        } => {
            let plan = listed::start(state, user, collection, revision)
                .await
                .ok_or(No::Refused)?;
            let current = cut(
                state,
                &user.corpus,
                *plan.items.first().ok_or(No::Refused)?,
                plan.source.record_history,
                grant.room,
            )
            .await?;
            opening = Some(plan);
            current
        }
        OrderCheck::Start {
            prior_credit,
            order,
            revision,
            play,
        } => {
            if !user.can_host {
                return Err(No::Refused);
            }
            let saved = repo
                .group_order(&user.corpus, order, revision, play)
                .await?;
            let mut plan = plan(user.corpus.account_id(), saved, play)
                .ok_or(No::Refused)?;
            let current = cut(
                state,
                &user.corpus,
                *plan.items.get(plan.index).ok_or(No::Refused)?,
                plan.source.record_history,
                grant.room,
            )
            .await?;
            if let Some(receipt) = prior_credit {
                if !plan.source.record_history {
                    return Err(No::Refused);
                }
                let link = current.1.ok_or(No::Refused)?;
                let target = ItemRef {
                    library: LibraryId(link.library),
                    item: ItemId(current.0.item),
                };
                plan.prior_session = Some(
                    repo.group_credit(
                        &user.corpus,
                        target,
                        link.rendition,
                        receipt,
                    )
                    .await?,
                );
            }
            opening = Some(plan);
            current
        }
        OrderCheck::Current {
            source,
            entry,
            occurrence,
            target: wanted,
            waiting,
            ref queued,
            ref preview,
        } => {
            source_access(state, source).await?;
            if source.owner != user.corpus.account_id()
                && !listed::eligible(state, user, source).await?
            {
                return Err(No::Refused);
            }
            if waiting {
                return Ok(());
            }
            let current = cut(
                state,
                &user.corpus,
                entry,
                source.record_history,
                occurrence,
            )
            .await?;
            if current.0.target() != wanted {
                return Err(No::Refused);
            }
            for &(id, expected, item) in queued {
                if cut(
                    state,
                    &user.corpus,
                    item,
                    source.record_history,
                    occurrence,
                )
                .await
                .is_ok_and(|(media, _)| media.target() == expected)
                {
                    grant.visible.push(id);
                }
            }
            if let Some(entries) = preview {
                let targets =
                    entries.iter().copied().map(target).collect::<Vec<_>>();
                if grant.visible.len() != queued.len()
                    || repo.group_targets(&user.corpus, &targets).await.is_err()
                {
                    grant.live = Some(ChannelGrant::PartialAccess);
                    return Ok(());
                }
            }
            current
        }
        OrderCheck::Advance {
            source,
            entry,
            ref viewers,
        } => {
            source_access(state, source).await?;
            let host = viewers
                .iter()
                .find(|seat| seat.hosting)
                .ok_or(No::Refused)?;
            let owner = viewer(state, host.account).await?;
            if !owner.can_host {
                return Err(No::Refused);
            }
            let current =
                cut(state, &owner.corpus, entry, source.record_history, play)
                    .await?;
            for seat in viewers.iter().filter(|v| v.account != host.account) {
                let result: Look<bool> = async {
                    let guest = viewer(state, seat.account).await?;
                    if !guest.can_join
                        || !listed::eligible(state, &guest, source).await?
                    {
                        return Ok(false);
                    }
                    let (media, delivery) = cut(
                        state,
                        &guest.corpus,
                        entry,
                        source.record_history,
                        play,
                    )
                    .await?;
                    still_current(state, &guest.corpus).await?;
                    Ok(media.target() == current.0.target()
                        && delivery == current.1)
                }
                .await;
                let eligible = match result {
                    Ok(allowed) => allowed,
                    Err(No::Refused) => false,
                    Err(No::Failed) => return Err(No::Failed),
                };
                if !eligible {
                    excluded.push(seat.account);
                }
            }
            still_current(state, &owner.corpus).await?;
            current
        }
    };
    grant.media = Some(media);
    grant.live = Some(ChannelGrant::Order(Box::new(OrderGrant {
        plan: opening,
        music,
        excluded,
    })));
    Ok(())
}
