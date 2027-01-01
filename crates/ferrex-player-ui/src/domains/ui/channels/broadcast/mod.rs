//! Scheduled broadcasts have no relationship to a personal lineup cursor.
//! A tuned screen is disposable, while a finished item goes through the same
//! ordinary playback command as its library card.
mod playback;
mod timer;
mod view;
pub(crate) use playback::{
    active, growing_position, intercept, label, release_screen, switching,
    transport, window_time,
};
pub use timer::TimerField;
pub(crate) use view::{entry, view};

use super::{ChannelsMessage, task};
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        search::keyboard::TenFootKeyboardKey as Key,
        ui::{
            feedback_ui::alerts::Alert, messages::UiMessage, types::ViewState,
        },
    },
    state::State,
};
use ferrex_core::api::types::broadcast::*;
use ferrex_player_api::{
    broadcast::BroadcastApi,
    channels::{
        PersonalChannelCode, PersonalChannelError, PersonalDelivery,
        PersonalResult,
    },
};
use iced::Task;
use std::time::Duration;
use uuid::Uuid;

const PAGE: usize = 16;
const SPAN: i64 = 4 * 3600;
const DAY: i64 = 86400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Guide,
    Station(Uuid),
    Programme(Uuid, Uuid),
    Library(Filter),
    Recording(Uuid),
    Rules,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Saved,
    Scheduled,
    Problems,
    Trash,
}

impl Filter {
    fn accepts(self, recording: &Recording) -> bool {
        use Status::*;
        let s = recording.status;
        match self {
            Self::All => s != Deleted,
            Self::Saved => matches!(s, Completed | Partial),
            Self::Scheduled => {
                matches!(s, Upcoming | Conflict | Recording | Finalizing)
            }
            Self::Problems if recording.shared => false,
            Self::Problems => {
                matches!(s, Conflict | Failed | Partial)
                    || (recording.problem.is_some()
                        && !matches!(s, Deleted | Cancelled))
            }
            Self::Trash => s == Deleted,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Adjust {
    Lead(i32),
    Tail(i32),
    Priority(i16),
    Days(i16),
    Count(i16),
    Repeat,
    Destination(Option<Uuid>),
    New,
    Day(u8),
    Start(i64),
    Duration(i64),
}

/// A calendar step should keep the viewer's local clock time on weekends
/// when the offset changes. If that time is skipped, advance through the gap.
fn move_start(from: i64, step: i64) -> i64 {
    if step.unsigned_abs() == DAY as u64
        && let Some(now) = chrono::DateTime::from_timestamp(from, 0)
        && let Some(next) = now
            .with_timezone(&chrono::Local)
            .naive_local()
            .checked_add_signed(chrono::TimeDelta::seconds(step))
        && let Some(local) = next.and_local_timezone(chrono::Local).earliest()
    {
        return local.timestamp();
    }
    from.saturating_add(step)
}

fn bounded(value: Option<u16>, delta: i16) -> Option<u16> {
    let v = value.unwrap_or_default().saturating_add_signed(delta);
    (v > 0).then_some(v)
}

#[derive(Debug, Clone)]
struct Draft {
    request: Uuid,
    source: Uuid,
    channel: Uuid,
    title: String,
    rule: Option<Uuid>,
    schedule: Schedule,
    options: Options,
    episodic: bool,
    clock: Option<timer::Fields>,
}

impl Draft {
    fn edit(&mut self, what: Adjust) {
        use Adjust::*;
        let o = &mut self.options;
        match what {
            Lead(n) => o.before = o.before.saturating_add_signed(n).min(21600),
            Tail(n) => o.after = o.after.saturating_add_signed(n).min(21600),
            Priority(n) => {
                o.priority = o.priority.saturating_add(n).clamp(-100, 100)
            }
            Days(n) => o.keep_days = bounded(o.keep_days, n),
            Count(n) => o.keep_latest = bounded(o.keep_latest, n),
            Repeat => o.allow_repeats = !o.allow_repeats,
            Destination(library) => o.destination = library,
            New => {
                if let Schedule::Series { new_only, .. } = &mut self.schedule {
                    *new_only = !*new_only
                }
            }
            _ if self.rule.is_some() => {}
            Day(d) => {
                if let Schedule::Timer { weekdays, .. } = &mut self.schedule {
                    if weekdays.contains(&d) {
                        weekdays.retain(|n| *n != d)
                    } else {
                        weekdays.push(d);
                        weekdays.sort_unstable()
                    }
                    let recurring = !weekdays.is_empty();
                    if self.episodic != recurring {
                        self.episodic = recurring;
                        self.options.destination = None;
                    }
                }
            }
            Start(n) => {
                self.clock = None;
                if let Schedule::Timer { start, end, .. } = &mut self.schedule {
                    let length = end.saturating_sub(*start);
                    *start = move_start(*start, n);
                    *end = start.saturating_add(length);
                }
            }
            Duration(n) => {
                self.clock = None;
                if let Schedule::Timer { start, end, .. } = &mut self.schedule {
                    *end = (*end + n).clamp(*start + 60, *start + DAY);
                }
            }
        }
    }

    fn command(&self) -> Result<Command, &'static str> {
        if let Some(problem) = self.problem() {
            return Err(problem);
        }
        Ok(match self.rule {
            Some(rule) => Command::Revise {
                rule,
                new_only: match self.schedule {
                    Schedule::Series { new_only, .. } => Some(new_only),
                    _ => None,
                },
                options: self.options,
            },
            None => Command::Schedule {
                request: self.request,
                channel: self.channel,
                schedule: self.schedule.clone(),
                options: self.options,
            },
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct GuideRead {
    id: Uuid,
    automatic: bool,
}

#[derive(Default, Debug)]
pub struct Live {
    pub open: bool,
    page: Page,
    filter: Filter,
    category: Option<Genre>,
    previous: Option<Page>,
    guide: Option<Guide>,
    recorder: Option<Recorder>,
    query: String,
    term: String,
    favourites: bool,
    hidden: bool,
    offset: usize,
    start: Option<i64>,
    search: Option<String>,
    draft: Option<Draft>,
    confirmation: Option<(String, Command)>,
    error: Option<String>,
    read_error: Option<String>,
    refresh_failed: bool,
    loading: Option<GuideRead>,
    writing: Option<Uuid>,
    uncertain: Option<Command>,
    visit: Uuid,
    tuning: Option<Uuid>,
    screen: Option<playback::Session>,
    list_offset: usize,
}

#[derive(Debug, Clone)]
pub enum Message {
    Open(Page),
    Go(Page),
    Back,
    Refresh,
    Pulse(Uuid),
    Query(String),
    ClearSearch,
    Showings(String),
    TimerName(String),
    TimerValue(TimerField, String),
    Find,
    Search,
    Key(Key),
    Favourites,
    Hidden,
    Offset(usize),
    Start(Option<i64>),
    More(usize),
    Category(Option<Genre>),
    Edit(Uuid),
    New(Uuid, Option<Uuid>, Plan),
    Adjust(Adjust),
    Save,
    Confirm(String, Command),
    Send(Command),
    Loaded(
        Uuid,
        PersonalResult<Box<Guide>>,
        PersonalResult<Option<Box<Recorder>>>,
    ),
    Wrote(Uuid, Command, Result<Box<Recorder>, (String, bool)>),
    Player(playback::Action),
}
#[derive(Debug, Clone, Copy)]
pub enum Plan {
    Now,
    Once,
    Series,
    Timer,
}

pub(crate) fn ui(message: Message) -> UiMessage {
    ChannelsMessage::Broadcast(Box::new(message)).into()
}
fn wrap(message: Message) -> ChannelsMessage {
    ChannelsMessage::Broadcast(Box::new(message))
}
fn live(state: &State) -> &Live {
    &state.domains.ui.state.channels.broadcast
}
fn live_mut(state: &mut State) -> &mut Live {
    &mut state.domains.ui.state.channels.broadcast
}
fn epoch(state: &State) -> Uuid {
    state.domains.ui.state.channels.epoch
}

fn explain(error: &PersonalChannelError) -> String {
    if let Some(message) = &error.message {
        return message.clone();
    }
    match error.status {
        Some(401)=>"Sign in again to use Live TV.",
        Some(403)=>"This account cannot do that. Check the source and account permissions.",
        Some(404)=>"Live TV or the selected programme is unavailable on this server.",
        Some(409)=>"Check tuner capacity, current recording status and library permissions.",
        _=>"Could not reach Live TV. Check the connection and refresh.",
    }.into()
}

impl Live {
    pub(crate) fn saving(&self) -> bool {
        self.open && self.writing.is_some()
    }

    fn show_loading(&self) -> bool {
        self.loading.is_some_and(|read| !read.automatic)
    }

    pub(crate) fn alerts(&self, all: &mut Vec<Alert>) {
        if self.search.is_some() || self.confirmation.is_some() {
            return;
        }
        if let Some(error) = &self.error {
            let mut alert = Alert::new("Live TV", error).about(self.visit);
            if let Some(command) = &self.uncertain {
                alert = alert.ui(
                    "Retry same request",
                    "live-retry-schedule",
                    ui(Message::Send(command.clone())),
                );
            }
            all.push(alert);
        }
        if self.draft.is_none()
            && let Some(error) = &self.read_error
        {
            all.push(
                Alert::new("Live TV", error).about(self.visit).quietly().ui(
                    "Refresh",
                    "live-retry-read",
                    ui(Message::Refresh),
                ),
            );
        }
    }

    fn query(&self) -> GuideQuery {
        GuideQuery {
            start: self.start,
            end: self.start.map(|start| start + SPAN),
            q: self.term.clone(),
            favourites: self.favourites,
            show_hidden: self.hidden,
            limit: Some(PAGE),
            offset: self.offset,
            ..Default::default()
        }
    }
    // Keep hidden stations hidden unless the viewer has opted into them.
    // A date or favourites filter from the previous visit can obscure every
    // repeat of a missed programme. Search the full week from now.
    fn showings(&mut self, title: &str) {
        self.go(Page::Guide);
        self.query = title.trim().chars().take(160).collect();
        self.term = self.query.clone();
        self.favourites = false;
        self.offset = 0;
        self.start = None;
        self.guide = None;
        self.error = None;
        self.read_error = None;
    }
    fn station(&self, channel: Uuid) -> Option<&Station> {
        self.guide
            .as_ref()?
            .channels
            .iter()
            .find(|s| s.id == channel)
    }
    fn begin(
        &self,
        channel: Uuid,
        airing: Option<Uuid>,
        plan: Plan,
    ) -> Option<Draft> {
        let station = self.station(channel)?;
        let now = self.guide.as_ref()?.now;
        let programme = if matches!(plan, Plan::Now) {
            station
                .programmes
                .iter()
                .find(|p| p.start <= now && p.end > now)
        } else {
            airing.and_then(|id| station.programmes.iter().find(|p| p.id == id))
        };
        let title =
            programme.map_or_else(|| station.name.clone(), |p| p.title.clone());
        let schedule = match plan {
            Plan::Now => Schedule::Now { seconds: None },
            Plan::Once => Schedule::Programme {
                programme: programme?.id,
            },
            Plan::Series => Schedule::Series {
                programme: programme?.id,
                new_only: false,
            },
            Plan::Timer => {
                let start = (self.start.unwrap_or(now).max(now) + 59) / 60 * 60;
                Schedule::Timer {
                    title: title.clone(),
                    start,
                    end: start + 3600,
                    weekdays: vec![],
                    zone: Some(
                        iana_time_zone::get_timezone()
                            .unwrap_or_else(|_| "UTC".into()),
                    ),
                }
            }
        };
        let episodic = programme
            .is_some_and(|p| p.genre == Genre::Series || p.episode.is_some())
            || matches!(plan, Plan::Series);
        Some(Draft {
            clock: None,
            request: Uuid::new_v4(),
            rule: None,
            title,
            source: station.source,
            channel,
            schedule,
            options: Options::default(),
            episodic,
        })
    }
    fn edit(&self, id: Uuid) -> Option<Draft> {
        let r = self.recorder.as_ref()?;
        let rule = r.rules.iter().find(|s| s.id == id)?;
        let episodic = matches!(rule.schedule, Schedule::Series { .. })
            || matches!(&rule.schedule,Schedule::Timer{weekdays,..} if !weekdays.is_empty())
            || r.recordings.iter().any(|j| {
                j.rule == id
                    && (j.programme.genre == Genre::Series
                        || j.programme.episode.is_some())
            });
        Some(Draft {
            clock: None,
            request: id,
            source: rule.source,
            channel: rule.channel,
            title: rule.title.clone(),
            rule: Some(id),
            options: rule.options,
            schedule: rule.schedule.clone(),
            episodic,
        })
    }
    fn planned(&self, id: Uuid) -> Option<&Recording> {
        self.recorder
            .as_ref()?
            .recordings
            .iter()
            .filter(|j| {
                j.programme.id == id
                    && matches!(
                        j.status,
                        Status::Upcoming
                            | Status::Recording
                            | Status::Finalizing
                            | Status::Conflict
                    )
            })
            .max_by_key(|j| {
                matches!(j.status, Status::Recording | Status::Finalizing)
            })
    }
    fn go(&mut self, page: Page) {
        self.tuning = None;
        if let Page::Library(filter) = page {
            if filter != self.filter {
                self.category = None;
            }
            self.filter = filter;
            self.list_offset = 0;
        }
        self.draft = None;
        self.confirmation = None;
        self.search = None;
        self.previous = Some(self.page);
        self.page = page;
    }
    fn back(&mut self) {
        self.tuning = None;
        if self.confirmation.take().is_some()
            || self.search.take().is_some()
            || self.draft.take().is_some()
        {
            return;
        }
        match self.page {
            Page::Recording(_)
                if matches!(self.previous, Some(Page::Programme(..))) =>
            {
                self.page = self.previous.take().unwrap_or_default()
            }
            Page::Recording(_) | Page::Rules => {
                self.page = Page::Library(self.filter)
            }
            Page::Programme(..)
                if matches!(self.previous, Some(Page::Station(_))) =>
            {
                self.page = self.previous.take().unwrap_or_default()
            }
            Page::Station(_) | Page::Programme(..) => self.page = Page::Guide,
            _ => {
                self.open = false;
                self.visit = Uuid::nil();
                self.loading = None;
            }
        }
    }
}

fn refresh(state: &mut State, automatic: bool) -> Task<DomainMessage> {
    let Some(api) = state.api_service.broadcast_api() else {
        let s = live_mut(state);
        s.refresh_failed = true;
        if !automatic {
            s.read_error =
                Some("This player has no connection to Live TV.".into());
        }
        return Task::none();
    };
    let id = Uuid::new_v4();
    let s = live_mut(state);
    if s.writing.is_some() {
        return Task::none();
    }
    if !automatic {
        s.read_error = None;
    }
    s.loading = Some(GuideRead { id, automatic });
    let query = s.query();
    task(
        epoch(state),
        async move {
            let guide = api.guide(query).await.map(Box::new);
            let recorder = if matches!(&guide,Ok(g) if g.sources.is_empty() && !g.recordings_available)
            {
                Ok(None)
            } else {
                api.recorder().await.map(|r| Some(Box::new(r)))
            };
            if !api.current() {
                return (
                    Err(PersonalChannelError {
                        code: PersonalChannelCode::Authentication,
                        delivery: PersonalDelivery::ReadOnly,
                        status: Some(401),
                        message: Some(
                            "Sign in again to refresh Live TV.".into(),
                        ),
                    }),
                    Ok(None),
                );
            }
            (guide, recorder)
        },
        move |(guide, recorder)| wrap(Message::Loaded(id, guide, recorder)),
    )
}

fn poll(state: &State) -> Task<DomainMessage> {
    let s = live(state);
    let visit = s.visit;
    let interval = if !s.refresh_failed
        && s.guide.as_ref().is_none_or(|g| g.initializing)
    {
        3
    } else {
        20
    };
    task(
        epoch(state),
        async move { tokio::time::sleep(Duration::from_secs(interval)).await },
        move |_| wrap(Message::Pulse(visit)),
    )
}

pub(crate) fn back(state: &mut State) -> Option<DomainUpdateResult> {
    (matches!(state.domains.ui.state.view, ViewState::Channels)
        && live(state).open)
        .then(|| update(state, Message::Back))
}

pub(super) fn update(
    state: &mut State,
    message: Message,
) -> DomainUpdateResult {
    let empty = || DomainUpdateResult::task(Task::none());
    if let Message::Player(action) = message {
        return playback::update(state, action);
    }
    if !live(state).open
        && !matches!(message, Message::Open(_) | Message::Wrote(..))
    {
        return empty();
    }
    let s = live_mut(state);
    use Message::*;
    match message {
        Player(..) => unreachable!(),
        Open(page) => {
            s.open = true;
            s.go(page);
            s.visit = Uuid::new_v4();
            s.error = None;
            return DomainUpdateResult::task(Task::batch([
                refresh(state, false),
                poll(state),
            ]));
        }
        Go(page) => {
            s.go(page);
            return empty();
        }
        Back => {
            s.back();
            return empty();
        }
        Category(kind) => {
            s.category = kind;
            s.list_offset = 0;
            return empty();
        }
        More(offset) => {
            s.list_offset = offset;
            return empty();
        }
        Query(q) => {
            s.query = q;
            return empty();
        }
        Showings(title) => {
            if s.writing.is_some() {
                return empty();
            }
            s.showings(&title);
        }
        ClearSearch => {
            s.query.clear();
            s.term.clear();
            s.offset = 0;
        }
        TimerValue(field, value) => {
            if let Some(d) = &mut s.draft {
                d.change_time(field, value);
                s.error = None;
            }
            return empty();
        }
        TimerName(value) => {
            s.error = None;
            if let Some(d) = &mut s.draft
                && d.rule.is_none()
                && let Schedule::Timer { title, .. } = &mut d.schedule
            {
                d.title = value
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(256)
                    .collect();
                title.clone_from(&d.title);
            }
            return empty();
        }
        Find => {
            s.search = Some(
                s.draft
                    .as_ref()
                    .map_or_else(|| s.query.clone(), |d| d.title.clone()),
            );
            return empty();
        }
        Key(key) => {
            let Some(q) = &mut s.search else {
                return empty();
            };
            match key {
                self::Key::Character(c) if q.len() < 150 => q.push(c),
                self::Key::Space if q.len() < 150 => q.push(' '),
                self::Key::Backspace => {
                    q.pop();
                }
                self::Key::Clear => q.clear(),
                self::Key::Search => {
                    let value = s.search.take().unwrap_or_default();
                    if s.draft.is_some() {
                        return update(state, TimerName(value));
                    }
                    s.query = value;
                    return update(state, Search);
                }
                self::Key::Done => s.search = None,
                _ => {}
            }
            return empty();
        }
        Search => {
            s.term = s.query.trim().to_owned();
            s.offset = 0;
        }
        Favourites => {
            s.favourites = !s.favourites;
            s.offset = 0;
        }
        Hidden => {
            s.hidden = !s.hidden;
            s.offset = 0;
        }
        Offset(n) => s.offset = n,
        Start(at) => {
            s.start = at;
            s.offset = 0;
        }
        Edit(id) => {
            s.draft = s.edit(id);
            s.error = None;
            return empty();
        }
        New(channel, airing, plan) => {
            s.draft = s.begin(channel, airing, plan);
            s.error = None;
            return empty();
        }
        Adjust(a) => {
            if let Some(d) = &mut s.draft {
                d.edit(a)
            }
            return empty();
        }
        Save => {
            match s.draft.as_ref().map(Draft::command) {
                Some(Ok(command)) => return update(state, Send(command)),
                Some(Err(problem)) => s.error = Some(problem.into()),
                None => {}
            }
            return empty();
        }
        Confirm(text, command) => {
            s.confirmation = Some((text, command));
            return empty();
        }
        Send(command) => {
            if s.writing.is_some() {
                return empty();
            }
            let Some(api) = state.api_service.broadcast_api() else {
                return empty();
            };
            let id = Uuid::new_v4();
            let s = live_mut(state);
            s.writing = Some(id);
            s.loading = None;
            s.error = None;
            s.uncertain = None;
            s.confirmation = None;
            return DomainUpdateResult::task(task(
                epoch(state),
                async move {
                    let answer =
                        api.command(&command).await.map(Box::new).map_err(
                            |e| {
                                (
                                    explain(&e),
                                    e.delivery == PersonalDelivery::Uncertain,
                                )
                            },
                        );
                    (command, answer)
                },
                move |(command, answer)| wrap(Wrote(id, command, answer)),
            ));
        }
        Wrote(id, command, result) => {
            if s.writing != Some(id) {
                return empty();
            }
            s.writing = None;
            match result {
                Ok(recorder) => {
                    s.recorder = Some(*recorder);
                    s.draft = None;
                    s.error = None;
                    s.uncertain = None;
                    let confirmation = match command {
                        Command::Preference { .. } => {
                            return DomainUpdateResult::task(refresh(
                                state, false,
                            ));
                        }
                        Command::Schedule { .. } => {
                            s.go(Page::Library(Filter::All));
                            "Schedule saved. Check the upcoming list for conflicts."
                        }
                        Command::CancelRule { .. } => {
                            s.go(Page::Rules);
                            return empty();
                        }
                        Command::Delete { .. } => {
                            s.go(Page::Library(s.filter));
                            "Moved to trash. Restore it there before it expires."
                        }
                        Command::Restore { .. } => {
                            s.go(Page::Library(Filter::All));
                            return empty();
                        }
                        _ => "Recording updated.",
                    };
                    if s.open {
                        state
                            .domains
                            .ui
                            .state
                            .toast_manager
                            .success(confirmation);
                    }
                }
                Err((e, uncertain)) => {
                    if uncertain {
                        s.error = Some(format!(
                            "{e} Refresh to check whether the change was saved."
                        ));
                        if matches!(command, Command::Schedule { .. }) {
                            s.uncertain = Some(command)
                        }
                    } else {
                        s.error = Some(e)
                    }
                }
            }
            return empty();
        }
        Loaded(id, guide, recorder) => {
            let Some(read) = s.loading.filter(|read| read.id == id) else {
                return empty();
            };
            s.loading = None;
            // A poll can resolve a previous read failure. It cannot tell
            // whether a recording command was accepted or replace its retry.
            s.refresh_failed = guide.is_err() || recorder.is_err();
            if !s.refresh_failed {
                s.read_error = None;
            } else if let Some(error) = guide
                .as_ref()
                .err()
                .into_iter()
                .chain(recorder.as_ref().err())
                .find(|e| {
                    !read.automatic || matches!(e.status, Some(401 | 403 | 404))
                })
            {
                s.read_error = Some(explain(error));
            }
            if let Ok(guide) = guide {
                s.guide = Some(*guide)
            }
            if let Ok(recorder) = recorder {
                s.recorder = recorder.map(|r| *r)
            }
            return empty();
        }
        Pulse(visit) => {
            if visit != s.visit {
                return empty();
            }
            let refresh = if s.loading.is_none()
                && s.writing.is_none()
                && s.draft.is_none()
                && s.confirmation.is_none()
                && matches!(state.domains.ui.state.view, ViewState::Channels)
            {
                refresh(state, true)
            } else {
                Task::none()
            };
            return DomainUpdateResult::task(Task::batch([
                refresh,
                poll(state),
            ]));
        }
        Refresh => {}
    }
    DomainUpdateResult::task(refresh(state, false))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn calendar_controls_preserve_an_evening_timer_across_clock_changes() {
        use chrono::{Local, TimeZone};
        for (month, day) in [(3, 28), (10, 24), (3, 7), (10, 31)] {
            let at = |d| {
                Local
                    .with_ymd_and_hms(2026, month, d, 19, 30, 0)
                    .earliest()
                    .unwrap()
                    .timestamp()
            };
            let following = if day == 31 {
                Local
                    .with_ymd_and_hms(2026, 11, 1, 19, 30, 0)
                    .earliest()
                    .unwrap()
                    .timestamp()
            } else {
                at(day + 1)
            };
            assert_eq!(move_start(at(day), DAY), following);
            assert_eq!(move_start(following, -DAY), at(day));
        }
    }

    pub(crate) fn fixture() -> (Live, Uuid, Uuid) {
        let [source, id, airing] = std::array::from_fn(|_| Uuid::new_v4());
        let p = Programme {
            id: airing,
            start: 1000,
            end: 4600,
            title: "Coast".into(),
            subtitle: Some("Tides".into()),
            description: Some("A shoreline survey".into()),
            genre: Genre::Series,
            season: Some(3),
            episode: Some(2),
            new: Some(true),
            categories: vec!["Science".into()],
            date: None,
        };
        let channel = Station {
            id,
            source,
            name: "Nature".into(),
            number: "14".into(),
            group: None,
            favourite: false,
            hidden: false,
            order: None,
            programmes: vec![p],
        };
        let guide = Guide {
            version: 1,
            now: 1800,
            start: 0,
            end: 14400,
            total: 1,
            initializing: false,
            recordings_available: true,
            channels: vec![channel],
            sources: vec![SourceStatus {
                id: source,
                name: "Aerial".into(),
                refreshed_at: None,
                problem: None,
                streams: Some(1),
                in_use: 0,
                can_record: true,
            }],
        };
        (
            Live {
                open: true,
                guide: Some(guide),
                ..Default::default()
            },
            id,
            airing,
        )
    }

    #[test]
    fn other_showings_use_the_full_week_and_leave_the_recorder_alone() {
        let (mut s, _, _) = fixture();
        s.start = Some(1200);
        s.offset = PAGE;
        s.favourites = true;
        s.page = Page::Recording(Uuid::new_v4());
        s.showings("  Coast  ");
        let query = s.query();
        assert!(matches!(s.page, Page::Guide));
        assert_eq!(s.query, "Coast");
        assert_eq!(query.q, s.query);
        assert!(query.start.is_none() && query.end.is_none());
        assert_eq!(query.offset, 0);
        assert!(!query.favourites && !query.show_hidden);
        assert!(s.guide.is_none() && s.writing.is_none() && s.tuning.is_none());
        s.hidden = true;
        s.showings(&"é".repeat(190));
        assert_eq!(s.query().q.chars().count(), 160);
        assert!(s.query().show_hidden);
    }

    #[test]
    fn incomplete_clock_edits_never_save_the_previous_timer() {
        let (s, id, _) = fixture();
        let mut timer = s.begin(id, None, Plan::Timer).unwrap();
        assert!(timer.command().is_ok());
        timer.change_time(TimerField::Minutes, String::new());
        assert!(timer.problem().is_some());
        assert!(timer.command().is_err());
        timer.change_time(TimerField::Date, "2028-02-29".into());
        timer.change_time(TimerField::Start, "23:50".into());
        timer.change_time(TimerField::Minutes, "45".into());
        assert_eq!(timer.problem(), None);
        let Schedule::Timer { start, end, .. } = timer.schedule else {
            panic!()
        };
        assert_eq!(end - start, 2700);
        let local = timer::Fields::at(start, end);
        assert_eq!(local.date, "2028-02-29");
        assert_eq!(local.time, "23:50");
        assert_eq!(timer::Fields::at(end, end + 60).date, "2028-03-01");
    }

    #[test]
    fn weekdays_and_retries_keep_the_same_schedule_identity() {
        let (s, id, airing) = fixture();
        let mut timer = s.begin(id, None, Plan::Timer).unwrap();
        timer.options.destination = Some(Uuid::new_v4());
        for day in 1..=5 {
            timer.edit(Adjust::Day(day));
        }
        assert!(timer.episodic && timer.options.destination.is_none());
        timer.edit(Adjust::Start(600));
        timer.edit(Adjust::Duration(-900));
        timer.edit(Adjust::Count(3));
        let command = timer.command().unwrap();
        assert_eq!(timer.command().unwrap(), command);
        let Command::Schedule {
            schedule:
                Schedule::Timer {
                    start,
                    end,
                    weekdays,
                    zone,
                    ..
                },
            options,
            ..
        } = command
        else {
            panic!()
        };
        assert_eq!((start, end), (2400, 5100));
        assert!(zone.is_some());
        assert_eq!(weekdays, vec![1, 2, 3, 4, 5]);
        assert_eq!(options.keep_latest, Some(3));
        let mut series = s.begin(id, Some(airing), Plan::Series).unwrap();
        series.edit(Adjust::New);
        assert!(matches!(
            series.schedule,
            Schedule::Series { new_only: true, .. }
        ));
        series.rule = Some(Uuid::new_v4());
        series.edit(Adjust::New);
        assert!(matches!(
            series.command().unwrap(),
            Command::Revise {
                new_only: Some(false),
                ..
            }
        ));
        assert!(s.begin(id, Some(Uuid::new_v4()), Plan::Once).is_none());
    }

    #[tokio::test]
    async fn polls_leave_the_guide_and_failed_recording_action_alone() {
        use crate::domains::ui::{feedback_ui::alerts, windows::WindowKind};
        let mut state = State::new("http://127.0.0.1:9".into());
        state.is_authenticated = true;
        state.domains.ui.state.view = ViewState::Channels;
        let (s, station, airing) = fixture();
        let guide = s.guide.clone().unwrap();
        *live_mut(&mut state) = s;
        let failed = |status| PersonalChannelError {
            status: Some(status),
            ..PersonalChannelError::protocol(PersonalDelivery::ReadOnly)
        };
        let complete = |state: &mut State, automatic, result, recorder| {
            let id = Uuid::new_v4();
            live_mut(state).loading = Some(GuideRead { id, automatic });
            assert_eq!(live(state).show_loading(), !automatic);
            drop(update(state, Message::Loaded(id, result, recorder)));
            alerts::reconcile(state);
        };
        for _ in 0..3 {
            complete(&mut state, true, Err(failed(503)), Ok(None));
            assert!(live(&state).refresh_failed);
            assert_eq!(live(&state).guide.as_ref(), Some(&guide));
            assert_eq!(alerts::count(&state), 0);
            assert!(!alerts::covers_input(&state));
        }
        // A recorder access failure still matters if the guide itself is offline.
        complete(&mut state, true, Err(failed(503)), Err(failed(403)));
        assert_eq!(live(&state).read_error, Some(explain(&failed(403))));
        assert_eq!(alerts::count(&state), 1);
        complete(&mut state, false, Err(failed(503)), Ok(None));
        let manual = live(&state).read_error.clone();
        assert!(manual.is_some());
        complete(&mut state, true, Err(failed(500)), Ok(None));
        assert_eq!(live(&state).read_error, manual);
        let command = live(&state)
            .begin(station, Some(airing), Plan::Series)
            .unwrap()
            .command()
            .unwrap();
        let id = Uuid::new_v4();
        live_mut(&mut state).writing = Some(id);
        drop(update(
            &mut state,
            Message::Wrote(
                id,
                command.clone(),
                Err(("No receipt".into(), true)),
            ),
        ));
        complete(&mut state, true, Ok(Box::new(guide)), Ok(None));
        assert!(!live(&state).refresh_failed);
        assert!(live(&state).read_error.is_none());
        assert_eq!(live(&state).uncertain.as_ref(), Some(&command));
        assert!(alerts::covers_input(&state));
        let mut screen = iced_test::Simulator::new(alerts::compose(
            &state,
            WindowKind::Main,
            view(&state).map(DomainMessage::Ui),
        ));
        assert!(screen.find("Retry same request").is_ok());
    }

    #[tokio::test]
    async fn shared_editions_only_offer_library_playback_in_both_layouts() {
        let sample: serde_json::Value =
            serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../ferrex-api-types/fixtures/broadcast/series.json"
            )))
            .unwrap();
        let household: Recorder =
            serde_json::from_value(sample["household"].clone()).unwrap();
        let edition = household.recordings[0].id;
        for television in [false, true] {
            let mut state = State::new("http://127.0.0.1:9".into());
            if television {
                state.interface_mode = crate::state::InterfaceMode::TenFoot;
            }
            state.domains.ui.state.view = ViewState::Channels;
            let (mut s, _, _) = fixture();
            s.recorder = Some(household.clone());
            s.page = Page::Recording(edition);
            state.domains.ui.state.channels.broadcast = s;
            let mut screen = iced_test::Simulator::new(view(&state));
            assert!(screen.find("Play recording").is_ok());
            for label in
                ["Protect", "Unprotect", "Move to Trash", "Add to Library"]
            {
                assert!(screen.find(label).is_err(), "{label}");
            }
        }
    }

    #[tokio::test]
    async fn both_native_layouts_offer_a_guide_and_navigate_back_without_tuning()
     {
        for television in [false, true] {
            let mut state = State::new("http://127.0.0.1:9".into());
            if television {
                state.interface_mode = crate::state::InterfaceMode::TenFoot;
            }
            state.domains.ui.state.view = ViewState::Channels;
            let (s, id, airing) = fixture();
            state.domains.ui.state.channels.broadcast = s;
            {
                let mut screen = iced_test::Simulator::new(view(&state));
                assert!(screen.find("Favourites").is_ok());
                assert!(screen.find("14  Nature").is_ok());
            }
            drop(update(&mut state, Message::Go(Page::Programme(id, airing))));
            {
                let mut screen = iced_test::Simulator::new(view(&state));
                assert!(screen.find("Watch live").is_ok());
                assert!(screen.find("Record series").is_ok());
            }
            drop(update(
                &mut state,
                Message::New(id, Some(airing), Plan::Series),
            ));
            assert!(
                iced_test::Simulator::new(view(&state))
                    .find("New episodes only")
                    .is_ok()
            );
            drop(back(&mut state));
            assert_eq!(live(&state).page, Page::Programme(id, airing));
            live_mut(&mut state).tuning = Some(Uuid::new_v4());
            drop(back(&mut state));
            assert_eq!(live(&state).page, Page::Guide);
            assert!(live(&state).tuning.is_none());
        }
    }
}
