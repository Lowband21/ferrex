//! The titles inside the open one, and what shares a credit or a tag with it.
//!
//! These are reads beside the page. They never take its controls away. Each
//! window has a ticket of its own, because the visit is renewed by every edit
//! of the page, and an answer counts only while its window still waits.
use super::*;

/// Read without another press. A longer list goes on when it is asked to.
const MOST: usize = 150;
/// Pages that Back shows at once, before the server has answered again.
const KEPT: usize = 6;

pub(super) const PAGE: &str = "catalog-detail-page";

/// A name on the page that leads somewhere.
#[derive(Clone, PartialEq, Eq)]
pub struct Topic {
    /// The view of the library that finds it.
    pub(super) axis: &'static str,
    pub(super) name: String,
    /// It names one item of this kind, which opens if only one is found.
    pub(super) opens: Option<&'static str>,
}

#[derive(Clone)]
pub enum Input {
    Order(&'static str),
    Season(String),
    More,
    MoreOfTopic,
    /// Every name of one group.
    Expand(&'static str),
    Again,
    Open(String),
    /// The place in the list and the title there, as they were drawn.
    Play(usize, String),
    Topic(Topic),
}

impl Input {
    /// It only reads, and leaves the page where it is.
    pub(in super::super::super) fn stays(&self) -> bool {
        !matches!(self, Self::Open(_) | Self::Play(..))
    }
}

/// The window that a read belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Ticket(pub(super) Uuid, pub(super) u64);

#[derive(Clone)]
pub enum Event {
    Read(Box<Result<CatalogAnswer, HistoryError>>),
    Scrolled(f32),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Reading {
    #[default]
    Idle,
    /// What is shown belongs to the choice before, or there is nothing yet.
    First,
    More,
    Failed,
}

#[derive(Clone, Default)]
pub(super) struct Window {
    pub(super) ticket: u64,
    pub(super) titles: Vec<CatalogTitle>,
    /// The order of what is shown, which may not be the one that was asked for.
    pub(super) scheme: &'static str,
    wanted: &'static str,
    pub(super) next: Option<CatalogCall>,
    pub(super) reading: Reading,
}

impl Window {
    pub(super) fn waits(&self) -> bool {
        matches!(self.reading, Reading::First | Reading::More)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Seasons,
    Rows,
    Topic,
}

/// What the lists of a page depend on. A favorite or a new position does not
/// read them again.
#[derive(Clone, PartialEq, Eq)]
struct Key {
    target: CatalogTarget,
    revision: i64,
    orderings: Vec<String>,
    hides_titles: bool,
}

impl Key {
    fn of(detail: &CatalogDetail) -> Self {
        Self {
            target: detail.summary.target.clone(),
            revision: detail.summary.revision,
            orderings: detail.orderings.clone(),
            hides_titles: detail
                .media
                .as_ref()
                .and_then(|m| m.viewer.as_ref())
                .is_some_and(|v| v.hide_episode_titles),
        }
    }
}

#[derive(Default)]
pub(in super::super::super) struct Inline {
    /// Never goes back, so that an old answer cannot meet a new window.
    serial: u64,
    of: Option<Key>,
    /// The title that was pressed, until its page is here.
    pub(super) opening: Option<CatalogTitle>,
    pub(super) order: &'static str,
    pub(super) seasons: Window,
    pub(super) season: Option<String>,
    pub(super) rows: Window,
    pub(super) topic: Option<(Topic, Window)>,
    pub(super) expanded: Vec<&'static str>,
    offset: f32,
    kept: Vec<Kept>,
}

/// A page on the way back.
struct Kept {
    detail: CatalogDetail,
    covers: HashMap<String, image::Handle>,
    of: Option<Key>,
    order: &'static str,
    seasons: Window,
    season: Option<String>,
    rows: Window,
    offset: f32,
}

impl Inline {
    /// A new page begins. The way back stays.
    pub(in super::super::super) fn clear(&mut self) {
        *self = Self {
            serial: self.serial,
            kept: std::mem::take(&mut self.kept),
            ..Self::default()
        };
    }

    pub(in super::super::super) fn forget(&mut self) {
        self.kept.clear();
    }

    /// The titles whose covers the page draws. The tracks of an album have the
    /// cover that is already on top of it.
    pub(in super::super::super) fn titles(
        &self,
    ) -> impl Iterator<Item = &CatalogTitle> {
        let rows = (self.rows.scheme != "album").then_some(&self.rows.titles);
        let topic = self.topic.iter().map(|(_, window)| &window.titles);
        self.opening
            .iter()
            .chain(rows.into_iter().chain(topic).flatten())
    }

    fn window(&mut self, slot: Slot) -> Option<&mut Window> {
        match slot {
            Slot::Seasons => Some(&mut self.seasons),
            Slot::Rows => Some(&mut self.rows),
            Slot::Topic => self.topic.as_mut().map(|(_, window)| window),
        }
    }

    fn waiting(&self, ticket: u64) -> Option<Slot> {
        let topic = self.topic.as_ref().map(|(_, window)| window);
        [
            (Slot::Seasons, Some(&self.seasons)),
            (Slot::Rows, Some(&self.rows)),
            (Slot::Topic, topic),
        ]
        .into_iter()
        .find(|(_, window)| {
            window.is_some_and(|w| w.ticket == ticket && w.waits())
        })
        .map(|(slot, _)| slot)
    }

    fn unfinished(&self) -> bool {
        self.seasons.waits() || self.rows.waits()
    }
}

/// The order a page opens with: what an album, a series or an artist is made
/// of, and else the order that Play follows.
fn first_order(detail: &CatalogDetail) -> Option<&'static str> {
    [
        "album",
        "season",
        "episode",
        "albums",
        "folders",
        "songs",
        "videos",
        "music_videos",
    ]
    .into_iter()
    .find(|order| detail.orderings.iter().any(|o| o == order))
    .or_else(|| sequence::preferred(detail).map(|(order, _)| order))
    .or_else(|| {
        detail
            .orderings
            .iter()
            .find_map(|order| ordering_label(order))
            .map(|(order, _)| order)
    })
}

fn ask(
    s: &mut Surface,
    slot: Slot,
    reading: Reading,
    call: CatalogCall,
) -> Task<DomainMessage> {
    s.inline.serial += 1;
    let serial = s.inline.serial;
    let Some(window) = s.inline.window(slot) else {
        return Task::none();
    };
    window.ticket = serial;
    window.reading = reading;
    window.next = None;
    let ticket = Ticket(s.id, serial);
    let connection = s.connection.clone();
    Task::perform(
        async move { connection.exchange(&call).await },
        move |answer| {
            msg(Message::Inline(ticket, Event::Read(Box::new(answer))))
        },
    )
}

fn children(
    s: &mut Surface,
    slot: Slot,
    parent: &CatalogTarget,
    scheme: &'static str,
) -> Task<DomainMessage> {
    let call = s
        .session()
        .and_then(|session| session.children(parent, scheme.into()).ok());
    let Some(window) = s.inline.window(slot) else {
        return Task::none();
    };
    window.wanted = scheme;
    match call {
        Some(call) => ask(s, slot, Reading::First, call),
        None => {
            window.reading = Reading::Failed;
            Task::none()
        }
    }
}

/// Reads the chosen order. What is shown stays until the answer is here.
fn read(s: &mut Surface) -> Task<DomainMessage> {
    let Some(parent) = s.detail.as_ref().map(|d| d.summary.target.clone())
    else {
        return Task::none();
    };
    match s.inline.order {
        "" => Task::none(),
        "season" => children(s, Slot::Seasons, &parent, "season"),
        order => children(s, Slot::Rows, &parent, order),
    }
}

fn read_season(s: &mut Surface) -> Task<DomainMessage> {
    let season = s.inline.season.as_ref().and_then(|season| {
        let mut all = s.inline.seasons.titles.iter();
        all.find(|title| &title.target.item == season)
    });
    let Some(season) = season.map(|title| title.target.clone()) else {
        return Task::none();
    };
    children(s, Slot::Rows, &season, "episode")
}

/// The page is here, or it came again.
pub(in super::super::super) fn opened(s: &mut Surface) -> Task<DomainMessage> {
    s.inline.opening = None;
    let Some(detail) = s.detail.as_ref().filter(|_| s.is_collection()) else {
        return Task::none();
    };
    let key = Key::of(detail);
    if s.inline.of.as_ref() == Some(&key) && !s.inline.unfinished() {
        return Task::none();
    }
    let first = first_order(detail).unwrap_or_default();
    let kept = s
        .inline
        .of
        .as_ref()
        .is_some_and(|of| of.target == key.target);
    if !kept || !key.orderings.iter().any(|o| o == s.inline.order) {
        s.inline.order = first;
        s.inline.season = None;
    }
    if !kept {
        s.inline.seasons = Window::default();
        s.inline.rows = Window::default();
        s.inline.topic = None;
    }
    s.inline.of = Some(key);
    read(s)
}

/// A page is left for another one. Back should find it as it was. Only a page
/// of this module was [`opened`], so television and videos of one's own keep
/// what Back did before.
pub(in super::super::super) fn leaving(s: &mut Surface, from: &CatalogRoute) {
    let CatalogRoute::Detail { item, .. } = from else {
        if matches!(from, CatalogRoute::Titles { .. }) {
            s.inline.forget();
        }
        return;
    };
    if s.inline.of.is_none() {
        return;
    }
    let Some(detail) = s.detail.take_if(|d| &d.summary.target.item == item)
    else {
        return;
    };
    let inline = &mut s.inline;
    if inline.kept.len() == KEPT {
        inline.kept.remove(0);
    }
    inline.kept.push(Kept {
        detail,
        covers: std::mem::take(&mut s.covers),
        of: inline.of.take(),
        order: inline.order,
        seasons: std::mem::take(&mut inline.seasons),
        season: inline.season.take(),
        rows: std::mem::take(&mut inline.rows),
        offset: inline.offset,
    });
}

/// Shows a page that was left, while the server is asked for it again.
pub(in super::super::super) fn returned(
    s: &mut Surface,
) -> Task<DomainMessage> {
    let CatalogRoute::Detail { item, .. } = s.nav.visit().route else {
        return Task::none();
    };
    let inline = &mut s.inline;
    let place = inline
        .kept
        .iter()
        .rposition(|kept| kept.detail.summary.target.item == item);
    let Some(kept) = place.and_then(|place| {
        inline.kept.truncate(place + 1);
        inline.kept.pop()
    }) else {
        return top();
    };
    inline.of = kept.of;
    inline.order = kept.order;
    inline.seasons = kept.seasons;
    inline.season = kept.season;
    inline.rows = kept.rows;
    inline.offset = kept.offset;
    s.detail = Some(kept.detail);
    s.covers = kept.covers;
    scroll(kept.offset)
}

fn scroll(y: f32) -> Task<DomainMessage> {
    iced::widget::operation::scroll_to(
        iced::widget::Id::new(PAGE),
        iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
    )
}

/// One page follows another in the same place of the window, and would open as
/// far down as the last one was.
pub(in super::super::super) fn top() -> Task<DomainMessage> {
    scroll(0.0)
}

/// What the next page can show at once: the title that was pressed.
pub(in super::super::super) struct Seed {
    title: CatalogTitle,
    cover: Option<(String, image::Handle)>,
}

impl Seed {
    pub(in super::super::super) fn of(
        s: &Surface,
        title: &CatalogTitle,
    ) -> Self {
        let cover = title
            .cover_path
            .as_ref()
            .and_then(|path| Some((path.clone(), s.covers.get(path)?.clone())));
        Self {
            title: title.clone(),
            cover,
        }
    }

    pub(in super::super::super) fn sow(self, s: &mut Surface) {
        s.inline.opening = Some(self.title);
        s.covers.extend(self.cover);
    }
}

fn open(
    s: &mut Surface,
    title: &CatalogTitle,
    play: bool,
) -> Task<DomainMessage> {
    let seed = Seed::of(s, title);
    let CatalogTarget { library, item } = title.target.clone();
    let Some(task) = s.visit(CatalogRoute::Detail { library, item }) else {
        s.notice = Some("Go back a few pages to open more from here.".into());
        return Task::none();
    };
    s.play_on_open = play;
    seed.sow(s);
    task
}

/// A title that this page offers. Nothing else opens from here.
fn offered(s: &Surface, item: &str) -> Option<CatalogTitle> {
    let inline = &s.inline;
    let topic = inline.topic.iter().flat_map(|(_, window)| &window.titles);
    let listed = inline
        .rows
        .titles
        .iter()
        .chain(&inline.seasons.titles)
        .chain(topic)
        .find(|title| title.target.item == item);
    if let Some(title) = listed {
        return Some(title.clone());
    }
    let detail = s.detail.as_ref()?;
    let mut related = detail.media.as_ref()?.related.iter();
    let related = related.find(|related| related.item == item)?;
    Some(CatalogTitle {
        target: CatalogTarget {
            library: detail.summary.target.library.clone(),
            item: related.item.clone(),
        },
        kind: detail.summary.kind.clone(),
        title: related.title.clone(),
        revision: 0,
        available: true,
        cover_path: None,
        byline: None,
        gap_from: None,
    })
}

pub(in super::super::super) fn act(
    s: &mut Surface,
    input: Input,
) -> Task<DomainMessage> {
    if !matches!(s.nav.visit().route, CatalogRoute::Detail { .. }) {
        return Task::none();
    }
    match input {
        Input::Order(order) => {
            let offered = s
                .detail
                .as_ref()
                .is_some_and(|d| d.orderings.iter().any(|o| o == order));
            if !offered || s.inline.order == order {
                return Task::none();
            }
            s.inline.order = order;
            s.inline.season = None;
            // Only the order that was chosen last may still answer.
            s.inline.seasons.reading = Reading::Idle;
            s.inline.rows.reading = Reading::Idle;
            read(s)
        }
        Input::Season(season) => {
            let mut seasons = s.inline.seasons.titles.iter();
            if s.inline.season.as_ref() == Some(&season)
                || !seasons.any(|title| title.target.item == season)
            {
                return Task::none();
            }
            s.inline.season = Some(season);
            read_season(s)
        }
        Input::More => match s.inline.rows.next.take() {
            Some(next) => ask(s, Slot::Rows, Reading::More, next),
            None => Task::none(),
        },
        Input::MoreOfTopic => {
            let topic = s.inline.topic.as_mut();
            match topic.and_then(|(_, window)| window.next.take()) {
                Some(next) => ask(s, Slot::Topic, Reading::More, next),
                None => Task::none(),
            }
        }
        Input::Expand(group) => {
            if !s.inline.expanded.contains(&group) {
                s.inline.expanded.push(group);
            }
            Task::none()
        }
        Input::Again => {
            let topic = s
                .inline
                .topic
                .as_ref()
                .filter(|(_, window)| window.reading == Reading::Failed)
                .map(|(topic, _)| topic.clone());
            let topic = topic.map(|topic| {
                s.inline.topic = None;
                look_up(s, topic)
            });
            let rows = if s.inline.seasons.reading == Reading::Failed {
                read(s)
            } else if s.inline.rows.reading == Reading::Failed {
                if s.inline.order == "season" {
                    read_season(s)
                } else {
                    read(s)
                }
            } else {
                Task::none()
            };
            Task::batch(topic.into_iter().chain([rows]))
        }
        Input::Open(item) => {
            let Some(title) = offered(s, &item) else {
                return Task::none();
            };
            s.sequence.reset_order();
            open(s, &title, false)
        }
        Input::Play(place, item) => play(s, place, &item),
        Input::Topic(topic) => {
            if s.inline.topic.take().is_some_and(|(open, _)| open == topic) {
                return Task::none();
            }
            look_up(s, topic)
        }
    }
}

/// Plays from here on, in the order that is on screen.
fn play(s: &mut Surface, place: usize, item: &str) -> Task<DomainMessage> {
    let rows = &s.inline.rows;
    let at = |place: usize| {
        let title = rows.titles.get(place)?;
        (title.target.item == item).then_some(place)
    };
    // The list may have come again between the drawing and the press.
    let place = at(place).or_else(|| {
        rows.titles
            .iter()
            .position(|title| title.target.item == item)
    });
    let Some(place) = place else {
        return Task::none();
    };
    let title = rows.titles[place].clone();
    if !title.available {
        return Task::none();
    }
    let titles = rows.titles.clone();
    s.sequence.reset_order();
    let lineup = &mut s.sequence.lineup;
    if lineup.insert(titles, false) && lineup.choose(place as u64 + 1).is_none()
    {
        *lineup = Default::default();
    }
    open(s, &title, true)
}

fn look_up(s: &mut Surface, topic: Topic) -> Task<DomainMessage> {
    let call = s.detail.as_ref().and_then(|detail| {
        let library = &detail.summary.target.library;
        s.session()?.browse(library, topic.axis, &topic.name).ok()
    });
    let known = call.is_some();
    let window = Window {
        reading: if known {
            Reading::First
        } else {
            Reading::Failed
        },
        ..Window::default()
    };
    s.inline.topic = Some((topic, window));
    match call {
        Some(call) => ask(s, Slot::Topic, Reading::First, call),
        None => Task::none(),
    }
}

pub(in super::super::super) fn received(
    state: &mut State,
    ticket: Ticket,
    event: Event,
) -> DomainUpdateResult {
    let Some(s) = state.catalog.surface.as_mut().filter(|s| s.id == ticket.0)
    else {
        return none();
    };
    let answer = match event {
        Event::Scrolled(offset) => {
            if s.detail.is_some() {
                s.inline.offset = offset;
            }
            return none();
        }
        Event::Read(answer) => *answer,
    };
    let Some(slot) = s.inline.waiting(ticket.1) else {
        return none();
    };
    let answer = match answer {
        Err(error)
            if matches!(
                error.failure,
                HistoryFailure::AccessDenied
                    | HistoryFailure::IdentityChanged
                    | HistoryFailure::Reauthentication
            ) =>
        {
            return failure(state, error);
        }
        answer => answer.ok(),
    };
    let page = answer.and_then(|answer| {
        let page = match answer.data {
            CatalogData::Children(children) => children.page?,
            CatalogData::Page(page) => page,
            _ => return None,
        };
        Some((page, answer.next))
    });
    let window = s.inline.window(slot).expect("a window that waits");
    let Some((page, next)) = page else {
        window.reading = Reading::Failed;
        return none();
    };
    let first = window.reading == Reading::First;
    window.reading = Reading::Idle;
    let known = if first { 0 } else { window.titles.len() };
    if first {
        window.scheme = window.wanted;
        window.titles = page.titles;
    } else {
        window.titles.extend(page.titles);
    }
    let goes_on = slot != Slot::Topic && window.titles.len() < MOST;
    let more = match next {
        Some(next) if goes_on => Some(ask(s, slot, Reading::More, next)),
        next => {
            window.next = next;
            None
        }
    };
    let then = match slot {
        Slot::Seasons => choose_season(s, known, more.is_none()),
        Slot::Topic => found(s),
        _ => Task::none(),
    };
    // The covers come once, when the whole list is known.
    let art = if more.is_some() || slot == Slot::Seasons {
        Task::none()
    } else {
        s.art()
    };
    done(Task::batch(more.into_iter().chain([then, art])))
}

/// Keeps the season somebody chose, on whichever page of the list it comes.
/// Without one, Specials come first in the order, but nobody begins a series
/// with them.
fn choose_season(
    s: &mut Surface,
    known: usize,
    last: bool,
) -> Task<DomainMessage> {
    let seasons = &s.inline.seasons.titles;
    if let Some(chosen) = &s.inline.season {
        let mut all = seasons.iter();
        match all.position(|title| &title.target.item == chosen) {
            Some(at) if at >= known => return read_season(s),
            // Its episodes were asked for with an earlier page.
            Some(_) => return Task::none(),
            None if !last => return Task::none(),
            None => {}
        }
    }
    let season = seasons
        .iter()
        .find(|title| title.title != "Specials")
        .or_else(|| seasons.first());
    s.inline.season = season.map(|title| title.target.item.clone());
    if s.inline.season.is_none() {
        s.inline.rows = Window::default();
    }
    read_season(s)
}

/// A name that belongs to one item opens it. Several stay to choose from.
fn found(s: &mut Surface) -> Task<DomainMessage> {
    let Some((topic, window)) = &s.inline.topic else {
        return Task::none();
    };
    let Some(kind) = topic.opens else {
        return Task::none();
    };
    let name = topic.name.to_lowercase();
    let mut same = window
        .titles
        .iter()
        .filter(|t| t.kind == kind && t.title.to_lowercase() == name);
    let (Some(title), None) = (same.next().cloned(), same.next()) else {
        return Task::none();
    };
    s.inline.topic = None;
    s.sequence.reset_order();
    open(s, &title, false)
}

pub(super) fn ticket(s: &Surface) -> Ticket {
    Ticket(s.id, 0)
}
