//! The console as a whole: what is open, what is known, and what to ask next.
//!
//! Whoever draws it calls [`Console::tick`] about once a second and after
//! everything that a person does, sends the requests it returns, and hands
//! the answers to [`Console::answer`]. What to show is always here.

use crate::{
    access::Access,
    ask::{Answer, Ask, Method, Request, Trouble, done, read},
    backup::{self, Backups},
    changes::ChangesDesk,
    clock::Clock,
    connections::{self, Connections, Parted},
    day::{self, Day},
    health::{self, Health},
    jobs::{self, Jobs},
    libraries::{self, Libraries, Library},
    log::{self, Level, Line, Page as LogPage, Question},
    machine::{self, Machine, Measurements},
    origins,
    page::Page,
    people::{self, People},
    review::{About, Decided, Heard, ReviewDesk, unclear::refused},
    settings::SettingsDesk,
    shares,
    sharing::{self, SharingDesk},
    sources::{self, SourcesDesk},
    viewing::{self, History, Statistics, Viewing},
};
use ferrex_api_types::api::{
    routes::v1::admin::{playback as playback_routes, playback_markers},
    types::playback::{PlaybackActivity, PlaybackCoverage, PlaybackDevice},
};
use ferrex_settings::wire::{self, HistoryEntry, SettingsView};
use serde::Serialize;
use std::collections::BTreeMap;

/// Everything the console knows and shows.
#[derive(Debug, Default)]
pub struct Console {
    /// What the account may do here.
    pub access: Access,
    page: Page,
    /// Whether the log is open below every page.
    log_open: bool,
    /// Whether somebody types into the search at the top.
    searching: bool,
    clock: Clock,
    feeds: BTreeMap<Feed, Timing>,
    /// Since when the server does not answer.
    lost_at: Option<i64>,
    deeds: BTreeMap<u32, Deed>,
    next_deed: u32,
    notices: Vec<Notice>,
    /// How the server is.
    pub health: Option<Health>,
    /// What the machine is doing.
    pub machine: Machine,
    /// Who is watching.
    pub activity: Option<PlaybackActivity>,
    /// What was watched.
    pub viewing: ViewingDesk,
    /// Devices that have played something, the last seen first.
    pub devices: Option<Vec<PlaybackDevice>>,
    /// How the library would play on the device that is looked at.
    pub coverage: Option<(String, PlaybackCoverage)>,
    /// The settings and what is being changed about them.
    pub settings: SettingsDesk,
    /// The setting whose changes were asked for.
    looked_at: Option<String>,
    /// What was changed about the setting that is looked at.
    pub history: Option<(String, Vec<HistoryEntry>)>,
    /// The log as it is being looked at.
    pub log: LogDesk,
    /// Everybody with an account.
    pub people: Option<People>,
    /// What people changed.
    pub changes: ChangesDesk,
    /// Every library.
    pub libraries: Option<Libraries>,
    /// Files whose match is missing or doubtful.
    pub review: ReviewDesk,
    /// Everything that is connected.
    pub connections: Option<Connections>,
    /// Every source, its catalogue and its rules.
    pub sources: SourcesDesk,
    /// What the servers of friends may use here.
    pub sharing: SharingDesk,
    /// What the server did in the last 24 hours.
    pub day: Option<Day>,
    /// All backups.
    pub backups: Option<Backups>,
    /// What works in the background.
    pub jobs: Option<Jobs>,
}

/// Something that is asked for again and again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Feed {
    Health,
    Machine,
    Activity,
    Devices,
    Settings,
    Log,
    Backups,
    Jobs,
    People,
    Libraries,
    Connections,
    Sources,
    Shares,
    Day,
}

#[derive(Debug, Clone, Copy, Default)]
struct Timing {
    /// Waiting for an answer since then.
    asked_at: Option<i64>,
    /// When to ask again.
    due_at: i64,
    /// Failures in a row.
    failed: u32,
    /// This account may not see it.
    denied: bool,
}

/// An answer that takes longer is given up on.
const PATIENCE: i64 = 30_000;
/// One lost answer is not worth telling.
const TELL_AFTER: u32 = 2;

impl Feed {
    const ALL: [Self; 14] = [
        Self::Health,
        Self::Machine,
        Self::Activity,
        Self::Devices,
        Self::Settings,
        Self::Log,
        Self::Backups,
        Self::Jobs,
        Self::People,
        Self::Libraries,
        Self::Connections,
        Self::Sources,
        Self::Shares,
        Self::Day,
    ];

    fn of(ask: &Ask) -> Option<Self> {
        Self::ALL.into_iter().find(|feed| feed.ask() == *ask)
    }

    fn ask(self) -> Ask {
        match self {
            Self::Health => Ask::Health,
            Self::Machine => Ask::Machine,
            Self::Activity => Ask::Activity,
            Self::Devices => Ask::Devices,
            Self::Settings => Ask::Settings,
            Self::Log => Ask::LogNews,
            Self::Backups => Ask::Backups,
            Self::Jobs => Ask::Jobs,
            Self::People => Ask::People,
            Self::Libraries => Ask::Libraries,
            Self::Connections => Ask::Connections,
            Self::Sources => Ask::Sources,
            Self::Shares => Ask::Shares,
            Self::Day => Ask::Day,
        }
    }

    /// Where the server tells it.
    fn route(self) -> &'static str {
        match self {
            Self::Health => health::HEALTH,
            Self::Machine => machine::MACHINE,
            Self::Activity => playback_routes::ACTIVITY,
            Self::Devices => playback_routes::DEVICES,
            Self::Settings => wire::SETTINGS,
            Self::Log => log::LOG,
            Self::Backups => backup::BACKUPS,
            Self::Jobs => jobs::JOBS,
            Self::People => people::PEOPLE,
            Self::Libraries => libraries::LIBRARIES,
            Self::Connections => connections::CONNECTIONS,
            Self::Sources => origins::ORIGINS,
            Self::Shares => shares::SHARES,
            Self::Day => day::DAY,
        }
    }
}

/// Something somebody pressed a button for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deed {
    /// What it is about, so that its button can show that it is busy.
    pub about: String,
    /// What to say when it is done.
    said: Option<String>,
}

/// A line that tells how something ended, until it is dismissed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Stays the same while it is shown.
    pub id: u32,
    /// What happened.
    pub text: String,
    /// Whether it went wrong.
    pub wrong: bool,
    /// When it goes by itself. What went wrong stays.
    until: Option<i64>,
}

/// How long good news are shown.
const GOOD_NEWS: i64 = 5_000;

impl Console {
    /// A console for somebody who may do this. The first page of their menu
    /// is open.
    pub fn new(access: Access) -> Self {
        let first = access.menu().find_map(|(_, pages)| pages.first().copied());
        Self {
            page: first.unwrap_or_default(),
            settings: SettingsDesk::new(
                access.allows(Method::Put, wire::SETTINGS),
            ),
            access,
            ..Self::default()
        }
    }

    /// What is open.
    pub fn page(&self) -> Page {
        self.page
    }

    /// What time it is.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Opens a page and asks for what it shows.
    pub fn open(&mut self, page: Page) -> Vec<Request> {
        self.page = page;
        self.searching = false;
        for feed in Feed::ALL {
            if self.every(feed).is_some() {
                let timing = self.feeds.entry(feed).or_default();
                timing.due_at = timing.due_at.min(self.clock.now_ms());
            }
        }
        self.due()
    }

    /// The log is open below every page, or no longer.
    pub fn open_log(&mut self, open: bool) {
        self.log_open = open;
    }

    /// Somebody looks for something, or no longer. Returns what to ask, so
    /// that everything there is can be found.
    pub fn search(&mut self, searching: bool) -> Vec<Request> {
        self.searching = searching;
        self.due()
    }

    /// Time goes on. Returns what to ask now.
    pub fn tick(&mut self, clock: Clock) -> Vec<Request> {
        self.clock = clock;
        let now = clock.now_ms();
        self.notices
            .retain(|one| one.until.is_none_or(|until| until > now));
        self.due()
    }

    /// How often to ask, in milliseconds, while the page is open. Nobody is
    /// asked for what the account may not see.
    fn every(&self, feed: Feed) -> Option<i64> {
        if !self.access.reads(feed.route()) {
            return None;
        }
        let (page, log) = (self.page, self.log_open);
        let watched = matches!(page, Page::Overview | Page::Activity);
        Some(match feed {
            Feed::Health => 10_000,
            Feed::Machine if page == Page::Overview => 2_000,
            Feed::Machine => return None,
            Feed::Activity if watched || page == Page::Playback => 3_000,
            // The menu says how many are watching.
            Feed::Activity => 15_000,
            Feed::Devices if page == Page::Playback => 60_000,
            Feed::Devices => return None,
            Feed::Settings => 10_000,
            Feed::Log if log || page == Page::Log => 1_500,
            // The line at the bottom shows the latest.
            Feed::Log => 5_000,
            Feed::Backups if page == Page::Backups => 3_000,
            Feed::Backups => return None,
            Feed::People if page == Page::People => 10_000,
            // A source can be kept to some of them.
            Feed::People if self.searching || page == Page::Sources => 60_000,
            Feed::People => return None,
            Feed::Libraries if page == Page::Libraries => {
                if self.is_scanning() { 2_000 } else { 10_000 }
            }
            // The strip at the bottom says what is being scanned.
            Feed::Libraries => {
                if self.is_scanning() {
                    5_000
                } else {
                    30_000
                }
            }
            Feed::Connections if page == Page::Connections => 5_000,
            Feed::Connections if self.searching => 60_000,
            Feed::Connections => return None,
            Feed::Sources if page == Page::Sources => {
                let mut all = self.sources.all.iter().flatten();
                let is_busy = all.any(|one| one.is_looked_through());
                if is_busy { 2_000 } else { 5_000 }
            }
            // The menu says how many of their titles need somebody.
            Feed::Sources => 60_000,
            Feed::Shares if page == Page::Sources => 5_000,
            Feed::Shares => return None,
            Feed::Day if page == Page::Overview => 60_000,
            Feed::Day => return None,
            Feed::Jobs if page == Page::Jobs => 2_000,
            // The menu says whether something failed.
            Feed::Jobs => 30_000,
        })
    }

    fn is_scanning(&self) -> bool {
        self.scanned().next().is_some()
    }

    /// Libraries that are being scanned.
    pub fn scanned(&self) -> impl Iterator<Item = &Library> {
        let all = self.libraries.iter().flat_map(|known| &known.all);
        all.filter(|one| one.scan.is_some())
    }

    /// Show a retry action if the first library directory failed to load.
    pub fn waiting_for_libraries(&self) -> bool {
        self.libraries.is_none()
            && self.feeds.get(&Feed::Libraries).is_none_or(|timing| {
                timing.failed == 0 || timing.asked_at.is_some()
            })
    }

    /// Only enabled video libraries support playback marker analysis.
    pub(crate) fn marker_libraries(&self) -> impl Iterator<Item = &Library> {
        self.libraries
            .iter()
            .flat_map(|all| &all.all)
            .filter(|lib| {
                lib.on
                    && matches!(
                        lib.kind,
                        libraries::Kind::Films | libraries::Kind::Series
                    )
            })
    }

    /// Check the same selection before displaying, polling or editing it.
    pub(crate) fn has_marker_library(&self) -> bool {
        let editor = &self.review.markers;
        self.page == Page::PlaybackMarkers
            && !editor.suspended()
            && !self.is_denied(Page::PlaybackMarkers)
            && editor.library().is_some_and(|id| {
                self.marker_libraries().any(|lib| lib.id == id)
            })
    }

    fn due(&mut self) -> Vec<Request> {
        let now = self.clock.now_ms();
        let mut requests = Vec::new();
        for feed in Feed::ALL {
            let Some(every) = self.every(feed) else {
                continue;
            };
            if feed == Feed::Log && !self.log.is_followed() {
                continue;
            }
            let timing = self.feeds.entry(feed).or_default();
            let waits = timing.asked_at.is_some_and(|at| now - at < PATIENCE);
            if waits || timing.denied || now < timing.due_at {
                continue;
            }
            timing.asked_at = Some(now);
            // Whoever does not answer is asked less and less often.
            let pause = every << timing.failed.min(3);
            timing.due_at = now + pause.min(30_000.max(every));
            let path = match feed {
                Feed::Machine => {
                    let after = self.machine.after();
                    format!("{}?after={after}", feed.route())
                }
                Feed::Log => self.log.news().address(),
                _ => feed.route().to_owned(),
            };
            requests.push(get(feed.ask(), path));
        }
        if self.has_marker_library()
            && self.access.reads(playback_markers::STATUS)
        {
            requests.extend(self.review.markers.poll(now));
        }
        if self.page == Page::Sources {
            requests.extend(self.sources.news(self.clock));
            requests.extend(self.sharing.news(self.clock));
        }
        requests
    }

    /// Takes an answer. Returns what to ask because of it.
    pub fn answer(&mut self, ask: Ask, answer: Answer) -> Vec<Request> {
        let trouble = match &ask {
            Ask::Health => put(&mut self.health, answer),
            Ask::Activity => put(&mut self.activity, answer),
            Ask::Backups => put(&mut self.backups, answer),
            Ask::People => put(&mut self.people, answer),
            Ask::Libraries => {
                let trouble = put(&mut self.libraries, answer);
                let mut requests = Vec::new();
                if let Some(all) = &self.libraries {
                    self.review.hear_libraries(all);
                    self.sharing.hear_libraries(all);
                    requests = self.sources.hear_libraries(all);
                }
                self.heard(Feed::Libraries, trouble);
                if self.review.markers.library().is_some()
                    && !self.review.markers.suspended()
                    && !self.has_marker_library()
                {
                    self.review.markers.suspend();
                }
                return requests;
            }
            Ask::Connections => put(&mut self.connections, answer),
            Ask::Day => put(&mut self.day, answer),
            // Whoever draws the form hears of it, not the console.
            Ask::Form(_)
            | Ask::Folders(_)
            | Ask::MusicFolders(_)
            | Ask::Connection(_)
            | Ask::Broadcast(_)
            | Ask::Trial(_) => None,
            Ask::Jobs => put(&mut self.jobs, answer),
            Ask::Devices => put(&mut self.devices, answer),
            Ask::Sources => match read(answer) {
                Ok(all) => {
                    self.heard(Feed::Sources, None);
                    return self.sources.hear_all(all);
                }
                Err(trouble) => {
                    let why = trouble.status.map(|_| trouble.message.clone());
                    self.sources.trouble = why;
                    Some(trouble)
                }
            },
            Ask::Shares => match read(answer) {
                Ok(all) => {
                    self.heard(Feed::Shares, None);
                    return self.sharing.hear_all(all);
                }
                Err(trouble) => {
                    self.sharing.failed(&trouble);
                    Some(trouble)
                }
            },
            Ask::Share(number, sharing::About::Use(id)) => {
                if let Ok(used) = read(answer) {
                    self.sharing.hear_use(*number, *id, used);
                }
                return Vec::new();
            }
            Ask::Share(_, sharing::About::Choices) => {
                self.sharing.hear_choices(read(answer));
                return Vec::new();
            }
            Ask::Share(_, sharing::About::Collections) => {
                if let Ok(all) = read(answer) {
                    self.sharing.hear_collections(all);
                }
                return Vec::new();
            }
            // Whoever draws the form hears of these.
            Ask::Share(..) => return Vec::new(),
            Ask::Source(_, sources::About::Viewers(id)) => {
                let heard = self.sources.hear_viewers(*id, answer);
                return heard.unwrap_or_else(|trouble| {
                    self.say(format!("{}.", trouble.message), true);
                    Vec::new()
                });
            }
            Ask::Source(number, about) => {
                let heard = self.sources.hear(*number, *about, answer);
                if let Some(told) = heard.told {
                    self.say(told.text, told.wrong);
                }
                return heard.asks;
            }
            Ask::Review(number, about) => {
                let heard = match about {
                    About::Progress => {
                        return self
                            .review
                            .progress_answer(*number, read(answer));
                    }
                    About::MarkerStatus => {
                        self.review.markers.hear_status(
                            *number,
                            read(answer),
                            self.clock.now_ms(),
                        );
                        return Vec::new();
                    }
                    About::MarkerCoverage => {
                        return self.review.markers.hear_coverage(
                            *number,
                            read(answer),
                            self.clock.now_ms(),
                        );
                    }
                    About::MarkerLibrary => {
                        return self
                            .review
                            .markers
                            .hear_library(*number, read(answer));
                    }
                    About::MarkerFile => {
                        self.review.markers.hear_file(*number, read(answer));
                        return Vec::new();
                    }
                    About::MarkerEdge => {
                        self.review.markers.hear_edge(*number, answer);
                        return Vec::new();
                    }
                    About::MusicReference => {
                        self.review.albums.probe_answer(*number, read(answer));
                        return Vec::new();
                    }
                    About::Albums => {
                        self.review.album_answer(*number, read(answer));
                        return Vec::new();
                    }
                    About::Local => {
                        self.review.local.hear(*number, read(answer));
                        return Vec::new();
                    }
                    About::List { .. } | About::Counts => {
                        read(answer).map(Heard::List)
                    }
                    About::Case => read(answer).map(Heard::Case),
                    About::Unclear { .. } => read(answer).map(Heard::Offers),
                    About::Compare => read(answer).map(Heard::Compared),
                    About::Chosen(ids) => {
                        // The menu says how many are left.
                        self.ask_again(Feed::Sources);
                        Ok(Heard::Decided(match done(answer) {
                            Ok(()) => Decided {
                                done: ids.clone(),
                                refused: Vec::new(),
                            },
                            Err(trouble) => {
                                refused(ids.clone(), &trouble.message)
                            }
                        }))
                    }
                    About::Search(_) => read(answer).map(Heard::Titles),
                    About::Effect(_) => read(answer).map(Heard::Effect),
                    About::Decision => read(answer).map(Heard::Decided),
                };
                let about = about.clone();
                let (mut requests, told) =
                    self.review.hear(*number, about, heard);
                if let Some(told) = told {
                    self.say(told.text, told.wrong);
                }
                // Somebody who has only those to look at sees them at once.
                if self.review.has_nothing() && self.sources.unclear() > 0 {
                    requests.extend(self.review.look_at(None, None));
                }
                return requests;
            }
            Ask::Changes(number) => {
                self.changes.turn(*number, read(answer));
                None
            }
            Ask::Viewing(number) => {
                self.viewing.turn(*number, read::<History>(answer));
                None
            }
            Ask::Statistics => {
                self.viewing.add_up(read::<Statistics>(answer));
                None
            }
            Ask::Coverage(device) => {
                match read(answer) {
                    Ok(coverage) => {
                        self.coverage = Some((device.clone(), coverage));
                    }
                    Err(trouble) => {
                        self.say(format!("{}.", trouble.message), true)
                    }
                }
                None
            }
            Ask::Machine => read::<Measurements>(answer)
                .map(|news| self.machine.show(news))
                .err(),
            Ask::Settings => match read::<SettingsView>(answer) {
                Ok(view) => {
                    let known =
                        self.settings.view().map(|known| known.revision);
                    let changed = known.is_some_and(|one| one != view.revision);
                    self.settings.show(view);
                    if changed {
                        self.heard(Feed::Settings, None);
                        return self.look_again();
                    }
                    None
                }
                Err(trouble) => Some(trouble),
            },
            Ask::LogNews => {
                read::<LogPage>(answer).map(|page| self.log.add(page)).err()
            }
            Ask::LogPage(number) => {
                let page = read::<LogPage>(answer);
                return self.log.turn(*number, page);
            }
            Ask::History(key) => {
                if let Ok(entries) = read(answer) {
                    self.history = Some((key.clone(), entries));
                }
                None
            }
            Ask::Apply => return self.applied(answer),
            Ask::Deed(number) => {
                self.ended(*number, answer);
                // Whatever it changed should be seen at once.
                return self.open(self.page);
            }
        };
        if let Some(feed) = Feed::of(&ask) {
            self.heard(feed, trouble);
        }
        Vec::new()
    }

    fn heard(&mut self, feed: Feed, trouble: Option<Trouble>) {
        let now = self.clock.now_ms();
        let timing = self.feeds.entry(feed).or_default();
        timing.asked_at = None;
        let Some(trouble) = trouble else {
            timing.failed = 0;
            self.lost_at = None;
            return;
        };
        timing.denied = trouble.is_denied();
        timing.failed += 1;
        if trouble.status.is_none() && timing.failed >= TELL_AFTER {
            self.lost_at.get_or_insert(now);
        }
    }

    /// Since when the server has not answered, to say it above everything
    /// else. What was known stays visible.
    pub fn lost_since(&self) -> Option<i64> {
        self.lost_at
    }

    /// Whether this account may not see what a page is about. Its rights may
    /// have changed since the console was opened.
    pub fn is_denied(&self, page: Page) -> bool {
        let feed = match page {
            Page::Overview => Feed::Health,
            Page::Activity => Feed::Activity,
            Page::Log => Feed::Log,
            Page::Backups => Feed::Backups,
            Page::Jobs => Feed::Jobs,
            Page::People => Feed::People,
            Page::Libraries | Page::PlaybackMarkers => Feed::Libraries,
            Page::Connections => Feed::Connections,
            Page::Sources => Feed::Sources,
            _ => Feed::Settings,
        };
        let denied = self.feeds.get(&feed).is_some_and(|timing| timing.denied);
        denied || !self.access.opens(page)
    }

    /// Looks at one setting, with what was changed about it earlier.
    pub fn look_at_setting(&mut self, key: &str) -> Vec<Request> {
        // Typing looks at it again and again.
        if self.looked_at.as_deref() == Some(key) {
            return Vec::new();
        }
        self.looked_at = Some(key.to_owned());
        self.history = None;
        let path = format!("{}?key={}", wire::HISTORY, crate::escape(key));
        vec![get(Ask::History(key.to_owned()), path)]
    }

    /// Something changed, so there is more to tell about the setting that is
    /// looked at.
    fn look_again(&mut self) -> Vec<Request> {
        let looked_at = self.looked_at.take();
        looked_at.map_or_else(Vec::new, |key| self.look_at_setting(&key))
    }

    /// Asks what the viewings of the last days add up to.
    pub fn add_up(&mut self, days: u32) -> Vec<Request> {
        self.viewing.days = days;
        self.viewing.trouble = None;
        let ahead = self.clock.ahead_minutes();
        let path = format!("{}?days={days}&ahead={ahead}", viewing::STATISTICS);
        vec![get(Ask::Statistics, path)]
    }

    /// Asks how the library would play on a device.
    pub fn look_at_device(&mut self, device: &str) -> Vec<Request> {
        self.coverage = None;
        let path = playback_routes::COVERAGE.replace("{device}", device);
        vec![get(Ask::Coverage(device.to_owned()), path)]
    }

    /// Sends every change that was not applied yet.
    pub fn apply(&mut self) -> Vec<Request> {
        let Some(changes) = self.settings.apply() else {
            return Vec::new();
        };
        vec![Request {
            ask: Ask::Apply,
            method: Method::Put,
            path: wire::SETTINGS.to_owned(),
            body: serde_json::to_string(&changes).ok(),
        }]
    }

    /// Takes back changes of settings that were made together.
    pub fn undo(&mut self, id: u64) -> Vec<Request> {
        vec![Request {
            ask: Ask::Apply,
            method: Method::Post,
            path: wire::UNDO.replace("{id}", &id.to_string()),
            body: None,
        }]
    }

    fn applied(&mut self, answer: Answer) -> Vec<Request> {
        match read::<SettingsView>(answer) {
            Ok(view) => {
                self.settings.applied(view);
                self.say("Applied".into(), false);
                return self.look_again();
            }
            Err(trouble) => {
                // A refusal says which of the changes cannot be made.
                let refused = refusals(&trouble.body);
                let named = !refused.is_empty();
                self.settings.refused(refused);
                if !named {
                    self.say(format!("{}.", trouble.message), true);
                }
                // Somebody else may have changed them in the meantime.
                self.ask_again(Feed::Settings);
            }
        }
        Vec::new()
    }

    fn ask_again(&mut self, feed: Feed) {
        self.feeds.entry(feed).or_default().due_at = 0;
    }

    /// Does something that a button stands for. `about` names it, so that
    /// the button can show that it is busy, and `said` is what to say when it
    /// is done.
    pub fn act(
        &mut self,
        about: impl Into<String>,
        method: Method,
        path: String,
        body: Option<&impl Serialize>,
        said: Option<&str>,
    ) -> Vec<Request> {
        let about = about.into();
        if self.is_busy(&about) {
            return Vec::new();
        }
        self.next_deed += 1;
        let said = said.map(str::to_owned);
        self.deeds.insert(self.next_deed, Deed { about, said });
        let body = body.and_then(|body| serde_json::to_string(body).ok());
        vec![Request {
            ask: Ask::Deed(self.next_deed),
            method,
            path,
            body,
        }]
    }

    /// Whether something that a button stands for is still being done.
    pub fn is_busy(&self, about: &str) -> bool {
        self.deeds.values().any(|deed| deed.about == about)
    }

    fn ended(&mut self, number: u32, answer: Answer) {
        let deed = self.deeds.remove(&number);
        // A program that could not be told leaves something to do by hand.
        let parted = read::<Parted>(answer.clone()).ok();
        if let Some(left) = parted.and_then(|parted| parted.left) {
            return self.say(format!("{left}."), true);
        }
        match (done(answer), deed.and_then(|deed| deed.said)) {
            (Ok(()), Some(said)) => self.say(said, false),
            (Ok(()), None) => {}
            (Err(trouble), _) => {
                self.say(format!("{}.", trouble.message), true)
            }
        }
    }

    /// Tells how something ended that the app around the console did.
    pub fn tell(&mut self, text: String, wrong: bool) {
        self.say(text, wrong);
    }

    /// Lines that tell how something ended, the latest last.
    pub fn notices(&self) -> &[Notice] {
        &self.notices
    }

    /// One failed action at a time, in order of arrival.
    pub fn alert(&self) -> Option<&Notice> {
        self.notices.iter().find(|one| one.wrong)
    }

    /// Confirmations float over the work and expire on the console clock.
    pub fn toasts(&self) -> impl Iterator<Item = &Notice> {
        self.notices.iter().filter(|one| !one.wrong).rev().take(3)
    }

    /// Takes a line away.
    pub fn dismiss(&mut self, id: u32) {
        self.notices.retain(|notice| notice.id != id);
    }

    fn say(&mut self, text: String, wrong: bool) {
        // Saying the same thing twice does not make it clearer.
        self.notices
            .retain(|notice| notice.wrong != wrong || notice.text != text);
        self.next_deed += 1;
        let until = (!wrong).then(|| self.clock.now_ms() + GOOD_NEWS);
        let id = self.next_deed;
        self.notices.push(Notice {
            id,
            text,
            wrong,
            until,
        });
    }
}

fn get(ask: Ask, path: String) -> Request {
    Request {
        ask,
        method: Method::Get,
        path,
        body: None,
    }
}

fn put<T: serde::de::DeserializeOwned>(
    place: &mut Option<T>,
    answer: Answer,
) -> Option<Trouble> {
    match read(answer) {
        Ok(news) => {
            *place = Some(news);
            None
        }
        Err(trouble) => Some(trouble),
    }
}

fn refusals(body: &str) -> Vec<ferrex_settings::change::Refusal> {
    #[derive(serde::Deserialize)]
    struct Unchanged {
        data: wire::CheckAnswer,
    }
    serde_json::from_str::<Unchanged>(body)
        .map(|unchanged| unchanged.data.refused)
        .unwrap_or_default()
}

/// What was watched, as somebody looks at it.
#[derive(Debug, Default)]
pub struct ViewingDesk {
    person: Option<String>,
    title: String,
    viewings: Vec<Viewing>,
    more: bool,
    number: u64,
    waiting: bool,
    days: u32,
    trouble: Option<String>,
    statistics: Option<Statistics>,
}

impl ViewingDesk {
    /// The viewings that fit, the latest first.
    pub fn viewings(&self) -> &[Viewing] {
        &self.viewings
    }

    /// Whether there are older ones to ask for.
    pub fn has_more(&self) -> bool {
        self.more
    }

    /// Whether an answer is on its way.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// Whose viewings are shown, if not everybody's.
    pub fn person(&self) -> Option<&str> {
        self.person.as_deref()
    }

    /// The words that titles have to have.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// What the last days add up to.
    pub fn statistics(&self) -> Option<&Statistics> {
        self.statistics.as_ref()
    }

    /// Why the last question has no answer.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Over how many days the statistics go.
    pub fn days(&self) -> u32 {
        if self.days == 0 { 30 } else { self.days }
    }

    /// Shows the viewings of one person, or with these words in the title.
    pub fn look_for(
        &mut self,
        person: Option<String>,
        title: String,
    ) -> Vec<Request> {
        self.person = person;
        self.title = title;
        self.viewings.clear();
        self.ask()
    }

    /// Goes further back.
    pub fn go_back(&mut self) -> Vec<Request> {
        if self.waiting || !self.more {
            Vec::new()
        } else {
            self.ask()
        }
    }

    fn ask(&mut self) -> Vec<Request> {
        self.number += 1;
        self.waiting = true;
        self.trouble = None;
        let before = self.viewings.last().map(|one| one.id.clone());
        let title = Some(self.title.trim()).filter(|title| !title.is_empty());
        let parts = [
            ("before", before.as_deref()),
            ("person", self.person.as_deref()),
            ("title", title),
        ];
        let parts = parts.into_iter().filter_map(|(name, value)| {
            Some(format!("{name}={}", crate::escape(value?)))
        });
        let query = parts.collect::<Vec<_>>().join("&");
        let path = match query.as_str() {
            "" => viewing::HISTORY.to_owned(),
            query => format!("{}?{query}", viewing::HISTORY),
        };
        vec![get(Ask::Viewing(self.number), path)]
    }

    fn turn(&mut self, number: u64, history: Result<History, Trouble>) {
        // Somebody already looks for something else.
        if number != self.number {
            return;
        }
        self.waiting = false;
        match history {
            Ok(history) => {
                self.more = history.more;
                self.viewings.extend(history.viewings);
            }
            Err(trouble) => self.trouble = Some(trouble.message),
        }
    }

    fn add_up(&mut self, statistics: Result<Statistics, Trouble>) {
        match statistics {
            // Somebody already wants to know it for another time.
            Ok(all) if all.days != self.days() => {}
            Ok(all) => self.statistics = Some(all),
            Err(trouble) => self.trouble = Some(trouble.message),
        }
    }
}

/// The log as somebody looks at it.
#[derive(Debug, Default)]
pub struct LogDesk {
    question: Question,
    /// Tells answers to an earlier question from those to this one.
    number: u64,
    lines: Vec<Line>,
    last: Option<u64>,
    more: bool,
    parts: Vec<String>,
    waiting: bool,
    paused: bool,
}

/// More lines would only be slow to draw.
const LINES_KEPT: usize = 5_000;

impl LogDesk {
    /// The lines that fit, the latest last.
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// The latest line of all that matter.
    pub fn latest(&self) -> Option<&Line> {
        self.lines.last()
    }

    /// What is being looked for.
    pub fn question(&self) -> &Question {
        &self.question
    }

    /// The parts of the server that wrote something.
    pub fn parts(&self) -> &[String] {
        &self.parts
    }

    /// Whether there are older lines to ask for.
    pub fn has_more(&self) -> bool {
        self.more
    }

    /// Whether an answer is on its way.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// Whether new lines appear as they come.
    pub fn is_followed(&self) -> bool {
        !self.paused
    }

    /// Shows new lines as they come, or stops doing so while somebody reads.
    pub fn follow(&mut self, follow: bool) {
        self.paused = !follow;
    }

    fn news(&self) -> Question {
        Question {
            after: self.last,
            ..self.question.clone()
        }
    }

    /// Looks for something else.
    pub fn look_for(
        &mut self,
        level: Level,
        part: Option<String>,
        find: String,
    ) -> Vec<Request> {
        let question = Question {
            level,
            part,
            find,
            ..Question::default()
        };
        if question == self.question {
            return Vec::new();
        }
        self.question = question;
        self.lines.clear();
        self.last = None;
        self.more = false;
        self.ask(None)
    }

    /// Goes further back.
    pub fn go_back(&mut self) -> Vec<Request> {
        match self.lines.first() {
            Some(first) if self.more && !self.waiting => {
                let before = Some(first.id);
                self.ask(before)
            }
            _ => Vec::new(),
        }
    }

    fn ask(&mut self, before: Option<u64>) -> Vec<Request> {
        self.number += 1;
        self.waiting = true;
        let question = Question {
            before,
            ..self.question.clone()
        };
        vec![get(Ask::LogPage(self.number), question.address())]
    }

    fn turn(
        &mut self,
        number: u64,
        page: Result<LogPage, Trouble>,
    ) -> Vec<Request> {
        // Somebody already looks for something else.
        if number == self.number {
            self.waiting = false;
            if let Ok(page) = page {
                self.more = page.more;
                self.parts = page.parts;
                self.last = Some(self.last.unwrap_or(page.last));
                self.lines.splice(0..0, page.lines);
            }
        }
        Vec::new()
    }

    fn add(&mut self, page: LogPage) {
        // Somebody just asked something else, whose answer is on its way.
        if self.waiting && self.last.is_none() {
            return;
        }
        let known = self.lines.last().map_or(0, |line| line.id);
        let wanted = |line: &Line| line.id > known && self.question.wants(line);
        let news: Vec<_> = page.lines.into_iter().filter(wanted).collect();
        if self.last.is_none() {
            self.more = page.more;
        }
        self.parts = page.parts;
        self.last = Some(page.last);
        self.lines.extend(news);
        let extra = self.lines.len().saturating_sub(LINES_KEPT);
        if extra > 0 {
            self.lines.drain(..extra);
            self.more = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: i64) -> Clock {
        Clock::new(1_000_000 + seconds * 1_000, 0)
    }

    fn asks(requests: &[Request]) -> Vec<Ask> {
        requests.iter().map(|request| request.ask.clone()).collect()
    }

    fn ok(data: &str) -> Answer {
        Ok((200, format!(r#"{{"status":"success","data":{data}}}"#)))
    }

    const WELL: &str =
        r#"{"version":"1","started_at":"2026-01-01T00:00:00Z","needs":[]}"#;

    #[test]
    fn only_what_the_page_shows_is_asked_for() {
        let mut console = Console::new(Access::all());
        let first = asks(&console.tick(at(0)));
        assert!(first.contains(&Ask::Machine), "the overview has it");
        assert!(!first.contains(&Ask::Backups));
        assert_eq!(console.tick(at(1)), [], "nobody has answered yet");
        let backups = asks(&console.open(Page::Backups));
        assert_eq!(backups, [Ask::Backups]);
    }

    #[test]
    fn a_server_that_is_gone_is_missed_after_the_second_time() {
        let mut console = Console::new(Access::all());
        console.tick(at(0));
        console.answer(Ask::Health, ok(WELL));
        for (seconds, lost) in [(10, false), (30, true)] {
            assert!(asks(&console.tick(at(seconds))).contains(&Ask::Health));
            console.answer(Ask::Health, Err(Trouble::unreachable()));
            assert_eq!(console.lost_since().is_some(), lost, "{seconds}");
        }
        assert!(console.health.is_some(), "what was known stays");
        console.tick(at(70));
        console.answer(Ask::Health, ok(WELL));
        assert_eq!(console.lost_since(), None);
    }

    #[test]
    fn what_an_account_may_not_see_is_not_asked_for_again() {
        let mut console = Console::new(Access::all());
        console.tick(at(0));
        console.answer(Ask::Health, Ok((403, String::new())));
        assert!(console.is_denied(Page::Overview));
        assert!(!asks(&console.tick(at(60))).contains(&Ask::Health));
    }

    #[test]
    fn failures_wait_in_order_while_confirmations_expire() {
        let mut console = Console::new(Access::all());
        console.tick(at(0));
        console.tell("One".into(), true);
        console.tell("Two".into(), true);
        for n in 0..6 {
            console.tell(format!("Saved {n}"), false);
        }
        console.tell("Saved 5".into(), false);
        assert_eq!(console.toasts().count(), 3);
        assert_eq!(console.toasts().next().unwrap().text, "Saved 5");
        let first = console.alert().unwrap();
        assert_eq!(first.text, "One");
        let id = first.id;
        console.tick(at(3_600));
        assert_eq!(console.toasts().count(), 0);
        assert_eq!(console.alert().unwrap().id, id);
        console.dismiss(id);
        assert_eq!(console.alert().unwrap().text, "Two");
        console.dismiss(id);
        assert_eq!(console.alert().unwrap().text, "Two");
    }

    #[test]
    fn a_button_is_busy_until_the_answer_comes() {
        let mut console = Console::new(Access::all());
        console.tick(at(0));
        let act = |console: &mut Console| {
            let path = "/somewhere".to_owned();
            let nothing: Option<&()> = None;
            console.act("scan", Method::Post, path, nothing, Some("Done"))
        };
        let request = act(&mut console).remove(0);
        assert!(console.is_busy("scan"));
        assert_eq!(act(&mut console), [], "once is enough");
        let refused = r#"{"error":{"message":"It runs already"}}"#;
        console.answer(request.ask, Ok((409, refused.into())));
        assert!(!console.is_busy("scan"));
        let [notice] = console.notices() else {
            panic!()
        };
        assert_eq!(
            (notice.text.as_str(), notice.wrong),
            ("It runs already.", true)
        );
        console.tick(at(3_600));
        assert_eq!(console.notices().len(), 1, "what went wrong stays");
    }

    fn page(ids: std::ops::Range<u64>, more: bool) -> String {
        let lines = ids.clone().map(|id| Line {
            id,
            at: "2026-01-01T00:00:00Z".into(),
            level: Level::Info,
            part: "scan".into(),
            text: format!("line {id}"),
            about: Vec::new(),
        });
        let page = LogPage {
            lines: lines.collect(),
            last: ids.end - 1,
            more,
            parts: vec!["scan".into()],
        };
        serde_json::to_string(&page).unwrap()
    }

    #[test]
    fn only_the_latest_question_about_viewings_counts() {
        let mut console = Console::new(Access::all());
        console.tick(at(0));
        let viewing = |id: &str| {
            let text = r#"{"id":"ID","person":"Anna","device":null,
                "platform":null,"title":"Arrival","episode":null,
                "started_at":"","ended_at":"","seconds":60.0,"done":null,
                "plays":"Original","converted":false,"why":null}"#;
            text.replace("ID", id)
        };
        let page = |ids: &[&str], more: bool| {
            let all: Vec<_> = ids.iter().map(|id| viewing(id)).collect();
            format!(r#"{{"viewings":[{}],"more":{more}}}"#, all.join(","))
        };
        let look = |console: &mut Console, person: Option<&str>| {
            let person = person.map(str::to_owned);
            console
                .viewing
                .look_for(person, "Dark & light".into())
                .remove(0)
        };
        let everybody = look(&mut console, None);
        let anna = look(&mut console, Some("Anna"));
        assert!(anna.path.ends_with("person=Anna&title=Dark%20%26%20light"));
        console.answer(anna.ask, ok(&page(&["b", "a"], true)));
        console.answer(everybody.ask, ok(&page(&["z"], false)));
        assert_eq!(console.viewing.viewings().len(), 2, "the older is late");
        let older = console.viewing.go_back().remove(0);
        assert!(older.path.contains("before=a&"), "{}", older.path);
        console.answer(older.ask, Ok((500, String::new())));
        assert!(console.viewing.trouble().is_some());
        assert_eq!(console.viewing.viewings().len(), 2, "what is known stays");

        console.add_up(365);
        let month = Statistics {
            days: 30,
            ..Statistics::default()
        };
        let month = serde_json::to_string(&month).unwrap();
        console.answer(Ask::Statistics, ok(&month));
        assert!(console.viewing.statistics().is_none(), "a year was asked");
    }

    #[test]
    fn the_log_is_followed_and_read_backwards() {
        let mut console = Console::new(Access::all());
        console.tick(at(0));
        console.answer(Ask::LogNews, ok(&page(10..13, true)));
        console.answer(Ask::LogNews, ok(&page(13..15, false)));
        assert!(console.log.has_more(), "the first answer knew");
        let back = console.log.go_back().remove(0);
        assert!(back.path.contains("before=10"), "{}", back.path);
        assert_eq!(console.log.go_back(), [], "one page at a time");
        console.answer(back.ask, ok(&page(1..10, false)));
        let ids: Vec<_> = console.log.lines().iter().map(|l| l.id).collect();
        assert_eq!(ids, (1..15).collect::<Vec<_>>());

        let find = |console: &mut Console, find: &str| {
            console
                .log
                .look_for(Level::Info, None, find.into())
                .remove(0)
        };
        let early = find(&mut console, "li");
        let late = find(&mut console, "line 3");
        console.answer(early.ask, ok(&page(1..9, false)));
        assert!(console.log.lines().is_empty(), "nobody wants it any more");
        console.answer(late.ask, ok(&page(3..4, false)));
        assert_eq!(console.log.lines().len(), 1);
    }
}
