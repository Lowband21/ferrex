//! What a console says about sources, and about what they offer.

use crate::{
    Facts, Mood, capital,
    clock::{Clock, count, lasting, many},
    origins::{Account, Kind, Offer, Only, Origin, Preview, Refresh, Titles},
};
use ferrex_model::playback::names;

/// The server's word for a friend who has not agreed yet.
const WAITS: &str = "source-waiting";
/// What stands where a source leaves something out.
const UNTOLD: &str = "It does not say";
/// What to say while there is no source.
pub const NONE: &str = "No source is connected";
/// What one is good for, and that it changes nothing by itself.
pub const INVITES: &str = "A provider or a friend's server can add films and \
                           series that play from there. Connecting one \
                           changes nothing in your libraries. What to take \
                           from it is up to you.";
/// The words on the button that adds a provider.
pub const ADD: &str = "Connect a provider";
/// The words on the button that adds a friend's server.
pub const JOIN: &str = "Use an invitation";
/// The words above digits that two owners compare.
pub const COMPARE: &str = "Compare these digits";
/// What they are good for, while the other owner has not agreed.
pub const SAME: &str = "The other owner sees the same ones. Ask them on the \
                        phone, for example. If theirs are others, somebody \
                        stands between you, and you should disconnect it.";
/// What happens once the other owner has agreed.
pub const AGREES: &str = "Once they have agreed, its titles come within a few \
                          minutes.";
/// What the rules of a source are for.
pub const RULES: &str = "Rules take titles in by themselves, now and later. \
                         Without one, nothing is taken.";

/// The number is never negative, but the server's database has no such type.
fn number(count: impl Into<i64>) -> u64 {
    count.into().unsigned_abs()
}

/// The same words without their last full stop, for a line of its own.
fn line(sentence: &str) -> String {
    sentence.trim_end_matches('.').to_owned()
}

/// `612 films and 3,411 episodes`, without those that there are none of.
fn both(films: i64, others: i64, one: &str, more: &str) -> Option<String> {
    let films = (films != 0).then(|| many(number(films), "film", "films"));
    let others = (others != 0).then(|| many(number(others), one, more));
    let all: Vec<_> = films.into_iter().chain(others).collect();
    (!all.is_empty()).then(|| all.join(" and "))
}

impl Kind {
    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Peer => "Friend's server",
            Self::Xtream => "Provider",
            Self::Unknown => "Unknown",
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
    /// `12,340 films and 1,120 series`.
    pub fn offered(&self) -> String {
        let all = both(self.films, self.series, "series", "series");
        all.unwrap_or_else(|| "nothing yet".into())
    }

    /// How much of that is in the libraries: `612 films and 3,411 episodes`.
    pub fn taken(&self) -> String {
        let (films, episodes) = (self.films_taken, self.episodes_taken);
        let all = both(films, episodes, "episode", "episodes");
        all.unwrap_or_else(|| "nothing yet".into())
    }
}

impl Origin {
    /// `Provider with 12,340 films and 1,120 series`. Nobody knows that of a
    /// friend who has not agreed yet.
    pub fn holds(&self) -> String {
        let kind = self.kind.title();
        match self.waits() {
            true => kind.to_owned(),
            false => format!("{kind} with {}", self.titles.offered()),
        }
    }

    /// Whether the owner of a friend's server still has to agree. Until then
    /// there is nothing in it to choose from, and nothing to switch off.
    pub fn waits(&self) -> bool {
        self.enabled && self.is_asked()
    }

    pub(super) fn is_asked(&self) -> bool {
        self.trouble.as_ref().is_some_and(|one| one.code == WAITS)
    }

    /// Whether somebody goes through its catalogue at the moment.
    pub fn is_looked_through(&self) -> bool {
        self.refresh.as_ref().is_some_and(Refresh::is_running)
    }

    /// The word on the button about that, and whether it begins one. There
    /// is none for a source that is off.
    pub fn looks(&self) -> Option<(&'static str, bool)> {
        match self.is_looked_through() {
            true => Some(("Stop", false)),
            false if self.waits() => Some(("Ask again now", true)),
            false => self.enabled.then_some(("Look again now", true)),
        }
    }

    /// Whether something is wrong with it. It is not while the owner of a
    /// friend's server has not agreed yet.
    pub fn is_in_trouble(&self) -> bool {
        self.trouble.is_some() && !self.is_asked()
    }

    /// Whether this console knows what can be changed about it.
    pub fn can_change(&self) -> bool {
        self.kind != Kind::Unknown
    }

    /// Whether it has a login that somebody can enter here.
    pub fn has_login(&self) -> bool {
        self.kind == Kind::Xtream
    }

    /// How it is, in a line.
    pub fn status(&self, clock: &Clock) -> (String, Mood) {
        let last = self.refresh.as_ref();
        if let Some(now) = last.filter(|look| look.is_running()) {
            let words = match number(now.listed) {
                0 => "Looking through its catalogue".into(),
                some => {
                    let titles = many(some, "title", "titles");
                    format!("Looking through it, {titles} so far")
                }
            };
            return (words, Mood::Busy);
        }
        if !self.enabled {
            let words = "It is switched off, so nothing plays from it";
            return (words.into(), Mood::Quiet);
        }
        if let Some(trouble) = &self.trouble {
            let mood = match self.is_in_trouble() {
                true => Mood::Wrong,
                false => Mood::Busy,
            };
            return (line(&trouble.why), mood);
        }
        match last {
            None => ("Nobody has looked through it yet".into(), Mood::Quiet),
            Some(last) => last.status(clock),
        }
    }

    /// `1 of 2` streams, or only how many if there is no limit.
    fn used(&self, streams: &str) -> String {
        let used = count(self.streams_in_use.into());
        let limits = [self.allowed_streams, self.stream_limit];
        match limits.into_iter().flatten().min() {
            Some(limit) => {
                format!("{used} of {}{streams} in use", count(limit.into()))
            }
            None => format!("{used}{streams} in use"),
        }
    }

    /// `ends on 14 March at 01:00`.
    fn ends(&self, clock: &Clock) -> Option<String> {
        let ends = self.access_ends.as_ref()?;
        let at = clock.read(ends).map(|at| at.timestamp_millis());
        Some(match at.is_some_and(|at| at <= clock.now_ms()) {
            true => format!("ended {}", clock.ago(ends)),
            false => format!("ends {}", clock.say_next(ends)),
        })
    }

    /// `1 of 2 streams in use, access ends on 14 March at 01:00`, or as much
    /// of that as there is to say. Streams only count while somebody watches.
    pub fn terms(&self, clock: &Clock) -> Option<String> {
        let used = self.streams_in_use > 0;
        let used = used.then(|| self.used(" streams"));
        let ends = self.ends(clock).map(|ends| format!("access {ends}"));
        let all: Vec<_> = used.into_iter().chain(ends).collect();
        (!all.is_empty()).then(|| capital(&all.join(", ")))
    }

    /// What there is to know about it.
    pub fn facts(&self, clock: &Clock) -> Facts {
        let own = self.stream_limit;
        let more = self.allowed_streams.filter(|all| Some(*all) > own);
        let streams = match (own, more) {
            (Some(_), Some(all)) => {
                format!("{}. It allows {all}", self.used(""))
            }
            _ => self.used(""),
        };
        let ends = self.ends(clock).map(|ends| capital(&ends));
        let mut facts = vec![("Kind", self.kind.title().to_owned())];
        if self.has_login() {
            // The one of a friend's server is a link that nobody can read.
            facts.push(("Address", self.address.clone()));
        }
        facts.extend([
            ("Offers", capital(&self.titles.offered())),
            ("Taken in", capital(&self.titles.taken())),
            ("Streams", streams),
            ("Access", ends.unwrap_or_else(|| "Without an end".into())),
        ]);
        if self.live {
            facts.push(("Also has", "Live television".into()));
        }
        if let Some(at) = &self.answered_at {
            facts.push(("Answered", capital(&clock.ago(at))));
        }
        facts
    }

    /// What to do next, while nothing of it is in the libraries.
    pub fn next(&self) -> Option<&'static str> {
        let titles = &self.titles;
        let offers = titles.films + titles.series > 0;
        let taken = titles.films_taken + titles.episodes_taken > 0;
        (offers && !taken).then_some(
            "Nothing of it is in your libraries yet. Rules take titles in by \
             themselves, and in the catalogue you pick single ones.",
        )
    }
}

impl Refresh {
    /// Whether it still goes on.
    pub fn is_running(&self) -> bool {
        self.ended_at.is_none()
    }

    /// How it ended, in a line.
    fn status(&self, clock: &Clock) -> (String, Mood) {
        let at = self.ended_at.as_ref().unwrap_or(&self.began_at);
        let ago = clock.ago(at);
        if let Some(why) = &self.why {
            let words = format!("The last look failed {ago}. {}", line(why));
            return (words, Mood::Wrong);
        }
        if !self.is_complete {
            return (format!("The last look was stopped {ago}"), Mood::Quiet);
        }
        match number(self.held_back) {
            0 => (format!("Looked through {ago}"), Mood::Quiet),
            some => {
                let titles = many(some, "title is", "titles are");
                let words = format!(
                    "Looked through {ago}, {titles} missing from its list"
                );
                (words, Mood::Wrong)
            }
        }
    }

    /// The words above what there is to know about it.
    pub fn title(&self) -> &'static str {
        match self.is_running() {
            true => "Looking through it",
            false => "The last look through it",
        }
    }

    /// What there is to know about it.
    pub fn facts(&self, clock: &Clock) -> Facts {
        let mut facts = vec![("Began", capital(&clock.say(&self.began_at)))];
        let ended = self.ended_at.as_ref().and_then(|at| clock.read(at));
        let took = clock.read(&self.began_at).zip(ended);
        let took = took.map(|(began, ended)| (ended - began).num_seconds());
        // A server that stopped in the middle does not know when that was.
        if let Some(took) = took.filter(|took| *took > 0) {
            facts.push(("Took", lasting(took.unsigned_abs())));
        }
        let listed = number(self.listed);
        facts.push(("Listed", many(listed, "title", "titles")));
        for (name, some) in [
            ("New", self.added),
            ("Gone", self.withdrawn),
            ("Held back", self.held_back),
            ("Unreadable", self.unreadable),
        ] {
            if some != 0 {
                facts.push((name, count(number(some))));
            }
        }
        facts
    }

    /// Why titles stay that are missing from the list.
    pub fn held(&self) -> Option<String> {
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
}

impl Account {
    /// `It works. It allows 2 streams at once. Access ends on 14 March at
    /// 01:00`.
    pub fn say(&self, clock: &Clock) -> String {
        let mut said = "It works".to_owned();
        if let Some(streams) = self.allowed_streams {
            let streams = many(streams.into(), "stream", "streams");
            said += &format!(". It allows {streams} at once");
        }
        if let Some(ends) = &self.access_ends {
            said += &format!(". Access ends {}", clock.say_next(ends));
        }
        said
    }
}

impl Only {
    /// Those to choose from.
    pub const ALL: [Self; 3] = [Self::Taken, Self::Doubtful, Self::Decided];

    /// What to call them.
    pub fn title(self) -> &'static str {
        match self {
            Self::Taken => "In your libraries",
            Self::Doubtful => "Need a decision",
            Self::Decided => "Decided one by one",
        }
    }

    /// Its name in addresses.
    pub fn name(self) -> &'static str {
        match self {
            Self::Taken => "taken",
            Self::Doubtful => "doubtful",
            Self::Decided => "decided",
        }
    }

    /// The state with this name.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|only| only.name() == name)
    }
}

impl Offer {
    /// `Heat (1995)`.
    pub fn named(&self) -> String {
        match self.year {
            Some(year) => format!("{} ({year})", self.title),
            None => self.title.clone(),
        }
    }

    /// `EN`, as sources mostly write it.
    pub fn speaks(&self) -> String {
        self.language.as_deref().unwrap_or_default().to_uppercase()
    }

    /// `4K HDR`.
    pub fn picture(&self) -> String {
        let height = self.height.and_then(|height| u32::try_from(height).ok());
        let size = height.map(names::size);
        let hdr = self.hdr.then(|| "HDR".to_owned());
        size.into_iter().chain(hdr).collect::<Vec<_>>().join(" ")
    }

    /// Whether it stays out of the libraries until somebody has said which
    /// title it is.
    pub fn waits_for_title(&self) -> bool {
        self.is_doubtful && !self.is_taken && self.take != Some(false)
    }

    /// How it stands, in a line. Without a rule, titles of its kind have no
    /// library to go to.
    pub fn status(&self, has_library: bool) -> (&'static str, Mood) {
        match (self.take, self.is_taken) {
            (Some(false), true) => ("Leaves your libraries soon", Mood::Busy),
            (Some(false), false) => ("You left it out", Mood::Quiet),
            (Some(true), true) => {
                ("In your libraries, because you took it", Mood::Quiet)
            }
            (None, true) => ("In your libraries", Mood::Quiet),
            (_, false) if self.is_doubtful => {
                ("It is not clear which title this is", Mood::Wrong)
            }
            (Some(true), false) if !has_library => {
                ("Waits for a library", Mood::Wrong)
            }
            (Some(true), false) => {
                ("On its way into your libraries", Mood::Busy)
            }
            (None, false) => ("Not in your libraries", Mood::Quiet),
        }
    }

    /// What somebody can decide about it, with the word for each. The one
    /// that helps the most comes last.
    pub fn decisions(&self) -> Vec<(&'static str, Option<bool>)> {
        let mut all = vec![
            ("Let the rules decide", None),
            ("Leave it out", Some(false)),
            ("Take it", Some(true)),
        ];
        all.retain(|(_, take)| *take != self.take);
        all
    }

    /// What there is to know about it. `sections` are the names of those that
    /// it is in.
    pub fn facts(&self, sections: &[&str]) -> Facts {
        let told = |text: String| match text.is_empty() {
            true => UNTOLD.to_owned(),
            false => text,
        };
        let mut facts = vec![
            ("Listed as", self.name.clone()),
            ("Language", told(self.speaks())),
            ("Picture", told(self.picture())),
            ("Sections", told(sections.join(", "))),
        ];
        if self.adult {
            facts.push(("Is for", "Adults only".into()));
        }
        if let Some(number) = self.tmdb_id {
            facts.push(("At TMDB", number.to_string()));
        }
        facts
    }
}

impl Preview {
    /// `This takes 1,204 titles. 311 of them are here already and only get
    /// another source, and 12 need a decision. 87 more stay out, because the
    /// source does not tell their picture or language.`
    pub fn say(&self) -> String {
        let is = |some: i64, one: &str, more: &str| {
            (some != 0).then(|| many(number(some), one, more))
        };
        let here = is(
            self.here,
            "of them is here already and only gets another source",
            "of them are here already and only get another source",
        );
        let doubtful = is(self.doubtful, "needs a decision", "need a decision");
        let parts: Vec<_> = here.into_iter().chain(doubtful).collect();
        let mut said = match number(self.taken) {
            0 => "This takes nothing.".to_owned(),
            some => {
                format!("This takes {}.", many(some, "title", "titles"))
            }
        };
        if !parts.is_empty() {
            said += &format!(" {}.", parts.join(", and "));
        }
        let untold = is(
            self.untold,
            "more stays out, because the source does not tell its picture or \
             language",
            "more stay out, because the source does not tell their picture or \
             language",
        );
        if let Some(untold) = untold {
            said += &format!(" {untold}.");
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{origins::Trouble, sample, sources::SourcesDesk};

    /// Friday, 25 December 2026, 19:58 in a place one hour ahead of UTC.
    fn clock() -> Clock {
        Clock::new(sample::NOW, 60)
    }

    #[test]
    fn a_source_says_how_it_is() {
        let mut one = sample::origins().remove(0);
        let said = |one: &Origin| one.status(&clock());
        let quiet = |words: &str| (words.to_owned(), Mood::Quiet);
        let wrong = |words: &str| (words.to_owned(), Mood::Wrong);
        assert_eq!(one.holds(), "Provider with 12,340 films and 1,120 series");
        assert_eq!(said(&one), quiet("Looked through 3 hours ago"));
        let terms = "1 of 2 streams in use, access ends on 14 March 2027 at \
                     01:00";
        assert_eq!(one.terms(&clock()).unwrap(), terms);
        one.streams_in_use = 0;
        let ends = "Access ends on 14 March 2027 at 01:00";
        assert_eq!(one.terms(&clock()).unwrap(), ends, "nobody watches");
        let ends = one.access_ends.take();
        assert_eq!(one.terms(&clock()), None);
        (one.streams_in_use, one.access_ends) = (1, ends);
        one.stream_limit = Some(1);
        let streams = |one: &Origin| one.facts(&clock())[4].1.clone();
        assert_eq!(streams(&one), "1 of 1 in use. It allows 2");
        (one.stream_limit, one.allowed_streams) = (None, None);
        assert_eq!(streams(&one), "1 in use");

        let last = one.refresh.clone().unwrap();
        one.refresh.as_mut().unwrap().held_back = 340;
        let missing = "Looked through 3 hours ago, 340 titles are missing \
                       from its list";
        assert_eq!(said(&one), wrong(missing));
        one.refresh = Some(Refresh {
            is_complete: false,
            ..last.clone()
        });
        assert_eq!(said(&one), quiet("The last look was stopped 3 hours ago"));
        let why = "It does not answer. Check its address.";
        one.refresh.as_mut().unwrap().why = Some(why.into());
        let failed = "The last look failed 3 hours ago. It does not answer. \
                      Check its address";
        assert_eq!(said(&one), wrong(failed));
        one.trouble = Some(Trouble {
            code: "source-offline".into(),
            why: why.into(),
            since: last.began_at.clone(),
        });
        assert_eq!(said(&one), wrong("It does not answer. Check its address"));
        one.enabled = false;
        assert_eq!(said(&one).1, Mood::Quiet, "nobody asks it anything");
        assert_eq!(one.looks(), None);
        one.enabled = true;
        one.refresh = Some(Refresh {
            ended_at: None,
            ..last
        });
        let words = "Looking through it, 13,460 titles so far".to_owned();
        assert_eq!(said(&one), (words, Mood::Busy));
        assert_eq!(one.looks(), Some(("Stop", false)));
    }

    #[test]
    fn a_friend_who_has_not_agreed_is_asked_and_nothing_else() {
        let all = sample::origins();
        let mut one = all.into_iter().find(Origin::waits).unwrap();
        assert_eq!(one.holds(), "Friend's server", "it has not said more");
        assert_eq!(one.looks(), Some(("Ask again now", true)));
        assert!(!one.is_in_trouble());
        one.enabled = false;
        assert!(!one.waits(), "somebody has to be able to switch it on");
        one.enabled = true;
        one.trouble = None;
        assert!(!one.waits());
        assert_eq!(one.looks(), Some(("Look again now", true)));
    }

    #[test]
    fn a_friend_who_has_not_agreed_does_not_count() {
        let mut all = sample::origins();
        let friend = all.iter().position(Origin::waits).unwrap();
        let friend = all.swap_remove(friend);
        let desk = |all| SourcesDesk {
            all: Some(all),
            ..SourcesDesk::default()
        };
        let said = desk(vec![friend.clone(), all.swap_remove(0)]);
        assert_eq!(said.summary(), "1 source is connected");
        let brings = "It brings 612 films and 3,411 episodes";
        assert_eq!(said.brings().unwrap(), brings);
        assert_eq!(desk(all).summary(), "2 sources are connected");
        let none = desk(vec![friend]);
        assert_eq!(none.summary(), "No source is connected yet");
        assert_eq!(none.brings(), None);
    }

    #[test]
    fn a_title_says_whether_it_is_in_the_library_and_why() {
        let offer = |take, is_taken, is_doubtful| Offer {
            take,
            is_taken,
            is_doubtful,
            ..sample::offers().remove(0)
        };
        let said = |one: Offer| one.status(true).0;
        for (one, words) in [
            (offer(None, false, false), "Not in your libraries"),
            (offer(None, true, false), "In your libraries"),
            (offer(Some(false), false, true), "You left it out"),
            (
                offer(Some(false), true, false),
                "Leaves your libraries soon",
            ),
            (
                offer(Some(true), false, false),
                "On its way into your libraries",
            ),
            (
                offer(Some(true), false, true),
                "It is not clear which title this is",
            ),
        ] {
            assert_eq!(said(one), words);
        }
        let picked = offer(Some(true), false, false).status(false);
        assert_eq!(picked, ("Waits for a library", Mood::Wrong));
        let heat = sample::offers().remove(0);
        assert_eq!((&*heat.named(), &*heat.speaks()), ("Heat (1995)", "EN"));
        assert_eq!(heat.picture(), "4K HDR");
    }

    #[test]
    fn a_preview_says_what_rules_would_do() {
        let some = Preview {
            taken: 1_204,
            here: 311,
            doubtful: 12,
            untold: 87,
            ..Preview::default()
        };
        let words = "This takes 1,204 titles. 311 of them are here already \
                     and only get another source, and 12 need a decision. 87 \
                     more stay out, because the source does not tell their \
                     picture or language.";
        assert_eq!(some.say(), words);
        let one = Preview {
            taken: 1,
            doubtful: 1,
            ..Preview::default()
        };
        assert_eq!(one.say(), "This takes 1 title. 1 needs a decision.");
        assert_eq!(Preview::default().say(), "This takes nothing.");
    }
}
