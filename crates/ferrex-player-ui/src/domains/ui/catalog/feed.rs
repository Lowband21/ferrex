//! Extra rows use the ordinary Home and Search destinations. They retain
//! only the current subject, with an independent token for reads and covers.
use super::super::shell_ui::{Destination, UiShellMessage, update_shell_ui};
use super::*;
use iced::{
    Element, Length,
    widget::{button, column, container, row, scrollable, text},
};

#[derive(Default)]
pub(super) struct Feed {
    id: Uuid,
    query: Option<String>,
    rows: Vec<CatalogShelf>,
    selected: usize,
    covers: HashMap<String, image::Handle>,
    loaded: Option<Instant>,
    fetching: bool,
    error: bool,
}

#[derive(Clone)]
pub enum Event {
    Read,
    Rows(Result<Vec<CatalogShelf>, HistoryError>),
    Art(usize, String, Result<image::Handle, HistoryError>),
    Select(usize),
    Open(usize, usize),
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
            (!query.is_empty() && query.len() <= 256).then_some(Some(query))
        }
        _ => None,
    }
}

fn eligible(state: &State) -> bool {
    active(state).is_some_and(|s| {
        s.folders.iter().any(|f| {
            f.browsable()
                && matches!(f.family.as_str(), "music" | "mixed_video")
        })
    })
}

pub(super) fn sync(state: &mut State) -> Task<DomainMessage> {
    let Some(query) = subject(state).filter(|_| eligible(state)) else {
        if !state.catalog.feed.id.is_nil() {
            state.catalog.feed = Feed::default();
        }
        return Task::none();
    };
    let feed = &state.catalog.feed;
    if !feed.id.is_nil()
        && feed.query.as_deref() == query
        && (feed.fetching
            || feed.error
            || feed
                .loaded
                .is_none_or(|t| t.elapsed() < Duration::from_secs(60)))
    {
        return Task::none();
    }
    let delay = query.is_some();
    let id = Uuid::new_v4();
    if feed.id.is_nil() || query != feed.query.as_deref() {
        state.catalog.feed = Feed {
            id,
            query: query.map(str::to_owned),
            ..Default::default()
        };
    }
    state.catalog.feed.id = id;
    state.catalog.feed.fetching = true;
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
    feed.covers.clear();
    let selected = feed.selected;
    let id = feed.id;
    let Some(row) = feed.rows.get(selected) else {
        return Task::none();
    };
    Task::batch(row.titles.iter().take(12).filter_map(|title| {
        let path = title.cover_path.clone()?;
        let connection = s.connection.clone();
        let title = title.clone();
        let session = session.clone();
        Some(Task::perform(
            async move {
                connection
                    .cover(&session, &title)
                    .await
                    .map(image::Handle::from_bytes)
            },
            move |reply| {
                msg(Message::Feed(
                    id,
                    Event::Art(selected, path.clone(), reply),
                ))
            },
        ))
    }))
}

fn refused(state: &mut State, error: HistoryError) -> DomainUpdateResult {
    state.catalog.feed = Feed::default();
    failure(state, error)
}

pub(super) fn update(
    state: &mut State,
    id: Uuid,
    event: Event,
) -> DomainUpdateResult {
    let feed = &state.catalog.feed;
    if feed.id != id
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
                session.discover(feed.query.as_deref()).ok()
            }) else {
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
        Event::Rows(Err(error)) | Event::Art(_, _, Err(error))
            if matches!(
                error.failure,
                HistoryFailure::AccessDenied
                    | HistoryFailure::IdentityChanged
                    | HistoryFailure::Reauthentication
            ) =>
        {
            refused(state, error)
        }
        Event::Rows(Err(_)) => {
            state.catalog.feed = Feed {
                error: true,
                fetching: false,
                id,
                query: feed.query.clone(),
                ..Default::default()
            };
            none()
        }
        Event::Rows(Ok(rows)) => {
            let feed = &mut state.catalog.feed;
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
            done(art(state))
        }
        Event::Art(index, path, Ok(handle)) if feed.selected == index => {
            state.catalog.feed.covers.insert(path, handle);
            none()
        }
        Event::Select(index)
            if index < feed.rows.len() && index != feed.selected =>
        {
            state.catalog.feed.selected = index;
            done(art(state))
        }
        Event::Open(index, slot) if index == feed.selected => {
            let Some(target) = feed
                .rows
                .get(index)
                .and_then(|row| row.titles.get(slot))
                .map(|title| title.target.clone())
            else {
                return none();
            };
            open_title(state, target)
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
    let mut result = update_shell_ui(
        state,
        UiShellMessage::SelectDestination(Destination::Browse(LibraryId(id))),
    );
    if visible(state)
        && let Some(s) = state.catalog.surface.as_mut()
        && s.selected().is_some_and(|f| f.id == target.library)
        && let Some(task) = s.visit(CatalogRoute::Detail {
            library: target.library,
            item: target.item,
        })
    {
        result.task = Task::batch([result.task, task]);
    }
    result
}

pub(crate) fn with_shelves<'a>(
    state: &'a State,
    base: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let feed = &state.catalog.feed;
    if feed.id.is_nil()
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
