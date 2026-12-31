//! Desktop Search keeps its native result tabs. Optional libraries add
//! only the tabs this login can use. Their result cards use catalog grants,
//! so a song or a film in Anime never needs an ordinary movie identity.
use super::*;
use crate::domains::{
    search::{SearchMessage, types::SearchMediaTab},
    ui::search_sessions::Route,
};
use iced::widget::Id;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Indexed(SearchMediaTab),
    Music,
    Anime,
}
impl Tab {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Indexed(tab) => tab.label(),
            Self::Music => "Music",
            Self::Anime => "Anime",
        }
    }
    fn key(self) -> Option<&'static str> {
        match self {
            Self::Music => Some("music_matches"),
            Self::Anime => Some("anime_matches"),
            Self::Indexed(_) => None,
        }
    }
    pub(crate) fn id(self) -> Id {
        Id::from(format!("search-tab:{}", self.label()))
    }
}

#[derive(Default)]
pub(super) struct Selection {
    session: Uuid,
    owner: Uuid,
    selected: Option<Tab>,
    offsets: [[f32; 2]; 2],
    cursors: [Option<usize>; 2],
    feed: Uuid,
}

#[derive(Clone, Copy)]
pub(crate) struct Tabs {
    owner: Uuid,
    session: Uuid,
    music: bool,
    anime: bool,
    pub(crate) indexed: bool,
    pub(crate) selected: Tab,
    feed: Uuid,
    row: Option<usize>,
    pub(crate) length: usize,
    pub(crate) cursor: Option<usize>,
}

fn families(s: &Surface) -> (bool, bool) {
    let offered = |kind: &str| {
        s.folders
            .iter()
            .any(|f| f.browsable() && !f.is_private && f.family == kind)
    };
    (offered("music"), offered("mixed_video"))
}

pub(crate) fn guidance(state: &State) -> Option<&'static str> {
    let s = active(state)?;
    if state.interface_mode.is_tenfoot() || s.has_indexed_libraries() {
        return None;
    }
    match families(s) {
        (true, false) => Some("Enter an artist, album or song title."),
        (false, true) => Some("Enter a series, film or episode title."),
        (true, true) => Some(
            "Search by title or artist. Choose Music or Anime to see those results.",
        ),
        _ => None,
    }
}

pub(crate) fn tabs(state: &State) -> Option<Tabs> {
    let ui = &state.domains.ui.state;
    if state.interface_mode.is_tenfoot()
        || ui.search_sessions.workspace.builder()
        || !matches!(ui.view,ViewState::Search(ref r) if !matches!(r,Route::History))
    {
        return None;
    }
    let s = active(state)?;
    let (music, anime) = families(s);
    if !music && !anime {
        return None;
    }
    let session = ui.search_sessions.active;
    let retained = &state.catalog.find;
    let tab = if retained.owner == s.id && retained.session == session {
        retained.selected.filter(|t| match t {
            Tab::Music => music,
            Tab::Anime => anime,
            _ => false,
        })
    } else {
        None
    };
    // Choose before the first results arrive. Prefer the calling library,
    // then the first public family in this account's directory.
    let indexed = s.has_indexed_libraries();
    let selected = tab.unwrap_or_else(|| {
        if indexed {
            return Tab::Indexed(state.domains.search.state.media_tab);
        }
        let mut available =
            s.folders.iter().filter(|f| f.browsable() && !f.is_private);
        let caller = ui.scope.lib_id().and_then(|library| {
            let id = library.0.to_string();
            available.clone().find(|f| f.id == id)
        });
        match caller.or_else(|| available.next()) {
            Some(folder) if folder.family == "mixed_video" => Tab::Anime,
            _ => Tab::Music,
        }
    });
    let feed = state.catalog.feed.id;
    let hits = selected.key().and_then(|key| {
        feed::current(state)?
            .1
            .iter()
            .enumerate()
            .find(|(_, r)| r.key == key)
    });
    let length = hits.map_or(0, |(_, r)| r.titles.len());
    let row = hits.map(|(n, _)| n);
    let cursor =
        retained.cursors[usize::from(selected == Tab::Anime)].filter(|n| {
            *n < length
                && retained.owner == s.id
                && retained.session == session
                && retained.feed == feed
        });
    Some(Tabs {
        owner: s.id,
        session,
        music,
        anime,
        indexed,
        selected,
        feed,
        row,
        length,
        cursor,
    })
}

impl Tabs {
    pub(crate) fn extra(self) -> impl Iterator<Item = Tab> {
        [
            self.music.then_some(Tab::Music),
            self.anime.then_some(Tab::Anime),
        ]
        .into_iter()
        .flatten()
    }
    pub(crate) fn shows_results(self) -> bool {
        self.selected.key().is_some()
    }
    pub(crate) fn count(self, state: &State, tab: Tab) -> Option<usize> {
        let key = tab.key()?;
        let (_, rows) = feed::current(state)?;
        let feed = &state.catalog.feed;
        if feed.query.is_none()
            || (feed.fetching || feed.error) && rows.is_empty()
        {
            return None;
        }
        Some(
            rows.iter()
                .find(|r| r.key == key)
                .map_or(0, |r| r.titles.len()),
        )
    }
    pub(crate) fn select(self, tab: Tab) -> DomainMessage {
        msg(Message::SearchTab(self.owner, self.session, tab))
    }
    pub(crate) fn step(self, backwards: bool) -> (Id, DomainMessage) {
        let order = [SearchMediaTab::Movies, SearchMediaTab::Series]
            .map(Tab::Indexed)
            .into_iter()
            .filter(|_| self.indexed)
            .chain(self.extra())
            .collect::<Vec<_>>();
        let index = order.iter().position(|x| *x == self.selected).unwrap_or(0);
        let next = order[(index + if backwards { order.len() - 1 } else { 1 })
            % order.len()];
        (next.id(), self.select(next))
    }
    fn index(self) -> usize {
        usize::from(self.selected == Tab::Anime)
    }
    pub(crate) fn position(self, state: &State, detached: bool) -> f32 {
        let selection = &state.catalog.find;
        if selection.owner != self.owner
            || selection.session != self.session
            || selection.feed != state.catalog.feed.id
        {
            return 0.;
        }
        selection.offsets[self.index()][usize::from(detached)]
    }
    pub(crate) fn scroll(
        self,
        feed: Uuid,
        detached: bool,
        y: f32,
    ) -> DomainMessage {
        msg(Message::SearchScroll(
            self.owner,
            self.session,
            self.selected,
            feed,
            detached,
            y,
        ))
    }
    pub(super) fn row(self, state: &State) -> Option<usize> {
        if self.feed != state.catalog.feed.id {
            return None;
        }
        self.row
    }

    pub(crate) fn offset_message(
        self,
        detached: bool,
        y: f32,
    ) -> DomainMessage {
        self.scroll(self.feed, detached, y)
    }

    pub(crate) fn focus(self, index: Option<usize>) -> DomainMessage {
        msg(Message::SearchCursor(
            self.owner,
            self.session,
            self.selected,
            self.feed,
            index,
        ))
    }

    pub(crate) fn next(self, previous: bool) -> DomainMessage {
        let next = match (self.cursor, previous) {
            (_, _) if self.length == 0 => None,
            (None, true) => Some(self.length - 1),
            (None, false) => Some(0),
            (Some(0), true) => None,
            (Some(n), true) => Some(n - 1),
            (Some(n), false) => Some((n + 1).min(self.length - 1)),
        };
        self.focus(next)
    }

    pub(crate) fn open(self) -> Option<DomainMessage> {
        Some(msg(Message::Feed(
            self.feed,
            feed::Event::Open(self.row?, self.cursor?),
        )))
    }
}

pub(super) fn choose(
    state: &mut State,
    owner: Uuid,
    session: Uuid,
    tab: Tab,
) -> DomainUpdateResult {
    let Some(tabs) =
        tabs(state).filter(|t| t.owner == owner && t.session == session)
    else {
        return none();
    };
    if (tab.key().is_none() && (!tabs.indexed || tabs.selected == tab))
        || (tab.key().is_some() && !tabs.extra().any(|x| x == tab))
    {
        return none();
    }
    let selection = state.catalog.find.for_session(owner, session);
    match tab {
        Tab::Indexed(tab) => {
            selection.selected = None;
            done(Task::done(DomainMessage::Search(
                SearchMessage::SetMediaTab(tab),
            )))
        }
        _ => {
            selection.selected = Some(tab);
            none()
        }
    }
}

pub(super) fn scrolled(
    state: &mut State,
    owner: Uuid,
    session: Uuid,
    tab: Tab,
    feed: Uuid,
    detached: bool,
    y: f32,
) -> DomainUpdateResult {
    if let Some(t) = tabs(state)
        && t.owner == owner
        && t.session == session
        && t.selected == tab
        && t.shows_results()
        && state.catalog.feed.id == feed
        && y.is_finite()
    {
        let selection = state.catalog.find.for_session(owner, session);
        if selection.feed != feed {
            selection.reset_feed(feed);
        }
        selection.selected = Some(tab);
        selection.offsets[t.index()][usize::from(detached)] = y.max(0.);
    }
    none()
}

pub(crate) fn selected(state: &State) -> Option<Tabs> {
    tabs(state).filter(|t| t.shows_results())
}

pub(crate) fn feed_id(state: &State) -> Uuid {
    state.catalog.feed.id
}

impl Selection {
    fn for_session(&mut self, owner: Uuid, session: Uuid) -> &mut Self {
        if self.owner != owner || self.session != session {
            *self = Self {
                owner,
                session,
                ..Default::default()
            };
        }
        self
    }

    fn reset_feed(&mut self, new: Uuid) {
        self.feed = new;
        self.offsets = Default::default();
        self.cursors = Default::default();
    }

    pub(super) fn replace_rows(
        &mut self,
        old: Uuid,
        new: Uuid,
        before: &[CatalogShelf],
        after: &[CatalogShelf],
    ) {
        if old != self.feed {
            return;
        }
        for (cursor, tab) in
            self.cursors.iter_mut().zip([Tab::Music, Tab::Anime])
        {
            *cursor = cursor.and_then(|n| {
                let key = tab.key()?;
                let target = &before
                    .iter()
                    .find(|r| r.key == key)?
                    .titles
                    .get(n)?
                    .target;
                after
                    .iter()
                    .find(|r| r.key == key)?
                    .titles
                    .iter()
                    .position(|title| &title.target == target)
            });
        }
        self.feed = new;
    }

    pub(super) fn carry(&mut self, old: Uuid, new: Uuid) {
        if old == self.feed {
            self.feed = new;
        }
    }
}

pub(super) fn cursor(
    state: &mut State,
    owner: Uuid,
    session: Uuid,
    tab: Tab,
    feed: Uuid,
    index: Option<usize>,
) -> DomainUpdateResult {
    let Some(t) = selected(state).filter(|t| {
        t.owner == owner
            && t.session == session
            && t.selected == tab
            && t.feed == feed
            && index.is_none_or(|n| n < t.length)
    }) else {
        return none();
    };
    let selection = state.catalog.find.for_session(owner, session);
    if selection.feed != feed {
        selection.reset_feed(feed);
    }
    selection.selected = Some(tab);
    selection.cursors[t.index()] = index;
    if index.is_some() {
        none()
    } else {
        done(super::super::windows::focus::focus_active_search_input(
            state,
        ))
    }
}
