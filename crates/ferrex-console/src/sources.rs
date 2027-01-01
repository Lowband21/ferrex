//! What the console makes of sources: systems of other people, such as a
//! provider, whose titles can play here. What the server tells about them is
//! in [`crate::origins`].

pub mod catalogue;
pub mod detail;
pub mod draft;
pub mod languages;
pub mod offered;
pub mod rules;
pub mod shown;
#[cfg(test)]
mod tests;
pub mod viewers;

use crate::{
    ask::{Answer, Ask, Method, Request, done, read},
    clock::{Clock, count},
    libraries::Libraries,
    origins::{
        Asked, Decided, LANGUAGES, Language, OVERVIEW, Offer, Origin, Overview,
        Rule, SECTIONS, Section, Watched,
    },
    page::Tab,
    review::Told,
};
use catalogue::Catalogue;
use rules::{Ground, Home, Rules};
use shown::number;
use uuid::Uuid;
use viewers::Viewers;

/// What is there is asked for again after that, in milliseconds: soon if it
/// is known to be another one by now, and else later.
const SOON: i64 = 5_000;
const LATER: i64 = 60_000;

/// What a request about one source is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum About {
    /// To connect it, or to change it.
    Form,
    /// To use an invitation of a friend's server.
    Join,
    /// Whether it works, before anything is saved.
    Trial,
    /// What it brings, and what people watch from it.
    Overview,
    /// The parts of its catalogue.
    Sections,
    /// The languages in it.
    Languages,
    /// Titles in it.
    Offers,
    /// How many titles there are.
    Numbers,
    /// What became of titles that somebody has decided about.
    News,
    /// Everything about one title.
    Title,
    /// Whether to take a title, which counts more than any rule.
    Decision(Uuid, Option<bool>),
    /// The same about several.
    Many(Option<bool>),
    /// What is taken from it by itself.
    Rules,
    /// What rules do.
    Preview,
    /// The titles that they do it to.
    Foreseen,
    /// To save them.
    NewRules,
    /// Who may watch from this source.
    Viewers(Uuid),
}

/// What comes of an answer.
#[derive(Debug, Default)]
pub(crate) struct Heard {
    /// What to tell.
    pub(crate) told: Option<Told>,
    /// What to ask.
    pub(crate) asks: Vec<Request>,
}

/// Every source, and what somebody sees of one of them.
#[derive(Debug, Default)]
pub struct SourcesDesk {
    /// All of them, once the server has told.
    pub all: Option<Vec<Origin>>,
    /// Why it has not. An older one knows of no sources.
    pub(crate) trouble: Option<String>,
    /// Who may watch from each, if somebody has just decided about it.
    viewers: Viewers,
    /// Every library that titles can go to.
    homes: Vec<Home>,
    /// The one that somebody chose to look into.
    chosen: Option<Uuid>,
    /// The open part of the page, if it is about that one.
    part: Option<Tab>,
    /// The source that everything below is about.
    of: Option<Uuid>,
    /// Counts the questions, to tell a late answer from one that matters, and
    /// how many there were before the first about this source.
    asked: u64,
    since: u64,
    /// What time it is, as of a moment ago.
    clock: Clock,
    /// When somebody last asked what there is, and whether that is another
    /// by now.
    asked_at: i64,
    is_old: bool,
    /// What it brings, once the server has told. An older one never does.
    pub overview: Option<Overview>,
    /// Whether that is from before it was switched on or off, or before
    /// something went wrong.
    has_turned: bool,
    /// Whether somebody sees what it offers of series, and not of films.
    pub series: bool,
    sections: Option<Vec<Section>>,
    languages: Vec<Language>,
    /// What it offers.
    pub catalogue: Catalogue,
    /// What is taken from it by itself.
    pub rules: Rules,
    /// Decisions to take titles that wait until the server knows where those
    /// go, each with whether it is about series.
    held: Vec<(bool, Request)>,
    /// The same of sources that somebody has left since, with the number of
    /// the rules that each waits for.
    behind: Vec<(u64, bool, Request)>,
}

/// Asks about one source, every time under another number.
struct Asks<'a> {
    source: Uuid,
    asked: &'a mut u64,
}

impl Asks<'_> {
    fn get(&mut self, about: About, route: &str) -> (u64, Request) {
        self.send(about, Method::Get, route, None)
    }

    fn send(
        &mut self,
        about: About,
        method: Method,
        route: &str,
        body: Option<String>,
    ) -> (u64, Request) {
        *self.asked += 1;
        let request = Request {
            ask: Ask::Source(*self.asked, about),
            method,
            path: route.replace("{id}", &self.source.to_string()),
            body,
        };
        (*self.asked, request)
    }
}

/// A section, with how much of it is in the libraries.
#[derive(Debug, Clone, PartialEq)]
pub struct Share {
    /// The server's word for it.
    pub key: String,
    /// What it is called.
    pub name: String,
    /// `312`, unless an older server does not tell.
    pub taken: Option<String>,
    /// `1,840`.
    pub all: String,
    /// How much of it is in a library, between 0 and 1.
    pub has: f64,
    /// The same for what is on its way into one.
    pub soon: f64,
    /// The same for what waits for somebody.
    pub waits: f64,
}

/// What becomes of titles that a source offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fate {
    /// They are in a library.
    Here,
    /// They are on their way into one.
    Soon,
    /// They wait for somebody to say which ones they are.
    Unclear,
    /// Nobody wants them.
    Out,
}

impl SourcesDesk {
    /// Why nobody can see any of them.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref().filter(|_| self.all.is_none())
    }

    /// The source with this id.
    pub fn source(&self, id: Uuid) -> Option<&Origin> {
        self.all.iter().flatten().find(|one| one.id == id)
    }

    /// The one that somebody looks into. Until they choose, it is the first.
    pub fn open(&self) -> Option<&Origin> {
        let chosen = self.chosen.and_then(|id| self.source(id));
        chosen.or_else(|| self.all.iter().flatten().next())
    }

    /// Whether nothing of it has come in and nobody has said what should, so
    /// that this is what to do first.
    pub fn is_fresh(&self, one: &Origin) -> bool {
        let is_open = one.enabled && one.trouble.is_none();
        let has_none = self.of != Some(one.id)
            || !self.rules.is_known()
            || self.rules.is_empty();
        is_open && one.rules == 0 && has_none && one.titles.taken() == 0
    }

    /// How many titles wait for somebody to say which ones they are.
    pub fn unclear(&self) -> u64 {
        let all = self.all.iter().flatten().filter(|one| !one.waits());
        all.map(|one| number(one.titles.unclear())).sum()
    }

    /// The parts of its catalogue with films, or those with series.
    pub fn sections(&self, series: bool) -> impl Iterator<Item = &Section> {
        let all = self.sections.iter().flatten();
        all.filter(move |one| one.series == series)
    }

    /// What the sections of a title are called.
    pub fn sections_of(&self, offer: &Offer) -> Vec<&str> {
        let all = self.sections(offer.series);
        let of = all.filter(|one| offer.sections.contains(&one.key));
        of.map(|one| one.name.as_str()).collect()
    }

    /// What it offers of films or of series, section by section.
    pub fn shares(&self) -> Vec<Share> {
        let all = self.sections(self.series).map(|one| {
            let of = |some: i64| some as f64 / one.titles.max(1) as f64;
            Share {
                key: one.key.clone(),
                name: one.name.clone(),
                taken: one.taken.map(|some| count(number(some))),
                all: count(number(one.titles)),
                has: of(one.taken.unwrap_or_default()),
                soon: of(one.soon),
                waits: of(one.unclear),
            }
        });
        all.collect()
    }

    /// The same for everything together: what becomes of it, in words, and of
    /// how much.
    pub fn fates(&self) -> Vec<(Fate, &'static str, String)> {
        let told = self.overview.as_ref().and_then(|all| match self.series {
            true => all.series,
            false => all.films,
        });
        let titles = self.open().map(|one| one.titles).unwrap_or_default();
        // An older server does not tell what is on its way.
        let all = told.unwrap_or_else(|| titles.numbers(self.series));
        let some = all.taken + all.soon + all.unclear;
        let fates = [
            (Fate::Here, "In your libraries", all.taken),
            (Fate::Soon, "On their way", all.soon),
            (Fate::Unclear, "Need a decision", all.unclear),
            (Fate::Out, "Stay out", (all.all - some).max(0)),
        ];
        // Most of the time there is nothing on its way.
        let fates = fates.into_iter();
        let fates =
            fates.filter(|(fate, _, some)| *fate != Fate::Soon || *some > 0);
        fates
            .map(|(fate, words, some)| (fate, words, count(number(some))))
            .collect()
    }

    /// How often people have watched from the open one. Whoever does so now
    /// is counted a little later.
    pub fn often(&self, watched: &Watched) -> String {
        let is_busy = self.open().is_some_and(|one| !one.now.is_empty());
        match watched.times() {
            0 if is_busy => "Right now".into(),
            _ => watched.say(),
        }
    }

    /// Whether nobody has said yet where titles go of the kind that the
    /// catalogue shows. Somebody has to, before they can take one.
    pub fn lacks_library(&self) -> bool {
        !self.rules.has_library(self.catalogue.has_series())
    }

    /// The libraries that those can go to, and the one they would.
    pub fn libraries(&self) -> (Vec<(Uuid, String)>, Option<Uuid>) {
        let series = self.catalogue.has_series();
        let all = rules::fitting(series, &self.homes);
        let all = all.map(|one| (one.id, one.name.clone())).collect();
        (all, self.goes_into(series))
    }

    fn goes_into(&self, series: bool) -> Option<Uuid> {
        let chosen = self.catalogue.into;
        chosen.or_else(|| rules::only(series, &self.homes))
    }

    /// What to say where titles would be, while there are none.
    pub fn nothing(&self, clock: &Clock) -> (String, String) {
        let running = self.open().filter(|one| one.is_looked_through());
        if self.catalogue.is_narrowed() {
            let words = "Try fewer letters, or another section.";
            return ("Nothing fits".into(), words.into());
        }
        if let Some(one) = running {
            let words = "Its titles appear here in a moment.";
            return (one.row(clock).words, words.into());
        }
        let kind = match self.catalogue.has_series() {
            true => "It has no series",
            false => "It has no films",
        };
        let words = "What the last look through it has found appears here.";
        (kind.into(), words.into())
    }

    fn ground(&self) -> Ground<'_> {
        Ground {
            sections: self.sections.as_deref().unwrap_or_default(),
            languages: &self.languages,
            homes: &self.homes,
        }
    }

    /// Whether the open one has films and series as well.
    pub fn has_both(&self) -> bool {
        let titles = self.open().map(|one| one.titles);
        titles.is_some_and(|all| all.films > 0 && all.series > 0)
    }

    /// Every rule as it is written now.
    pub fn laws(&self) -> Vec<rules::Law> {
        self.rules.laws(self.ground())
    }

    /// The open rule, to write in.
    pub fn form(&self) -> Option<rules::Form<'_>> {
        self.rules.form(self.ground(), self.has_both())
    }

    /// What the bar below the rules says, once somebody has changed them.
    pub fn bar(&self) -> Option<rules::Bar> {
        self.rules.bar(&self.homes)
    }

    /// The same below a new source.
    pub fn first(&self) -> rules::Bar {
        self.rules.first(&self.homes)
    }

    /// What to say there instead of titles that would come in, if there are
    /// none.
    pub fn awaits(&self) -> Option<&'static str> {
        self.rules.awaits(&self.homes)
    }

    /// What nobody has saved yet about the rules of the open one.
    pub(crate) fn unsaved(&self) -> Option<String> {
        let one = self.of.and_then(|id| self.source(id))?;
        let changed = self.rules.is_changed();
        changed.then(|| {
            format!("What you changed about the rules of {}", one.name)
        })
    }

    /// Somebody wants to look into this one.
    pub(crate) fn choose(&mut self, source: Uuid) {
        self.chosen = Some(source);
    }

    /// Another part of the page is open, or the same once more. Returns what
    /// it has to ask.
    pub(crate) fn show(&mut self, tab: Tab) -> Vec<Request> {
        if self.part != Some(tab) {
            self.rules.tidy();
        }
        self.part = Some(tab).filter(|tab| tab.is_of_a_source());
        self.look_into();
        self.ask(true)
    }

    /// Shows what the open one offers of series, or of films.
    pub(crate) fn show_kind(&mut self, series: bool) -> Vec<Request> {
        self.series = series;
        let open = self.open();
        if open.is_some_and(|one| self.is_fresh(one)) {
            return self.rule(rules::Action::Begin(series));
        }
        Vec::new()
    }

    /// Shows these titles of the open one in its catalogue.
    pub(crate) fn show_titles(&mut self, asked: Asked) -> Vec<Request> {
        self.look_into();
        self.catalogue.turn_to(asked);
        self.show(Tab::Catalogue)
    }

    /// Turns to the open source, if everything here is about another one.
    fn look_into(&mut self) {
        let open = self.open().map(|one| (one.id, one.titles));
        let source = open.map(|(id, _)| id);
        if source != self.of {
            // What is on its way about the other one no longer matters.
            self.of = source;
            self.since = self.asked;
            self.overview = None;
            self.has_turned = false;
            self.sections = None;
            self.languages.clear();
            self.catalogue = Catalogue::of(open.map(|(_, titles)| titles));
            self.series = self.catalogue.has_series();
            let held = std::mem::take(&mut self.held).into_iter();
            if let Some(number) = self.rules.saving() {
                let held = held.map(|(series, one)| (number, series, one));
                self.behind.extend(held);
            }
            self.rules = Rules::default();
        }
    }

    /// Asks for what the open part of the page shows. `anew` is for whoever
    /// has just opened it.
    fn ask(&mut self, anew: bool) -> Vec<Request> {
        self.is_old = false;
        self.asked_at = self.clock.now_ms();
        let one = self.open().filter(|one| !one.waits());
        let Some((one, part)) = one.zip(self.part) else {
            return Vec::new();
        };
        let (source, is_fresh) = (one.id, self.is_fresh(one));
        let is_first = is_fresh && part == Tab::Sources;
        self.rules.is_shown = part == Tab::Taking || is_first;
        if is_first && !self.rules.is_opened() {
            self.rules.begin(self.series);
        }
        let ahead = self.clock.ahead_minutes();
        let asked = &mut self.asked;
        let mut asks = Asks { source, asked };
        let mut requests = Vec::new();
        if matches!(part, Tab::Sources | Tab::Viewers) {
            let route = format!("{OVERVIEW}?ahead={ahead}");
            requests.push(asks.get(About::Overview, &route).1);
        }
        if part != Tab::Viewers {
            requests.push(asks.get(About::Sections, SECTIONS).1);
            requests.extend(self.rules.ask(&mut asks));
        }
        if self.rules.is_shown {
            requests.push(asks.get(About::Languages, LANGUAGES).1);
        }
        if part == Tab::Catalogue && anew {
            requests.extend(self.catalogue.look(&mut asks));
        } else if part == Tab::Catalogue {
            requests.push(self.catalogue.count(&mut asks));
        }
        self.rules.turn_old();
        requests.extend(self.rule_looks());
        requests
    }

    /// Asks what the rules do, if somebody can see that.
    fn rule_looks(&mut self) -> Vec<Request> {
        let Some(source) = self.of else {
            return Vec::new();
        };
        let ground = Ground {
            sections: self.sections.as_deref().unwrap_or_default(),
            languages: &self.languages,
            homes: &self.homes,
        };
        let asked = &mut self.asked;
        self.rules.look(ground, &mut Asks { source, asked })
    }

    /// The server told which sources there are. Returns what to ask because
    /// of that.
    pub(crate) fn hear_all(&mut self, all: Vec<Origin>) -> Vec<Request> {
        let state = |one: &Origin| {
            let trouble = one.trouble.as_ref().map(|one| one.code.clone());
            let look = one.refresh.as_ref().map(|look| look.ended_at.clone());
            let now = one.now.clone();
            (one.titles, look, trouble, one.enabled, one.rules, now)
        };
        let was = self.of.and_then(|id| self.source(id));
        let was_running = was.is_some_and(Origin::is_looked_through);
        let plays = |one: &Origin| one.enabled && one.fault().is_none();
        let played = was.map(plays);
        let was = was.map(state);
        self.all = Some(all);
        if self.open().map(|one| one.id) != self.of {
            self.look_into();
            return self.ask(true);
        }
        let open = self.open();
        let is_over = was_running
            && open.is_some_and(|one| !one.is_looked_through())
            // Whoever went on to more titles keeps their place.
            && self.catalogue.is_at_its_beginning();
        let has_turned = played != open.map(plays);
        if was != open.map(state) {
            self.is_old = true;
        }
        self.has_turned |= has_turned;
        // What waits for it, or no longer does, should not take a while.
        match is_over || has_turned {
            true => self.ask(is_over),
            false => Vec::new(),
        }
    }

    /// Whether there is nothing to say about the open source but that it is
    /// switched off: nothing is wrong, and nothing waits for it.
    pub fn just_rests(&self) -> bool {
        let waits = self.overview.as_ref().and_then(|all| all.waits.as_ref());
        self.open().is_some_and(|one| one.fault().is_none())
            && !self.has_turned
            && waits.is_none_or(|all| all.titles.is_empty())
    }

    /// The libraries are known, or others than before.
    pub(crate) fn hear_libraries(&mut self, all: &Libraries) -> Vec<Request> {
        self.homes = rules::homes(all);
        // Only now somebody knows where the titles of a rule go.
        self.rule_looks()
    }

    /// Somebody does something in the catalogue.
    pub(crate) fn browse(&mut self, action: catalogue::Action) -> Vec<Request> {
        use catalogue::Action::{Decide, Many};
        let Some(source) = self.of else {
            return Vec::new();
        };
        let takes = matches!(action, Many(Some(true)) | Decide(_, Some(true)));
        let series = self.catalogue.has_series();
        let waits = takes && !self.rules.has_library(series);
        let asked = &mut self.asked;
        let mut asks = Asks { source, asked };
        let requests = self.catalogue.act(action, waits, &mut asks);
        if !waits {
            return requests;
        }
        let requests = requests.into_iter().map(|one| (series, one));
        self.held.extend(requests);
        // Whatever is being saved may say where they go.
        match self.rules.is_saving() {
            true => Vec::new(),
            false => self.release(),
        }
    }

    /// Lets those decisions go that have waited for a library. If there is
    /// still none for some of them, it is saved first.
    fn release(&mut self) -> Vec<Request> {
        let held = std::mem::take(&mut self.held).into_iter();
        let (go, stay): (Vec<_>, Vec<_>) =
            held.partition(|(series, _)| self.rules.has_library(*series));
        let mut requests: Vec<_> = go.into_iter().map(|(_, one)| one).collect();
        let Some((series, _)) = stay.first() else {
            return requests;
        };
        let library = self.goes_into(*series).zip(self.of);
        let add = library.and_then(|(library, source)| {
            let asked = &mut self.asked;
            let mut asks = Asks { source, asked };
            self.rules.add_library(*series, library, &mut asks)
        });
        self.held = stay;
        match add {
            Some(add) => requests.push(add),
            None => self.give_up(),
        }
        requests
    }

    /// The rules of a source that somebody has left are saved, or are not.
    /// Returns what they had decided there and what can go now.
    fn catch_up(
        &mut self,
        number: u64,
        rules: Option<Vec<Rule>>,
    ) -> Vec<Request> {
        let all = std::mem::take(&mut self.behind).into_iter();
        let (mine, others): (Vec<_>, Vec<_>) =
            all.partition(|(of, ..)| *of == number);
        self.behind = others;
        let rules = rules.unwrap_or_default();
        let has_library =
            |series: bool| rules.iter().any(|one| one.series == series);
        let mine = mine.into_iter().filter(|(_, one, _)| has_library(*one));
        mine.map(|(.., request)| request).collect()
    }

    /// Nobody can say where titles go, so the decisions to take them come to
    /// nothing.
    fn give_up(&mut self) {
        let now = self.clock.now_ms();
        for (_, request) in std::mem::take(&mut self.held) {
            match request.ask {
                Ask::Source(_, About::Decision(offer, take)) => {
                    self.catalogue.decided(offer, take, false, now);
                }
                Ask::Source(_, About::Many(take)) => {
                    self.catalogue.decided_many(take, None, now);
                }
                _ => {}
            }
        }
    }

    /// Asks how many titles are in each state, because somebody has just
    /// decided about some.
    fn count_anew(&mut self) -> Vec<Request> {
        let here = self.of.filter(|_| self.part == Some(Tab::Catalogue));
        let asked = &mut self.asked;
        let count = |source| self.catalogue.count(&mut Asks { source, asked });
        here.map(count).into_iter().collect()
    }

    /// Somebody looks at a title in the catalogue.
    pub(crate) fn look_at(&mut self, offer: Uuid) -> Vec<Request> {
        let Some(source) = self.of else {
            return Vec::new();
        };
        let asked = &mut self.asked;
        vec![self.catalogue.look_at(offer, &mut Asks { source, asked })]
    }

    /// Somebody does something about the rules.
    pub(crate) fn rule(&mut self, action: rules::Action) -> Vec<Request> {
        let Some(source) = self.of else {
            return Vec::new();
        };
        let ground = Ground {
            sections: self.sections.as_deref().unwrap_or_default(),
            languages: &self.languages,
            homes: &self.homes,
        };
        let asked = &mut self.asked;
        self.rules.act(action, ground, &mut Asks { source, asked })
    }

    /// Time went on. Asks for what somebody sees, once that may be another.
    pub(crate) fn news(&mut self, clock: Clock) -> Vec<Request> {
        self.clock = clock;
        let now = clock.now_ms();
        let Some((source, part)) = self.of.zip(self.part) else {
            return Vec::new();
        };
        let pause = if self.is_old { SOON } else { LATER };
        let mut requests = Vec::new();
        if now >= self.asked_at + pause {
            requests.extend(self.ask(false));
        }
        if part == Tab::Catalogue {
            let asked = &mut self.asked;
            let mut asks = Asks { source, asked };
            requests.extend(self.catalogue.news(now, &mut asks));
        }
        requests
    }

    /// Takes an answer about the open source.
    pub(crate) fn hear(
        &mut self,
        number: u64,
        about: About,
        answer: Answer,
    ) -> Heard {
        let tell = |text: String| Heard {
            told: Some(Told { text, wrong: false }),
            asks: Vec::new(),
        };
        let wrong = |why: String| Heard {
            told: Some(Told {
                text: format!("{why}."),
                wrong: true,
            }),
            asks: Vec::new(),
        };
        let now = self.clock.now_ms();
        if self.of.is_none() || number <= self.since {
            // Somebody went on to another source. Whatever they changed about
            // this one still has to work.
            if matches!(about, About::NewRules) {
                return match read(answer) {
                    Ok(rules) => Heard {
                        told: None,
                        asks: self.catch_up(number, Some(rules)),
                    },
                    Err(trouble) => {
                        self.catch_up(number, None);
                        wrong(trouble.message)
                    }
                };
            }
            let is_change =
                matches!(about, About::Decision(..) | About::Many(_));
            return match done(answer) {
                Err(trouble) if is_change => wrong(trouble.message),
                _ => Heard::default(),
            };
        }
        match about {
            // These say more than what to tell, so others hear of them.
            About::Form | About::Join | About::Trial | About::Viewers(_) => {}
            About::Overview => {
                self.overview = read(answer).ok().or(self.overview.take());
                self.has_turned = false;
            }
            About::Sections => {
                self.sections = read(answer).ok().or(self.sections.take());
            }
            About::Languages => {
                if let Ok(all) = read(answer) {
                    self.languages = all;
                }
            }
            About::Offers => self.catalogue.hear(number, read(answer)),
            About::Numbers => {
                self.catalogue.hear_numbers(number, read(answer));
            }
            About::Title => self.catalogue.hear_title(number, read(answer)),
            About::News => {
                let is_other =
                    read(answer).is_ok_and(|news| self.catalogue.update(news));
                let looked = self.catalogue.looked.as_ref();
                if let Some(id) = looked.map(|one| one.id).filter(|_| is_other)
                {
                    return Heard {
                        told: None,
                        asks: self.look_at(id),
                    };
                }
            }
            About::Decision(offer, take) => {
                let result = done(answer);
                let is_known = result.is_ok();
                self.catalogue.decided(offer, take, is_known, now);
                self.is_old = true;
                return match result {
                    Ok(_) => Heard {
                        told: None,
                        asks: self.count_anew(),
                    },
                    Err(trouble) => wrong(trouble.message),
                };
            }
            About::Many(take) => {
                let result = read::<Decided>(answer);
                let some = result.as_ref().ok().map(|one| one.titles);
                let told = self.catalogue.decided_many(take, some, now);
                self.is_old = true;
                return match (result, told) {
                    (Err(trouble), _) => wrong(trouble.message),
                    (_, Some(told)) => Heard {
                        asks: self.count_anew(),
                        ..tell(told)
                    },
                    _ => Heard::default(),
                };
            }
            About::Rules => {
                self.rules.hear(number, read(answer));
                let open = self.open();
                let is_fresh = open.is_some_and(|one| self.is_fresh(one));
                if is_fresh && self.part == Some(Tab::Sources) {
                    self.rules.begin(self.series);
                }
            }
            About::Preview => self.rules.foresee(number, read(answer)),
            About::Foreseen => self.rules.hear_titles(number, read(answer)),
            About::NewRules => {
                let result = read(answer);
                let why = result.as_ref().err().map(|one| one.message.clone());
                let (is_here, is_extra) = self.rules.saved(number, result);
                self.is_old = true;
                if why.is_some() && is_extra {
                    self.give_up();
                }
                let mut asks = self.release();
                let told = match why {
                    None if is_extra => None,
                    None => {
                        asks.extend(self.rule_looks());
                        let words =
                            "Applied. Titles come and go within minutes";
                        tell(words.into()).told
                    }
                    // The page says it beside the button.
                    Some(_) if is_here && !is_extra => None,
                    Some(why) => wrong(why).told,
                };
                return Heard { told, asks };
            }
        }
        Heard {
            told: None,
            asks: self.rule_looks(),
        }
    }

    /// The source that was not there before.
    pub(crate) fn newest(&self, all: &[Origin]) -> Option<Uuid> {
        let mut ids = all.iter().map(|one| one.id);
        ids.find(|id| self.source(*id).is_none())
    }

    /// Where the artwork is that somebody sees here.
    pub(crate) fn pictures(&self) -> impl Iterator<Item = &String> {
        let part = self.part;
        let only = move |tab| move |_: &&String| part == Some(tab);
        let overview = self.overview.iter().flat_map(|all| {
            let watched = all.watched.titles.iter().map(|one| &one.title);
            let waits = all.waits.iter().flat_map(|one| &one.titles);
            let titles = all.newest.iter().chain(watched).chain(waits);
            let unclear =
                all.unclear.iter().filter_map(|one| one.cover.as_ref());
            titles.filter_map(|one| one.poster.as_ref()).chain(unclear)
        });
        let listed = self.catalogue.offers().iter();
        let listed = listed.filter_map(|one| one.cover.as_ref());
        let details = self.catalogue.looked.iter();
        let details = details.filter_map(|one| one.details.as_ref());
        let details = details.filter_map(|one| one.backdrop.as_ref());
        let foreseen = self.rules.titles().iter();
        let foreseen = foreseen.filter_map(|one| one.cover.as_ref());
        overview
            .filter(only(Tab::Sources))
            .chain(listed.chain(details).filter(only(Tab::Catalogue)))
            .chain(foreseen.filter(|_| self.rules.is_shown))
    }
}
