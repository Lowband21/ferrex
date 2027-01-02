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
    SeasonDetails(String),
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
        !matches!(
            self,
            Self::Open(_) | Self::SeasonDetails(_) | Self::Play(..)
        )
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
    // Ordinal, not an item ID. Two editions of the same recording can
    // legitimately occupy different positions in an order.
    pub(super) cards: Vec<CatalogCard>,
    // Revalidate visible children on the way back without temporarily
    // shrinking a long track list to its first page.
    replacement: Option<Replacement>,
    /// The order of what is shown, which may not be the one that was asked for.
    pub(super) scheme: &'static str,
    wanted: &'static str,
    pub(super) next: Option<CatalogCall>,
    pub(super) reading: Reading,
}

#[derive(Clone, Default)]
struct Replacement {
    titles: Vec<CatalogTitle>,
    cards: Vec<CatalogCard>,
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
    neighbors: Option<CatalogSiblingWindow>,
    preferred: Option<String>,
    hides_titles: bool,
}

impl Key {
    fn of(detail: &CatalogDetail) -> Self {
        Self {
            target: detail.summary.target.clone(),
            revision: detail.summary.revision,
            orderings: detail.orderings.clone(),
            neighbors: detail.overview.as_ref().and_then(|o| o.siblings),
            preferred: detail
                .media
                .as_ref()
                .and_then(|m| m.viewer.as_ref()?.watch_order.clone()),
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
    pub(in super::super::super) revalidate: bool,
    /// The title that was pressed, until its page is here.
    pub(super) opening: Option<CatalogTitle>,
    pub(super) opening_frame: Option<CatalogImage>,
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
    playback: Option<Box<PlaybackOrder>>,
}

/// Only the personal order and the position of its next read travel with a
/// page. Back never restores a player, prepared file or in-flight request.
struct PlaybackOrder {
    lineup: CatalogLineup,
    following: Option<following::Following>,
}

/// Refreshing the list can move a title. A title link has no occurrence
/// number, so a repeated target is only safe at the exact row pressed.
fn row_place(rows: &Window, item: &str, at: Option<usize>) -> Option<usize> {
    if let Some(at) = at
        && rows.titles.get(at).is_some_and(|t| t.target.item == item)
    {
        return Some(at);
    }
    let mut matches = rows
        .titles
        .iter()
        .enumerate()
        .filter(|(_, t)| t.target.item == item);
    let (place, _) = matches.next()?;
    matches.next().is_none().then_some(place)
}

impl PlaybackOrder {
    fn from_row(
        rows: &Window,
        title: &CatalogTitle,
        at: Option<usize>,
    ) -> Option<Self> {
        if !rows::plays_here(title) {
            return None;
        }
        let place = row_place(rows, &title.target.item, at)?;
        if rows.titles[place].target != title.target {
            return None;
        }
        let mut lineup = CatalogLineup::default();
        if !lineup.insert(rows.titles.clone(), false) {
            return None;
        }
        lineup.choose(place as u64 + 1)?;
        let following = rows
            .next
            .clone()
            .map(|call| following::Following::cursor(call, rows.titles.len()));
        Some(Self { lineup, following })
    }

    fn restore(self, s: &mut Surface) {
        s.sequence.lineup = self.lineup;
        s.sequence.following = self.following;
    }
}

impl Inline {
    fn neighbors(&self) -> Option<CatalogSiblingWindow> {
        self.of.as_ref().and_then(|key| key.neighbors)
    }

    pub(in super::super::super) fn displayed_order(&self) -> &'static str {
        self.order
    }

    pub(in super::super::super) fn restore_offset(
        &self,
    ) -> Task<DomainMessage> {
        scroll(self.offset)
    }

    pub(in super::super::super) fn track(
        &self,
        at: usize,
    ) -> Option<&CatalogTitle> {
        self.rows.titles.get(at)
    }

    pub(in super::super::super) fn previous_title(&self) -> Option<&str> {
        self.kept
            .last()
            .map(|page| page.detail.summary.title.as_str())
    }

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
    ) -> impl Iterator<Item = (&CatalogTitle, Option<&CatalogCard>)> {
        let rows = (self.rows.scheme != "album").then_some(&self.rows.titles);
        let topic = self.topic.iter().map(|(_, window)| &window.titles);
        let stills = self.rows.titles.iter().all(|t| t.kind == "tv.episode");
        self.opening
            .iter()
            .map(|t| (t, None))
            .chain(rows.into_iter().flatten().enumerate().map(
                move |(at, title)| {
                    (title, self.rows.cards.get(at).filter(|_| stills))
                },
            ))
            .chain(topic.flatten().map(|t| (t, None)))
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
    // A press on one of the visible tracks can race a More request. Keep
    // its checked continuation for playback, independent of this read.
    if window.replacement.is_none() && reading == Reading::More {
        window.next = Some(call.clone());
    }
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
    window.replacement = None;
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
        "" if s.browser.enabled
            && s.inline.neighbors().is_some()
            && !s.browser.play_from_parent =>
        {
            let Some(d) = s.detail.as_ref() else {
                return Task::none();
            };
            let Some(call) = s
                .session()
                .and_then(|session| session.sibling_window(d).ok())
            else {
                return Task::none();
            };
            s.inline.rows.wanted = if d.summary.kind == "tv.episode" {
                "episode"
            } else {
                "album"
            };
            s.inline.rows.replacement = None;
            ask(s, Slot::Rows, Reading::First, call)
        }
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
    s.inline.opening_frame = None;
    let Some(detail) = s.detail.as_ref().filter(|_| {
        s.is_collection() || (s.browser.enabled && s.video_profile())
    }) else {
        return Task::none();
    };
    let key = Key::of(detail);
    let returning = std::mem::take(&mut s.inline.revalidate);
    if s.inline.of.as_ref() == Some(&key) && !s.inline.unfinished() {
        if returning && s.inline.rows.reading == Reading::Failed {
            return read(s);
        }
        if returning && !s.inline.rows.cards.is_empty() {
            let task = if s.inline.order == "season" {
                read_season(s)
            } else {
                read(s)
            };
            if s.inline.rows.waits() {
                s.inline.rows.replacement = Some(Replacement::default());
            }
            return task;
        }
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
        s.inline.season = detail
            .overview
            .as_ref()
            .and_then(|o| o.following.as_ref()?.season_item)
            .map(|i| i.0.to_string());
    }
    if !kept
        || s.inline.of.as_ref().is_some_and(|of| {
            of.hides_titles != key.hides_titles || of.neighbors != key.neighbors
        })
    {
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
        playback: None,
    });
}

/// Shows a page that was left, while the server is asked for it again.
pub(in super::super::super) fn returned(
    s: &mut Surface,
) -> Task<DomainMessage> {
    let CatalogRoute::Detail { item, .. } = s.nav.visit().route else {
        return Task::none();
    };
    s.sequence.reset_order();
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
    inline.revalidate = true;
    inline.order = kept.order;
    inline.seasons = kept.seasons;
    inline.season = kept.season;
    inline.rows = kept.rows;
    inline.offset = kept.offset;
    if let Some(order) = kept.playback {
        order.restore(s);
    }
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
    frame: Option<(CatalogImage, Option<image::Handle>)>,
}

impl Seed {
    pub(in super::super::super) fn of(
        s: &Surface,
        title: &CatalogTitle,
    ) -> Self {
        let card = (title.kind == "tv.episode")
            .then(|| {
                let find = |t: &CatalogTitle| {
                    t.target == title.target && t.revision == title.revision
                };
                if let Some(at) = s.inline.rows.titles.iter().position(find) {
                    return s.inline.rows.cards.get(at);
                }
                let page = s.page_with(&title.target.item)?;
                let at = page.titles.iter().position(find)?;
                page.grid.as_ref()?.cards.get(at)
            })
            .flatten();
        Self::from_card(title, card, &s.covers)
    }

    pub(in super::super::super) fn from_card(
        title: &CatalogTitle,
        card: Option<&CatalogCard>,
        covers: &HashMap<String, image::Handle>,
    ) -> Self {
        let cached =
            |path: &String| Some((path.clone(), covers.get(path)?.clone()));
        let frame = card
            .and_then(|c| CatalogImage::episode_still(title, c))
            .map(|shot| {
                let handle = covers.get(&shot.path).cloned();
                (shot, handle)
            });
        Self {
            title: title.clone(),
            cover: title.cover_path.as_ref().and_then(cached),
            frame,
        }
    }

    pub(in super::super::super) fn sow(self, s: &mut Surface) {
        s.inline.opening = Some(self.title);
        s.covers.extend(self.cover);
        s.inline.opening_frame = self.frame.map(|(shot, handle)| {
            if let Some(image) = handle {
                s.covers.insert(shot.path.clone(), image);
            }
            shot
        });
    }
}

fn open(
    s: &mut Surface,
    title: &CatalogTitle,
    play_at: Option<usize>,
) -> Task<DomainMessage> {
    let previous = s.detail.as_ref().map(|d| d.summary.target.clone());
    let next = PlaybackOrder::from_row(&s.inline.rows, title, play_at);
    if s.browser.enabled
        && play_at.is_some()
        && previous.as_ref() != Some(&title.target)
        && title.kind == "music.recording"
    {
        let Some(order) = next else {
            return Task::none();
        };
        s.sequence.reset_order();
        order.restore(s);
        return dock::listen(s, title.target.clone(), OpenPlayback::Play)
            .unwrap_or_default();
    }
    // A sibling row includes the open title. Reuse its checked detail and
    // normal Play action instead of trying to push the same route twice.
    if play_at.is_some() && previous.as_ref() == Some(&title.target) {
        let Some(order) = next else {
            return Task::none();
        };
        let restart_song = title.kind == "music.recording"
            && s.detail
                .as_ref()
                .and_then(|d| d.media.as_ref())
                .is_some_and(|m| !m.video);
        s.sequence.reset_order();
        order.restore(s);
        s.browser.play_from_parent = false;
        return Task::done(msg(Message::Click(
            s.token(),
            Action::Play(restart_song),
        )));
    }
    let seed = Seed::of(s, title);
    let CatalogTarget { library, item } = title.target.clone();
    let Some(task) = s.visit(CatalogRoute::Detail { library, item }) else {
        s.notice = Some("Go back a few pages to open more from here.".into());
        return Task::none();
    };
    if !s.playlist_output
        && s.sequence.lineup.publication().is_none()
        && let Some(kept) = s.inline.kept.last_mut()
        && previous.as_ref() == Some(&kept.detail.summary.target)
        && s.sequence
            .lineup
            .current()
            .is_some_and(|r| r.title.target == kept.detail.summary.target)
    {
        kept.playback = Some(Box::new(PlaybackOrder {
            lineup: std::mem::take(&mut s.sequence.lineup),
            following: s
                .sequence
                .following
                .take()
                .map(following::Following::detached),
        }));
    }
    s.sequence.reset_order();
    if let Some(next) = next {
        next.restore(s);
    }
    s.play_on_open = play_at.map(|_| OpenPlayback::Play);
    s.browser.play_from_parent = play_at.is_some();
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
    if let Some(parent) = detail.overview.as_ref().and_then(|o| {
        o.parents
            .iter()
            .find(|p| p.target.item.0.to_string() == item)
    }) {
        return Some(parent.clone().into());
    }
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
        Input::More
            if s.inline.rows.waits() || s.inline.neighbors().is_some() =>
        {
            Task::none()
        }
        Input::More => match s.inline.rows.next.take() {
            Some(next) => ask(s, Slot::Rows, Reading::More, next),
            None => Task::none(),
        },
        Input::MoreOfTopic
            if s.inline
                .topic
                .as_ref()
                .is_some_and(|(_, rows)| rows.waits()) =>
        {
            Task::none()
        }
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
        Input::Again
            if s.inline.rows.reading == Reading::Failed
                && s.inline.neighbors().is_some() =>
        {
            // A completed scan may have moved the recording or episode.
            // Retry with a fresh placement instead of the expired cursor.
            s.inline.revalidate = true;
            s.on_route().unwrap_or_default()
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
        Input::SeasonDetails(item) => {
            if s.inline.order != "season"
                || s.inline.season.as_ref() != Some(&item)
            {
                return Task::none();
            }
            let Some(title) = s
                .inline
                .seasons
                .titles
                .iter()
                .find(|t| t.kind == "tv.season" && t.target.item == item)
                .cloned()
            else {
                return Task::none();
            };
            open(s, &title, None)
        }
        Input::Open(item) => {
            if s.detail
                .as_ref()
                .is_some_and(|d| d.summary.target.item == item)
            {
                return Task::none();
            }
            let Some(title) = offered(s, &item) else {
                return Task::none();
            };
            open(s, &title, None)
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
    let Some(place) = row_place(rows, item, Some(place)) else {
        return Task::none();
    };
    let title = rows.titles[place].clone();
    if !rows::plays_here(&title) {
        return Task::none();
    }
    if s.browser.enabled && order_bridge::source_block(s).is_some() {
        // Preserve the selected occurrence, including duplicates in the
        // displayed order. Its bound cursor can carry more discs/episodes.
        let titles = rows.titles.clone();
        let seasons = rows.cards.iter().map(|card| card.season).collect();
        let cursor = rows.next.clone();
        let scheme = rows.scheme;
        if let Some(task) =
            sequence::from_visible(s, titles, seasons, cursor, place, scheme)
        {
            return task;
        }
    }
    open(s, &title, Some(place))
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

// A server rolling forward or backward between pages can include cards
// on just one of them. Never display a later track's progress on an earlier one.
fn append(
    titles: &mut Vec<CatalogTitle>,
    cards: &mut Vec<CatalogCard>,
    more: Vec<CatalogTitle>,
    additional: Vec<CatalogCard>,
) {
    if cards.len() == titles.len() && additional.len() == more.len() {
        cards.extend(additional);
    } else {
        cards.clear();
    }
    titles.extend(more);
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
    // Children with no cursor can race a rescan too. Check both the
    // revision and this occurrence before showing any neighboring titles.
    let nearby = (slot == Slot::Rows && s.inline.order.is_empty())
        .then(|| s.inline.neighbors())
        .flatten();
    let page = answer.and_then(|answer| {
        if let Some(at) = nearby {
            let CatalogData::Children(rows) = &answer.data else {
                return None;
            };
            let focus = &s.detail.as_ref()?.summary.target;
            if rows.revision != at.revision
                || rows.parent.item != at.parent.0.to_string()
                || !rows
                    .entries
                    .iter()
                    .any(|e| e.position == at.position && e.child == *focus)
            {
                return None;
            }
        }
        let page = match answer.data {
            CatalogData::Children(children) => (children.page?, children.cards),
            CatalogData::Page(page) => (page, Vec::new()),
            _ => return None,
        };
        Some((page.0, page.1, answer.next))
    });
    let window = s.inline.window(slot).expect("a window that waits");
    let Some((page, cards, next)) = page else {
        window.replacement = None;
        window.reading = Reading::Failed;
        return none();
    };
    let first = window.reading == Reading::First;
    window.reading = Reading::Idle;
    let known = if first { 0 } else { window.titles.len() };
    if let Some(mut fresh) = window.replacement.take() {
        append(&mut fresh.titles, &mut fresh.cards, page.titles, cards);
        if nearby.is_none()
            && fresh.titles.len() < window.titles.len()
            && let Some(next) = next
        {
            window.replacement = Some(fresh);
            return done(ask(s, slot, Reading::More, next));
        }
        window.titles = fresh.titles;
        window.cards = fresh.cards;
    } else if first {
        window.scheme = window.wanted;
        window.titles = page.titles;
        window.cards = cards;
    } else {
        append(&mut window.titles, &mut window.cards, page.titles, cards);
    }
    // Retain the cursor for Play without reading an entire season or
    // album to illustrate one episode or recording.
    let goes_on =
        nearby.is_none() && slot != Slot::Topic && window.titles.len() < MOST;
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
    // An unseen page could still contain another edition with this name.
    if window.next.is_some() {
        return Task::none();
    }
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
    open(s, &title, None)
}

pub(super) fn ticket(s: &Surface) -> Ticket {
    Ticket(s.id, 0)
}
