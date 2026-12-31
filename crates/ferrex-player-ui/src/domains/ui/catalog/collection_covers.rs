//! Reuse the authenticated catalog artwork pipeline, with a bounded window
//! for the current Collection visit. Never pass catalog IDs to movie caches.
use super::super::collections::{
    collections_tab,
    ordered::{Editor, WINDOW, matches_filter},
};
use super::*;
use ferrex_core::api::types::{
    catalog::Summary,
    collections::{CollectionId, CollectionTarget, OrderedCollectionEntry},
};
use iced::{Element, Size};

#[derive(Default)]
pub(super) struct Covers {
    owner: Option<Visit>,
    demand: Option<Demand>,
    pictures: artwork::Loader,
    handles: HashMap<String, image::Handle>,
    retry: Option<Instant>,
}
#[derive(PartialEq)]
struct Demand {
    collection: CollectionId,
    source: Uuid,
    revision: u64,
    page: usize,
    query: String,
    edits: usize,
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

pub(super) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let Some((collection, editor, surface)) =
        current(state).filter(|(_, e, _)| e.base.is_some())
    else {
        if state.catalog.collection_covers.owner.is_some() {
            state.catalog.collection_covers = Covers::default();
        }
        return Task::none();
    };
    let Some(base) = &editor.base else {
        return Task::none();
    };
    let request = Demand {
        collection,
        source: surface.id,
        revision: base.revision,
        page: editor.page,
        edits: editor.edits.len(),
        query: editor.query.trim().to_lowercase(),
    };
    let pictures = &state.catalog.collection_covers;
    let retry = pictures.retry.is_some_and(|at| at <= Instant::now());
    if pictures.demand.as_ref() == Some(&request) && !retry {
        return Task::none();
    }
    let Some(session) = surface.session().cloned() else {
        return Task::none();
    };
    let connection = surface.connection.clone();
    let slots = editor
        .rows
        .iter()
        .filter(|e| matches_filter(e, &request.query))
        .collect::<Vec<_>>();
    let page = request.page.min(slots.len().saturating_sub(1) / WINDOW);
    let demand = slots
        .into_iter()
        .skip(page * WINDOW)
        .take(WINDOW)
        .filter_map(|e| artwork::Picture::cover(&subject(surface, e)?))
        .collect();
    let covers = &mut state.catalog.collection_covers;
    if covers.demand.as_ref().is_some_and(|old| {
        old.collection != collection || old.source != request.source
    }) {
        *covers = Covers::default();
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

pub(super) fn received(
    state: &mut State,
    token: Visit,
    path: &str,
    result: &Result<image::Handle, HistoryError>,
) -> Option<DomainUpdateResult> {
    let covers = &state.catalog.collection_covers;
    if covers.owner != Some(token) {
        return None;
    }
    if !covers.pictures.waiting_for(path) || current(state).is_none() {
        return Some(none());
    }
    let covers = &mut state.catalog.collection_covers;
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

pub(crate) fn tile(
    state: &State,
    entry: &OrderedCollectionEntry,
    side: f32,
) -> Option<Element<'static, UiMessage>> {
    let (id, _, s) = current(state)?;
    let title = subject(s, entry)?;
    let covers = &state.catalog.collection_covers;
    let scoped = covers
        .demand
        .as_ref()
        .is_some_and(|q| q.collection == id && q.source == s.id);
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
        entry
            .music
            .as_ref()
            .and_then(|music| music.album.as_deref()),
    ))
}
