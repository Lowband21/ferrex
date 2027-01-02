//! Scheduled broadcasts have no relationship to a personal lineup cursor.
//! A tuned screen is disposable, while a finished item goes through the same
//! ordinary playback command as its library card.
mod playback;
mod timer;
mod view;
mod window;
pub(crate) use playback::{
    active, can_jump, clocks, growing_position, intercept, label, quick_action,
    release_screen, return_hint, seek_bar, switching, titles, transport,
    window_time,
};
pub use timer::TimerField;
pub(crate) use view::{Grid, controls, entry, grid, view};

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
const SPAN: i64 = 2 * 3600;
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
    All,
    #[default]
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
            Self::Saved => {
                matches!(s, Recording | Finalizing)
                    || (matches!(s, Completed | Partial)
                        && recording.media.is_some())
            }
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
    New(bool),
    Day(u8),
    RepeatDays(&'static [u8]),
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct Draft {
    request: Uuid,
    source: Uuid,
    channel: Uuid,
    title: String,
    rule: Option<Uuid>,
    schedule: Schedule,
    expected_airing: Option<AirTime>,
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
            New(enabled) => {
                if let Schedule::Series { new_only, .. } = &mut self.schedule {
                    *new_only = enabled
                }
            }
            _ if self.rule.is_some() => {}
            Day(_) | RepeatDays(_) => {
                if let Schedule::Timer { weekdays, .. } = &mut self.schedule {
                    match what {
                        RepeatDays(days) => *weekdays = days.to_vec(),
                        Day(d) if weekdays.contains(&d) => {
                            weekdays.retain(|n| *n != d)
                        }
                        Day(d) => {
                            weekdays.push(d);
                            weekdays.sort_unstable()
                        }
                        _ => unreachable!(),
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
                expected_airing: self.expected_airing.clone(),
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
    access: GuideAccess,
    checking: Option<Uuid>,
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
    // Station requested by Right at the end of the guide.
    focus_station: Option<Uuid>,
    search: Option<String>,
    draft: Option<Draft>,
    original: Option<Draft>,
    expanded: bool,
    discarding: bool,
    follow_up: Option<Page>,
    confirmation: Option<(String, Command)>,
    error: Option<String>,
    notice: Option<String>,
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
    Access(Uuid, GuideAccess),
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
    Later(Uuid, i64),
    More(usize),
    Category(Option<Genre>),
    Edit(Uuid),
    New(Uuid, Option<Uuid>, Plan),
    Adjust(Adjust),
    Save,
    Options,
    Discard,
    Confirm(String, Command),
    Send(Command),
    Loaded(
        Uuid,
        Option<Uuid>,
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
    TimerAt(i64),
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
pub(super) fn destination(
    state: &State,
    message: &Message,
) -> Option<(Uuid, u64, String)> {
    let Message::Player(playback::Action::Watch(target)) = message else {
        return None;
    };
    let live = live(state);
    match *target {
        Tune::Channel { channel } => Some((
            channel,
            0,
            live.guide
                .as_ref()?
                .channels
                .iter()
                .find(|s| s.id == channel)?
                .name
                .clone(),
        )),
        Tune::Recording { recording } => Some((
            recording,
            0,
            live.recorder
                .as_ref()?
                .recordings
                .iter()
                .find(|r| r.id == recording)?
                .programme
                .title
                .clone(),
        )),
    }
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
        _=>"Couldn’t reach Live TV. Check your connection.",
    }.into()
}

impl Live {
    pub(super) fn leave_directory(&mut self) {
        self.checking = None;
        if !self.open {
            self.access = GuideAccess::None;
        }
    }

    fn permits(&self, page: Page) -> bool {
        match self.access {
            GuideAccess::None => false,
            GuideAccess::Recordings => {
                matches!(
                    page,
                    Page::Library(_) | Page::Recording(_) | Page::Rules
                )
            }
            GuideAccess::Live => true,
        }
    }

    fn set_access(&mut self, access: GuideAccess) {
        self.checking = None;
        self.access = access;
        if access != GuideAccess::Live {
            self.guide = None;
            self.previous = None;
        }
        if access == GuideAccess::None
            || (self.open && !self.permits(self.page))
        {
            // Stop polling and discard any private data on withdrawal. An
            // active player still owns its own release and expiry.
            *self = Self {
                access,
                screen: self.screen.take(),
                ..Self::default()
            };
        }
    }

    pub(crate) fn saving(&self) -> bool {
        self.open && self.writing.is_some()
    }

    fn show_loading(&self) -> bool {
        self.loading.is_some_and(|read| !read.automatic)
    }

    pub(crate) fn alerts(&self, all: &mut Vec<Alert>) {
        if self.search.is_some()
            || self.confirmation.is_some()
            || self.discarding
            || self.screen.is_some()
        {
            return;
        }
        if let Some(error) = &self.error {
            let title = if self.uncertain.is_some() {
                "Recording unconfirmed"
            } else {
                "Live TV"
            };
            let mut alert = Alert::new(title, error).about(self.visit);
            if let Some(command) = &self.uncertain {
                alert = alert.ui(
                    "Retry same request",
                    "live-retry-schedule",
                    ui(Message::Send(command.clone())),
                );
            }
            all.push(alert);
        }
        if let (Some(page), Some(notice)) = (self.follow_up, &self.notice) {
            all.push(
                Alert::new("Recording needs attention", notice)
                    .about(self.visit)
                    .ui("Review", "live-review-booking", ui(Message::Go(page))),
            );
        }
        if self.draft.is_none()
            && let Some(error) = &self.read_error
        {
            all.push(
                Alert::new("Live TV", error).about(self.visit).rereads().ui(
                    "Refresh",
                    "live-retry-read",
                    ui(Message::Refresh),
                ),
            );
        }
    }

    fn read_only(&self) -> bool {
        self.guide.as_ref().is_some_and(|g| g.read_only)
            || self.recorder.as_ref().is_some_and(|r| r.read_only)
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
        let guide = self.guide.as_ref()?;
        let now = guide.now;
        let programme = if matches!(plan, Plan::Now) {
            station.at(now)
        } else {
            airing.and_then(|id| station.programmes.iter().find(|p| p.id == id))
        };
        let title =
            programme.map_or_else(|| station.name.clone(), |p| p.title.clone());
        let schedule = match plan {
            Plan::Now => Schedule::Now {
                seconds: programme.is_none().then_some(3600),
            },
            Plan::Once => Schedule::Programme {
                programme: programme?.id,
            },
            Plan::Series => Schedule::Series {
                programme: programme?.id,
                new_only: false,
            },
            Plan::Timer | Plan::TimerAt(_) => {
                let at = if let Plan::TimerAt(at) = plan {
                    at
                } else {
                    self.start.unwrap_or(now)
                };
                let start = (at.max(now) + 59) / 60 * 60;
                let mut minutes = 60;
                if matches!(plan, Plan::TimerAt(_))
                    && let Some(next) =
                        station.programmes.iter().find(|p| p.start >= start)
                {
                    minutes = ((next.start - start) / 60).clamp(1, 60);
                }
                Schedule::Timer {
                    title: title.clone(),
                    start,
                    end: start + minutes * 60,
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
            expected_airing: if matches!(
                plan,
                Plan::Now | Plan::Once | Plan::Series
            ) && guide.checks_airing
            {
                programme.map(AirTime::from)
            } else {
                None
            },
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
            expected_airing: None,
            episodic,
        })
    }
    // A search or a different day can omit the programme that is on air.
    // A manual timer has its own identity even on a fully populated guide.
    fn recording_on(
        &self,
        channel: Uuid,
        current: Option<Uuid>,
    ) -> Option<&Recording> {
        self.recorder
            .as_ref()?
            .recordings
            .iter()
            .filter(|j| {
                !j.shared
                    && j.channel == channel
                    && j.status == Status::Recording
            })
            .max_by_key(|j| (Some(j.programme.id) == current, j.start))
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
    fn edit_draft(&mut self, draft: Option<Draft>, expanded: bool) {
        self.original = draft.clone();
        self.draft = draft;
        self.expanded = expanded;
        self.discarding = false;
        self.error = None;
        self.notice = None;
        self.follow_up = None;
    }

    fn dirty(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| {
            d.problem().is_some()
                || self.original.as_ref().is_some_and(|old| {
                    old.schedule != d.schedule
                        || old.options != d.options
                        || old.title != d.title
                })
        })
    }

    fn dismiss_draft(&mut self) {
        self.draft = None;
        self.original = None;
        self.discarding = false;
        self.expanded = false;
        self.error = None;
        self.uncertain = None;
    }

    fn saved(&mut self, r: &Recorder, revised: bool) {
        self.follow_up = None;
        let Some(id) = r.saved_rule else {
            self.notice = Some("Recording settings saved.".into());
            return;
        };
        let rule = r.rules.iter().find(|rule| rule.id == id);
        let entries = r.recordings.iter().filter(|job| job.rule == id);
        if let Some(problem) = entries.clone().find(|job| {
            matches!(
                job.status,
                Status::Upcoming | Status::Conflict | Status::Recording
            ) && (job.status == Status::Conflict || job.problem.is_some())
        }) {
            self.notice = Some(format!(
                "{}   ·   {}",
                problem.programme.title,
                problem.problem.as_deref().unwrap_or("Tuner conflict")
            ));
            self.follow_up = Some(Page::Recording(problem.id));
            return;
        }
        if let Some(problem) = rule.and_then(|rule| rule.problem.as_ref()) {
            self.notice = Some(problem.to_string());
            self.follow_up = Some(Page::Rules);
            return;
        }
        let mut jobs = entries.filter(|job| {
            matches!(
                job.status,
                Status::Upcoming | Status::Recording | Status::Finalizing
            )
        });
        let count = jobs.clone().count();
        let outcome = if revised {
            "Changes saved"
        } else {
            "Scheduled"
        };
        self.notice = Some(if let Some(job) = jobs.next() {
            let next = if job.status == Status::Recording {
                "Recording now".into()
            } else {
                view::when(job.start)
            };
            let others = if count > 1 {
                format!("   ·   {} more", count - 1)
            } else {
                String::new()
            };
            format!(
                "{outcome}   ·   {}   ·   {next}{others}",
                job.programme.title
            )
        } else if rule
            .is_some_and(|r| matches!(r.schedule, Schedule::Series { .. }))
        {
            "Series saved. Waiting for a matching episode in the guide.".into()
        } else {
            "Recording settings saved.".into()
        });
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
        self.dismiss_draft();
        self.confirmation = None;
        self.search = None;
        self.notice = None;
        self.follow_up = None;
        self.previous = Some(self.page);
        self.page = page;
    }
    fn back(&mut self) {
        self.tuning = None;
        if self.confirmation.take().is_some() || self.search.take().is_some() {
            return;
        }
        if self.discarding {
            self.discarding = false;
            return;
        }
        if self.draft.is_some() {
            if self.dirty() || self.uncertain.is_some() {
                self.discarding = true;
            } else {
                self.dismiss_draft();
            }
            return;
        }
        self.notice = None;
        self.follow_up = None;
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

/// Run independently of the personal directory. A missing route, failed
/// read or changed account must not add controls or trigger an alert.
pub(super) fn check_access(state: &mut State) -> Task<DomainMessage> {
    if live(state).open || !state.domains.ui.state.channels.personal.visible {
        return Task::none();
    }
    let Some(api) = state.api_service.broadcast_api() else {
        live_mut(state).set_access(GuideAccess::None);
        return Task::none();
    };
    let id = Uuid::new_v4();
    live_mut(state).checking = Some(id);
    task(
        epoch(state),
        async move {
            match api.guide(GuideQuery::access()).await {
                Ok(guide) if api.current() => guide.access(),
                _ => GuideAccess::None,
            }
        },
        move |access| wrap(Message::Access(id, access)),
    )
}

fn refresh(state: &mut State) -> Task<DomainMessage> {
    read_guide(state, None, false)
}

// A turn requested from a programme is transactional. Keep showing the
// original channel and window until the new guide has arrived.
fn read_guide(
    state: &mut State,
    turn: Option<(Uuid, i64)>,
    automatic: bool,
) -> Task<DomainMessage> {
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
    let mut query = s.query();
    if let Some((_, start)) = turn {
        query.start = Some(start);
        query.end = Some(start + SPAN);
    }
    task(
        epoch(state),
        async move {
            let guide = api.guide(query).await.map(Box::new);
            let recorder = if matches!(&guide, Ok(g) if g.access() == GuideAccess::None)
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
        move |(guide, recorder)| {
            wrap(Message::Loaded(
                id,
                turn.map(|(station, _)| station),
                guide,
                recorder,
            ))
        },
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
    if let Message::Access(id, access) = message {
        let s = live_mut(state);
        if !s.open && s.checking == Some(id) {
            s.set_access(access);
        }
        return empty();
    }
    if !live(state).open
        && !matches!(message, Message::Open(_) | Message::Wrote(..))
    {
        return empty();
    }
    let s = live_mut(state);
    use Message::*;
    if s.writing.is_some() && !matches!(message, Wrote(..) | Pulse(..)) {
        return empty();
    }
    if matches!(
        message,
        Search
            | ClearSearch
            | Showings(_)
            | Favourites
            | Hidden
            | Offset(_)
            | Start(_)
            | Open(_)
    ) {
        s.focus_station = None;
    }
    match message {
        Player(..) | Access(..) => unreachable!(),
        Open(page) | Go(page) if !s.permits(page) => return empty(),
        Open(page) => {
            s.checking = None;
            s.open = true;
            s.go(page);
            s.visit = Uuid::new_v4();
            s.error = None;
            return DomainUpdateResult::task(Task::batch([
                refresh(state),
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
            if s.writing.is_some() || !s.permits(Page::Guide) {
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
            s.start = None;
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
        Later(channel, start) => {
            if s.show_loading()
                || !s.term.is_empty()
                || s.page != Page::Guide
                || s.guide.as_ref().is_none_or(|g| {
                    s.window(g).end != start || start + SPAN > g.now + 21 * DAY
                })
                || s.station(channel).is_none()
            {
                return empty();
            }
            return DomainUpdateResult::task(read_guide(
                state,
                Some((channel, start)),
                false,
            ));
        }
        Start(at) => {
            s.start = at;
            // The station under the viewer must stay put when paging time.
            // Matching channels can change only while a search is applied.
            if !s.term.is_empty() {
                s.term.clear();
                s.query.clear();
                s.offset = 0;
            }
        }
        Send(_) | Confirm(..) | New(..) | Edit(_) if s.read_only() => {
            s.error = Some("Sign in with full access to make changes.".into());
            return empty();
        }
        Edit(id) => {
            s.edit_draft(s.edit(id), true);
            return empty();
        }
        New(channel, airing, plan) => {
            s.edit_draft(s.begin(channel, airing, plan), false);
            return empty();
        }
        Discard => {
            if s.discarding {
                s.dismiss_draft();
            }
            return empty();
        }
        Options => {
            s.expanded = !s.expanded;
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
            s.notice = None;
            s.follow_up = None;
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
                    s.dismiss_draft();
                    s.follow_up = None;
                    if matches!(
                        command,
                        Command::Schedule { .. } | Command::Revise { .. }
                    ) {
                        s.saved(
                            &recorder,
                            matches!(command, Command::Revise { .. }),
                        );
                        if let Command::Schedule {
                            channel,
                            schedule: Schedule::Now { .. },
                            ..
                        } = &command
                            && let Some(screen) = s.screen.as_mut()
                            && let Some(message) = s.notice.as_deref()
                        {
                            screen.saved(*channel, message);
                        }
                    }
                    s.recorder = Some(*recorder);
                    match command {
                        Command::Preference { .. } => {
                            return DomainUpdateResult::task(refresh(state));
                        }
                        Command::Schedule { .. } | Command::Revise { .. } => {}
                        Command::CancelRule { .. } => s.go(Page::Rules),
                        Command::RecordInstead { .. } => {
                            s.notice = Some(
                                "Scheduled. Only the other airing was skipped."
                                    .into(),
                            )
                        }
                        Command::Delete { .. } => {
                            s.go(Page::Library(s.filter));
                            s.notice=Some("Moved to trash. Restore it there before it expires.".into());
                        }
                        Command::Restore { .. } => {
                            s.go(Page::Library(Filter::Saved));
                            s.notice = Some("Restored to Recordings.".into())
                        }
                        Command::Retain { .. } => {
                            s.notice = Some(
                                "Added to library. Watch history is unchanged."
                                    .into(),
                            )
                        }
                        Command::Protect { protected, .. } => {
                            s.notice = Some(
                                if protected {
                                    "Protected from automatic cleanup."
                                } else {
                                    "Automatic retention applies again."
                                }
                                .into(),
                            )
                        }
                        _ => s.notice = Some("Recording updated.".into()),
                    }
                    // Show an ordinary receipt once. A conflict stays actionable
                    // until reviewed, and the live player has its own readout.
                    if s.open
                        && s.follow_up.is_none()
                        && s.screen.is_none()
                        && let Some(message) = s.notice.take()
                    {
                        state.domains.ui.state.toast_manager.success(message);
                    }
                }
                Err((e, uncertain)) => {
                    s.error = Some(if !uncertain {
                        e
                    } else if matches!(command, Command::Schedule { .. }) {
                        s.uncertain = Some(command);
                        format!(
                            "{e} You can retry without creating a second booking."
                        )
                    } else {
                        format!("{e} Check Recordings before trying again.")
                    });
                }
            }
            return empty();
        }
        Loaded(id, turn, guide, recorder) => {
            let Some(read) = s.loading.filter(|read| read.id == id) else {
                return empty();
            };
            s.loading = None;
            match &guide {
                Ok(view) => s.set_access(view.access()),
                Err(e) if matches!(e.status, Some(401 | 403 | 404)) => {
                    s.set_access(GuideAccess::None);
                }
                _ => {}
            }
            if !s.open {
                return empty();
            }
            if let Some(channel) = turn {
                if s.page != Page::Guide
                    || s.draft.is_some()
                    || s.search.is_some()
                    || s.tuning.is_some()
                    || s.screen.is_some()
                {
                    return empty();
                }
                if let Ok(response) = &guide {
                    if !response.channels.iter().any(|ch| ch.id == channel) {
                        s.read_error=Some("The channel lineup changed. Refresh the guide and try again.".into());
                        return empty();
                    }
                    s.start = Some(response.start);
                    s.focus_station = Some(channel);
                }
            }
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
                read_guide(state, None, true)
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
    DomainUpdateResult::task(refresh(state))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[tokio::test]
    async fn personal_channels_only_offer_the_current_viewers_destinations() {
        use crate::{domains::ui::views::tenfoot, state::InterfaceMode};

        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.ui.state.view = ViewState::Channels;
        state.domains.ui.state.channels.personal =
            tenfoot::channels::tests::state();
        for mode in [InterfaceMode::Desktop, InterfaceMode::TenFoot] {
            state.interface_mode = mode;
            for access in [
                GuideAccess::None,
                GuideAccess::Live,
                GuideAccess::Recordings,
                GuideAccess::None,
            ] {
                let id = Uuid::new_v4();
                live_mut(&mut state).checking = Some(id);
                drop(update(&mut state, Message::Access(id, access)));
                let page = if mode.is_tenfoot() {
                    tenfoot::channels::view(&state)
                } else {
                    super::super::view(&state).map(DomainMessage::Ui)
                };
                let mut screen = iced_test::Simulator::new(page);
                assert_eq!(
                    screen.find("Live TV").is_ok(),
                    access == GuideAccess::Live
                );
                assert_eq!(
                    screen.find("Recordings").is_ok(),
                    access != GuideAccess::None
                );
                let mut expected = Vec::new();
                if access == GuideAccess::Live {
                    screen.click("Live TV").unwrap();
                    expected.push(Page::Guide);
                }
                if access != GuideAccess::None {
                    screen.click("Recordings").unwrap();
                    expected.push(Page::Library(Filter::Saved));
                }
                let opened = screen
                    .into_messages()
                    .filter_map(|message| match message {
                        DomainMessage::Ui(UiMessage::Channels(
                            ChannelsMessage::Broadcast(action),
                        )) => match *action {
                            Message::Open(page) => Some(page),
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(opened, expected);
                if access != GuideAccess::Live {
                    drop(update(&mut state, Message::Open(Page::Guide)));
                    assert!(!live(&state).open);
                }
            }
        }
    }

    #[tokio::test]
    async fn access_is_scoped_to_the_directory_visit_and_rechecked_in_the_guide()
     {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.ui.state.view = ViewState::Channels;
        let stale = Uuid::new_v4();
        live_mut(&mut state).checking = Some(stale);
        live_mut(&mut state).leave_directory();
        drop(update(
            &mut state,
            Message::Access(stale, GuideAccess::Live),
        ));
        assert_eq!(live(&state).access, GuideAccess::None);

        let (mut screen, _, _) = fixture();
        let mut revoked = screen.guide.clone().unwrap();
        revoked.sources.clear();
        revoked.channels.clear();
        let id = Uuid::new_v4();
        screen.loading = Some(GuideRead {
            id,
            automatic: true,
        });
        *live_mut(&mut state) = screen;
        drop(update(
            &mut state,
            Message::Loaded(id, None, Ok(Box::new(revoked)), Ok(None)),
        ));
        assert!(!live(&state).open);
        assert_eq!(live(&state).access, GuideAccess::Recordings);
        assert!(live(&state).guide.is_none());
        drop(update(
            &mut state,
            Message::Open(Page::Library(Filter::Saved)),
        ));
        assert!(live(&state).open);
        let mut shelf = iced_test::Simulator::new(view(&state));
        assert!(shelf.find("Recordings").is_ok());
        assert!(shelf.find("Live TV").is_err());
        drop(shelf);
        drop(update(&mut state, Message::Go(Page::Guide)));
        drop(update(&mut state, Message::Showings("News".into())));
        assert_eq!(live(&state).page, Page::Library(Filter::Saved));
    }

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
            end_inferred: false,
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
            read_only: false,
            checks_airing: true,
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
                access: GuideAccess::Live,
                guide: Some(guide),
                ..Default::default()
            },
            id,
            airing,
        )
    }

    pub(crate) fn two_shows() -> (Live, Uuid, Uuid, Uuid) {
        let (mut screen, station, current) = fixture();
        let listings =
            &mut screen.guide.as_mut().unwrap().channels[0].programmes;
        let next = Uuid::new_v4();
        let mut future = listings[0].clone();
        future.id = next;
        future.start = listings[0].end;
        future.end = future.start + 1500; // Ends at 6100, leaving a gap for a manual timer.
        future.episode = Some(3);
        future.subtitle = Some("Headlands".into());
        listings.push(future);
        (screen, station, current, next)
    }

    #[tokio::test]
    async fn right_at_the_end_changes_time_on_the_same_station_only_after_success()
     {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.ui.state.view = ViewState::Channels;
        let (mut screen, station, _, _) = two_shows();
        let guide = screen.guide.as_mut().unwrap();
        let mut other = guide.channels[0].clone();
        other.id = Uuid::new_v4();
        for p in &mut other.programmes {
            p.id = Uuid::new_v4();
        }
        guide.channels.insert(0, other);
        guide.total = 2;
        // Keep the clock independent of the machine's local time zone.
        screen.start = Some(guide.start);
        let start = guide.start + SPAN;
        let mut future = guide.clone();
        future.start = start;
        future.end = start + SPAN;
        let next = Uuid::new_v4();
        for ch in &mut future.channels {
            let p = &mut ch.programmes[0];
            p.id = if ch.id == station {
                next
            } else {
                Uuid::new_v4()
            };
            p.start = start;
            p.end = start + SPAN;
            ch.programmes.truncate(1);
        }
        state.domains.ui.state.channels.broadcast = screen;
        let before = live(&state).scene();
        drop(update(&mut state, Message::Later(station, start)));
        let ticket = live(&state).loading.unwrap().id;
        assert_eq!(live(&state).scene(), before);
        drop(update(
            &mut state,
            Message::Loaded(
                ticket,
                Some(station),
                Err(PersonalChannelError::protocol(PersonalDelivery::ReadOnly)),
                Ok(None),
            ),
        ));
        assert_eq!(live(&state).scene(), before);
        drop(update(&mut state, Message::Later(station, start)));
        let retry = live(&state).loading.unwrap().id;
        drop(update(
            &mut state,
            Message::Loaded(
                ticket,
                Some(station),
                Ok(Box::new(future.clone())),
                Ok(None),
            ),
        ));
        assert_eq!(live(&state).scene(), before);
        drop(update(
            &mut state,
            Message::Loaded(
                retry,
                Some(station),
                Ok(Box::new(future)),
                Ok(None),
            ),
        ));
        assert_eq!(live(&state).first_listing(), Some(next));
        assert_eq!(live(&state).query().start, Some(start));
        assert_eq!(
            live(&state).preferred(),
            iced::widget::Id::from(format!("live-{next}"))
        );
    }

    #[test]
    fn timer_presets_keep_matching_destinations_and_clear_incompatible_ones() {
        let (s, id, _) = fixture();
        let mut draft = s.begin(id, None, Plan::Timer).unwrap();
        draft.options.destination = Some(Uuid::new_v4());
        draft.edit(Adjust::RepeatDays(&[1, 2, 3, 4, 5]));
        assert!(draft.episodic && draft.options.destination.is_none());
        let tv = Some(Uuid::new_v4());
        draft.options.destination = tv;
        draft.edit(Adjust::Day(1));
        draft.edit(Adjust::RepeatDays(&[1, 2, 3, 4, 5, 6, 7]));
        assert_eq!(draft.options.destination, tv);
        draft.edit(Adjust::RepeatDays(&[]));
        assert!(!draft.episodic && draft.options.destination.is_none());
    }

    #[test]
    fn only_changed_drafts_prompt_including_partial_clock_input() {
        let (mut s, id, p) = fixture();
        s.edit_draft(s.begin(id, Some(p), Plan::Series), false);
        s.expanded = true;
        s.back();
        assert!(!s.discarding && s.draft.is_none());
        s.edit_draft(s.begin(id, None, Plan::Timer), false);
        s.draft
            .as_mut()
            .unwrap()
            .change_time(TimerField::Minutes, String::new());
        s.back();
        assert!(s.discarding && s.draft.is_some());
        s.back();
        assert!(!s.discarding && s.draft.as_ref().unwrap().command().is_err());
        s.draft
            .as_mut()
            .unwrap()
            .change_time(TimerField::Minutes, "60".into());
        assert!(!s.dirty());
        s.draft.as_mut().unwrap().edit(Adjust::Count(3));
        s.back();
        assert!(s.discarding);
        s.dismiss_draft();
        assert!(s.original.is_none() && !s.discarding);
    }

    #[tokio::test]
    async fn saving_stays_on_the_programme_and_names_the_conflicting_airing() {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.is_authenticated = true;
        state.domains.ui.state.view = ViewState::Channels;
        let sample: serde_json::Value =
            serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../ferrex-api-types/fixtures/broadcast/series.json"
            )))
            .unwrap();
        let mut r: Recorder =
            serde_json::from_value(sample["recorder"].clone()).unwrap();
        let mut s = Live {
            open: true,
            guide: Some(
                serde_json::from_value(sample["guide"].clone()).unwrap(),
            ),
            ..Default::default()
        };
        let j = &mut r.recordings[0];
        let id = j.id;
        j.status = Status::Conflict;
        j.problem = Some("No tuner free".into());
        r.saved_rule = Some(j.rule);
        let page = Page::Programme(j.channel, j.programme.id);
        s.go(page);
        s.edit_draft(
            s.begin(j.channel, Some(j.programme.id), Plan::Once),
            false,
        );
        let command = s.draft.as_ref().unwrap().command().unwrap();
        let request = Uuid::new_v4();
        s.writing = Some(request);
        state.domains.ui.state.channels.broadcast = s;
        drop(update(
            &mut state,
            Message::Wrote(request, command, Ok(Box::new(r))),
        ));
        let s = live(&state);
        assert_eq!(s.page, page);
        assert!(
            s.draft.is_none()
                && s.notice.as_ref().unwrap().contains("No tuner free")
        );
        assert_eq!(s.follow_up, Some(Page::Recording(id)));

        use crate::domains::ui::{feedback_ui::alerts, windows::WindowKind};
        alerts::reconcile(&mut state);
        assert!(alerts::covers_input(&state));
        let mut screen = iced_test::Simulator::new(alerts::compose(
            &state,
            WindowKind::Main,
            view(&state).map(DomainMessage::Ui),
        ));
        assert!(screen.find("Review").is_ok());
    }

    #[test]
    fn a_one_airing_choice_requires_confirmation_and_never_focuses_a_protected_airing()
     {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../ferrex-api-types/fixtures/broadcast/series.json"
            )))
            .unwrap();
        let r: Recorder =
            serde_json::from_value(fixture["competition"].clone()).unwrap();
        let choice = r.choices[0];
        let mut s = Live {
            open: true,
            recorder: Some(r),
            ..Default::default()
        };
        s.go(Page::Recording(choice.record.id));
        let prefer =
            iced::widget::Id::from(format!("live-instead-{}", choice.skip.id));
        assert_eq!(s.preferred(), prefer);
        s.confirmation = Some((
            "Change this airing?".into(),
            Command::RecordInstead { choice },
        ));
        assert_eq!(s.preferred(), iced::widget::Id::from("live-back"));
        s.back();
        assert_eq!(s.preferred(), prefer);
        let r = s.recorder.as_mut().unwrap();
        r.recordings[1].protected = true;
        assert_eq!(s.preferred(), iced::widget::Id::from("live-edit"));
        let r = s.recorder.as_mut().unwrap();
        r.recordings[1].protected = false;
        r.read_only = true;
        assert_eq!(s.preferred(), iced::widget::Id::from("live-back"));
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
        series.edit(Adjust::New(true));
        assert!(matches!(
            series.schedule,
            Schedule::Series { new_only: true, .. }
        ));
        series.rule = Some(Uuid::new_v4());
        series.edit(Adjust::New(false));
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
            drop(update(state, Message::Loaded(id, None, result, recorder)));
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
        assert!(screen.find("Recording unconfirmed").is_ok());
        let desktop = screen.find("Retry same request").unwrap().bounds();
        drop(screen);
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        let mut tv = iced_test::Simulator::new(alerts::compose(
            &state,
            WindowKind::Main,
            view(&state).map(DomainMessage::Ui),
        ));
        // A living-room prompt should scale with the timer it covers.
        let retry = tv.find("Retry same request").unwrap().bounds();
        assert!(retry.height > desktop.height * 1.3);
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

    #[test]
    fn record_now_pins_the_reviewed_listing_or_an_explicit_hour() {
        let (mut s, id, airing) = fixture();
        for plan in [Plan::Once, Plan::Series] {
            let d = s.begin(id, Some(airing), plan).unwrap();
            let shown = d.expected_airing.unwrap();
            assert_eq!(
                shown,
                AirTime::from(
                    &s.guide.as_ref().unwrap().channels[0].programmes[0]
                )
            );
        }
        assert!(
            s.begin(id, Some(airing), Plan::Timer)
                .unwrap()
                .expected_airing
                .is_none()
        );
        let draft = s.begin(id, None, Plan::Now).unwrap();
        let g = s.guide.as_mut().unwrap();
        g.channels[0].programmes[0].title = "Replacement".into();
        let Command::Schedule {
            expected_airing: Some(shown),
            ..
        } = draft.command().unwrap()
        else {
            panic!()
        };
        assert_eq!((shown.title.as_str(), shown.end), ("Coast", 4600));
        g.checks_airing = false;
        assert!(
            s.begin(id, None, Plan::Now)
                .unwrap()
                .expected_airing
                .is_none()
        );
        s.guide.as_mut().unwrap().channels[0].programmes.clear();
        let d = s.begin(id, None, Plan::Now).unwrap();
        assert!(matches!(
            d.schedule,
            Schedule::Now {
                seconds: Some(3600)
            }
        ));
    }

    #[tokio::test]
    async fn station_offers_the_channel_capture_when_the_grid_has_moved_on() {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.ui.state.view = ViewState::Channels;
        let data: serde_json::Value =
            serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../ferrex-api-types/fixtures/broadcast/series.json"
            )))
            .unwrap();
        let mut guide: Guide =
            serde_json::from_value(data["guide"].clone()).unwrap();
        let channel = guide.channels[0].id;
        let mut recorder: Recorder =
            serde_json::from_value(data["recorder"].clone()).unwrap();
        let original = recorder.recordings[0].id;
        let mut padding = recorder.recordings[0].clone();
        padding.id = Uuid::new_v4();
        padding.programme.id = Uuid::new_v4();
        padding.start += 60;
        let latest = padding.id;
        recorder.recordings.push(padding);
        let s = live_mut(&mut state);
        s.open = true;
        s.page = Page::Station(channel);
        s.recorder = Some(recorder);
        let programme = guide.channels[0].programmes[0].id;
        assert_eq!(
            s.recording_on(channel, Some(programme)).unwrap().id,
            original
        );
        assert_eq!(s.recording_on(channel, None).unwrap().id, latest);
        assert!(s.recording_on(Uuid::new_v4(), None).is_none());
        guide.channels[0].programmes.clear();
        guide.sources[0].streams = Some(1);
        s.guide = Some(guide);
        {
            let mut screen = iced_test::Simulator::new(view(&state));
            for name in [
                "Watch live",
                "Watch from beginning",
                "Recording options",
                "Set a timer",
                "Watch from the start without using another tuner or provider connection.",
            ] {
                assert!(screen.find(name).is_ok(), "{name}");
            }
            assert!(screen.find("Record now").is_err());
        }
        let s = live_mut(&mut state);
        for j in &mut s.recorder.as_mut().unwrap().recordings {
            j.shared = true;
        }
        assert!(s.recording_on(channel, None).is_none());
        let mut screen = iced_test::Simulator::new(view(&state));
        assert!(screen.find("Record now").is_ok());
        assert!(screen.find("Watch from beginning").is_err());
        assert!(screen.find("All streams are in use. If this channel won’t open, close a stream or try again later.").is_ok());
    }

    #[tokio::test]
    async fn viewing_session_can_tune_and_resume_without_edit_controls() {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.ui.state.view = ViewState::Channels;
        let (mut s, id, _) = fixture();
        let g = s.guide.as_mut().unwrap();
        g.read_only = true;
        g.sources[0].can_record = false;
        s.page = Page::Station(id);
        state.domains.ui.state.channels.broadcast = s;
        {
            let mut screen = iced_test::Simulator::new(view(&state));
            assert!(screen.find("Watch live").is_ok());
            for name in
                ["Favourite", "Record now", "Hide channel", "Set a timer"]
            {
                assert!(screen.find(name).is_err(), "{name}");
            }
        }
        let sample: serde_json::Value =
            serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../ferrex-api-types/fixtures/broadcast/series.json"
            )))
            .unwrap();
        let mut recorder: Recorder =
            serde_json::from_value(sample["recorder"].clone()).unwrap();
        recorder.read_only = true;
        let edition = recorder.recordings[1].id;
        let s = live_mut(&mut state);
        s.page = Page::Recording(edition);
        s.recorder = Some(recorder);
        let mut screen = iced_test::Simulator::new(view(&state));
        assert!(screen.find("Resume at 12:14").is_ok());
        assert!(screen.find("Start over").is_ok());
        for name in [
            "Unprotect",
            "Recording options",
            "Move to Trash",
            "Add to Library",
        ] {
            assert!(screen.find(name).is_err(), "{name}");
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
                assert!(
                    screen
                        .find(iced::widget::Id::from(format!(
                            "live-station-{id}"
                        )))
                        .is_ok()
                );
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
