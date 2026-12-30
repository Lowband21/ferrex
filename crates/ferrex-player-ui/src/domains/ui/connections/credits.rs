//! Details lets one credit introduce its films. Remember the person's id
//! and the film the viewer opened on the way back, never the result page.
use super::*;
use crate::domains::ui::views::{
    detail::desktop_detail_scrollable_id, tenfoot::detail as couch,
};
use ferrex_core::player_prelude::{Media, MediaOps};
use ferrex_presentation::detail_page::SectionKind;

pub(crate) mod art;
pub(crate) mod drawer;
pub(crate) mod glass;
mod people;
mod picks;
pub(crate) mod stage;

pub(crate) const SELECTED_PERSON: &str = "detail-selected-person";
pub(crate) const SELECTED_STRIP: &str = "detail-selected-strip";

#[derive(Clone, Debug)]
pub struct Event {
    ticket: Uuid,
    action: Action,
}

#[derive(Clone, Debug)]
enum Action {
    Begin,
    Person(people::Portrait),
    Pointer(people::Portrait),
    About,
    SeeAll,
    Clear,
    Retry,
    Focus(usize),
    Open(usize),
    Turn(usize),
    Hover(usize, bool),
    Select(usize, Side),
    Explore(usize),
    Tick(Instant),
    Scrolled(f32),
    BandHeight(f32, bool),
    Revealed(bool, RevealMeasurement),
    PortraitVisible(RevealMeasurement),
}

#[derive(Default)]
pub(super) struct Shelf {
    active: Option<Visit>,
    returns: Vec<Bookmark>,
}

struct Bookmark {
    authority: ContentTaskAuthority,
    caller: CallerToken,
    depth: u32,
    origin: MediaID,
    portrait: Option<people::Portrait>,
    had_suggestion: bool,
    reveal: Option<ReturnTo>,
}

struct ReturnTo {
    film: MediaID,
    position: iced::Vector,
    suggestion: bool,
    grid_page: Option<u16>,
}

impl Bookmark {
    fn current(&self, state: &State) -> bool {
        let nav = &state.domains.ui.state.navigation;
        self.caller == nav.caller()
            && self.depth == nav.depth()
            && source(state) == Some(ConnectionNode::Work(self.origin))
            && current_authority(&self.authority, state)
    }
}

struct Visit {
    bookmark: Bookmark,
    row: Row,
    // On desktop the suggestion by Play stays interactive while a person's
    // films are open below. TV has a single focus-driven row.
    suggestion: Option<Row>,
    // Paint only. It owns neither the active ticket nor a focus target.
    retiring: Option<Row>,
    started: bool,
    follow: bool,
    // Preserve the clicked position if an expanded row shrinks near the end of the page.
    minimum_scroll: f32,
    opening: Option<Uuid>,
}

#[derive(Clone, Debug)]
pub(crate) struct Film {
    pub(crate) link: ConnectionLink,
    pub(crate) title: String,
    pub(crate) timing: String,
    pub(crate) job: Option<String>,
}

#[derive(Debug)]
pub(super) struct Batch {
    pub films: Vec<Film>,
    pub next: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Side {
    Details,
    Connections,
    Back,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Loading,
    Failed,
    Empty,
    Ready,
}

/// Two independent positions in the desktop page. Only the selected
/// person's row ever belongs to a portrait.
#[derive(Clone, Debug)]
pub(crate) struct Desktop {
    pub(crate) title: Option<Box<Row>>,
    pub(crate) person: Option<Box<Row>>,
    pub(crate) minimum_scroll: f32,
}

/// Shared by the ordinary page and the focus-driven couch page.
#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub(crate) ticket: Uuid,
    pub(crate) lead: &'static str,
    pub(crate) title: String,
    pub(crate) films: Vec<Film>,
    pub(super) all: Option<std::sync::Arc<Batch>>,
    people: std::sync::Arc<[people::Person]>,
    quality: ferrex_model::ImageSize,
    reduce_motion: bool,
    portrait: Option<people::Portrait>,
    work: std::sync::Arc<str>,
    pub(super) profile: Option<ConnectionProfile>,
    pub(crate) team: Vec<ConnectionFact>,
    phase: Phase,
    drawer: drawer::Motion,
    band_height: f32,
    pub(super) horizontal: f32,
    hovered: Option<usize>,
    pending: Option<usize>,
    failed: Option<usize>,
    turned: Option<(usize, Side)>,
    motion: Option<(usize, Instant, bool)>,
}

impl Row {
    fn new(
        state: &State,
        portrait: Option<people::Portrait>,
        people: std::sync::Arc<[people::Person]>,
        work: std::sync::Arc<str>,
    ) -> Self {
        let mut row = Self {
            ticket: Uuid::new_v4(),
            people,
            quality: ferrex_model::ImageSize::Poster(
                state.domains.settings.display.library_poster_quality,
            ),
            reduce_motion: state.domains.settings.display.reduce_poster_motion,
            lead: "More credits for",
            title: String::new(),
            portrait,
            work,
            profile: None,
            team: vec![],
            phase: Phase::Loading,
            films: vec![],
            all: None,
            drawer: drawer::Motion::Still,
            band_height: 0.,
            horizontal: 0.,
            hovered: None,
            pending: None,
            failed: None,
            turned: None,
            motion: None,
        };
        if let Some(at) = row.portrait {
            if let Some(name) = row.portrait_name(at) {
                row.title = name.to_owned();
            } else {
                row.portrait = None;
            }
        }
        row
    }

    pub(crate) fn visible(&self) -> bool {
        self.portrait.is_some() || !self.films.is_empty()
    }

    fn command(&self, action: Action) -> Message {
        Message::Credit(Event {
            ticket: self.ticket,
            action,
        })
    }

    pub(crate) fn status(&self) -> Option<&'static str> {
        match self.phase {
            Phase::Loading => Some("Finding other titles…"),
            Phase::Failed => Some("Couldn’t load these credits."),
            Phase::Empty => Some("No other titles in your library."),
            Phase::Ready if self.failed.is_some() => {
                Some("Couldn’t open this title. Check access or try another.")
            }
            Phase::Ready if self.pending.is_some() => Some("Opening details…"),
            Phase::Ready => None,
        }
    }

    pub(crate) fn retry(&self) -> bool {
        self.phase == Phase::Failed
    }

    pub(crate) fn len(&self) -> usize {
        self.films.len()
            + usize::from(self.retry())
            + usize::from(self.portrait.is_some())
    }
    pub(crate) fn summary(&self) -> Option<String> {
        self.profile.as_ref().map(profile::summary)
    }

    pub(crate) fn has_all(&self) -> bool {
        self.all.is_some()
    }
    pub(crate) fn has_about(&self) -> bool {
        self.profile.as_ref().is_some_and(|p| p.about.is_some())
    }

    // On a long row Clear moves into the heading, leaving the last
    // horizontal slot for See all. About stays adjacent to the first film.
    pub(crate) fn offset(&self) -> usize {
        usize::from(self.has_about()) + usize::from(self.has_all())
    }
    pub(crate) fn tv_index(&self, index: usize) -> usize {
        if self.films.is_empty() {
            0
        } else {
            self.offset() + index
        }
    }
    pub(crate) fn tv_press(&self, index: usize) -> Option<Message> {
        if index == 0 && self.has_all() {
            return Some(self.command(Action::Clear));
        }
        if index < self.offset() {
            return Some(self.about());
        }
        let index = index - self.offset();
        (index < self.len()).then(|| self.press(index))
    }
    pub(crate) fn about(&self) -> Message {
        self.command(Action::About)
    }

    pub(crate) fn action_label(&self, index: usize) -> &'static str {
        if self.retry() && index == 0 {
            "Try again"
        } else if self.has_all() {
            "See all"
        } else {
            "Clear selection"
        }
    }
    pub(crate) fn selected(&self, index: usize) -> Option<Side> {
        self.turned
            .filter(|(i, _)| *i == index)
            .map(|(_, side)| side)
    }
    pub(crate) fn press(&self, index: usize) -> Message {
        self.command(if index < self.films.len() {
            match self.selected(index) {
                Some(Side::Connections) => Action::Explore(index),
                Some(Side::Back) => Action::Turn(index),
                _ => Action::Open(index),
            }
        } else if self.has_all() && index == self.films.len() {
            Action::SeeAll
        } else if self.retry() && index == 0 {
            Action::Retry
        } else {
            Action::Clear
        })
    }
    pub(crate) fn turn(&self, index: usize) -> Message {
        self.command(Action::Turn(index))
    }
    pub(crate) fn menu_input(
        &self,
        direction: Option<SpatialDirection>,
    ) -> Option<Message> {
        let (i, _) = self.turned?;
        Some(self.command(match direction {
            Some(SpatialDirection::Up) => Action::Select(i, Side::Details),
            Some(SpatialDirection::Down) => {
                Action::Select(i, Side::Connections)
            }
            _ => Action::Turn(i),
        }))
    }

    fn tick(&mut self, state: &State, start: Instant) -> Task<DomainMessage> {
        if state.domains.settings.display.reduce_poster_motion
            || start.elapsed() >= Duration::from_millis(260)
        {
            self.motion = None;
            return Task::none();
        }
        let next = self.command(Action::Tick(start));
        Task::perform(
            async { tokio::time::sleep(Duration::from_millis(16)).await },
            move |()| message(next.clone()),
        )
    }
    fn close(&mut self) {
        self.turned = None;
        self.motion = None;
    }
    fn read(&self, state: &State, origin: MediaID) -> Task<DomainMessage> {
        let mut request = ConnectionRequest::new(
            self.person()
                .map_or(ConnectionNode::Work(origin), ConnectionNode::Person),
        );
        request.expected = authority(state);
        let ticket = self.ticket;
        Task::perform(
            state.api_service.media_connections(request, None),
            move |reply| {
                message(Message::Loaded(
                    ticket,
                    reply.ok().map(Box::new),
                    false,
                ))
            },
        )
    }
    fn accept(
        &mut self,
        state: &State,
        origin: MediaID,
        data: Option<Box<ConnectionResponse>>,
    ) {
        let query = ConnectionRequest::new(
            self.person()
                .map_or(ConnectionNode::Work(origin), ConnectionNode::Person),
        );
        self.phase = match data.filter(|d| {
            admitted(state, d) && profile::matches(&query, d.profile.as_ref())
        }) {
            Some(mut d) => {
                self.profile = d.profile.take();
                if self.fill(&d, origin) {
                    Phase::Ready
                } else {
                    Phase::Empty
                }
            }
            None => Phase::Failed,
        };
    }

    fn reset_interaction(&mut self) {
        // A click already in flight belongs to the previous selection.
        self.ticket = Uuid::new_v4();
        self.close();
        self.hovered = None;
        self.pending = None;
        self.failed = None;
    }

    fn scroll(&self) -> Id {
        Id::from(format!("credit-rail-{}", self.ticket))
    }
    pub(crate) fn target(&self, index: usize) -> Id {
        Id::from(format!("credit-{}-{index}", self.ticket))
    }
    pub(crate) fn about_button(&self) -> Id {
        Id::from(format!("credit-about-{}", self.ticket))
    }
    pub(crate) fn pair(&self) -> Id {
        Id::from(format!("credit-pair-{}", self.ticket))
    }
    fn bounds(&self) -> Id {
        Id::from(format!("credit-block-{}", self.ticket))
    }
}

fn current(state: &State) -> Option<&Visit> {
    let visit = state.domains.ui.state.connections.credits.active.as_ref()?;
    visit.bookmark.current(state).then_some(visit)
}

pub(crate) fn row(state: &State) -> Option<&Row> {
    Some(&current(state)?.row)
}

pub(crate) fn retiring(state: &State) -> Option<&Row> {
    current(state)?.retiring.as_ref()
}

pub(crate) fn portrait_row(state: &State) -> Option<&Row> {
    let visit = current(state)?;
    visit.portrait_row()
}

impl Visit {
    fn portrait_row(&self) -> Option<&Row> {
        if self.row.person().is_some() {
            Some(&self.row)
        } else {
            self.retiring.as_ref().filter(|r| r.person().is_some())
        }
    }

    fn visible_suggestion(&self, state: &State) -> Option<&Row> {
        self.suggestion
            .as_ref()
            .filter(|r| !state.interface_mode.is_tenfoot() && r.visible())
    }

    fn anchor(
        &mut self,
        state: &mut State,
        next: Option<people::Portrait>,
    ) -> Task<DomainMessage> {
        use iced::widget::{operation::scroll_to, scrollable::AbsoluteOffset};
        let backdrop = &mut state.domains.ui.state.background_shader_state;
        let y = backdrop.scroll_offset;
        // Expanding a lower group also removes the old person's films
        // above the pointer. Compensate for their measured height once.
        let removed = self
            .portrait_row()
            .filter(|row| {
                row.portrait
                    .zip(next)
                    .is_some_and(|(old, next)| old.above(next))
            })
            .map_or(0., |row| row.band_height);
        self.minimum_scroll = (y - removed).max(0.);
        if self.minimum_scroll == y {
            return Task::none();
        }
        backdrop.set_vertical_scroll_px(self.minimum_scroll);
        scroll_to(
            desktop_detail_scrollable_id(),
            AbsoluteOffset {
                x: 0.,
                y: self.minimum_scroll,
            },
        )
    }

    fn select(
        &mut self,
        state: &mut State,
        action: Action,
    ) -> Task<DomainMessage> {
        let desktop = !state.interface_mode.is_tenfoot();
        let wanted = match action {
            Action::Person(at) | Action::Pointer(at) => {
                if self.row.portrait_name(at).is_none() {
                    return Task::none();
                }
                Some(at)
            }
            Action::Clear => None,
            Action::Retry => self.row.portrait,
            _ => return Task::none(),
        };
        self.opening = None;
        self.started = true;
        // Pointer selection leaves the clicked portrait under the cursor.
        // Enter and the TV remote take focus to the first available film.
        // Closing should never follow the director's suggestion as it
        // reappears above Cast, even if it arrives after another move.
        self.follow = match action {
            Action::Clear => false,
            Action::Pointer(_) => !desktop,
            _ => true,
        };
        let anchor = if !desktop || self.follow {
            self.minimum_scroll = 0.;
            Task::none()
        } else {
            self.anchor(state, wanted)
        };
        self.bookmark.portrait = wanted;
        self.bookmark.reveal = None;

        // Switching before a return read finishes retires that request.
        // A late title result would insert a new row above the pointer.
        if self.suggestion.as_ref().is_some_and(|r| !r.visible()) {
            self.suggestion = None;
        } else if let Some(suggestion) = &mut self.suggestion {
            suggestion.reset_interaction();
        }
        // A reversal can reuse a result that is still on this page. Give
        // it a fresh ticket so commands from the outgoing strip stay inert.
        let resume = self.retiring.take().filter(|r| {
            wanted.is_some() && r.portrait == wanted && r.phase == Phase::Ready
        });
        let mut next = if let Some(mut old) = resume {
            old.reset_interaction();
            old
        } else if desktop
            && wanted.is_none()
            && let Some(title) = self.suggestion.take()
        {
            title
        } else {
            Row::new(
                state,
                wanted,
                self.row.people.clone(),
                self.row.work.clone(),
            )
        };
        let animate = !state.domains.settings.display.reduce_poster_motion;
        if animate && (wanted.is_some() || !desktop) {
            next.drawer = drawer::Motion::Open;
        }
        let mut previous = std::mem::replace(&mut self.row, next);
        // A click on another group has already compensated its old height.
        // TV also retracts the suggestion at the watch bar on the way out.
        if animate
            && previous.visible()
            && ((wanted.is_none() && previous.person().is_some())
                || (!desktop
                    && previous.person().is_none()
                    && wanted.is_some()))
        {
            previous.drawer = drawer::Motion::Close;
            self.retiring = Some(previous);
        } else if desktop
            && previous.person().is_none()
            && previous.visible()
            && wanted.is_some()
        {
            previous.reset_interaction();
            self.suggestion = Some(previous);
        }
        if desktop && wanted.is_none() {
            // The viewer picked someone before a suggestion appeared. A
            // fresh read on Clear would insert a new row above the click.
            // Restore the empty slot for the rest of this visit.
            if !self.row.visible() {
                self.row.phase = Phase::Empty;
            }
            return anchor;
        }
        if self.row.phase != Phase::Loading {
            return anchor;
        }
        Task::batch([anchor, self.row.read(state, self.bookmark.origin)])
    }
}

/// The native button emits pointer actions. Its keyboard wrapper keeps the
/// original command so Enter can reveal the films even below the fold.
pub(crate) fn pointer_action(mut message: UiMessage) -> UiMessage {
    if let UiMessage::Connections(Message::Credit(event)) = &mut message
        && let Action::Person(at) = event.action
    {
        event.action = Action::Pointer(at);
    }
    message
}

/// Give the visible face the first Back, including a header click or a
/// mouse Back button. Playback and existing dialogs keep their own policy.
pub(crate) fn back_to_cover(state: &State) -> Option<Message> {
    let ui = &state.domains.ui.state;
    if ui.connections.active()
        || ui.poster_menu_open.is_some()
        || ui.navigation.watch_menu().is_some()
        || ui.navigation.view().system_back
            != ferrex_presentation::navigation::BackAction::PopFrame
    {
        return None;
    }
    let visit = current(state)?;
    visit
        .row
        .menu_input(None)
        .or_else(|| visit.visible_suggestion(state)?.menu_input(None))
}

pub(super) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let ui = &state.domains.ui.state;
    let existing = &ui.connections.credits;
    let origin = source(state);
    if existing.active.is_none()
        && existing.returns.is_empty()
        && !matches!(origin, Some(ConnectionNode::Work(_)))
    {
        return Task::none();
    }
    if row(state).is_some() {
        return Task::none();
    }
    let mut shelf =
        std::mem::take(&mut state.domains.ui.state.connections.credits);
    let task = shelf.sync(state, origin);
    state.domains.ui.state.connections.credits = shelf;
    task
}

impl Shelf {
    fn sync(
        &mut self,
        state: &State,
        origin: Option<ConnectionNode>,
    ) -> Task<DomainMessage> {
        let ui = &state.domains.ui.state;
        let caller = ui.navigation.caller();
        let depth = ui.navigation.depth();
        self.returns.retain(|mark| {
            mark.caller.epoch == caller.epoch
                && current_authority(&mark.authority, state)
                && (mark.depth < depth || mark.current(state))
        });
        if let Some(old) = self.active.take()
            && old.bookmark.depth < depth
            && old.bookmark.caller.epoch == caller.epoch
            && current_authority(&old.bookmark.authority, state)
            && (old.bookmark.portrait.is_some()
                || old.bookmark.reveal.is_some())
        {
            if self.returns.len() >= MAX_RETURNS {
                self.returns.remove(0);
            }
            let mut bookmark = old.bookmark;
            bookmark.had_suggestion =
                old.suggestion.is_some_and(|r| r.visible());
            self.returns.push(bookmark);
        }
        let Some(ConnectionNode::Work(origin)) = origin else {
            return Task::none();
        };
        let Some(authority) = ContentTaskAuthority::capture(state)
            .filter(|a| current_authority(a, state))
        else {
            return Task::none();
        };
        let Some((people, work)) = people::for_title(state, origin) else {
            return Task::none();
        };
        let mut bookmark = self
            .returns
            .iter()
            .position(|mark| mark.current(state))
            .map(|i| self.returns.remove(i))
            .unwrap_or(Bookmark {
                authority,
                caller,
                depth,
                origin,
                portrait: None,
                had_suggestion: false,
                reveal: None,
            });
        let row = Row::new(state, bookmark.portrait, people, work.into());
        if row.portrait != bookmark.portrait {
            bookmark.portrait = None;
            bookmark.reveal = None;
        }
        let follow = bookmark.reveal.is_some();
        let started = bookmark.portrait.is_some() || follow;
        // Re-read both sources on Back. Only their identities and scroll
        // offsets survive navigation. Either response can finish first.
        let suggestion = (bookmark.had_suggestion
            && bookmark.portrait.is_some()
            && !state.interface_mode.is_tenfoot())
        .then(|| Row::new(state, None, row.people.clone(), row.work.clone()));
        let task = if let Some(title) = &suggestion {
            Task::batch([row.read(state, origin), title.read(state, origin)])
        } else if started {
            row.read(state, origin)
        } else {
            let event = row.command(Action::Begin);
            Task::perform(
                async { tokio::time::sleep(Duration::from_millis(180)).await },
                move |()| message(event.clone()),
            )
        };
        self.active = Some(Visit {
            bookmark,
            row,
            suggestion,
            retiring: None,
            started,
            follow,
            minimum_scroll: 0.,
            opening: None,
        });
        task
    }
}

pub(super) fn update_summary(
    state: &mut State,
    ticket: Uuid,
    profile: &ConnectionProfile,
) {
    if let Some(visit) =
        state.domains.ui.state.connections.credits.active.as_mut()
        && visit.row.ticket == ticket
        && visit.row.person() == Some(profile.id)
    {
        visit.row.profile = Some(profile.clone());
    }
}

pub(super) fn handles(state: &State, event: &Message) -> bool {
    let visit = state.domains.ui.state.connections.credits.active.as_ref();
    match event {
        Message::Credit(_) => true,
        Message::Loaded(ticket, _, false) => visit.is_some_and(|v| {
            v.row.ticket == *ticket
                || v.suggestion.as_ref().is_some_and(|s| s.ticket == *ticket)
        }),
        Message::Details(ticket, _) => {
            visit.is_some_and(|v| v.opening == Some(*ticket))
        }
        _ => false,
    }
}

/// A manual move after choosing a portrait takes precedence over a slow
/// reply. Keep updating its films without taking focus from the viewer.
pub(crate) fn moved(state: &mut State) {
    if let Some(visit) =
        state.domains.ui.state.connections.credits.active.as_mut()
    {
        visit.follow = false;
    }
}

pub(super) fn remember_grid(
    state: &mut State,
    film: MediaID,
    page: u16,
    position: iced::Vector,
) {
    if let Some(visit) =
        state.domains.ui.state.connections.credits.active.as_mut()
    {
        visit.bookmark.reveal = Some(ReturnTo {
            film,
            position,
            suggestion: false,
            grid_page: Some(page),
        });
    }
}

pub(super) fn reveal_all(
    state: &mut State,
    position: iced::Vector,
) -> Task<DomainMessage> {
    let Some(visit) =
        state.domains.ui.state.connections.credits.active.as_mut()
    else {
        return Task::none();
    };
    visit.follow = true;
    visit.bookmark.reveal = None;
    let index = visit.row.films.len();
    reveal(state, false, index, Some(position))
}

fn reveal(
    state: &mut State,
    suggestion: bool,
    index: usize,
    preferred: Option<iced::Vector>,
) -> Task<DomainMessage> {
    if state.domains.ui.state.connections.active() {
        return Task::none();
    }
    let Some(row) = current(state)
        .and_then(|visit| {
            if suggestion {
                visit.visible_suggestion(state)
            } else {
                Some(&visit.row)
            }
        })
        .filter(|r| r.visible())
    else {
        return Task::none();
    };
    if state.interface_mode.is_tenfoot() {
        let target = row.tv_index(index);
        return couch::focus_credit(
            state,
            SectionKind::Recommendations,
            target,
        );
    }
    let ticket = row.ticket;
    Task::batch([
        input_focus::main(row.target(index)),
        input_focus::measure_group_from(
            state,
            row.bounds(),
            row.person().map(|_| row.pair()),
            desktop_detail_scrollable_id(),
            preferred,
        )
        .map(move |m| {
            message(Message::Credit(Event {
                ticket,
                action: Action::Revealed(false, m),
            }))
        }),
        input_focus::measure_reveal_from(
            state,
            row.target(index),
            row.scroll(),
            preferred,
        )
        .map(move |m| {
            message(Message::Credit(Event {
                ticket,
                action: Action::Revealed(true, m),
            }))
        }),
    ])
}

pub(super) fn update(state: &mut State, event: Message) -> DomainUpdateResult {
    if row(state).is_none() {
        return idle();
    }
    let panel = state.domains.ui.state.connections.active();
    let Some(mut visit) =
        state.domains.ui.state.connections.credits.active.take()
    else {
        return idle();
    };
    let mark = &mut visit.bookmark;
    let suggestion =
        visit.suggestion.as_ref().is_some_and(|title| match &event {
            Message::Credit(Event { ticket, .. })
            | Message::Loaded(ticket, _, false) => *ticket == title.ticket,
            Message::Details(ticket, _) => {
                visit.opening == Some(*ticket) && title.pending.is_some()
            }
            _ => false,
        });
    let (row, other) = match &mut visit.suggestion {
        Some(title) if suggestion => (title, Some(&mut visit.row)),
        otherwise => (&mut visit.row, otherwise.as_mut()),
    };
    let mut task = Task::none();
    let mut focus = None;
    let mut portrait = None;
    let mut explore = None;
    let mut about = false;
    let mut grid = None;
    let mut open = None;
    match event {
        Message::Loaded(ticket, data, false)
            if row.ticket == ticket
                && visit.started
                && row.phase == Phase::Loading =>
        {
            row.accept(state, mark.origin, data);
            // The saved page offset is meaningful only once the upper
            // suggestion and the selected person have both been laid out.
            if row.drawer != drawer::Motion::Open
                && other.is_none_or(|r| r.phase != Phase::Loading)
            {
                let target = mark.reveal.take();
                if visit.follow {
                    let saved_title =
                        visit.visible_suggestion(state).filter(|_| {
                            target.as_ref().is_some_and(|t| t.suggestion)
                        });
                    let title = saved_title.is_some();
                    let destination = saved_title.unwrap_or(&visit.row);
                    if destination.visible() {
                        let found = target.and_then(|t| {
                            if let Some(page) = t.grid_page
                                && destination.has_all()
                                && !panel
                            {
                                grid = Some((
                                    Some((t.film, page)),
                                    Some(t.position),
                                ));
                                return None;
                            }
                            destination
                                .films
                                .iter()
                                .position(|f| f.link.media_id == t.film)
                                .map(|index| (index, Some(t.position)))
                        });
                        let (index, position) = found.unwrap_or((0, None));
                        if grid.is_none() {
                            focus = Some((title, index, position));
                            task = destination
                                .measure_portrait(state, visit.bookmark.origin);
                        }
                    }
                }
            }
        }
        Message::Credit(Event {
            ticket,
            action: Action::BandHeight(h, _),
        }) if visit.retiring.as_ref().is_some_and(|r| r.ticket == ticket) => {
            if h <= 0. {
                visit.retiring = None;
            } else if let Some(old) = &mut visit.retiring {
                old.band_height = h;
            }
        }
        Message::Credit(Event { ticket, action }) if ticket == row.ticket => {
            match action {
                Action::Begin if !visit.started => {
                    visit.started = true;
                    task = row.read(state, mark.origin);
                }
                Action::Tick(start)
                    if row.motion.is_some_and(|(_, t, _)| t == start) =>
                {
                    task = row.tick(state, start)
                }
                Action::BandHeight(h, settled) if h.is_finite() && h >= 0. => {
                    row.band_height = h;
                    // A keyboard reveal needs the finished page height. A
                    // manual move in the meantime still cancels the reveal.
                    if settled
                        && row.drawer == drawer::Motion::Open
                        && row.phase != Phase::Loading
                    {
                        row.drawer = drawer::Motion::Still;
                        if visit.follow && !panel && row.visible() {
                            focus = Some((false, 0, None));
                            task = row.measure_portrait(state, mark.origin);
                        }
                    }
                }
                _ if panel
                    || (suggestion && state.interface_mode.is_tenfoot()) => {}
                Action::Hover(i, true) if i < row.films.len() => {
                    row.hovered = Some(i)
                }
                Action::Hover(i, false) if row.hovered == Some(i) => {
                    row.hovered = None
                }
                Action::Scrolled(x) if x.is_finite() => row.horizontal = x,
                Action::PortraitVisible(m)
                    if visit.follow
                        && m.is_current(state)
                        && row.person().is_some() =>
                {
                    task = row.reveal_portrait(state, mark.origin, m);
                }
                Action::Revealed(horizontal, measurement)
                    if visit.follow && measurement.is_current(state) =>
                {
                    task = if horizontal {
                        row.horizontal = measurement.x;
                        measurement.apply_horizontal(state, row.scroll())
                    } else {
                        state
                            .domains
                            .ui
                            .state
                            .background_shader_state
                            .set_vertical_scroll_px(measurement.y);
                        measurement.apply(state, desktop_detail_scrollable_id())
                    };
                }
                Action::Person(_)
                | Action::Pointer(_)
                | Action::Clear
                | Action::Retry
                    if !suggestion =>
                {
                    if state.interface_mode.is_tenfoot()
                        && matches!(action, Action::Clear)
                    {
                        portrait = row.position();
                    }
                    task = visit.select(state, action);
                }
                _ if visit.opening.is_some() => {}
                Action::SeeAll if !suggestion && row.has_all() => {
                    row.close();
                    grid = Some((None, None));
                }
                Action::About if row.has_about() => {
                    row.close();
                    about = true;
                }
                Action::Focus(i) if i < row.films.len() => {
                    row.close();
                    visit.follow = true;
                    focus = Some((suggestion, i, None));
                }
                Action::Turn(i) if i < row.films.len() => {
                    if let Some(other) = other {
                        other.close();
                    }
                    let opening = row.selected(i).is_none();
                    row.turned = opening.then_some((i, Side::Details));
                    let start = Instant::now();
                    row.motion = Some((i, start, opening));
                    task = row.tick(state, start);
                }
                Action::Select(i, side) if row.selected(i).is_some() => {
                    row.turned = Some((i, side))
                }
                Action::Open(i) if i < row.films.len() => {
                    if let Some(other) = other {
                        other.close();
                    }
                    row.close();
                    row.failed = None;
                    let ticket = Uuid::new_v4();
                    if let Some(read) =
                        hydrate(state, row.films[i].link.clone(), ticket)
                    {
                        row.pending = Some(i);
                        visit.opening = Some(ticket);
                        task = read;
                    } else {
                        row.failed = Some(i)
                    }
                }
                Action::Explore(i) if row.selected(i).is_some() => {
                    row.close();
                    let link = &row.films[i].link;
                    explore = Some(poster_with_art(
                        state,
                        link.media_id,
                        link.poster_iid,
                        None,
                    ));
                }
                _ => {}
            }
        }
        Message::Details(ticket, data) if visit.opening == Some(ticket) => {
            visit.opening = None;
            if let Some(i) = row.pending.take()
                && !panel
            {
                let expected = &row.films[i].link;
                if let Some(detail) = data.filter(|d| d.link == *expected)
                    && let Some(route) = prepare_details(state, &detail)
                {
                    // The shell restores its scroll position before the row
                    // is loaded. A shorter page can clamp that offset. Recheck
                    // both axes once the new set of posters has been measured.
                    let y = state
                        .domains
                        .ui
                        .state
                        .background_shader_state
                        .scroll_offset;
                    mark.reveal = Some(ReturnTo {
                        film: expected.media_id,
                        position: iced::Vector::new(row.horizontal, y),
                        suggestion,
                        grid_page: None,
                    });
                    open = Some(route);
                } else {
                    row.failed = Some(i)
                }
            }
        }
        _ => {}
    }
    state.domains.ui.state.connections.credits.active = Some(visit);
    if let Some((target, position)) = grid {
        return grid::show(state, target, position);
    }
    if about {
        return profile::show_inline(state);
    }
    if let Some(route) = open {
        return crate::domains::ui::shell_ui::update_shell_ui(state, route);
    }
    if let Some(event) = explore {
        return super::update(state, event);
    }
    if let Some((kind, index)) = portrait {
        task = Task::batch([task, couch::focus_credit(state, kind, index)]);
    } else if let Some((suggestion, index, position)) = focus {
        task = Task::batch([task, reveal(state, suggestion, index, position)]);
    }
    result(task)
}
