//! Scoped artwork for the currently visible saved and playing orders.
//! These can be visible together, with independent cancellation and caching.
use super::super::collections::{
    collections_tab,
    ordered::{Editor, WINDOW, directory_covers, matches_filter},
};
use super::*;
use ferrex_core::api::types::{
    catalog::Summary,
    collections::{CollectionId, CollectionTarget, OrderedCollectionEntry},
};
use iced::{Element, Size};

#[derive(Default)]
pub(super) struct Covers {
    saved: Gallery,
    queue: Gallery,
}

#[derive(Default)]
struct Gallery {
    owner: Option<Visit>,
    demand: Option<Demand>,
    pictures: artwork::Loader,
    handles: HashMap<String, image::Handle>,
    retry: Option<Instant>,
}

#[derive(PartialEq)]
struct Demand {
    source: Uuid,
    list: List,
}

#[derive(PartialEq)]
enum List {
    Saved {
        collection: CollectionId,
        revision: u64,
        page: usize,
        query: String,
        edits: usize,
    },
    Queue {
        id: Uuid,
        nonce: Uuid,
    },
    Directory(Uuid),
}

impl List {
    fn same_order(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Saved { collection: a, .. },
                Self::Saved { collection: b, .. },
            ) => a == b,
            (Self::Queue { id: a, .. }, Self::Queue { id: b, .. }) => a == b,
            (Self::Directory(a), Self::Directory(b)) => a == b,
            _ => false,
        }
    }
}

fn current(state: &State) -> Option<(CollectionId, &Editor, &Surface)> {
    let ViewState::CollectionDetail { collection_id } =
        &state.domains.ui.state.view
    else {
        return None;
    };
    let editor = &collections_tab(state)?
        .workspaces
        .get(collection_id)?
        .ordered;
    if !editor.active || !editor.authority.as_ref()?.is_current(state) {
        return None;
    }
    let surface = active(state).filter(|s| s.current(state))?;
    Some((*collection_id, editor, surface))
}

fn subject(
    s: &Surface,
    entry: &OrderedCollectionEntry,
) -> Option<CatalogTitle> {
    if !entry.available {
        return None;
    }
    let CollectionTarget::Catalog { target } = entry.target? else {
        return None;
    };
    let music = entry.music.as_ref()?;
    let kind = entry
        .catalog_kind
        .as_ref()
        .filter(|k| k.starts_with("music."))?;
    let library = target.library.0.to_string();
    s.folders.iter().find(|f| {
        f.id == library && f.enabled && !f.is_private && f.family == "music"
    })?;
    Some(CatalogTitle::from(Summary {
        target,
        kind: kind.clone(),
        title: entry.title.clone(),
        available: true,
        revision: music.revision,
        cover_revision: music.cover_revision,
        byline: music.artist.clone(),
        gap_from: None,
    }))
}

fn playing(
    state: &State,
) -> Option<(Uuid, Uuid, &[OrderedCollectionEntry], &Surface)> {
    let (id, nonce, entries) = state.orders.visible_cards(state)?;
    let surface = active(state).filter(|s| s.current(state))?;
    Some((id, nonce, entries, surface))
}

fn load(state: &mut State, queue: bool) -> Task<DomainMessage> {
    let demand = if queue {
        playing(state).map(|(id, nonce, _, s)| (s, List::Queue { id, nonce }))
    } else if let Some((visit, _)) = directory_covers(state) {
        active(state)
            .filter(|s| s.current(state))
            .map(|s| (s, List::Directory(visit)))
    } else {
        current(state).and_then(|(collection, e, s)| {
            Some((
                s,
                List::Saved {
                    collection,
                    revision: e.base.as_ref()?.revision,
                    page: e.page,
                    edits: e.edits.len(),
                    query: e.query.trim().to_lowercase(),
                },
            ))
        })
    };
    let Some((surface, list)) = demand else {
        let gallery = state.catalog.collection_covers.get_mut(queue);
        if gallery.owner.is_some() {
            *gallery = Gallery::default();
        }
        return Task::none();
    };
    let request = Demand {
        source: surface.id,
        list,
    };
    let pictures = state.catalog.collection_covers.get(queue);
    let retry = pictures.retry.is_some_and(|at| at <= Instant::now());
    if pictures.demand.as_ref() == Some(&request) && !retry {
        return Task::none();
    }
    let Some(session) = surface.session().cloned() else {
        return Task::none();
    };
    let connection = surface.connection.clone();
    let picture = |e: &OrderedCollectionEntry| {
        artwork::Picture::cover(&subject(surface, e)?)
    };
    let demand = match &request.list {
        List::Queue { .. } => {
            let Some((_, _, rows, _)) = playing(state) else {
                return Task::none();
            };
            rows.iter().filter_map(picture).collect()
        }
        List::Directory(_) => {
            let Some((_, leads)) = directory_covers(state) else {
                return Task::none();
            };
            leads.filter_map(picture).collect()
        }
        List::Saved { page, query, .. } => {
            let Some((_, editor, _)) = current(state) else {
                return Task::none();
            };
            let slots = editor
                .rows
                .iter()
                .filter(|e| matches_filter(e, query))
                .collect::<Vec<_>>();
            let index = (*page).min(slots.len().saturating_sub(1) / WINDOW);
            slots
                .into_iter()
                .skip(index * WINDOW)
                .take(WINDOW)
                .filter_map(picture)
                .collect()
        }
    };
    let covers = state.catalog.collection_covers.get_mut(queue);
    if covers.demand.as_ref().is_some_and(|old| {
        !old.list.same_order(&request.list) || old.source != request.source
    }) {
        *covers = Gallery::default();
    }
    let token = if covers.demand.as_ref() == Some(&request) {
        covers.owner.unwrap_or_else(|| Visit(Uuid::new_v4(), 0))
    } else {
        Visit(Uuid::new_v4(), 0)
    };
    covers.owner = Some(token);
    covers.demand = Some(request);
    covers.retry = None;
    covers.pictures.load(
        token,
        demand,
        &mut covers.handles,
        &session,
        &connection,
        move |path, result| msg(Message::Cover(token, path, result)),
    )
}

impl Covers {
    fn get(&self, queue: bool) -> &Gallery {
        if queue { &self.queue } else { &self.saved }
    }
    fn get_mut(&mut self, queue: bool) -> &mut Gallery {
        if queue {
            &mut self.queue
        } else {
            &mut self.saved
        }
    }
}

pub(super) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    Task::batch([load(state, true), load(state, false)])
}

pub(super) fn received(
    state: &mut State,
    token: Visit,
    path: &str,
    result: &Result<image::Handle, HistoryError>,
) -> Option<DomainUpdateResult> {
    let queue = state.catalog.collection_covers.queue.owner == Some(token);
    let covers = state.catalog.collection_covers.get(queue);
    if covers.owner != Some(token) {
        return None;
    }
    let live = if queue {
        playing(state).is_some_and(|(id, nonce, _, s)| {
            covers.demand.as_ref().is_some_and(|d| {
                d.source == s.id && d.list == (List::Queue { id, nonce })
            })
        })
    } else if let Some((id, _)) = directory_covers(state) {
        covers.demand.as_ref().is_some_and(|d| {
            d.list == List::Directory(id)
                && active(state)
                    .is_some_and(|s| s.id == d.source && s.current(state))
        })
    } else {
        current(state).is_some_and(|(id,e,s)|covers.demand.as_ref().is_some_and(|d|
            s.id==d.source && matches!(&d.list,List::Saved{collection,revision,..}
                if *collection==id && e.base.as_ref().is_some_and(|p|p.revision==*revision))))
    };
    if !covers.pictures.waiting_for(path) || !live {
        return Some(none());
    }
    let covers = state.catalog.collection_covers.get_mut(queue);
    match result {
        Ok(handle) => {
            covers.pictures.finished(path);
            covers.handles.insert(path.to_owned(), handle.clone());
        }
        Err(error)
            if matches!(
                error.failure,
                HistoryFailure::AccessDenied
                    | HistoryFailure::IdentityChanged
                    | HistoryFailure::Reauthentication
            ) =>
        {
            state.catalog.collection_covers = Covers::default();
            return Some(done(playback::revoke(state)));
        }
        Err(_) => {
            covers.pictures.failed(path);
            covers.retry = Some(Instant::now() + Duration::from_secs(45));
        }
    }
    Some(none())
}

fn render(
    covers: &Gallery,
    s: &Surface,
    entry: &OrderedCollectionEntry,
    side: f32,
    scope: impl FnOnce(&List) -> bool,
) -> Option<Element<'static, UiMessage>> {
    let title = subject(s, entry)?;
    let scoped = covers
        .demand
        .as_ref()
        .is_some_and(|q| q.source == s.id && scope(&q.list));
    let art = title
        .cover_path
        .as_ref()
        .filter(|_| scoped)
        .and_then(|path| covers.handles.get(path));
    Some(view::scoped_cover(
        &title,
        Size::new(side, side),
        art,
        scoped && covers.pictures.pending(&title),
        entry.music.as_ref().and_then(|m| m.album.as_deref()),
    ))
}

pub(crate) fn tile(
    state: &State,
    entry: &OrderedCollectionEntry,
    side: f32,
) -> Option<Element<'static, UiMessage>> {
    let (collection, _, s) = current(state)?;
    render(
        &state.catalog.collection_covers.saved,
        s,
        entry,
        side,
        |list| matches!(list,List::Saved{collection:id,..} if *id==collection),
    )
}

pub(crate) fn queue_tile(
    state: &State,
    entry: &OrderedCollectionEntry,
    side: f32,
) -> Option<Element<'static, UiMessage>> {
    let (id, nonce, _, s) = playing(state)?;
    render(
        &state.catalog.collection_covers.queue,
        s,
        entry,
        side,
        |list| list == &(List::Queue { id, nonce }),
    )
}

pub(crate) fn directory_tile(
    state: &State,
    entry: &OrderedCollectionEntry,
    side: f32,
) -> Option<Element<'static, UiMessage>> {
    let (id, _) = directory_covers(state)?;
    let s = active(state).filter(|s| s.current(state))?;
    render(
        &state.catalog.collection_covers.saved,
        s,
        entry,
        side,
        |list| list == &List::Directory(id),
    )
}
