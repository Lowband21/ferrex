//! Snapshot canonical order on each new start. A working queue only holds
//! references, never a mutable handle back to a collection definition.
use super::*;
use crate::domains::ui::collections::{
    CollectionsMessage, ordered::Action as CollectionAction,
};
use ferrex_core::api::types::{
    catalog::MAX_QUEUE_ITEMS,
    collections::{CollectionId, CollectionTarget, OrderedCollectionPage},
};

pub struct Loaded {
    group: Option<group::Destination>,
    page: OrderedCollectionPage,
    entry: Option<Uuid>,
    place: Place,
}

fn dispatch(action: CollectionAction) -> Task<DomainMessage> {
    Task::done(DomainMessage::Ui(
        CollectionsMessage::Ordered(action).into(),
    ))
}

pub(crate) fn open_created(id: Uuid) -> Task<DomainMessage> {
    dispatch(CollectionAction::Open(CollectionId(id)))
}

pub(crate) fn playlists() -> UiMessage {
    CollectionsMessage::Ordered(CollectionAction::Playlists).into()
}

pub(super) fn target(entry: &PlayEntry) -> Option<CollectionTarget> {
    Some(match entry.target.kind {
        QueueMedia::Catalog => CollectionTarget::Catalog {
            target: entry.target.reference,
        },
        _ => CollectionTarget::Video {
            library: entry.target.reference.library,
            media_id: entry.target.video_id()?,
        },
    })
}

pub(super) fn add_video(
    state: &mut State,
    id: MediaID,
) -> Option<Task<DomainMessage>> {
    let library = match id {
        MediaID::Season(_) | MediaID::Series(_) => episodes::owner(state, id)?,
        _ => library::video(state, id)?.0.reference.library,
    };
    if matches!(id, MediaID::Season(_)) {
        let (client, grant) = connection(state)?;
        let key = Uuid::new_v4();
        state.orders.load = Some(key);
        return Some(Task::perform(
            async move { episodes::resolve(&client, &grant, library, id).await },
            move |items| {
                msg(Action::SeasonChoice(key, library, id, items.map(Box::new)))
            },
        ));
    }
    let targets = vec![CollectionTarget::Video {
        library,
        media_id: id,
    }];
    Some(choose(targets, Vec::new(), true, false))
}

pub(super) fn season_choice(
    library: LibraryId,
    id: MediaID,
    items: Selection,
) -> Option<Task<DomainMessage>> {
    let targets = vec![CollectionTarget::Video {
        library,
        media_id: id,
    }];
    let tracks = items
        .entries
        .iter()
        .map(target)
        .collect::<Option<Vec<_>>>()?;
    Some(choose(targets, tracks, true, true))
}

fn choose(
    targets: Vec<CollectionTarget>,
    tracks: Vec<CollectionTarget>,
    append: bool,
    season: bool,
) -> Task<DomainMessage> {
    dispatch(if season {
        CollectionAction::ChooseSeason {
            targets,
            tracks,
            append,
        }
    } else {
        CollectionAction::Choose {
            targets,
            tracks,
            append,
        }
    })
}

pub(super) fn save(
    state: &mut State,
    targets: Vec<CollectionTarget>,
) -> Task<DomainMessage> {
    if targets.is_empty() {
        return Task::none();
    }
    state.orders.panel = Panel::Closed;
    // Saving the queue is always an explicit append. Repeated songs stay at
    // their chosen positions. No progress, play IDs or device bindings move.
    dispatch(CollectionAction::Choose {
        targets,
        tracks: vec![],
        append: true,
    })
}

/// The detail's Add action preserves the exact row order, including
/// repeats. A release or season also has a canonical whole-item form.
pub(crate) fn add_to_playlist(
    container: Option<ItemRef>,
    refs: Vec<ItemRef>,
    season: bool,
) -> Task<DomainMessage> {
    if refs.is_empty() {
        return Task::none();
    }
    let rows = refs
        .into_iter()
        .map(|target| CollectionTarget::Catalog { target })
        .collect();
    let (targets, tracks) = match container {
        Some(target) => (vec![CollectionTarget::Catalog { target }], rows),
        None => (rows, Vec::new()),
    };
    choose(targets, tracks, true, season)
}

pub(crate) fn save_catalog(
    state: &mut State,
    item: ItemRef,
    order: Option<&'static str>,
    season: bool,
) -> Task<DomainMessage> {
    let Some(visit) = bridge::saving_detail(state, item) else {
        return Task::none();
    };
    let Some(order) = order else {
        return group(state, item, season, None);
    };
    if state.orders.load.is_some() {
        return Task::none();
    }
    let Some((session, connection)) = bridge::session_pair(state) else {
        return group(state, item, season, None);
    };
    let key = Uuid::new_v4();
    state.orders.load = Some(key);
    Task::perform(
        bridge::expand(session, connection, item, Some(order), None),
        move |tracks| {
            msg(Action::ExpandedGroup(
                key,
                visit,
                item,
                season,
                tracks.map(Box::new),
            ))
        },
    )
}

pub(super) fn group(
    state: &mut State,
    item: ItemRef,
    season: bool,
    result: Option<Box<Selection>>,
) -> Task<DomainMessage> {
    let tracks = result
        .and_then(|s| s.entries.iter().map(target).collect::<Option<Vec<_>>>())
        .unwrap_or_default();
    state.orders.panel = Panel::Closed;
    choose(
        vec![CollectionTarget::Catalog { target: item }],
        tracks,
        false,
        season,
    )
}

pub(crate) fn play_member(
    id: CollectionId,
    revision: u64,
    entry: Uuid,
    place: Place,
) -> UiMessage {
    ui(Action::SelectCollection(id, revision, entry, place))
}

pub(crate) fn play(
    state: &mut State,
    collection_id: CollectionId,
    revision: u64,
) -> DomainUpdateResult {
    select(state, collection_id, revision, None, Place::Entire)
}

pub(crate) fn play_together(
    state: &mut State,
    id: CollectionId,
    revision: u64,
    devices: bool,
) -> DomainUpdateResult {
    let group = if devices {
        group::Destination::Devices
    } else {
        group::Destination::Invite
    };
    load(state, id, revision, None, Place::Entire, Some(group))
}

pub(super) fn select(
    state: &mut State,
    collection_id: CollectionId,
    revision: u64,
    entry: Option<Uuid>,
    place: Place,
) -> DomainUpdateResult {
    load(state, collection_id, revision, entry, place, None)
}

fn load(
    state: &mut State,
    collection_id: CollectionId,
    revision: u64,
    entry: Option<Uuid>,
    place: Place,
    group: Option<group::Destination>,
) -> DomainUpdateResult {
    if !player::offered(state)
        || state.orders.load.is_some()
        || state.orders.leaving()
        || state.orders.prompt.is_some()
    {
        return DomainUpdateResult::task(Task::none());
    }
    let Some(access) = state
        .content_access
        .as_ref()
        .filter(|a| a.is_current(crate::host_now()))
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let capture = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id);
    let key = Uuid::new_v4();
    state.orders.load = Some(key);
    state.orders.panel = Panel::Current;
    state.orders.notice = None;
    DomainUpdateResult::task(Task::perform(
        async move {
            let mut page =
                capture.await.ok()?.ordered(collection_id).await.ok()?;
            if let Some(anchor) = entry {
                // A repeated title can have several distinct entry identities.
                let chosen =
                    page.entries.iter().find(|row| row.id == anchor)?;
                if chosen.target.is_none() || !chosen.available {
                    return None;
                }
                if place != Place::Entire {
                    page.entries.retain(|row| row.id == anchor);
                }
            }
            if page.collection_id != collection_id
                || page.revision != revision
                || page.entries.is_empty()
                || page.entries.len() > MAX_QUEUE_ITEMS
                || !page
                    .entries
                    .iter()
                    .any(|e| e.available && e.target.is_some())
            {
                return None;
            }
            // Existing playlist stations retain their own clock and membership.
            if group.is_some() && page.access.is_some() {
                return None;
            }
            Some(Arc::new(Loaded {
                page,
                entry,
                place,
                group,
            }))
        },
        move |page| msg(Action::LoadedCollection(key, page)),
    ))
}

/// Only a single playable occurrence can interrupt a group. A container
/// needs expansion and an explicit choice of which item to insert.
pub(crate) fn direct_member(
    row: &ferrex_core::api::types::collections::OrderedCollectionEntry,
) -> Option<PlayTarget> {
    if !row.available {
        return None;
    }
    match row.target? {
        CollectionTarget::Video { library, media_id } => {
            PlayTarget::video(library, media_id)
        }
        CollectionTarget::Catalog { target } => {
            match row.catalog_kind.as_deref()? {
                "music.release" | "music.artist" | "music.folder"
                | "music.genre" | "tv.series" | "tv.season"
                | "tv.franchise" => None,
                _ => Some(PlayTarget::catalog(target)),
            }
        }
    }
}

#[cfg(test)]
mod group_members {
    use super::*;
    use ferrex_core::api::types::{
        catalog::ItemId, collections::OrderedCollectionEntry,
    };

    #[test]
    fn only_individual_accessible_items_can_be_offered_as_one_insert() {
        let reference = ItemRef {
            library: LibraryId::new(),
            item: ItemId::generate(),
        };
        let mut row = OrderedCollectionEntry {
            id: Uuid::now_v7(),
            target: Some(CollectionTarget::Catalog { target: reference }),
            title: "Selected entry".into(),
            catalog_kind: Some("music.recording".into()),
            available: true,
            music: None,
        };
        assert_eq!(direct_member(&row), Some(PlayTarget::catalog(reference)));
        for kind in ["music.release", "tv.series", "tv.season", "music.artist"]
        {
            row.catalog_kind = Some(kind.into());
            assert!(direct_member(&row).is_none());
        }
        row.catalog_kind = Some("tv.episode".into());
        assert!(direct_member(&row).is_some());
        row.available = false;
        assert!(direct_member(&row).is_none());
        row.available = true;
        row.target = None;
        assert!(direct_member(&row).is_none());
    }
}

enum Part {
    Entries(Selection),
    Album(ItemRef),
    Television(LibraryId, MediaID),
}

fn plan(page: &OrderedCollectionPage) -> Option<Vec<(Uuid, Part)>> {
    let mut parts = Vec::with_capacity(page.entries.len());
    for row in page
        .entries
        .iter()
        .filter(|row| row.available && row.target.is_some())
    {
        let value = if let Some(target) = direct_member(row) {
            Part::Entries(Selection::single(target, row.title.clone()))
        } else {
            match row.target? {
                CollectionTarget::Video {
                    library,
                    media_id:
                        media_id @ (MediaID::Series(_) | MediaID::Season(_)),
                } => Part::Television(library, media_id),
                CollectionTarget::Catalog { target }
                    if matches!(
                        row.catalog_kind.as_deref()?,
                        "music.release"
                            | "music.artist"
                            | "tv.series"
                            | "tv.season"
                    ) =>
                {
                    Part::Album(target)
                }
                _ => return None,
            }
        };
        parts.push((row.id, value));
    }
    Some(parts)
}

pub(super) fn expand(
    state: &mut State,
    key: Uuid,
    result: Option<Arc<Loaded>>,
) -> Task<DomainMessage> {
    let Some(loaded) = result else {
        state.orders.notice = Some(
            "This collection changed or isn’t available. Reopen it to check the order.",
        );
        return Task::none();
    };
    let missing = loaded
        .page
        .entries
        .iter()
        .filter(|row| !row.available || row.target.is_none())
        .count();
    if missing != 0 {
        state.orders.ask(
            state.domains.player.state.playback_attempt,
            loaded.page.title.clone(),
            Confirmation::Unavailable(loaded, missing),
        );
        return Task::none();
    }
    resolved(state, key, &loaded)
}

pub(super) fn resolved(
    state: &mut State,
    key: Uuid,
    loaded: &Loaded,
) -> Task<DomainMessage> {
    let page = &loaded.page;
    let place = loaded.place;
    let group = loaded.group;
    let anchor = loaded.entry.filter(|_| place == Place::Entire);
    let Some(parts) = plan(page) else {
        state.orders.notice = Some(
            "This collection changed or an item is unavailable. Review the order and try again.",
        );
        return Task::none();
    };
    let source = OrderSource {
        collection: Some(page.collection_id.0),
        revision: i64::try_from(page.revision).ok(),
        station: page.access.as_ref().map(|a| a.station),
        record_history: page.record_listens,
    };
    let catalog = bridge::session_pair(state);
    let video = connection(state);
    state.orders.load = Some(key);
    Task::perform(
        async move {
            let mut items = Selection {
                entries: vec![],
                titles: vec![],
                blocks: vec![],
                source: Some(source),
            };
            let mut albums = HashMap::new();
            let mut episodes = HashMap::new();
            for (source_entry, part) in parts {
                let mut selection = match part {
                    Part::Entries(value) => value,
                    Part::Television(library, id) => {
                        let (api, grant) = video.as_ref()?;
                        if let std::collections::hash_map::Entry::Vacant(
                            entry,
                        ) = episodes.entry((library, id))
                        {
                            entry.insert(
                                episodes::resolve(api, grant, library, id)
                                    .await?,
                            );
                        }
                        episodes.get(&(library, id))?.clone()
                    }
                    Part::Album(id) => {
                        if let std::collections::hash_map::Entry::Vacant(
                            entry,
                        ) = albums.entry(id)
                        {
                            let (session, connection) = catalog.clone()?;
                            entry.insert(
                                bridge::expand(
                                    session, connection, id, None, None,
                                )
                                .await?,
                            );
                        }
                        albums.get(&id)?.clone()
                    }
                };
                // Repeated groups share a resolved snapshot, never identity.
                for block in &mut selection.blocks {
                    let old = block.id;
                    block.id = Uuid::new_v4();
                    for entry in &mut selection.entries {
                        if entry.block == Some(old) {
                            entry.block = Some(block.id);
                        }
                    }
                }
                if selection.entries.len()
                    > MAX_QUEUE_ITEMS - items.entries.len()
                {
                    return None;
                }
                for entry in &mut selection.entries {
                    entry.occurrence = Uuid::new_v4();
                    entry.source_entry = Some(source_entry);
                    entry.start = EntryStart::Beginning;
                }
                items.entries.extend(selection.entries);
                items.titles.extend(selection.titles);
                items.blocks.extend(selection.blocks);
            }
            Some(items)
        },
        move |items| match (anchor, group) {
            (_, Some(destination)) => {
                msg(Action::GroupReady(key, destination, items.map(Box::new)))
            }
            (Some(id), None) => {
                msg(Action::CollectionReady(key, id, items.map(Box::new)))
            }
            (None, None) => selected(key, place, items),
        },
    )
}
