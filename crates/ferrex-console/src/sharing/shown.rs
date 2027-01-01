//! What a console says about shares with the servers of friends.

use crate::{
    Facts, Mood,
    clock::{Clock, count, many},
    machine::scaled,
    origins::{self, Often, Watched},
    question::Question,
    shares::{Limits, Playing, Share, Stage, Title, Use},
    sources::shown::{Reached, Row, Step, kind, number},
};
use chrono::NaiveDate;
use ferrex_model::playback::names;
use std::collections::{BTreeMap, BTreeSet};

/// What to know about an invitation while somebody can see it.
pub const ONCE: &str =
    "It is shown only now. If you lose it, make another one.";
/// What to know about it once nobody can see it any more.
pub const GONE: &str = "It is shown only once, right after it was made. If \
                        it got lost, make another one.";
/// What comes after that.
pub const AGREES: &str = "Nobody gets in before you agree.";
/// What becomes of a share that has ended.
pub const OVER: &str = "A new invitation takes its place over there, with all \
                        the rules that they had made.";
/// What the names are that somebody sees here.
pub const MADE_UP: &str = "Their server makes these names up. It does not \
                           tell who they are.";
/// What to say once nobody new can watch.
pub const FULL: &str = "Every place is taken. Free one if somebody there no \
                        longer watches.";
/// The word on the button for that.
pub const FREE: &str = "Free the place";

/// So many days are in the chart of what was watched.
const DAYS: usize = 30;
/// In milliseconds.
const DAY: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;

/// The form of a verb that goes with a name: `gets` for Theo, and `get` for
/// Mira and family.
pub(super) fn verb<'a>(name: &str, one: &'a str, several: &'a str) -> &'a str {
    let name = name.trim().to_lowercase();
    let and = [" and ", " & ", " + "].iter().any(|and| name.contains(and));
    let all = ["the ", "my ", "our "]
        .iter()
        .any(|all| name.starts_with(all));
    let are = all && name.ends_with('s') && !name.ends_with("ss");
    if and || are { several } else { one }
}

/// `1080p`, or that everything goes as it is.
pub(super) fn height(height: Option<u32>) -> String {
    height.map_or_else(|| "As it is".into(), names::size)
}

/// Somebody at the other server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guest {
    /// The name that the other server made up.
    pub alias: String,
    /// `Watches now`, or the day when they last did.
    pub note: String,
    /// How many times they watched something.
    pub plays: String,
    /// Whether they watch at this moment.
    pub is_here: bool,
    /// Whether somebody new needs the place that they take.
    pub can_go: bool,
}

impl Limits {
    /// The last day, if there is one.
    fn last_day(&self, clock: &Clock) -> Option<String> {
        let ends = self.ends_at.as_ref()?;
        Some(clock.say_day(clock.day_until(ends)?))
    }
}

impl Share {
    /// Whether nobody can use it any more.
    pub fn is_over(&self) -> bool {
        self.stage == Stage::Ended
    }

    /// Whether another server waits for an answer.
    pub fn is_asked(&self) -> bool {
        self.stage == Stage::Asked
    }

    /// Whether the other server has been let in, so that there is something
    /// to tell about what it does.
    pub fn is_agreed(&self) -> bool {
        !matches!(self.stage, Stage::Invited | Stage::Asked)
    }

    /// Whether titles play from here, as far as somebody can switch that.
    pub fn runs(&self) -> Option<bool> {
        match self.stage {
            Stage::Active => Some(true),
            Stage::Paused => Some(false),
            _ => None,
        }
    }

    /// Whether something can play from here at the moment, or still does.
    pub fn plays(&self, used: &Use) -> bool {
        self.stage == Stage::Active || !used.now.is_empty()
    }

    /// What to ask before it ends for good.
    pub fn end(&self) -> Question {
        Question::EndShare {
            id: self.id,
            name: self.name.clone(),
            stage: self.stage,
        }
    }

    /// How long somebody can still use the invitation, in milliseconds.
    fn left(&self, clock: &Clock) -> Option<i64> {
        let ends = self.invitation_ends.as_ref();
        let ends = ends.and_then(|ends| clock.read(ends))?;
        Some(ends.timestamp_millis() - clock.now_ms())
    }

    /// Whether nobody has used the invitation in time.
    pub fn is_late(&self, clock: &Clock) -> bool {
        let left = self.left(clock);
        self.stage == Stage::Invited && left.is_some_and(|left| left <= 0)
    }

    /// What the list says about it.
    pub fn row(&self, clock: &Clock) -> Row {
        let is_used = self.streams_in_use > 0;
        let (words, mood) = match self.stage {
            Stage::Invited if self.is_late(clock) => {
                ("Nobody used the link".into(), Mood::Wrong)
            }
            Stage::Invited => {
                // Two clocks are never quite the same. One that is a little
                // late must not make eight days out of a week.
                let days = self.left(clock).map(|left| left - HOUR);
                let days = days.map(|left| ((left + DAY - 1) / DAY).max(1));
                let words = match days {
                    Some(days) => {
                        let days = many(number(days), "day", "days");
                        format!("Invited, {days} left")
                    }
                    None => "Invited".into(),
                };
                (words, Mood::Quiet)
            }
            Stage::Asked => ("Asks to get in".into(), Mood::Wrong),
            Stage::Active if is_used => ("Watching now".into(), Mood::Busy),
            Stage::Active => ("Nobody watches now".into(), Mood::Quiet),
            Stage::Paused => ("Switched off".into(), Mood::Quiet),
            Stage::Ended => ("Ended".into(), Mood::Quiet),
            Stage::Unknown => ("Newer than this console".into(), Mood::Quiet),
        };
        let mut row = Row::new(words, mood);
        row.aside = is_used.then(|| (self.used(), "streams"));
        row
    }

    /// `1 of 2`.
    fn used(&self) -> String {
        let used = count(self.streams_in_use.into());
        format!("{used} of {}", count(self.limits.streams.into()))
    }

    /// `1 of 2 streams`.
    pub fn streams(&self) -> String {
        let all = self.limits.streams;
        format!(
            "{} {}",
            self.used(),
            if all == 1 { "stream" } else { "streams" }
        )
    }

    /// The words above its page.
    pub fn title(&self) -> String {
        match self.stage {
            Stage::Asked => {
                let asks = verb(&self.name, "asks", "ask");
                format!("{} {asks} to get in", self.name)
            }
            _ => self.name.clone(),
        }
    }

    /// The line below them.
    pub fn note(&self, clock: &Clock) -> (String, Mood) {
        let server = self.caller_name.as_ref();
        let quiet = |words: String| (words, Mood::Quiet);
        let plays = |plays: &str| match server {
            Some(name) => format!("{plays}. Their server is called {name}"),
            None => plays.to_owned(),
        };
        match self.stage {
            Stage::Invited if self.is_late(clock) => {
                let words = "Nobody has used the link in time";
                (words.into(), Mood::Wrong)
            }
            Stage::Invited => {
                let ends = self.invitation_ends.as_ref();
                let day = ends.and_then(|ends| clock.read(ends));
                let day = day.map(|day| clock.say_day(day.date_naive()));
                let until = day.map(|day| format!(", until {day}"));
                let until = until.unwrap_or_default();
                quiet(format!("Invited. The link works once{until}"))
            }
            Stage::Asked => quiet(match server {
                Some(name) => format!("The server calls itself {name}"),
                None => "The server does not tell its name".into(),
            }),
            Stage::Active => quiet(plays("They play from here")),
            Stage::Paused => {
                quiet(plays("Switched off, so nothing plays from here"))
            }
            Stage::Ended => {
                let by = match self.ended_by_them {
                    true => "They ended it",
                    false => "It ended",
                };
                let ago = self.ended_at.as_ref().map(|at| clock.ago(at));
                let ago = ago.map(|ago| format!(" {ago}")).unwrap_or_default();
                quiet(format!("{by}{ago}"))
            }
            Stage::Unknown => quiet("A newer server knows how it is".into()),
        }
    }

    /// What to ask somebody about the digits, and what to do then.
    pub fn compares(&self) -> (String, [String; 2]) {
        let name = &self.name;
        let help = [
            format!(
                "Ask {name}, on the phone for example. If they are the same, \
                 it is really {name}\u{2019}s server."
            ),
            "If they are different, somebody else has got hold of the link. \
             Then refuse."
                .into(),
        ];
        let does = verb(name, "does", "do");
        (format!("Which digits {does} {name} see?"), help)
    }

    /// What comes of letting them in, and the words on the button for that.
    pub fn lets_in(&self) -> (String, String) {
        let name = &self.name;
        (
            format!("Then {name} can play from here at once."),
            format!("They are the same, let {name} in"),
        )
    }

    /// The words above what an invitation is for.
    pub fn gets(&self) -> String {
        format!("What {} {}", self.name, verb(&self.name, "gets", "get"))
    }

    /// What it allows, and how much is in it.
    pub fn facts(&self, clock: &Clock, used: Option<&Use>) -> Facts {
        let limits = &self.limits;
        let places = used.filter(|_| self.is_agreed()).map(Use::places);
        let people = match (limits.viewers, places) {
            (None, _) => "Any number".into(),
            (Some(most), Some(taken)) => format!("{taken} of {most}"),
            (Some(most), None) => format!("{most} at most"),
        };
        let picture = match limits.max_height {
            Some(_) => format!("Up to {}", height(limits.max_height)),
            None => height(None),
        };
        let day = |at: &Option<String>| {
            let at = at.as_ref().and_then(|at| clock.read(at))?;
            Some(clock.say_day(at.date_naive()))
        };
        // Once it has ended, it no longer matters until when it could go on.
        let ended = self.ended_at.is_some();
        let until = match limits.last_day(clock) {
            _ if ended => None,
            until => Some(until.unwrap_or_else(|| "You end it".into())),
        };
        let titles = used.and_then(Use::size);
        let titles = titles.map(|titles| ("Titles", titles));
        let streams = ("Streams", format!("{} at once", limits.streams));
        let (people, picture) = (("People", people), ("Picture", picture));
        let until = until.map(|until| ("Until", until));
        if !self.is_agreed() {
            let rest = [picture, streams, people];
            return titles.into_iter().chain(rest).chain(until).collect();
        }
        let since = day(&self.agreed_at).map(|day| ("Since", day));
        let ended = day(&self.ended_at).map(|day| ("Ended", day));
        let first = [streams, people, picture].into_iter().chain(until);
        first.chain(titles).chain(since).chain(ended).collect()
    }

    /// What happens after somebody has made an invitation.
    pub fn steps(&self) -> [Step; 3] {
        let name = &self.name;
        [
            Step::new(
                format!("Send the link to {name}"),
                "Privately, as a message for example. Whoever has it can ask \
                 to get in.",
                Reached::Next,
            ),
            Step::new(
                format!("{name} {} it", verb(name, "uses", "use")),
                "In the console of their own server, under Sources, Add, \
                 Friend\u{2019}s server",
                Reached::Later,
            ),
            Step::new(
                format!("You compare six digits, and let {name} in"),
                "This page shows them as soon as the link is used",
                Reached::Later,
            ),
        ]
    }
}

impl Title {
    /// `Heat (1995)`.
    pub fn named(&self) -> String {
        match self.year {
            Some(year) => format!("{} ({year})", self.title),
            None => self.title.clone(),
        }
    }
}

impl Playing {
    /// `Dark, S01E02`.
    pub fn named(&self) -> String {
        match &self.episode {
            Some(episode) => format!("{}, {episode}", self.title.title),
            None => self.title.title.clone(),
        }
    }

    /// `1080p`, if anybody knows that.
    pub fn picture(&self) -> Option<String> {
        self.height.map(names::size)
    }

    /// `12 Mb/s`: how much the file takes of the connection.
    pub fn rate(&self) -> Option<String> {
        let rate = self.bit_rate? as f64;
        Some(scaled(rate, 1_000.0, "b/s"))
    }

    /// Where a picture of it is, below the server's address.
    pub fn still(&self) -> Option<&String> {
        self.backdrop.as_ref().or(self.title.poster.as_ref())
    }
}

/// When somebody was last there: `Today`, or `On 23 December`.
fn last(at: &str, clock: &Clock) -> String {
    let Some(day) = clock.read(at).map(|at| at.date_naive()) else {
        return at.to_owned();
    };
    match (clock.today() - day).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => format!("On {}", clock.say_day(day)),
    }
}

impl Use {
    /// `1,298`, or `1,204 films` if there is nothing else in it. An older
    /// server does not tell.
    pub(super) fn size(&self) -> Option<String> {
        let (films, series) = (self.films?, self.series?);
        Some(match (films, series) {
            (_, 0) => kind(films, false),
            (0, _) => kind(series, true),
            _ => count(number(films + series)),
        })
    }

    /// How many people there take a place.
    fn places(&self) -> usize {
        let plays = self.plays.iter().map(|one| one.alias.as_str());
        let plays = plays.collect::<BTreeSet<_>>().len();
        self.viewers.len().max(plays)
    }

    /// Everybody who takes a place, the last one first.
    pub fn guests(&self, limits: &Limits, clock: &Clock) -> Vec<Guest> {
        let most = limits.viewers.map(|most| most as usize);
        let is_full = most.is_some_and(|most| self.places() >= most);
        let guest = |alias: &str, at: &str, plays: u64, is_here| Guest {
            alias: alias.to_owned(),
            note: match is_here {
                true => "Watches now".into(),
                false => last(at, clock),
            },
            plays: count(plays),
            is_here,
            can_go: is_full && !is_here,
        };
        if !self.viewers.is_empty() {
            let all = self.viewers.iter();
            let all = all.map(|one| {
                guest(&one.alias, &one.last_at, number(one.plays), one.now)
            });
            return all.collect();
        }
        // An older server only tells what they watched last.
        let mut all: Vec<(&str, &str, u64)> = Vec::new();
        for play in &self.plays {
            match all.iter_mut().find(|(alias, ..)| *alias == play.alias) {
                Some((_, _, plays)) => *plays += 1,
                None => all.push((&play.alias, &play.last_at, 1)),
            }
        }
        let all = all.into_iter();
        all.map(|(alias, at, plays)| guest(alias, at, plays, false))
            .collect()
    }

    /// What they watched lately. An older server only tells what was last,
    /// and that is counted here.
    pub fn lately(&self, clock: &Clock) -> Watched {
        if let Some(watched) = &self.watched {
            return watched.clone();
        }
        let today: NaiveDate = clock.today();
        let mut days = vec![0; DAYS];
        let mut titles: BTreeMap<&str, i64> = BTreeMap::new();
        let mut people: Vec<&str> = Vec::new();
        for play in &self.plays {
            let at = clock.read(&play.began_at);
            let ago = at.map(|at| (today - at.date_naive()).num_days());
            let ago = ago.and_then(|ago| usize::try_from(ago).ok());
            let Some(ago) = ago.filter(|ago| *ago < DAYS) else {
                continue;
            };
            days[DAYS - 1 - ago] += 1;
            *titles.entry(&play.title).or_default() += 1;
            if !people.contains(&&*play.alias) {
                people.push(&play.alias);
            }
        }
        let titles = titles.into_iter().map(|(title, times)| Often {
            title: origins::Title {
                title: title.to_owned(),
                ..origins::Title::default()
            },
            times,
        });
        let mut titles: Vec<_> = titles.collect();
        titles.sort_by_key(|one| -one.times);
        Watched {
            days,
            people: people.len() as i64,
            titles,
        }
    }

    /// Whether a single title is in it, whatever the libraries say. Nothing
    /// if they decide.
    fn has(&self, title: &Title) -> Option<bool> {
        let all = match title.series {
            true => &self.content.series,
            false => &self.content.films,
        };
        let one = all.iter().find(|(id, _)| *id == title.id);
        one.map(|(_, is_in)| *is_in)
    }

    /// Single titles, each with whether it is in it.
    pub fn singles(&self) -> impl Iterator<Item = (&Title, bool)> {
        let all = self.titles.iter();
        all.filter_map(|title| Some((title, self.has(title)?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sample, shares};

    fn clock() -> Clock {
        Clock::new(sample::NOW, 60)
    }

    #[test]
    fn a_share_says_how_far_it_is() {
        let clock = clock();
        let all = sample::shares();
        let of = |stage| all.iter().find(|one| one.stage == stage).unwrap();
        let said = |one: &Share| {
            let row = one.row(&clock);
            (row.words, row.mood, row.aside.map(|(some, _)| some))
        };
        let busy = ("Watching now".into(), Mood::Busy, Some("1 of 2".into()));
        let friend = of(Stage::Active);
        assert_eq!((said(friend), friend.runs()), (busy, Some(true)));
        let note = "They play from here. Their server is called Cinema Hill";
        assert_eq!(friend.note(&clock), (note.into(), Mood::Quiet));
        // One that is off already cannot be switched off instead.
        let mut off = friend.clone();
        let advice = "switch it off instead";
        assert!(off.end().consequence().contains(advice));
        off.stage = Stage::Paused;
        assert!(!off.end().consequence().contains(advice));
        let asks = of(Stage::Asked);
        let words = ("Asks to get in".into(), Mood::Wrong, None);
        assert_eq!((said(asks), asks.runs()), (words, None));
        assert_eq!(asks.title(), "Theo asks to get in");
        let note = "The server calls itself Theo\u{2019}s flat";
        assert_eq!(asks.note(&clock).0, note);
        assert_eq!(of(Stage::Ended).note(&clock).0, "They ended it 2 days ago");

        let mut invited = of(Stage::Invited).clone();
        let words = ("Invited, 6 days left".into(), Mood::Quiet, None);
        assert_eq!(said(&invited), words);
        let note = "Invited. The link works once, until 31 December";
        assert_eq!(invited.note(&clock).0, note);
        // The server made it for a week, and this clock is a little late.
        for (ends, left) in [
            ("2027-01-01T18:58:20Z", "7 days"),
            ("2026-12-25T19:20:00Z", "1 day"),
        ] {
            invited.invitation_ends = Some(ends.into());
            assert_eq!(said(&invited).0, format!("Invited, {left} left"));
        }
        invited.invitation_ends = Some("2026-12-25T18:57:00Z".into());
        assert!(invited.is_late(&clock));
        assert_eq!(said(&invited).1, Mood::Wrong);
    }

    #[test]
    fn several_people_under_one_name_take_another_verb() {
        let gets = |name| verb(name, "gets", "get");
        for one in ["Theo", "Chris Jones", "The boss", "Mikes", "Anderson"] {
            assert_eq!(gets(one), "gets", "{one}");
        }
        for several in ["Mira and family", "Ann & Tom", "My parents"] {
            assert_eq!(gets(several), "get", "{several}");
        }
        let mut asks = sample::shares()[1].clone();
        asks.name = "Ann & Tom".into();
        assert_eq!(asks.title(), "Ann & Tom ask to get in");
        assert_eq!(asks.compares().0, "Which digits do Ann & Tom see?");
        assert_eq!(asks.gets(), "What Ann & Tom get");
        assert_eq!(asks.steps()[1].title, "Ann & Tom use it");
    }

    #[test]
    fn a_share_says_what_it_allows() {
        let clock = clock();
        let (friend, used) = (&sample::shares()[0], sample::used());
        let facts = [
            ("Streams", "2 at once"),
            ("People", "3 of 5"),
            ("Picture", "Up to 1080p"),
            ("Until", "31 January 2027"),
            ("Titles", "1,291"),
            ("Since", "28 November"),
        ];
        let facts = facts.map(|(name, what)| (name, what.to_owned()));
        assert_eq!(friend.facts(&clock, Some(&used)), facts);
        let asks = &sample::shares()[1];
        let facts = asks.facts(&clock, None);
        let names = |facts: &Facts| -> Vec<_> {
            facts.iter().map(|(name, _)| *name).collect()
        };
        assert_eq!(names(&facts), ["Picture", "Streams", "People", "Until"]);

        let mut ended = friend.clone();
        ended.stage = Stage::Ended;
        ended.ended_at = Some("2026-12-23T10:00:00Z".into());
        let facts = ended.facts(&clock, Some(&used));
        let all = ["Streams", "People", "Picture", "Titles", "Since", "Ended"];
        assert_eq!(names(&facts), all);
        assert_eq!(facts.last().unwrap().1, "23 December");
    }

    #[test]
    fn whoever_watches_is_named_once() {
        let clock = clock();
        let (friend, mut used) = (&sample::shares()[0], sample::used());
        let said = |used: &Use, limits: &Limits| {
            let all = used.guests(limits, &clock).into_iter();
            all.map(|one| (one.alias, one.note, one.plays, one.can_go))
                .collect::<Vec<_>>()
        };
        let all = said(&used, &friend.limits);
        let owl = ("Quiet Owl", "Watches now", "21", false);
        let fox = ("Brave Fox", "On 23 December", "12", false);
        let is = |(alias, note, plays, can_go): (&str, &str, &str, bool)| {
            (alias.to_owned(), note.to_owned(), plays.to_owned(), can_go)
        };
        assert_eq!(all[..2], [is(owl), is(fox)]);
        // Somebody new needs a place.
        let few = Limits {
            viewers: Some(3),
            ..friend.limits.clone()
        };
        assert!(said(&used, &few)[1].3 && !said(&used, &few)[0].3);

        // An older server only tells what was watched last.
        (used.watched, used.viewers) = (None, Vec::new());
        let play = |alias: &str, title: &str, day: u32| shares::Play {
            alias: alias.into(),
            title: title.into(),
            began_at: format!("2026-12-{day}T18:10:00Z"),
            last_at: format!("2026-12-{day}T19:10:00Z"),
            bytes: 1,
        };
        used.plays = vec![
            play("Owl", "Heat (1995)", 25),
            play("Fox", "Heat (1995)", 24),
            play("Owl", "Dark, S01E02", 20),
        ];
        let owl = ("Owl", "Today", "2", false);
        let fox = ("Fox", "Yesterday", "1", false);
        assert_eq!(said(&used, &friend.limits), [is(owl), is(fox)]);
        let watched = used.lately(&clock);
        assert_eq!((watched.times(), watched.people), (3, 2));
        assert_eq!(watched.titles[0].title.title, "Heat (1995)");
        assert_eq!((watched.days[29], watched.days[24]), (1, 1));
    }
}
