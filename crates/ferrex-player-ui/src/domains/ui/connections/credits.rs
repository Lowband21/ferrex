//! Details lets one credit introduce its films. Remember the person's id
//! and the film the viewer opened on the way back, never the result page.
use super::*;
use crate::domains::ui::views::{
    detail::desktop_detail_scrollable_id, tenfoot::detail as couch,
};
use ferrex_core::player_prelude::{Media, MediaOps};

pub(crate) mod art;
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
    About,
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
    reveal: Option<(MediaID, iced::Vector)>,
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
    started: bool,
    follow: bool,
    opening: Option<Uuid>,
}

#[derive(Clone, Debug)]
pub(crate) struct Film {
    pub(crate) link: ConnectionLink,
    pub(crate) title: String,
    pub(crate) timing: String,
    pub(crate) job: Option<String>,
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

/// Shared by the ordinary page and the focus-driven couch page.
#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub(crate) ticket: Uuid,
    pub(crate) lead: &'static str,
    pub(crate) title: String,
    pub(crate) films: Vec<Film>,
    people: std::sync::Arc<[people::Person]>,
    quality: ferrex_model::ImageSize,
    reduce_motion: bool,
    portrait: Option<people::Portrait>,
    work: std::sync::Arc<str>,
    pub(super) profile: Option<ConnectionProfile>,
    pub(crate) team: Vec<ConnectionFact>,
    phase: Phase,
    horizontal: f32,
    hovered: Option<usize>,
    pending: Option<usize>,
    failed: Option<usize>,
    turned: Option<(usize, Side)>,
    motion: Option<(usize, Instant, bool)>,
}

impl Row {
    fn new(
        state: &State,
        bookmark: &Bookmark,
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
            portrait: bookmark.portrait,
            work,
            profile: None,
            team: vec![],
            phase: Phase::Loading,
            films: vec![],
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

    // TV puts About to the left of the films. Keep the indices for
    // artwork, turning and remembered films independent of this button.
    pub(crate) fn offset(&self) -> usize {
        usize::from(self.profile.as_ref().is_some_and(|p| p.about.is_some()))
    }
    pub(crate) fn tv_index(&self, index: usize) -> usize {
        if self.films.is_empty() {
            0
        } else {
            self.offset() + index
        }
    }
    pub(crate) fn tv_press(&self, index: usize) -> Option<Message> {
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

pub(crate) fn row(state: &State) -> Option<&Row> {
    let visit = state.domains.ui.state.connections.credits.active.as_ref()?;
    visit.bookmark.current(state).then_some(&visit.row)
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
    row(state)?.menu_input(None)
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
            self.returns.push(old.bookmark);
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
                reveal: None,
            });
        let row = Row::new(state, &bookmark, people, work.into());
        if row.portrait != bookmark.portrait {
            bookmark.portrait = None;
            bookmark.reveal = None;
        }
        let follow = bookmark.reveal.is_some();
        let started = bookmark.portrait.is_some() || follow;
        let task = if started {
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
            started,
            follow,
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
        Message::Loaded(ticket, _, false) => {
            visit.is_some_and(|v| v.row.ticket == *ticket)
        }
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

fn reveal(
    state: &mut State,
    index: usize,
    preferred: Option<iced::Vector>,
) -> Task<DomainMessage> {
    if state.domains.ui.state.connections.active() {
        return Task::none();
    }
    let Some(row) = row(state).filter(|r| r.visible()) else {
        return Task::none();
    };
    if state.interface_mode.is_tenfoot() {
        let target = row.tv_index(index);
        return couch::focus_credit(state, target);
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
    let row = &mut visit.row;
    let mut task = Task::none();
    let mut focus = None;
    let mut explore = None;
    let mut about = false;
    let mut open = None;
    match event {
        Message::Loaded(ticket, data, false)
            if row.ticket == ticket
                && visit.started
                && row.phase == Phase::Loading =>
        {
            let source = row.person().map_or(
                ConnectionNode::Work(mark.origin),
                ConnectionNode::Person,
            );
            let query = ConnectionRequest::new(source);
            row.phase = match data.filter(|d| {
                admitted(state, d)
                    && profile::matches(&query, d.profile.as_ref())
            }) {
                Some(mut d) => {
                    row.profile = d.profile.take();
                    if row.fill(&d, mark.origin) {
                        Phase::Ready
                    } else {
                        Phase::Empty
                    }
                }
                None => Phase::Failed,
            };
            let target = mark.reveal.take();
            if row.visible() && visit.follow {
                let found = target.and_then(|(id, position)| {
                    row.films
                        .iter()
                        .position(|f| f.link.media_id == id)
                        .map(|index| (index, Some(position)))
                });
                focus = Some(found.unwrap_or((0, None)));
                task = row.measure_portrait(state, mark.origin);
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
                _ if panel => {}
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
                Action::Person(at) if row.portrait_name(at).is_none() => {}
                Action::Person(..) | Action::Clear | Action::Retry => {
                    match action {
                        Action::Person(at) => mark.portrait = Some(at),
                        Action::Clear => mark.portrait = None,
                        _ => {}
                    }
                    visit.opening = None;
                    visit.started = true;
                    visit.follow = true;
                    mark.reveal = None;
                    *row = Row::new(
                        state,
                        mark,
                        row.people.clone(),
                        row.work.clone(),
                    );
                    task = row.read(state, mark.origin);
                }
                _ if visit.opening.is_some() => {}
                Action::About if row.offset() > 0 => {
                    row.close();
                    about = true;
                }
                Action::Focus(i) if i < row.films.len() => {
                    row.close();
                    visit.follow = true;
                    focus = Some((i, None));
                }
                Action::Turn(i) if i < row.films.len() => {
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
                    mark.reveal = Some((
                        expected.media_id,
                        iced::Vector::new(row.horizontal, y),
                    ));
                    open = Some(route);
                } else {
                    row.failed = Some(i)
                }
            }
        }
        _ => {}
    }
    state.domains.ui.state.connections.credits.active = Some(visit);
    if about {
        return profile::show_inline(state);
    }
    if let Some(route) = open {
        return crate::domains::ui::shell_ui::update_shell_ui(state, route);
    }
    if let Some(event) = explore {
        return super::update(state, event);
    }
    if let Some((index, position)) = focus {
        task = Task::batch([task, reveal(state, index, position)])
    }
    result(task)
}
