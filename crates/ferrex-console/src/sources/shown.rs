//! What a console says about sources, and about what they offer.

use crate::{
    Facts, Mood, capital,
    clock::{Clock, count, lasting, many},
    origins::{
        Account, Kind, Numbers, Often, Origin, Overview, Person, Preview,
        Refresh, Titles, Trouble, Waits, Watched,
    },
};
use chrono::TimeDelta;
use ferrex_model::playback::names;

/// The words above digits that somebody compares with a friend.
pub const COMPARE: &str = "Compare these digits with them";
/// What comes of it once both are the same.
pub const AGREES: &str = "Their titles come within a few minutes after that.";
/// What to say about one that somebody has switched off, as long as nothing
/// waits for it.
pub const OFF: (&str, &str) = (
    "It is switched off",
    "Nothing plays from it, and Ferrex does not look through it, until you \
     switch it on.",
);
/// What to say while nothing has come in.
pub const NOTHING_CAME: &str = "Nothing has come in from here yet.";

/// The server's word for a friend who has not agreed yet.
const WAITS: &str = "source-waiting";
/// Its word for a login that no longer works.
const SIGN_IN: &str = "source-sign-in";
/// So many streams have a place of their own in a row.
const PLACES: usize = 6;
/// In milliseconds.
const HALF_A_DAY: i64 = 43_200_000;
const TWO_DAYS: i64 = 4 * HALF_A_DAY;

/// What a line of the list says about a source, or about a share.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// How it is.
    pub words: String,
    /// Whether that is as it should be.
    pub mood: Mood,
    /// A number, and what it counts.
    pub aside: Option<(String, &'static str)>,
    /// How much of something is done, between 0 and 1.
    pub done: Option<f64>,
}

impl Row {
    pub(crate) fn new(words: impl Into<String>, mood: Mood) -> Self {
        Self {
            words: words.into(),
            mood,
            aside: None,
            done: None,
        }
    }
}

/// A step of something that two people do together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// What somebody does.
    pub title: String,
    /// How, if that is not clear.
    pub note: &'static str,
    /// Whether it is done.
    pub reached: Reached,
}

/// How far somebody is with a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reached {
    /// It is done.
    Done,
    /// It is the one to do now.
    Next,
    /// It comes after that.
    Later,
}

impl Step {
    pub(crate) fn new(
        title: impl Into<String>,
        note: &'static str,
        reached: Reached,
    ) -> Self {
        Self {
            title: title.into(),
            note,
            reached,
        }
    }
}

/// The digits that two people compare, one by one.
pub fn digits(code: &str) -> Vec<char> {
    code.chars().filter(|one| !one.is_whitespace()).collect()
}

/// The number is never negative, but the server's database has no such type.
pub(crate) fn number(count: impl Into<i64>) -> u64 {
    count.into().unsigned_abs()
}

/// `12,340 films`.
pub(crate) fn films(some: i64) -> String {
    many(number(some), "film", "films")
}

/// `1,120 series`.
pub(crate) fn series(some: i64) -> String {
    many(number(some), "series", "series")
}

/// `691 titles`.
pub(crate) fn titles(some: i64) -> String {
    many(number(some), "title", "titles")
}

/// So many of a kind.
pub(crate) fn kind(some: i64, is_series: bool) -> String {
    if is_series { series(some) } else { films(some) }
}

/// `New releases, 4K films and Drama`.
pub(crate) fn join(all: &[String], last: &str) -> String {
    match all {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., end] => format!("{} {last} {end}", first.join(", ")),
    }
}

/// The same without all of them, if that would be too long to read.
pub(crate) fn join_some(all: &[String], last: &str) -> String {
    match all.len() {
        0..=4 => join(all, last),
        long => {
            let mut some = all[..3].to_vec();
            some.push(format!("{} more", long - 3));
            join(&some, last)
        }
    }
}

/// `3 times`, or how many episodes.
pub(crate) fn times(some: i64, is_series: bool) -> String {
    match is_series {
        true => many(number(some), "episode", "episodes"),
        false => many(number(some), "time", "times"),
    }
}

impl Kind {
    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Peer => "Friend\u{2019}s server",
            Self::Xtream => "Provider",
            Self::Unknown => "Source",
        }
    }

    /// Its sign in the Lucide set, which both kinds of console draw from.
    pub fn sign(self) -> &'static str {
        match self {
            Self::Peer => "users",
            Self::Xtream | Self::Unknown => "cloud",
        }
    }
}

impl Titles {
    /// Films and series that are in a library.
    pub fn taken(&self) -> i64 {
        self.films_taken + self.series_taken
    }

    /// Those that wait for somebody to say which titles they are.
    pub fn unclear(&self) -> i64 {
        self.films_unclear + self.series_unclear
    }

    /// Those of one kind: all of them, how many are in a library, and how
    /// many wait for somebody.
    pub fn of(&self, series: bool) -> (i64, i64, i64) {
        match series {
            true => (self.series, self.series_taken, self.series_unclear),
            false => (self.films, self.films_taken, self.films_unclear),
        }
    }

    /// The same as the numbers of its catalogue, as far as this knows them.
    pub(super) fn numbers(&self, series: bool) -> Numbers {
        let (all, taken, unclear) = self.of(series);
        Numbers {
            all,
            taken,
            unclear,
            ..Numbers::default()
        }
    }
}

impl Trouble {
    /// What the line in the list says about it.
    fn short(&self) -> &'static str {
        match self.code.as_str() {
            SIGN_IN => "Refuses its password",
            "source-ended" => "Access has ended",
            "source-offline" => "Does not answer",
            "source-busy" => "Every stream is in use",
            "source-slow-down" => "Asks for a break",
            _ => "Does not work",
        }
    }

    /// What is missing since then, for the line below its name.
    fn lacks(&self) -> &'static str {
        match self.code.as_str() {
            SIGN_IN | "source-ended" => "no access",
            "source-offline" => "no answer",
            _ => "in trouble",
        }
    }

    /// The words above what to do about it.
    pub fn title(&self) -> &'static str {
        match self.code.as_str() {
            SIGN_IN => "It refuses the user name and the password",
            "source-ended" => "The access to it has ended",
            "source-offline" => "It does not answer",
            "source-busy" => "Every stream that it allows is in use",
            "source-slow-down" => "It asks for fewer requests",
            _ => "Something is wrong with it",
        }
    }

    /// What to do about it, with a source of this kind.
    pub fn advice(&self, kind: Kind) -> String {
        match self.code.as_str() {
            SIGN_IN => "Your provider may have changed them, or the access \
                        has ended. Enter them again."
                .into(),
            "source-ended" if kind == Kind::Peer => {
                "Ask its owner for a new invitation, and add it like the \
                 first one. What you chose here stays."
                    .into()
            }
            "source-ended" => "Renew it with your provider. Nothing plays \
                               from it until then."
                .into(),
            "source-offline" => "Ferrex asks again by itself. If this lasts, \
                                 check its address."
                .into(),
            _ => self.why.clone(),
        }
    }

    /// Until when its titles wait.
    fn until(&self) -> &'static str {
        match self.code.as_str() {
            SIGN_IN => "Waits until then",
            "source-ended" => "Waits until it lets this server in",
            _ => "Waits until it answers",
        }
    }
}

impl Origin {
    /// Whether the owner of a friend's server still has to agree. Until then
    /// there is nothing in it to choose from, and nothing to switch off.
    pub fn waits(&self) -> bool {
        self.enabled && self.is_asked()
    }

    pub(super) fn is_asked(&self) -> bool {
        self.trouble.as_ref().is_some_and(|one| one.code == WAITS)
    }

    /// Whether it no longer accepts the login that this server has.
    pub fn refuses_login(&self) -> bool {
        let code = self.trouble.as_ref().map(|one| one.code.as_str());
        self.has_login() && self.enabled && code == Some(SIGN_IN)
    }

    /// What is wrong with it, while it is on. Nothing is while the owner of a
    /// friend's server has not agreed yet.
    pub fn fault(&self) -> Option<&Trouble> {
        let trouble = self.trouble.as_ref();
        trouble.filter(|_| self.enabled && !self.is_asked())
    }

    /// Whether somebody goes through its catalogue at the moment.
    pub fn is_looked_through(&self) -> bool {
        self.refresh.as_ref().is_some_and(Refresh::is_running)
    }

    /// Whether that is the first time.
    fn is_looked_through_at_first(&self) -> bool {
        let now = self.refresh.as_ref().filter(|look| look.is_running());
        let had_some = self.titles.films + self.titles.series > 0;
        now.is_some_and(|look| {
            look.listed == look.added && (look.listed > 0 || !had_some)
        })
    }

    /// The word on the button about that, and whether it begins one. There
    /// is none for a source that nobody gets into.
    pub fn looks(&self) -> Option<(&'static str, bool)> {
        match self.is_looked_through() {
            true => Some(("Stop", false)),
            false if self.waits() => Some(("Ask again now", true)),
            false if self.refuses_login() => None,
            false => self.enabled.then_some(("Look again", true)),
        }
    }

    /// What happens until titles come from a friend's server.
    pub fn steps(&self) -> [Step; 4] {
        [
            Step::new("You used their invitation", "", Reached::Done),
            Step::new("You compare the digits", "", Reached::Next),
            Step::new("They let you in", "", Reached::Later),
            Step::new(
                "You choose what comes in",
                "As with a provider: by section, or title by title",
                Reached::Later,
            ),
        ]
    }

    /// What to do with the digits that both owners see.
    pub fn compares(&self) -> [String; 2] {
        [
            format!(
                "Call the owner of {}. They see six digits as well, and let \
                 you in once both are the same.",
                self.name
            ),
            "If theirs are different, somebody else is answering in their \
             name. Then give it up, and ask for a new invitation."
                .into(),
        ]
    }

    /// How many titles wait for a decision, and what that means.
    pub fn needs(&self) -> Option<(String, &'static str)> {
        let all = self.titles;
        let some = match (all.films_unclear, all.series_unclear) {
            (0, 0) => return None,
            (some, 0) => films(some),
            (0, some) => series(some),
            _ => titles(all.unclear()),
        };
        Some(match all.unclear() {
            1 => (
                format!("{some} needs a decision"),
                "Its name fits several, or none. It stays out until you say \
                 which one it is.",
            ),
            _ => (
                format!("{some} need a decision"),
                match all.series_unclear {
                    0 => {
                        "Their names fit several films, or none. They stay \
                         out until you say which ones they are."
                    }
                    _ => {
                        "Their names fit several titles, or none. They stay \
                         out until you say which ones they are."
                    }
                },
            ),
        })
    }

    /// Whether this console knows what can be changed about it.
    pub fn can_change(&self) -> bool {
        self.kind != Kind::Unknown
    }

    /// Whether it has a login that somebody can enter here.
    pub fn has_login(&self) -> bool {
        self.kind == Kind::Xtream
    }

    /// What the list says about it.
    pub fn row(&self, clock: &Clock) -> Row {
        if self.waits() {
            return Row::new("Compare the digits", Mood::Wrong);
        }
        let mut row = self.how(clock);
        let taken = count(number(self.titles.taken()));
        row.aside = Some((taken, "titles"));
        row
    }

    fn how(&self, clock: &Clock) -> Row {
        if !self.enabled {
            return Row::new("Switched off", Mood::Quiet);
        }
        let last = self.refresh.as_ref();
        if let Some(now) = last.filter(|look| look.is_running()) {
            return Row {
                done: now.done(),
                ..Row::new("Looking through it", Mood::Busy)
            };
        }
        if let Some(fault) = self.fault() {
            return Row::new(fault.short(), Mood::Wrong);
        }
        match (self.titles.unclear(), last) {
            (1.., _) => {
                let some = count(number(self.titles.unclear()));
                Row::new(format!("{some} to decide"), Mood::Wrong)
            }
            (_, None) => Row::new("Not looked through yet", Mood::Quiet),
            (_, Some(last)) => {
                let (words, mood) = last.status(clock);
                Row::new(capital(&words), mood)
            }
        }
    }

    /// The line below its name.
    pub fn note(&self, clock: &Clock) -> (String, Mood) {
        if self.waits() {
            let words = "Its owner still has to let you in";
            return (words.into(), Mood::Quiet);
        }
        let (words, mood) = self.state(clock);
        (format!("{}, {words}", self.kind.title()), mood)
    }

    fn state(&self, clock: &Clock) -> (String, Mood) {
        if !self.enabled {
            return ("switched off".into(), Mood::Quiet);
        }
        let last = self.refresh.as_ref();
        if let Some(now) = last.filter(|look| look.is_running()) {
            let words = match self.is_looked_through_at_first() {
                true => "connected just now".into(),
                false => format!("looking through it, {}", now.so_far(clock)),
            };
            return (words, Mood::Quiet);
        }
        if let Some(fault) = self.fault() {
            let since = clock.say(&fault.since);
            return (format!("{} since {since}", fault.lacks()), Mood::Wrong);
        }
        let Some(last) = last else {
            return ("not looked through yet".into(), Mood::Quiet);
        };
        let (mut words, mood) = last.status(clock);
        if let Some(next) = self.next(clock) {
            // Where a line ends before that, all of it goes to the next one.
            words += &format!(", {}", next.replace(' ', "\u{a0}"));
        }
        (words, mood)
    }

    /// When somebody looks through it again, unless that is days ahead.
    fn next(&self, clock: &Clock) -> Option<String> {
        let at = self.next_look.as_ref()?;
        let time = clock.read(at)?;
        match time.timestamp_millis() - clock.now_ms() {
            // Everybody knows in the evening which night that is.
            0..HALF_A_DAY => Some(format!("next at {}", time.format("%H:%M"))),
            HALF_A_DAY..TWO_DAYS => {
                Some(format!("next {}", clock.say_next(at)))
            }
            _ => None,
        }
    }

    /// How many streams may run at once, if there is a limit.
    fn allows(&self) -> Option<u32> {
        let limits = [self.allowed_streams, self.stream_limit];
        limits.into_iter().flatten().min()
    }

    /// `2 streams at once`, if there is a limit.
    pub(super) fn at_once(&self) -> Option<String> {
        let most = self.allows()?;
        Some(format!(
            "{} at once",
            many(most.into(), "stream", "streams")
        ))
    }

    /// Those who watch from it now, each with what, and how many more could.
    /// Nobody sees more than a few places.
    pub fn places(&self) -> (Vec<(String, String)>, usize) {
        let watching = self.now.iter().map(|one| {
            let episode = one.episode.iter().cloned();
            let size = one.height.map(names::size);
            let what = std::iter::once(one.title.clone());
            let what: Vec<_> = what.chain(episode).chain(size).collect();
            (one.name.clone(), what.join(", "))
        });
        let mut all: Vec<_> = watching.collect();
        // Live television does not say who watches it.
        let used = all.len().max(self.streams_in_use as usize);
        all.resize(used.min(PLACES), ("In use".into(), String::new()));
        let most = self.allows().map_or(0, |most| most as usize);
        let free = most.min(PLACES).saturating_sub(used);
        (all, free)
    }

    /// `1 of 2 streams in use`.
    pub fn streams(&self) -> String {
        let used = count(self.streams_in_use.into());
        match self.allows() {
            Some(most) => {
                let most = many(most.into(), "stream", "streams");
                format!("{used} of {most} in use")
            }
            None => {
                let used = self.streams_in_use.into();
                format!("{} in use", many(used, "stream", "streams"))
            }
        }
    }

    /// `Until 14 March 2027`, as far as the source has told.
    fn access(&self, clock: &Clock) -> String {
        let Some(ends) = &self.access_ends else {
            return "Without an end".into();
        };
        let at = clock.read(ends);
        let day = at.map(|at| clock.say_day(at.date_naive()));
        let day = day.unwrap_or_else(|| ends.clone());
        match at.is_some_and(|at| at.timestamp_millis() <= clock.now_ms()) {
            true => format!("Ended on {day}"),
            false => format!("Until {day}"),
        }
    }

    /// What there is to know about the connection. `people` are all who have
    /// an account here, if somebody knows them.
    pub fn facts(&self, clock: &Clock, people: Option<usize>) -> Facts {
        let is_well = self.fault().is_none();
        let mut facts = Vec::new();
        if self.has_login() {
            let access = self.access(clock);
            let access = match is_well || self.access_ends.is_none() {
                true => access,
                false => format!("{access}, as it said last"),
            };
            facts.push(("Access", access));
            // The one of a friend's server is a link that nobody can read.
            facts.push(("Address", place(&self.address)));
        }
        if let Some(at) = self.answered_at.as_ref().filter(|_| !is_well) {
            facts.push(("Last answer", capital(&clock.say(at))));
        }
        if let Some(most) = self.stream_limit {
            let all = self.allowed_streams.filter(|all| *all > most);
            facts.push((
                "Streams",
                match all {
                    Some(all) => format!("{most} at most. It allows {all}"),
                    None => format!("{most} at most"),
                },
            ));
        }
        if self.has_login() {
            let live = if self.live {
                "Comes from here too"
            } else {
                "Not used"
            };
            facts.push(("Live TV", live.into()));
        }
        let may = match (&self.viewers, people) {
            (None, _) => "Everybody may watch".into(),
            (Some(some), Some(all)) => {
                format!("{} of {all} may watch", some.len().min(all))
            }
            (Some(some), None) => {
                let some = many(some.len() as u64, "person", "people");
                format!("{some} may watch")
            }
        };
        facts.push(("People", may));
        facts
    }

    /// The words above titles that nobody can play now, and how many of its
    /// titles those are.
    pub fn waiting(&self, waits: &Waits) -> (&'static str, String) {
        let title = match self.fault() {
            Some(fault) => fault.until(),
            None => "Waits until you switch it on",
        };
        let (some, all) = (waits.films + waits.series, self.titles.taken());
        let of = match (self.titles.films_taken, self.titles.series_taken) {
            (_, 0) => films(all),
            (0, _) => series(all),
            _ => titles(all),
        };
        let note = match all - some {
            ..=0 => format!("All of its {of}"),
            1 => format!(
                "{some} of its {of}. The other one plays from \
                          somewhere else"
            ),
            rest => format!(
                "{some} of its {of}. The other {} play from \
                             somewhere else",
                count(number(rest))
            ),
        };
        (title, note)
    }
}

/// `tv.example.org:8080`: where a source is, without what nobody reads.
fn place(address: &str) -> String {
    let address = address.trim();
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    rest.trim_end_matches('/').to_owned()
}

impl Refresh {
    /// Whether it still goes on.
    pub fn is_running(&self) -> bool {
        self.ended_at.is_none()
    }

    /// How much of it is done, between 0 and 1, as far as somebody knows.
    pub fn done(&self) -> Option<f64> {
        let all = self.expected.filter(|all| *all > 0)?;
        Some((f64::from(self.listed) / all as f64).clamp(0.0, 0.99))
    }

    /// `4,120 titles so far, about 2 minutes left`.
    pub fn so_far(&self, clock: &Clock) -> String {
        let said = format!("{} so far", titles(self.listed.into()));
        let began = clock.read(&self.began_at).map(|at| at.timestamp_millis());
        let took = began.map(|at| (clock.now_ms() - at) as f64 / 1_000.0);
        let left = took.zip(self.done()).filter(|(took, done)| {
            // Before that, it would only jump.
            *took > 5.0 && *done > 0.02
        });
        match left.map(|(took, done)| took / done - took) {
            Some(left) if left < 60.0 => {
                format!("{said}, less than a minute left")
            }
            Some(left) => {
                let left = lasting((left / 60.0).round() as u64 * 60);
                format!("{said}, about {left} left")
            }
            None => said,
        }
    }

    /// How it ended, in the middle of a line.
    fn status(&self, clock: &Clock) -> (String, Mood) {
        let at = self.ended_at.as_ref().unwrap_or(&self.began_at);
        let ago = clock.ago(at);
        if self.why.is_some() {
            return (format!("the last look failed {ago}"), Mood::Wrong);
        }
        match self.is_complete {
            true => (format!("looked through {ago}"), Mood::Quiet),
            false => (format!("the last look was stopped {ago}"), Mood::Quiet),
        }
    }

    /// Why it did not get to the end, or why titles stay that are missing
    /// from the list.
    pub fn says(&self) -> Option<String> {
        if let Some(why) = self.why.as_ref().filter(|_| !self.is_running()) {
            return Some(format!("It did not get to the end. {why}"));
        }
        let some = number(self.held_back);
        let titles = many(some, "title is", "titles are");
        (some > 0).then(|| {
            format!(
                "{titles} missing from its list and stay for now, because so \
                 many at once are more often a fault. What is still missing \
                 on the third day goes."
            )
        })
    }

    /// What there is to know about it.
    pub fn facts(&self, clock: &Clock) -> Facts {
        let mut when = capital(&clock.say(&self.began_at));
        let ended = self.ended_at.as_ref().and_then(|at| clock.read(at));
        let took = clock.read(&self.began_at).zip(ended);
        let took = took.map(|(began, ended)| (ended - began).num_seconds());
        // A server that stopped in the middle does not know when that was.
        if let Some(took) = took.filter(|took| *took > 0) {
            when += &format!(", it took {}", lasting(took.unsigned_abs()));
        }
        let mut facts = vec![("When", when)];
        let came = self.came_in.filter(|some| *some > 0 && self.added > 0);
        for (name, some) in [
            ("New", self.added),
            ("Gone", self.withdrawn),
            ("Held back", self.held_back),
            ("Unreadable", self.unreadable),
        ] {
            let mut said = titles(some.into());
            if let Some(came) = came.filter(|_| name == "New") {
                let came = count(number(came));
                said += &format!(", {came} of them came in");
            }
            if some != 0 {
                facts.push((name, said));
            }
        }
        if facts.len() == 1 && self.is_complete {
            facts.push(("New", "Nothing".into()));
        }
        facts
    }
}

impl Account {
    /// `It works. 6,210 films, 435 series, 2 streams at once, until 9 October
    /// 2027.`
    pub fn say(&self, clock: &Clock) -> String {
        let streams = self.allowed_streams.map(|some| {
            let streams = many(some.into(), "stream", "streams");
            format!("{streams} at once")
        });
        let ends = self.access_ends.as_ref().and_then(|at| clock.read(at));
        let ends = ends.map(|at| clock.say_day(at.date_naive()));
        let all = [
            self.films.map(films),
            self.series.map(series),
            streams,
            ends.map(|day| format!("until {day}")),
        ];
        let all: Vec<_> = all.into_iter().flatten().collect();
        match all.is_empty() {
            true => "It works.".into(),
            false => format!("It works. {}.", capital(&all.join(", "))),
        }
    }
}

impl Overview {
    /// `14 today`, if any have come.
    pub fn came(&self) -> String {
        match self.came_today {
            0 => String::new(),
            some => format!("{} today", count(number(some))),
        }
    }
}

impl Often {
    /// `6 times`, or `4 episodes`.
    pub fn say(&self) -> String {
        times(self.times, self.title.series)
    }
}

impl Watched {
    /// How many times in all.
    pub fn times(&self) -> i64 {
        self.days.iter().sum()
    }

    /// `38 times in 30 days`.
    pub fn often(&self) -> String {
        let days = many(self.days.len() as u64, "day", "days");
        match self.times() {
            0 => format!("Not in the last {days}"),
            some => format!("{} in {days}", times(some, false)),
        }
    }

    /// `17 titles in 30 days`, if there were any.
    pub fn several(&self) -> String {
        let days = many(self.days.len() as u64, "day", "days");
        match self.titles.len() {
            0 => String::new(),
            some => format!("{} in {days}", titles(some as i64)),
        }
    }

    /// Every day, with its words and how it compares to the one with the
    /// most, between 0 and 1.
    pub fn bars(&self, clock: &Clock) -> Vec<(String, f64)> {
        let most = self.days.iter().copied().max().unwrap_or_default();
        let long = self.days.len() as i64;
        let all = self.days.iter().zip(1..);
        let all = all.map(|(some, at)| {
            let day = match long - at {
                0 => "today".into(),
                1 => "yesterday".into(),
                ago => {
                    let day = clock.today() - TimeDelta::days(ago);
                    format!("on {}", clock.say_day(day))
                }
            };
            let words = match some {
                0 => format!("Nothing {day}"),
                some => format!("{} {day}", times(*some, false)),
            };
            (words, *some as f64 / most.max(1) as f64)
        });
        all.collect()
    }

    /// `41 times in 30 days, by 3 people`.
    pub fn say(&self) -> String {
        match self.times() {
            0 => self.often(),
            _ => {
                let people = many(number(self.people), "person", "people");
                format!("{}, by {people}", self.often())
            }
        }
    }

    /// The days at the beginning and in the middle of the chart.
    pub fn axis(&self, clock: &Clock) -> [String; 2] {
        let long = self.days.len() as i64;
        [long - 1, long / 2].map(|ago| {
            let day = clock.today() - TimeDelta::days(ago.max(0));
            clock.say_day(day)
        })
    }
}

impl Person {
    /// What to say about them beside their name.
    pub fn note(&self, clock: &Clock) -> String {
        match &self.last_at {
            _ if self.now => "Watches from here now".into(),
            Some(at) => {
                let day = clock.read(at).map(|at| at.date_naive());
                let ago = day.map(|day| (clock.today() - day).num_days());
                let when = match (ago, day) {
                    (Some(0), _) => "today".into(),
                    (Some(1), _) => "yesterday".into(),
                    (_, Some(day)) => format!("on {}", clock.say_day(day)),
                    (_, None) => at.clone(),
                };
                format!("Last watched from here {when}")
            }
            None => "Has never watched from here".into(),
        }
    }
}

impl Preview {
    /// The same in a sentence, for an older server that tells no more.
    pub fn say(&self) -> String {
        let mut said = match self.taken {
            0 => "They take nothing.".to_owned(),
            some => format!("They take {}.", titles(some)),
        };
        for (some, one, more) in [
            (
                self.here,
                "One of them is here already and gets another source.",
                "of them are here already and get another source.",
            ),
            (self.doubtful, "One needs a decision.", "need a decision."),
            (
                self.untold,
                "One more stays out, because its source does not tell its \
                 picture or language.",
                "more stay out, because their source does not tell their \
                 picture or language.",
            ),
        ] {
            match some {
                0 => {}
                1 => said += &format!(" {one}"),
                some => said += &format!(" {} {more}", count(number(some))),
            }
        }
        said
    }
}
