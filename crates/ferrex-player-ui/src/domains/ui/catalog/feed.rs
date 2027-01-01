//! Extra rows use the ordinary Home and Search destinations. They retain
//! only the current subject, with an independent token for reads and covers.
use super::super::shell_ui::{Destination, UiShellMessage, update_shell_ui};
use super::*;
use iced::{
    Element, Length,
    widget::{button, column, container, row, scrollable, text},
};

mod attached;
mod continue_card;
pub(crate) use attached::attached_card;

#[derive(Default)]
pub(super) struct Feed {
    pub(super) id: Uuid,
    owner: Uuid,
    pictures: artwork::Loader,
    paused: bool,
    pub(super) query: Option<String>,
    rows: Vec<CatalogShelf>,
    attached_visit: Option<Uuid>,
    selected: usize,
    covers: HashMap<String, image::Handle>,
    loaded: Option<Instant>,
    pub(super) fetching: bool,
    // A personal edit can commit while a background refresh is in flight.
    superseded: bool,
    finishing: Vec<(Uuid, CatalogTarget)>,
    pub(super) error: bool,
}

#[derive(Clone)]
pub enum Event {
    Read,
    Rows(Result<Vec<CatalogShelf>, HistoryError>),
    Art(String, Result<image::Handle, HistoryError>),
    Select(usize),
    Open(usize, usize),
    Shortcut(usize, usize, poster::Shortcut),
    Play(usize, usize),
    Finish(usize, usize),
    Finished(Result<(), HistoryError>),
    More(usize, String),
}

fn subject(state: &State) -> Option<Option<&str>> {
    let ui = &state.domains.ui.state;
    match &ui.view {
        ViewState::Library if ui.scope == Scope::Home => Some(None),
        ViewState::Search(super::super::search_sessions::Route::History) => {
            None
        }
        ViewState::Search(_) if !ui.search_sessions.workspace.builder() => {
            let query = state.domains.search.state.query.trim();
            (!query.is_empty()
                && query.len() <= 256
                && !query.chars().any(char::is_control))
            .then_some(Some(query))
        }
        _ => None,
    }
}

fn eligible(state: &State) -> bool {
    active(state).is_some_and(|s| {
        s.folders.iter().any(|f| {
            f.browsable()
                && !f.is_private
                && matches!(f.family.as_str(), "music" | "mixed_video")
        })
    })
}

/// Keep the existing geometry and refresh the next active shelf in place.
pub(super) fn invalidate(controller: &mut Controller) {
    for feed in std::iter::once(&mut controller.feed)
        .chain(controller.home.as_deref_mut())
    {
        feed.loaded = None;
        feed.superseded = feed.fetching;
    }
}

pub(super) fn sync(state: &mut State) -> Task<DomainMessage> {
    let normal = sync_feed(state);
    Task::batch([normal, attached::refresh(state)])
}

fn sync_feed(state: &mut State) -> Task<DomainMessage> {
    let owner = active(state).filter(|_| eligible(state)).map(|s| s.id);
    if owner != Some(state.catalog.feed.owner)
        && !state.catalog.feed.id.is_nil()
    {
        state.catalog.feed = Feed::default();
    }
    if state
        .catalog
        .home
        .as_ref()
        .is_some_and(|saved| Some(saved.owner) != owner)
    {
        state.catalog.home = None;
    }
    let Some(owner) = owner else {
        return Task::none();
    };
    let Some(query) = subject(state) else {
        let feed = &mut state.catalog.feed;
        if !feed.paused && !feed.id.is_nil() {
            // Retain this login's Home rows across a trip into a title. Drop
            // the old visit's pending reads and any previous search results.
            let returning = state
                .catalog
                .surface
                .as_ref()
                .is_some_and(|s| s.origin.is_some());
            if feed.query.is_some() && !returning || feed.rows.is_empty() {
                *feed = Feed::default();
            } else {
                feed.paused = true;
                feed.fetching = false;
                feed.pictures = Default::default();
            }
        }
        return Task::none();
    };
    if query.is_none() {
        if let Some(saved) = state.catalog.home.take() {
            state.catalog.feed = *saved;
        }
        if !libraries(state)
            .any(|(_, f)| f.family == "mixed_video" && !f.is_private)
        {
            return attached::standalone(state, owner);
        }
    } else if state.catalog.feed.query.is_none()
        && !state.catalog.feed.rows.is_empty()
    {
        let mut home = std::mem::take(&mut state.catalog.feed);
        home.paused = true;
        home.pictures = Default::default();
        home.fetching = false;
        state.catalog.home = Some(Box::new(home));
    }
    // Reborrow the text after switching the retained surfaces. No
    // allocation is needed for the common unchanged-query path.
    let query = subject(state).flatten();
    let feed = &state.catalog.feed;
    if !feed.id.is_nil()
        && feed.query.as_deref() == query
        && (feed.fetching
            || feed
                .loaded
                .is_some_and(|t| t.elapsed() < Duration::from_secs(60)))
    {
        if feed.paused {
            state.catalog.feed.paused = false;
            let next = Uuid::new_v4();
            state.catalog.find.carry(state.catalog.feed.id, next);
            state.catalog.feed.id = next;
            return art(state);
        }
        return Task::none();
    }
    let delay = query.is_some();
    // Keep the existing poster identities on a background refresh. A
    // change of order, query or navigation visit retires them instead.
    let id = if !feed.paused
        && !feed.rows.is_empty()
        && query == feed.query.as_deref()
    {
        feed.id
    } else {
        Uuid::new_v4()
    };
    if feed.id.is_nil() || query != feed.query.as_deref() {
        state.catalog.feed = Feed {
            id,
            owner,
            query: query.map(str::to_owned),
            ..Default::default()
        };
    } else {
        state.catalog.find.carry(state.catalog.feed.id, id);
    }
    state.catalog.feed.id = id;
    state.catalog.feed.paused = false;
    state.catalog.feed.fetching = true;
    state.catalog.feed.superseded = false;
    Task::perform(
        async move {
            if delay {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        },
        move |_| msg(Message::Feed(id, Event::Read)),
    )
}

fn art(state: &mut State) -> Task<DomainMessage> {
    let Some(s) = state.catalog.surface.as_ref() else {
        return Task::none();
    };
    let Some(session) = s.session() else {
        return Task::none();
    };
    let feed = &mut state.catalog.feed;
    let id = feed.id;
    let tv = state.interface_mode.is_tenfoot();
    let mut pictures = Vec::new();
    for (i, row) in feed.rows.iter().enumerate() {
        if tv && i != feed.selected {
            continue;
        }
        let wide = !tv && home_mode(row) == ViewMode::Wide;
        for (slot, title) in row.titles.iter().enumerate() {
            pictures.extend(artwork::Picture::cover(title));
            if wide {
                pictures.extend(artwork::Picture::still(
                    title,
                    row.cards.get(slot),
                ));
            }
        }
    }
    feed.pictures.load(
        Visit(id, 0),
        pictures,
        &mut feed.covers,
        session,
        &s.connection,
        move |path, reply| msg(Message::Feed(id, Event::Art(path, reply))),
    )
}

pub(super) fn current(state: &State) -> Option<(Uuid, &[CatalogShelf])> {
    let feed = &state.catalog.feed;
    (!feed.id.is_nil()
        && !feed.paused
        && subject(state) == Some(feed.query.as_deref())
        && feed.owner == active(state)?.id
        && eligible(state))
    .then_some((feed.id, feed.rows.as_slice()))
}

fn same_slots(before: &[CatalogShelf], after: &[CatalogShelf]) -> bool {
    before.len() == after.len()
        && before.iter().zip(after).all(|(a, b)| {
            a.key == b.key
                && a.titles
                    .iter()
                    .map(|t| &t.target)
                    .eq(b.titles.iter().map(|t| &t.target))
        })
}

fn reconcile(state: &mut State) -> Task<DomainMessage> {
    if !state.interface_mode.is_tenfoot() && subject(state) == Some(None) {
        super::super::home_rows::runtime::reconcile(state)
    } else {
        Task::none()
    }
}

fn refused(state: &mut State, error: HistoryError) -> DomainUpdateResult {
    state.catalog.home = None;
    state.catalog.feed = Feed::default();
    failure(state, error)
}

pub(super) fn update(
    state: &mut State,
    id: Uuid,
    event: Event,
) -> DomainUpdateResult {
    if let Event::Finished(result) = event {
        return continue_card::finished(state, id, result);
    }
    let feed = &state.catalog.feed;
    if feed.id != id
        || feed.paused
        || id.is_nil()
        || !eligible(state)
        || subject(state) != Some(feed.query.as_deref())
    {
        return none();
    }
    match event {
        Event::Read => {
            let Some(s) = active(state) else {
                return none();
            };
            let Some(call) = s.session().and_then(|session| {
                match feed.query.as_deref() {
                    Some(query) => session.discover(Some(query)),
                    None => session.video_home(),
                }
                .ok()
            }) else {
                let feed = &mut state.catalog.feed;
                feed.fetching = false;
                feed.error = true;
                feed.loaded = Some(Instant::now());
                return none();
            };
            let connection = s.connection.clone();
            state.catalog.feed.fetching = true;
            state.catalog.feed.error = false;
            done(Task::perform(
                async move {
                    connection.exchange(&call).await.map(|answer| match answer
                        .data
                    {
                        CatalogData::Shelves(rows) => rows,
                        _ => Vec::new(),
                    })
                },
                move |rows| msg(Message::Feed(id, Event::Rows(rows))),
            ))
        }
        Event::Rows(Err(error)) | Event::Art(_, Err(error))
            if matches!(
                error.failure,
                HistoryFailure::AccessDenied
                    | HistoryFailure::IdentityChanged
                    | HistoryFailure::Reauthentication
            ) =>
        {
            refused(state, error)
        }
        Event::Rows(_) if feed.superseded => {
            // Keep the previous buttons usable until the response that
            // includes the edit arrives. Access failures take precedence.
            state.catalog.feed.fetching = false;
            return done(sync(state));
        }
        Event::Rows(Err(_)) => {
            // An unavailable extra row must not displace the main results.
            let feed = &mut state.catalog.feed;
            feed.fetching = false;
            feed.error = true;
            feed.loaded = Some(Instant::now());
            done(reconcile(state))
        }
        Event::Rows(Ok(mut rows)) => {
            let feed = &mut state.catalog.feed;
            if feed.query.is_none() {
                rows.extend(
                    feed.rows
                        .iter()
                        .filter(|s| attached::is_placed(s))
                        .cloned(),
                );
            }
            // While an in-place refresh is in flight the old cards remain
            // usable. Retire those buttons before any slot changes its target.
            if !feed.rows.is_empty() && !same_slots(&feed.rows, &rows) {
                let next = Uuid::new_v4();
                state
                    .catalog
                    .find
                    .replace_rows(feed.id, next, &feed.rows, &rows);
                feed.id = next;
            }
            feed.error = false;
            if let Some(index) = feed
                .rows
                .get(feed.selected)
                .and_then(|old| rows.iter().position(|row| row.key == old.key))
            {
                feed.selected = index;
            } else {
                feed.selected = 0;
            }
            feed.rows = rows;
            feed.loaded = Some(Instant::now());
            feed.fetching = false;
            done(Task::batch([reconcile(state), art(state)]))
        }
        Event::Art(path, Err(_)) => {
            state.catalog.feed.pictures.failed(&path);
            none()
        }
        Event::Art(path, Ok(handle)) if feed.pictures.waiting_for(&path) => {
            state.catalog.feed.pictures.finished(&path);
            state.catalog.feed.covers.insert(path, handle);
            none()
        }
        Event::Select(index)
            if index < feed.rows.len() && index != feed.selected =>
        {
            state.catalog.feed.selected = index;
            done(art(state))
        }
        Event::Finish(row, slot) => continue_card::finish(state, row, slot),
        Event::More(index, library) => {
            if state.interface_mode.is_tenfoot() {
                return none();
            }
            if feed.query.is_some()
                && super::search::selected(state)
                    .and_then(|tabs| tabs.row(state))
                    != Some(index)
            {
                return none();
            }
            let Some(row) = feed.rows.get(index) else {
                return none();
            };
            if feed.query.is_some() {
                if !active(state).is_some_and(|s| {
                    search_destinations(s, row).any(|lib| lib.id == library)
                }) {
                    return none();
                }
            } else if !row.titles.iter().all(|t| t.target.library == library)
                || row.titles.is_empty()
            {
                return none();
            }
            let Ok(id) = Uuid::parse_str(&library) else {
                return none();
            };
            let key = row.key.clone();
            let query = feed.query.clone();
            let Some(mut origin) = Origin::capture(state) else {
                return none();
            };
            origin.direct = false;
            let Some(initial) = choose(state, LibraryId(id)) else {
                return none();
            };
            let suspend =
                super::super::search_surface::suspend_for_child(state);
            let Some(s) = state
                .catalog
                .surface
                .as_mut()
                .filter(|s| s.selected().is_some_and(|f| f.id == library))
            else {
                return done(initial);
            };
            s.origin = Some(Box::new(origin));
            let task = desktop::open_shelf(s, &key, query).unwrap_or(initial);
            done(Task::batch([task, suspend]))
        }
        Event::Open(index, slot)
        | Event::Play(index, slot)
        | Event::Shortcut(index, slot, _)
            if !state.interface_mode.is_tenfoot() || index == feed.selected =>
        {
            let Some(title) =
                feed.rows.get(index).and_then(|row| row.titles.get(slot))
            else {
                return none();
            };
            if feed.query.is_some()
                && !state.interface_mode.is_tenfoot()
                && super::search::selected(state)
                    .and_then(|tabs| tabs.row(state))
                    != Some(index)
            {
                return none();
            }
            if !attached::valid_visit(state, &feed.rows[index]) {
                return none();
            }
            let play = matches!(event, Event::Play(..));
            let launch =
                play.then_some(if feed.rows[index].key == "listening" {
                    OpenPlayback::Resume
                } else {
                    OpenPlayback::Play
                });
            if play && !poster::playable(state, title) {
                return none();
            }
            let seed = view::detail::Seed::from_card(
                title,
                feed.rows[index].cards.get(slot),
                &feed.covers,
            );
            let target = title.target.clone();
            let result = open_title(state, target.clone());
            if let Some(s) = &mut state.catalog.surface
                && matches!(s.nav.visit().route, CatalogRoute::Detail { library, item }
                    if library == target.library && item == target.item)
            {
                seed.sow(s);
                s.play_on_open = launch;
                if let Event::Shortcut(_, _, command) = event {
                    s.shortcut = Some(command)
                }
            }
            result
        }
        _ => none(),
    }
}

pub(super) fn open_title(
    state: &mut State,
    target: CatalogTarget,
) -> DomainUpdateResult {
    let Ok(id) = Uuid::parse_str(&target.library) else {
        return none();
    };
    let origin = Origin::capture(state);
    let mut result = if origin.is_some() {
        // Enter the collection without selecting another root. Only issue the
        // detail call. The first grid is unnecessary for this visit.
        let Some(task) = choose(state, LibraryId(id)) else {
            return none();
        };
        drop(task);
        done(super::super::search_surface::suspend_for_child(state))
    } else {
        update_shell_ui(
            state,
            UiShellMessage::SelectDestination(Destination::Browse(LibraryId(
                id,
            ))),
        )
    };
    if visible(state)
        && let Some(s) = state.catalog.surface.as_mut()
        && s.selected().is_some_and(|f| f.id == target.library)
        && let Some(task) = s.visit(CatalogRoute::Detail {
            library: target.library,
            item: target.item,
        })
    {
        s.origin = origin.map(Box::new);
        result.task = Task::batch([result.task, task]);
    }
    result
}

/// Decide from the authorized directory before discovery completes. Never
/// move a film or television shelf when extra results arrive late.
pub(crate) fn catalog_only_home(state: &State) -> bool {
    !state.interface_mode.is_tenfoot()
        && subject(state) == Some(None)
        && eligible(state)
        && active(state).is_some_and(|s| !s.has_indexed_libraries())
}

/// Give a new, empty library the standard Home action. A missing catalog
/// response and a completed empty scan need different recovery actions.
pub(crate) fn empty_home(state: &State) -> Option<Element<'_, UiMessage>> {
    use ferrex_player_kit::{Icon, action, empty, failed, loading};
    if !catalog_only_home(state) || !home_rows(state).is_empty() {
        return None;
    }
    let k = &state.domains.ui.state.size_provider.kit();
    if !libraries(state).any(|(_, f)| f.family == "mixed_video")
        && let Some((id, music)) =
            libraries(state).find(|(_, f)| f.family == "music")
    {
        let browse = UiShellMessage::SelectDestination(Destination::Browse(id));
        return Some(
            empty(
                k,
                Icon::Music,
                "Listen to music",
                "Browse albums, artists, songs and videos in your library.",
            )
            .action(
                action(k, format!("Open {}", music.name))
                    .lead()
                    .id("home-browse-library")
                    .on_press(browse.into()),
            )
            .into(),
        );
    }
    let feed = &state.catalog.feed;
    if feed.fetching || current(state).is_none() {
        return Some(loading(k, "Loading Home…", "").into());
    }
    if feed.error {
        let retry = UiMessage::Catalog(Message::Feed(feed.id, Event::Read));
        return Some(
            failed(
                k,
                "Home did not load",
                "Check the connection to the server and try again.",
            )
            .action(
                action(k, "Try again")
                    .id("catalog-retry-home")
                    .on_press(retry),
            )
            .into(),
        );
    }
    let (library, _) =
        libraries(state).find(|(_, f)| f.family == "mixed_video")?;
    let browse =
        UiShellMessage::SelectDestination(Destination::Browse(library));
    Some(
        empty(
            k,
            Icon::Tv,
            "No anime yet",
            "New series and films appear here after matching and review.",
        )
        .action(
            action(k, "Browse library")
                .lead()
                .id("home-browse-library")
                .on_press(browse.into()),
        )
        .into(),
    )
}

pub(crate) fn home_rows(state: &State) -> &[CatalogShelf] {
    if state.interface_mode.is_tenfoot() || subject(state) != Some(None) {
        return &[];
    }
    current(state).map_or(&[], |(_, rows)| {
        let end = rows
            .iter()
            .position(attached::is_placed)
            .unwrap_or(rows.len());
        &rows[..end]
    })
}

fn shown<'a>(
    state: &'a State,
    row: usize,
    slot: usize,
    carousel: Option<super::super::views::virtual_carousel::CarouselKey>,
) -> Option<Element<'a, UiMessage>> {
    let feed = &state.catalog.feed;
    let title = feed.rows.get(row)?.titles.get(slot)?;
    let handle = title.cover_path.as_ref().and_then(|p| feed.covers.get(p));
    Some(poster::card(
        state,
        poster::Source::Shelf(feed.id, row, slot),
        title,
        handle,
        &feed.pictures,
        poster::layout(state, title.kind.starts_with("music.")),
        carousel,
    ))
}

/// Keep action rows the same size as Continue Watching. New releases
/// and search results retain their cover or poster layout.
pub(crate) fn home_mode(shelf: &CatalogShelf) -> ViewMode {
    if matches!(shelf.key.as_str(), "listening" | "watching" | "next") {
        ViewMode::Wide
    } else {
        ViewMode::Posters
    }
}

pub(crate) fn home_card(
    state: &State,
    row: usize,
    slot: usize,
    carousel: super::super::views::virtual_carousel::CarouselKey,
) -> Option<Element<'_, UiMessage>> {
    let shelf = home_rows(state).get(row)?;
    if home_mode(shelf) == ViewMode::Wide {
        return continue_card::render(state, shelf, row, slot);
    }
    shown(state, row, slot, Some(carousel))
}

/// The shelf can combine libraries. Link to one library only if it accounts
/// for the entire row, never to an arbitrary first result.
pub(crate) fn home_more(
    state: &State,
    row: usize,
) -> Option<Element<'_, UiMessage>> {
    use super::super::{
        theme::Button, views::components::primitives::hint_tooltip,
        widgets::keyboard_action::keyboard_action_with_id,
    };
    let shelf = home_rows(state).get(row)?;
    let library = &shelf.titles.first()?.target.library;
    if !shelf.titles.iter().all(|t| &t.target.library == library) {
        return None;
    }
    let library = active(state)?.folders.iter().find(|f| f.id == *library)?;
    let sizes = &state.domains.ui.state.size_provider;
    let go = UiMessage::Catalog(Message::Feed(
        current(state)?.0,
        Event::More(row, library.id.clone()),
    ));
    let control = button(crate::common::ui_utils::icon_text_with_size(
        lucide_icons::Icon::ArrowRight,
        sizes.scale(20.0),
    ))
    .padding(sizes.scale(8.0))
    .style(Button::Icon.style())
    .on_press(go.clone());
    Some(
        hint_tooltip(
            keyboard_action_with_id(
                control,
                go,
                sizes.scale,
                iced::widget::Id::from(format!(
                    "home-open-library:{}",
                    shelf.key
                )),
            ),
            text(format!("Browse {}", library.name)).size(sizes.font.body),
            iced::widget::tooltip::Position::Bottom,
            sizes.scale,
        )
        .into(),
    )
}

/// Discovery ranks hits across all granted libraries. A single large library
/// can take the entire preview. Still offer a way to run the same search in
/// each of the other sources without suggesting they definitely have hits.
pub(super) fn search_destinations<'a>(
    s: &'a Surface,
    shelf: &CatalogShelf,
) -> impl Iterator<Item = &'a CatalogFolder> {
    let family = match shelf.key.as_str() {
        "music_matches" => Some("music"),
        "anime_matches" => Some("mixed_video"),
        _ => None,
    }
    .filter(|_| shelf.titles.len() >= 24);
    s.folders.iter().filter(move |f| {
        f.browsable() && !f.is_private && Some(f.family.as_str()) == family
    })
}

/// The Search workspace owns the scroll viewport, query field, result tabs
/// and focus ring. Catalog results never mix into the selected movie tab.
pub(crate) fn search_results(
    state: &State,
) -> Option<Element<'_, DomainMessage>> {
    use ferrex_player_kit::{Icon, action, empty, failed, loading};
    let tabs = super::search::selected(state)?;
    let kit = &state.domains.ui.state.size_provider.kit();
    let sizes = &state.domains.ui.state.size_provider;
    let feed = &state.catalog.feed;
    let family = tabs.selected.label();
    let content: Element<'_, UiMessage> =
        if state.domains.search.state.query.trim().is_empty() {
            let help = if tabs.selected == super::search::Tab::Music {
                "Look for an artist, album or song."
            } else {
                "Look for a series, film or episode."
            };
            empty(kit, Icon::Search, format!("Search {family}"), help).into()
        } else if state.domains.search.state.query.trim().len() > 256 {
            empty(
                kit,
                Icon::Search,
                "Search text is too long",
                "Use a shorter name or title.",
            )
            .into()
        } else if state
            .domains
            .search
            .state
            .query
            .trim()
            .chars()
            .any(char::is_control)
        {
            empty(
                kit,
                Icon::Search,
                "Search on one line",
                "Remove line breaks and tabs from the search text.",
            )
            .into()
        } else if (feed.fetching && tabs.row(state).is_none())
            || current(state).is_none()
        {
            loading(kit, format!("Searching {family}…"), "").into()
        } else if feed.error && tabs.row(state).is_none() {
            let retry = UiMessage::Catalog(Message::Feed(feed.id, Event::Read));
            failed(
                kit,
                format!("{family} did not load"),
                "Check your connection and try again.",
            )
            .action(
                action(kit, "Try again")
                    .id("catalog-retry-search")
                    .on_press(retry),
            )
            .into()
        } else if let Some(index) = tabs.row(state) {
            let shelf = &feed.rows[index];
            let cards =
                row(shelf.titles.iter().enumerate().filter_map(|(slot, _)| {
                    Some(
                    container(shown(state, index, slot, None)?)
                        .id(super::super::views::components::search_result_id(
                            slot,
                        ))
                        .into(),
                )
                }))
                .spacing(sizes.scale(16.))
                .wrap();
            let mut matches =
                column![].spacing(sizes.scale(16.)).width(Length::Fill);
            matches = matches.push(cards);
            if feed.error {
                let retry =
                    UiMessage::Catalog(Message::Feed(feed.id, Event::Read));
                matches = matches.push(
                    action(kit, "Couldn’t refresh results · Try again")
                        .id("catalog-retry-search")
                        .on_press(retry),
                );
            }
            for library in search_destinations(active(state)?, shelf) {
                let more = UiMessage::Catalog(Message::Feed(
                    feed.id,
                    Event::More(index, library.id.clone()),
                ));
                let present =
                    shelf.titles.iter().any(|t| t.target.library == library.id);
                let verb = if present { "See all in" } else { "Search in" };
                matches = matches.push(
                    action(kit, format!("{verb} {}", library.name))
                        .id(format!("catalog-all-in-{}", library.id))
                        .icon(Icon::ArrowRight)
                        .on_press(more),
                );
            }
            matches
                .padding(iced::Padding::ZERO.bottom(sizes.scale(32.)))
                .into()
        } else {
            empty(
                kit,
                Icon::Search,
                format!("No matches in {family}"),
                "Check the spelling or try fewer words.",
            )
            .into()
        };
    Some(content.map(DomainMessage::from))
}

pub(crate) fn with_shelves<'a>(
    state: &'a State,
    base: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let feed = &state.catalog.feed;
    if !state.interface_mode.is_tenfoot()
        || feed.id.is_nil()
        || subject(state) != Some(feed.query.as_deref())
        || !eligible(state)
    {
        return base;
    }
    let send = |event| msg(Message::Feed(feed.id, event));
    if feed.error {
        return column![
            button("Retry music and anime").on_press(send(Event::Read)),
            base,
        ]
        .spacing(8)
        .into();
    }
    let Some(current) = feed.rows.get(feed.selected) else {
        return base;
    };
    let Some(s) = active(state) else { return base };
    let mut headings = row![].spacing(6);
    for (index, shelf) in feed.rows.iter().enumerate() {
        let control = button(text(&shelf.label).size(15))
            .on_press(send(Event::Select(index)));
        headings = headings.push(if index == feed.selected {
            control
        } else {
            control.style(button::text)
        });
    }
    let mut cards = row![].spacing(8);
    for (slot, title) in current.titles.iter().enumerate() {
        let folder = s
            .folders
            .iter()
            .find(|l| l.id == title.target.library)
            .map(|f| f.name.as_str())
            .unwrap_or_default();
        let mut parts = row![].spacing(8).align_y(iced::Alignment::Center);
        if let Some(art) = title
            .cover_path
            .as_ref()
            .and_then(|path| feed.covers.get(path))
        {
            parts = parts.push(
                image(art.clone())
                    .width(52)
                    .height(52)
                    .content_fit(iced::ContentFit::Contain),
            );
        }
        let label = column![
            text(&title.title)
                .size(16)
                .wrapping(iced::widget::text::Wrapping::None),
            text(folder)
                .size(13)
                .wrapping(iced::widget::text::Wrapping::None),
        ]
        .spacing(4);
        cards = cards.push(
            button(parts.push(label))
                .width(222)
                .height(66)
                .style(button::secondary)
                .on_press(send(Event::Open(feed.selected, slot))),
        );
    }
    let strip = scrollable(cards)
        .direction(scrollable::Direction::Horizontal(Default::default()));
    let rows =
        container(column![headings.wrap(), strip].spacing(6)).padding([8, 18]);
    column![rows, container(base).height(Length::Fill)]
        .height(Length::Fill)
        .into()
}

#[cfg(test)]
pub(super) fn install_for_test(
    state: &mut State,
    rows: Vec<CatalogShelf>,
    covers: HashMap<String, image::Handle>,
) {
    state.catalog.feed = Feed {
        id: Uuid::new_v4(),
        owner: active(state).expect("fixture login").id,
        rows,
        covers,
        loaded: Some(Instant::now()),
        ..Default::default()
    };
}

/// Home and Search already own a navigation frame. Keep it while a
/// checked catalog detail is open, as well as the workspace it came from.
/// No private title or query is put into saved routing preferences.
pub(super) struct Origin {
    pub(super) direct: bool,
    search_mode: crate::domains::search::types::SearchPresentation,
    presentation: Option<super::super::collection_save::OriginContext>,
    view: ViewState,
    tab: super::super::tabs::TabId,
    scope: Scope,
    current: Option<LibraryId>,
    browse: Option<LibraryId>,
}

impl Origin {
    fn capture(state: &State) -> Option<Self> {
        if state.interface_mode.is_tenfoot() {
            return None;
        }
        subject(state)?;
        let ui = &state.domains.ui.state;
        Some(Self {
            direct: true,
            search_mode: state.domains.search.state.presentation,
            presentation: super::super::collection_save::capture_origin(
                state, None,
            ),
            view: ui.view.clone(),
            tab: state.tab_manager.active_tab_id(),
            scope: ui.scope,
            current: ui.current_library_id,
            browse: ui.library_surfaces.browse_library,
        })
    }

    pub(super) fn label(&self) -> &'static str {
        if matches!(self.view, ViewState::Search(_)) {
            "Back to Search"
        } else {
            "Back to Home"
        }
    }

    pub(super) fn restore(self, state: &mut State) -> Task<DomainMessage> {
        let ui = &mut state.domains.ui.state;
        state.domains.search.state.presentation = self.search_mode;
        ui.view = self.view;
        ui.scope = self.scope;
        ui.current_library_id = self.current;
        ui.library_surfaces.browse_library = self.browse;
        state.tab_manager.set_active_tab(self.tab);
        state
            .catalog
            .surface
            .as_mut()
            .expect("checked caller")
            .reset();
        let restore = self.presentation.map_or_else(Task::none, |context| {
            super::super::collection_save::restore_origin(
                state, &context, self.tab, None,
            )
        });
        Task::batch([restore, sync(state)])
    }
}
