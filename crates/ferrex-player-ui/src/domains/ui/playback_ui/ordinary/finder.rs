//! Silent, forward recognition from title details. No start, watch write,
//! or change to Story eligibility occurs while looking through pictures.
mod catalog;
mod input;
mod picture;
#[cfg(test)]
pub(crate) mod tests;
mod view;

use super::{
    super::PlaybackMessage, DomainMessage, DomainUpdateResult, Media, MediaID,
    Scope, State, Task, Uuid,
};
pub(crate) use catalog::offer;
use catalog::{Access, Catalog, Entry, Offer};
use ferrex_core::api::types::story::{
    StoryPlaces, StoryPlacesRequest, StoryPoint,
};
use ferrex_player_api::catalog::story::StoryConnection;
use iced::Subscription;
pub(crate) use input::{spatial, subscription};
use picture::{Fault, Pending, Picture};
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};
pub(crate) use view::view;

const DWELL: Duration = Duration::from_secs(1);
const HOLD: Duration = Duration::from_millis(450);

fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Location {
    episode: usize,
    index: usize,
    episodes: bool,
}
impl Location {
    fn same_picture(self, other: Self) -> bool {
        self.episode == other.episode && self.index == other.index
    }
    fn start(episode: usize) -> Self {
        Self {
            episode,
            index: 0,
            episodes: false,
        }
    }
    fn tour(episode: usize) -> Self {
        Self {
            episodes: true,
            ..Self::start(episode)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Destination {
    Start,
    Here(Location),
}

#[derive(Clone, Debug)]
pub struct Event(Kind);

#[derive(Clone, Debug)]
enum Kind {
    Open(Box<Offer>),
    Press(Uuid, Action),
    Key(Uuid, iced::window::Id, Action),
    Read(Uuid, Option<Result<Picture, Fault>>),
    Ready(Uuid, Result<(), Fault>),
    Tick(Uuid, Instant),
}
fn event(kind: Kind) -> DomainMessage {
    super::message(super::Message::Finder(Box::new(Event(kind))))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Reveal,
    Scrub(usize),
    Seek,
    Next,
    Earlier,
    Unknown,
    Play,
    Scan,
    Episode,
    Beginning,
    First,
    PreviousEpisode,
    NextEpisode,
    PreviousSeason,
    NextSeason,
    Retry,
    Close,
    Hold,
    Release,
    Focus(bool),
    Activate,
    More,
    Explore,
}

#[derive(Debug)]
pub(super) struct Picker {
    id: Uuid,
    offer: Offer,
    catalog: Catalog,
    picture: Option<Picture>,
    welcome: bool,
    scrub: Option<Location>,
    prepared: VecDeque<Picture>,
    pending: Option<Pending>,
    failed: Option<(Destination, Fault)>,
    since: Instant,
    scanning: bool,
    held: Option<Instant>,
    review: bool,
    menu: bool,
    focus: Option<Action>,
    committing: Option<Uuid>,
}

impl Picker {
    fn new(offer: Offer, catalog: Catalog) -> Self {
        Self {
            id: Uuid::new_v4(),
            offer,
            catalog,
            picture: None,
            welcome: true,
            scrub: None,
            prepared: VecDeque::new(),
            pending: None,
            failed: None,
            since: Instant::now(),
            scanning: false,
            held: None,
            review: false,
            menu: false,
            focus: None,
            committing: None,
        }
    }

    fn valid_picture(&self, pic: &Picture, state: &State) -> bool {
        self.catalog
            .entries
            .get(pic.loc.episode)
            .is_some_and(|entry| {
                entry.file == pic.map.file_id
                    && (*entry == self.offer.origin || entry.current(state))
            })
    }

    fn current(&self, state: &State) -> bool {
        self.offer.current(state)
            && self
                .picture
                .as_ref()
                .is_none_or(|pic| self.valid_picture(pic, state))
    }

    fn stop(&mut self) {
        self.scrub = None;
        self.scanning = false;
        self.held = None;
        if let Some(p) = self.pending.as_mut()
            && self.picture.is_some()
        {
            p.show = false;
        }
    }
    fn waiting(&self) -> bool {
        self.pending.as_ref().is_some_and(|r| r.show)
    }
    fn entry(&self) -> Option<Entry> {
        self.catalog
            .entries
            .get(self.picture.as_ref()?.loc.episode)
            .copied()
    }
    fn next(&self) -> Option<Location> {
        self.picture.as_ref()?.next(&self.catalog)
    }
    // Every alternative is a location in this already bounded catalogue.
    // Only an explicit action can skip a season, and only during the pass
    // through episode openings. Gaps in the library are fine.
    fn other_starts(&self, loc: Location) -> Vec<(Action, Location)> {
        use Action::{
            Beginning, First, NextEpisode, NextSeason, PreviousEpisode,
            PreviousSeason,
        };
        let list = &self.catalog.entries;
        let mut choices = Vec::new();
        if loc.episodes {
            let season = |entry: &Entry| entry.episode.map_or(0, |n| n.0);
            let Some(current) = list.get(loc.episode).map(season) else {
                return choices;
            };
            let first = list.partition_point(|e| season(e) < current);
            let previous = first.checked_sub(1).map(|end| {
                let before = season(&list[end]);
                list.partition_point(|e| season(e) < before)
            });
            if let Some(index) = previous {
                choices.push((PreviousSeason, Location::tour(index)));
            }
            if loc.episode > 0 && previous != Some(0) {
                choices.push((First, Location::tour(0)));
            }
            let next = list.partition_point(|e| season(e) <= current);
            if next < list.len() {
                choices.push((NextSeason, Location::tour(next)));
            }
        } else {
            if loc.episode > 0 {
                choices
                    .push((PreviousEpisode, Location::start(loc.episode - 1)))
            }
            if loc.index > 0 {
                choices.push((Beginning, Location::start(loc.episode)))
            }
            if list.len() > 1 {
                choices.push((First, Location::tour(0)))
            }
            if self.later_episode() {
                choices.push((NextEpisode, Location::start(loc.episode + 1)))
            }
        }
        choices
    }

    fn later_episode(&self) -> bool {
        self.picture.as_ref().is_some_and(|p| {
            !p.loc.episodes && p.loc.episode + 1 < self.catalog.entries.len()
        })
    }
    fn available(&self) -> bool {
        self.picture.is_some()
            && self.failed.is_none()
            && !self.waiting()
            && self.committing.is_none()
    }
    // Positions in the slider are actual preview marks. Resolve a drag
    // against this pass only, never against unplayed episodes or source time.
    fn jump(&self, index: usize) -> Option<Location> {
        let pic = self.picture.as_ref()?;
        if self.welcome
            || !self.available()
            || self.menu
            || self.review
            || self.scanning
            || self.held.is_some()
        {
            return None;
        }
        if pic.loc.episodes {
            (index < self.catalog.entries.len())
                .then_some(Location::tour(index))
        } else {
            (index < pic.map.marks.len())
                .then_some(Location { index, ..pic.loc })
        }
    }
    fn step(&mut self, loc: Location) -> Task<DomainMessage> {
        if !self.scanning {
            self.focus = None;
        }
        self.menu = false;
        self.scrub = None;
        self.failed = None;
        if let Some(pic) = self.picture.as_mut()
            && pic.loc.same_picture(loc)
        {
            pic.loc = loc;
            self.stop();
            return self.prepare();
        }
        if let Some(index) =
            self.prepared.iter().position(|p| p.loc.same_picture(loc))
            && let Some(mut picture) = self.prepared.remove(index)
        {
            picture.loc = loc;
            return self.display(picture);
        }
        self.load(Destination::Here(loc), true)
    }

    // Six neighbors plus the visible picture. All decoded handles die
    // with the visit. The episode opening is also its first moment.
    fn remember(&mut self, pic: Picture) {
        self.prepared.retain(|p| !p.loc.same_picture(pic.loc));
        self.prepared.push_back(pic);
        if self.prepared.len() > 6 {
            self.prepared.pop_front();
        }
    }

    fn prepare(&mut self) -> Task<DomainMessage> {
        if !self.review
            && self.failed.is_none()
            && let Some(pic) = &self.picture
            && let Some(to) = pic
                .nearby(&self.catalog)
                .into_iter()
                .flatten()
                .find(|&loc| {
                    !self.prepared.iter().any(|p| p.loc.same_picture(loc))
                })
        {
            return self.load(Destination::Here(to), false);
        }
        self.pending = None;
        Task::none()
    }

    fn display(&mut self, frame: Picture) -> Task<DomainMessage> {
        self.since = Instant::now();
        self.scrub = None;
        // Reading a picture must not move focus off Pause, More or Close.
        self.failed = None;
        if let Some(old) = self.picture.replace(frame) {
            self.remember(old)
        }
        // Keep the stop control (and a held key) armed on the last
        // picture. The timer cannot roll into another episode.
        self.prepare()
    }
    fn unknown(&mut self) -> Task<DomainMessage> {
        self.stop();
        let Some(pic) = &self.picture else {
            return Task::none();
        };
        if pic.loc.episodes {
            let previous = pic.loc.episode.saturating_sub(1);
            self.review = false;
            return self.step(Location::start(previous));
        }
        self.review = true;
        self.step(pic.earlier().unwrap_or(pic.loc))
    }
    fn tick(&mut self, now: Instant) -> Task<DomainMessage> {
        if self
            .held
            .is_some_and(|t| now.saturating_duration_since(t) >= HOLD)
            && self.next().is_some()
        {
            self.scanning = true;
        }
        if self.scanning
            && self.available()
            && now.saturating_duration_since(self.since) >= DWELL
            && let Some(loc) = self.next()
        {
            return self.step(loc);
        }
        Task::none()
    }

    fn press(&mut self, action: Action, now: Instant) -> Task<DomainMessage> {
        if self.committing.is_some() {
            return Task::none();
        }
        if matches!(action, Action::Activate) {
            return self.press(self.selection(), now);
        }
        if let Action::Focus(reverse) = action {
            // Moving among controls is not a decision about the picture.
            // In particular, keep Pause in the focus order during a scan.
            self.held = None;
            self.scrub = None;
            self.move_focus(reverse);
            return Task::none();
        }
        if self.welcome && action != Action::Retry {
            if self.failed.is_none()
                && matches!(
                    action,
                    Action::Reveal | Action::Next | Action::Hold
                )
            {
                self.welcome = false;
                self.focus = None;
            }
            return Task::none();
        }
        if let Action::Scrub(index) = action {
            self.scrub = self.jump(index);
            return Task::none();
        }
        if action == Action::Seek {
            let target = self.scrub.take();
            if let Some(loc) = target
                && self.jump(if loc.episodes { loc.episode } else { loc.index })
                    == Some(loc)
            {
                return self.step(loc);
            }
            return Task::none();
        }
        self.scrub = None;
        if self.menu {
            match action {
                Action::Hold | Action::Earlier | Action::Next => {
                    self.move_focus(action == Action::Earlier);
                    return Task::none();
                }
                _ if !self.actions().contains(&action) => return Task::none(),
                _ => {}
            }
        }
        if action == Action::Release {
            if self
                .held
                .take()
                .is_some_and(|t| now.saturating_duration_since(t) >= HOLD)
            {
                return self.unknown();
            }
            return Task::none();
        }
        if action == Action::Unknown {
            return self.unknown();
        }
        if action == Action::Retry {
            if let Some((want, fault)) = self.failed.take() {
                if fault == Fault::Play {
                    return self.play();
                }
                return self.load(want, true);
            }
            return Task::none();
        }
        let Some(pic) = self.picture.as_ref() else {
            return Task::none();
        };
        let loc = pic.loc;
        let previous = pic.earlier();
        match action {
            Action::Hold | Action::Next
                if self.available() && self.next().is_some() =>
            {
                if self.held.is_some() {
                    return Task::none();
                }
                self.scanning = false;
                self.held = (action == Action::Hold).then_some(now);
                self.review = false;
                self.step(self.next().expect("available next mark"))
            }
            Action::Explore if self.review && self.available() => {
                self.review = false;
                self.focus = None;
                self.prepare()
            }
            Action::Scan => {
                if self.scanning {
                    self.stop()
                } else if self.available() && self.next().is_some() {
                    self.review = false;
                    self.scanning = true;
                    self.since = now;
                    self.focus = None;
                }
                Task::none()
            }
            Action::Earlier if previous.is_some() => {
                self.stop();
                self.step(previous.expect("available previous mark"))
            }
            Action::More if self.menu || !self.other_starts(loc).is_empty() => {
                self.stop();
                self.menu = !self.menu;
                self.focus = None;
                Task::none()
            }
            Action::Play
                if self.available() && !loc.episodes && !self.scanning =>
            {
                self.play()
            }
            Action::Episode
            | Action::Beginning
            | Action::First
            | Action::PreviousEpisode
            | Action::NextEpisode
            | Action::PreviousSeason
            | Action::NextSeason => {
                let selected = if action == Action::Episode && loc.episodes {
                    Location::start(loc.episode)
                } else if let Some((_, target)) = self
                    .other_starts(loc)
                    .into_iter()
                    .find(|(a, _)| *a == action)
                {
                    target
                } else {
                    return Task::none();
                };
                self.stop();
                self.review = false;
                self.step(selected)
            }
            _ => Task::none(),
        }
    }
    fn play(&mut self) -> Task<DomainMessage> {
        let Some(pic) = self.picture.as_ref().filter(|p| !p.loc.episodes)
        else {
            return Task::none();
        };
        let point = pic.point();
        self.stop();
        let id = Uuid::new_v4();
        self.pending = None;
        self.committing = Some(id);
        let connection = self.offer.access.connection.clone();
        Task::perform(
            async move {
                connection
                    .recover(&point)
                    .await
                    .map_err(|err| Fault::read(err, Fault::Play))
            },
            move |ok| event(Kind::Ready(id, ok)),
        )
    }
    fn fail(&mut self, want: Destination, fault: Fault) {
        self.stop();
        self.focus = None;
        self.menu = false;
        if fault.stale() {
            self.picture = None;
            self.prepared.clear();
            self.pending = None;
        }
        self.failed = Some((want, fault));
    }

    fn read(
        &mut self,
        id: Uuid,
        result: Option<Result<Picture, Fault>>,
    ) -> Task<DomainMessage> {
        if self.pending.as_ref().is_none_or(|r| r.id != id) {
            return Task::none();
        }
        let pending = self.pending.take().expect("matching read");
        match result {
            Some(Ok(mut pic)) => {
                if let Destination::Here(loc) = pending.want {
                    if !pic.loc.same_picture(loc) {
                        self.fail(pending.want, Fault::Changed);
                        return Task::none();
                    }
                    pic.loc = loc;
                }
                if pending.show {
                    self.display(pic)
                } else {
                    self.remember(pic);
                    self.prepare()
                }
            }
            Some(Err(fault)) if fault.stale() => {
                self.fail(pending.want, fault);
                Task::none()
            }
            err if pending.show => {
                self.fail(
                    pending.want,
                    err.and_then(|e| e.err()).unwrap_or(Fault::Still),
                );
                Task::none()
            }
            _ => Task::none(),
        }
    }
}

#[derive(Debug)]
pub(super) struct Restore {
    access: Access,
    origin: Entry,
    destination: Entry,
    attempt: u64,
    installed: bool,
}

// An ordinary start reserves one attempt for the lookup, may retire an
// outgoing delivery, then gives the decoder its own attempt. Follow only
// the two synchronous transitions on this exact start. A later Play of
// the same file must never pick up an old return point.
pub(super) fn advance_admission(
    state: &mut State,
    from: u64,
    media: MediaID,
    file: Uuid,
    installed: bool,
) {
    if let Some(saved) = state.ordinary_playback.restore.as_mut()
        && !saved.installed
        && saved.attempt == from
        && saved.destination.media == media
        && saved.destination.file == file
    {
        saved.attempt = state.domains.player.state.playback_attempt;
        saved.installed = installed;
    }
}

impl Restore {
    fn current(&self, state: &State) -> bool {
        self.attempt == state.domains.player.state.playback_attempt
            && self.access.current(state)
            && self.origin.current(state)
    }
    fn attached(&self, state: &State) -> bool {
        let player = &state.domains.player.state;
        self.installed
            && self.current(state)
            && player.current_media_id == Some(self.destination.media)
            && player.current_media.as_ref().is_some_and(|f| {
                f.id == self.destination.file
                    && f.media_id == self.destination.media
            })
    }
}

pub(crate) fn restore_label(state: &State) -> Option<String> {
    let saved = state.ordinary_playback.restore.as_ref()?;
    if !saved.attached(state) {
        return None;
    }
    Some(format!("Restore {}", saved.origin.at(saved.origin.limit?)))
}
pub(crate) fn restore(state: &mut State) -> Task<DomainMessage> {
    let Some(saved) = state
        .ordinary_playback
        .restore
        .take()
        .filter(|s| s.attached(state))
    else {
        return Task::none();
    };
    let Some(ms) = saved.origin.limit else {
        return Task::none();
    };
    launch(state, saved.origin, ms)
}

fn launch(state: &mut State, entry: Entry, ms: u64) -> Task<DomainMessage> {
    let position = ferrex_presentation::play_intent::seconds_from_ms(ms) as f32;
    super::super::update::launch_at(
        state,
        entry.media,
        position,
        super::super::start::Point::Manual,
    )
    .task
}

pub(crate) fn active(state: &State) -> bool {
    state.ordinary_playback.finder.is_some()
}
fn focused(state: &State) -> bool {
    let main = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main);
    main.is_some() && main == state.windows.focused
}
pub(super) fn synchronize(state: &mut State) {
    if state
        .ordinary_playback
        .restore
        .as_ref()
        .is_some_and(|s| !s.current(state))
    {
        state.ordinary_playback.restore = None
    }
    if state
        .ordinary_playback
        .finder
        .as_ref()
        .is_some_and(|p| !p.current(state))
    {
        state.ordinary_playback.finder = None;
    } else if !focused(state)
        && let Some(p) = &mut state.ordinary_playback.finder
    {
        p.stop()
    }
}
pub(super) fn update(
    state: &mut State,
    Event(value): Event,
) -> DomainUpdateResult {
    let idle = || super::result(Task::none());
    let value = match value {
        Kind::Key(id, window, a)
            if state.windows.focused == Some(window) && focused(state) =>
        {
            Kind::Press(id, a)
        }
        other => other,
    };
    if let Kind::Open(offer) = value {
        if active(state) {
            return idle();
        }
        let Some(catalog) = offer.catalog(state) else {
            return idle();
        };
        let mut picker = Box::new(Picker::new(*offer, catalog));
        let task = picker.load(Destination::Start, true);
        state.ordinary_playback.finder = Some(picker);
        return super::result(task);
    }
    let Some(mut picker) = state
        .ordinary_playback
        .finder
        .take()
        .filter(|p| p.current(state))
    else {
        return idle();
    };
    let task = match value {
        Kind::Read(id, result) => {
            if picker.pending.as_ref().is_some_and(|p| p.id == id)
                && let Some(Ok(pic)) = &result
                && !picker.valid_picture(pic, state)
            {
                picker.fail(Destination::Start, Fault::Changed);
                Task::none()
            } else {
                picker.read(id, result)
            }
        }
        Kind::Ready(id, ok) if picker.committing == Some(id) => {
            picker.committing = None;
            if let (Ok(()), Some(entry), Some(pic)) =
                (ok, picker.entry(), picker.picture.as_ref())
                && entry.current(state)
                && entry.file == pic.map.file_id
            {
                let before = state.domains.player.state.playback_attempt;
                let task = launch(state, entry, pic.point().position_ms);
                let attempt = state.domains.player.state.playback_attempt;
                if before != attempt && picker.offer.origin.limit.is_some() {
                    state.ordinary_playback.restore = Some(Restore {
                        attempt,
                        installed: false,
                        destination: entry,
                        origin: picker.offer.origin,
                        access: picker.offer.access.clone(),
                    })
                }
                return super::result(task);
            }
            picker.fail(Destination::Start, ok.err().unwrap_or(Fault::Changed));
            Task::none()
        }
        Kind::Press(id, a)
            if id == picker.id && picker.committing.is_none() =>
        {
            let a = if a == Action::Activate {
                picker.selection()
            } else {
                a
            };
            if a == Action::Close {
                if !picker.menu {
                    return idle();
                }
                picker.menu = false;
                picker.focus = None;
            }
            let launching = a == Action::Play
                || (a == Action::Retry
                    && matches!(picker.failed, Some((_, Fault::Play))));
            if launching && !picker.entry().is_some_and(|e| e.current(state)) {
                picker.fail(Destination::Start, Fault::Changed);
                Task::none()
            } else {
                picker.press(a, Instant::now())
            }
        }
        Kind::Tick(id, now) if id == picker.id && focused(state) => {
            picker.tick(now)
        }
        _ => Task::none(),
    };
    // A cached opening can refer to another episode that disappeared
    // while the title was open. Check it before the next draw as well.
    if let Some(pic) = &picker.picture
        && !picker.valid_picture(pic, state)
    {
        picker.fail(Destination::Start, Fault::Changed);
        state.ordinary_playback.finder = Some(picker);
        return idle();
    }
    state.ordinary_playback.finder = Some(picker);
    super::result(task)
}
