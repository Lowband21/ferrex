//! What the console makes of sources: systems of other people, such as a
//! provider, whose titles can play here. What the server tells about them is
//! in [`crate::origins`].

pub mod catalogue;
pub mod draft;
pub mod identity;
pub mod rules;
pub mod shown;
pub mod viewers;

use crate::{
    Mood,
    ask::{Answer, Ask, Method, Request, done, read},
    clock::{Clock, count},
    desk::Message,
    libraries::Libraries,
    origins::{Offer, Origin, SECTIONS, Section, Titles},
    page::Tab,
    review::Told,
};
use catalogue::Catalogue;
use rules::Rules;
use uuid::Uuid;
use viewers::Viewers;

/// What a request about one source is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum About {
    /// To connect it, or to change it.
    Form,
    /// To use an invitation of a friend's server.
    Join,
    /// Whether it works, before anything is saved.
    Trial,
    /// The parts of its catalogue.
    Sections,
    /// Titles in it.
    Offers,
    /// What became of titles that somebody has decided about.
    News,
    /// Whether to take a title, which counts more than any rule, and which
    /// one it is, by its number at TMDB.
    Decision(Uuid, Option<bool>, Option<u64>),
    /// Titles that an entry could be.
    Titles,
    /// What is taken from it by itself.
    Rules,
    /// What other rules would take.
    Preview,
    /// To save them.
    NewRules,
    /// Who may watch from this source.
    Viewers(Uuid),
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
    /// The one that somebody chose to look into.
    chosen: Option<Uuid>,
    /// The open part of the page, if it is about that one.
    part: Option<Tab>,
    /// The source that everything below is about.
    of: Option<Uuid>,
    /// Counts the questions, to tell a late answer from one that matters.
    asked: u64,
    sections: Option<Vec<Section>>,
    /// The question about them that has no answer yet.
    waits: Option<u64>,
    /// What it offers.
    pub catalogue: Catalogue,
    /// What is taken from it by itself.
    pub rules: Rules,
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

    /// The parts of its catalogue with films, or those with series.
    pub fn sections(&self, series: bool) -> impl Iterator<Item = &Section> {
        let all = self.sections.iter().flatten();
        all.filter(move |one| one.series == series)
    }

    /// What the sections of a title are called.
    pub fn sections_of(&self, offer: &Offer) -> Vec<&str> {
        let all = self.sections(self.catalogue.has_series());
        let of = all.filter(|one| offer.sections.contains(&one.key));
        of.map(|one| one.name.as_str()).collect()
    }

    /// Those that let this server in.
    fn connected(&self) -> impl Iterator<Item = &Origin> {
        self.all.iter().flatten().filter(|one| !one.is_asked())
    }

    /// `2 sources are connected`. A friend who has not agreed yet does not
    /// count.
    pub fn summary(&self) -> String {
        match self.connected().count() as u64 {
            0 => format!("{} yet", shown::NONE),
            1 => "1 source is connected".to_owned(),
            some => format!("{} sources are connected", count(some)),
        }
    }

    /// `They bring 653 films and 3,411 episodes`, once something is taken.
    pub fn brings(&self) -> Option<String> {
        let all = || self.connected().map(|one| one.titles);
        let taken = Titles {
            films_taken: all().map(|one| one.films_taken).sum(),
            episodes_taken: all().map(|one| one.episodes_taken).sum(),
            ..Titles::default()
        };
        let they = if all().count() == 1 {
            "It brings"
        } else {
            "They bring"
        };
        let some = taken != Titles::default();
        some.then(|| format!("{they} {}", taken.taken()))
    }

    /// How a title stands, and whether that is as it should be.
    pub fn status(&self, offer: &Offer) -> (&'static str, Mood) {
        offer.status(!self.lacks_library())
    }

    /// Whether nobody has said yet where titles go of the kind that the
    /// catalogue shows. Then nothing comes of a decision to take one.
    pub fn lacks_library(&self) -> bool {
        !self.rules.has_library(self.catalogue.has_series())
    }

    /// Why a title does not get into the library as it is, and what to do.
    pub fn hinders(&self, offer: &Offer) -> Option<(String, Option<Message>)> {
        if offer.waits_for_title() {
            let words = "Several titles fit its name, or none. Choosing the \
                         right one lets it in.";
            return Some((words.into(), None));
        }
        if offer.is_taken || offer.take == Some(false) {
            return None;
        }
        let kind = rules::heading(self.catalogue.has_series());
        let rules = self.of.map(|id| Message::OpenSource(id, Tab::Taking));
        self.lacks_library().then(|| {
            let words = format!(
                "{kind} that you take from here need a library to go to. A \
                 rule says which one, even if it takes nothing by itself."
            );
            (words, rules)
        })
    }

    /// What to say where titles would be, while there are none.
    pub fn nothing(&self, clock: &Clock) -> (String, String) {
        let running = self.open().filter(|one| one.is_looked_through());
        if let Some(one) = running {
            let words = "Its titles appear here when that is done.";
            return (one.status(clock).0, words.into());
        }
        if self.catalogue.is_narrowed() {
            let words = "Try fewer letters, or another section.";
            return ("Nothing fits".into(), words.into());
        }
        let kind = match self.catalogue.has_series() {
            true => "It has no series",
            false => "It has no films",
        };
        let words = "What the last look through it has found appears here.";
        (kind.into(), words.into())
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
        let is_about_one = matches!(tab, Tab::Catalogue | Tab::Taking);
        self.part = is_about_one.then_some(tab);
        self.look_into()
    }

    fn look_into(&mut self) -> Vec<Request> {
        let open = self.open().map(|one| (one.id, one.titles));
        let source = open.map(|(id, _)| id);
        if source != self.of {
            // What is on its way about another one no longer matters.
            self.of = source;
            self.sections = None;
            self.waits = None;
            self.catalogue = Catalogue::of(open.map(|(_, titles)| titles));
            self.rules = Rules::default();
        }
        let (Some(source), Some(part)) = (source, self.part) else {
            return Vec::new();
        };
        let asked = &mut self.asked;
        let mut asks = Asks { source, asked };
        let (number, sections) = asks.get(About::Sections, SECTIONS);
        self.waits = Some(number);
        let mut requests = vec![sections, self.rules.ask(&mut asks)];
        if part == Tab::Catalogue {
            requests.push(self.catalogue.look(&mut asks));
        }
        requests
    }

    /// The server told which sources there are. Returns what to ask because
    /// of that.
    pub(crate) fn hear_all(&mut self, all: Vec<Origin>) -> Vec<Request> {
        let was = self.of.and_then(|id| self.source(id));
        let was_running = was.is_some_and(Origin::is_looked_through);
        self.all = Some(all);
        let open = self.open();
        let is_new = open.map(|one| one.id) != self.of;
        let is_over = was_running
            && open.is_some_and(|one| !one.is_looked_through())
            // Whoever went on to more titles keeps their place.
            && self.catalogue.is_at_its_beginning();
        if self.part.is_some() && (is_new || is_over) {
            self.look_into()
        } else {
            Vec::new()
        }
    }

    /// Somebody does something in the catalogue.
    pub(crate) fn browse(&mut self, action: catalogue::Action) -> Vec<Request> {
        let Some(source) = self.of else {
            return Vec::new();
        };
        let asked = &mut self.asked;
        let request = self.catalogue.act(action, &mut Asks { source, asked });
        request.into_iter().collect()
    }

    /// Somebody looks at a title in the catalogue.
    pub(crate) fn look_at(&mut self, offer: Uuid) -> Vec<Request> {
        let Some(source) = self.of else {
            return Vec::new();
        };
        let asked = &mut self.asked;
        let mut asks = Asks { source, asked };
        let request = self.catalogue.look_at(offer, &mut asks);
        request.into_iter().collect()
    }

    /// Takes titles that an entry could be. Returns what to ask because of
    /// that.
    pub(crate) fn hear_titles(
        &mut self,
        number: u64,
        answer: Answer,
    ) -> Vec<Request> {
        let Some(source) = self.of else {
            return Vec::new();
        };
        let asked = &mut self.asked;
        let mut asks = Asks { source, asked };
        let identity = &mut self.catalogue.identity;
        let request = identity.hear(number, read(answer), &mut asks);
        request.into_iter().collect()
    }

    /// Where the artwork is that somebody sees here.
    pub(crate) fn pictures(&self) -> impl Iterator<Item = &String> {
        self.catalogue.identity.pictures()
    }

    /// Somebody does something about the rules. The libraries say where
    /// titles can go.
    pub(crate) fn rule(
        &mut self,
        action: rules::Action,
        libraries: Option<&Libraries>,
    ) -> Vec<Request> {
        let Some(source) = self.of else {
            return Vec::new();
        };
        let asked = &mut self.asked;
        let mut asks = Asks { source, asked };
        let request = self.rules.act(action, libraries, &mut asks);
        request.into_iter().collect()
    }

    /// Time went on. Asks what became of the last decisions, while somebody
    /// can see it.
    pub(crate) fn news(&mut self, now: i64) -> Option<Request> {
        let source = self.of?;
        self.part.filter(|part| *part == Tab::Catalogue)?;
        let asked = &mut self.asked;
        self.catalogue.news(now, &mut Asks { source, asked })
    }

    /// Takes an answer about the open source. Returns what to tell.
    pub(crate) fn hear(
        &mut self,
        number: u64,
        about: About,
        answer: Answer,
        now: i64,
    ) -> Option<Told> {
        let wrong = |why: String| {
            let text = format!("{why}.");
            Some(Told { text, wrong: true })
        };
        match about {
            // These say more than what to tell, so others hear of them.
            About::Form
            | About::Join
            | About::Trial
            | About::Titles
            | About::Viewers(_) => {}
            About::Sections if self.waits == Some(number) => {
                self.waits = None;
                self.sections = read(answer).ok().or(self.sections.take());
            }
            About::Sections => {}
            About::Offers => self.catalogue.hear(number, read(answer)),
            About::News => {
                if let Ok(news) = read(answer) {
                    self.catalogue.update(news);
                }
            }
            About::Decision(offer, take, tmdb) => {
                let result = done(answer);
                let is_known = result.is_ok();
                let all = &mut self.catalogue;
                let name = all.decided(offer, take, tmdb, is_known, now);
                if let Err(trouble) = result {
                    return wrong(trouble.message);
                }
                return name.map(|name| Told {
                    text: format!("It is {name} now"),
                    wrong: false,
                });
            }
            About::Rules => self.rules.hear(number, read(answer)),
            About::Preview => self.rules.foresee(number, read(answer)),
            About::NewRules => {
                let result = read(answer);
                let why = result.as_ref().err().map(|one| one.message.clone());
                let is_here = self.rules.saved(number, result);
                return match (why, is_here) {
                    (None, _) => Some(Told {
                        text: "Saved. Titles come and go in the next minutes"
                            .into(),
                        wrong: false,
                    }),
                    // The page says it beside the button.
                    (Some(_), true) => None,
                    (Some(why), false) => wrong(why),
                };
            }
        }
        None
    }

    /// The source that was not there before.
    pub(crate) fn newest(&self, all: &[Origin]) -> Option<Uuid> {
        let mut ids = all.iter().map(|one| one.id);
        ids.find(|id| self.source(*id).is_none())
    }
}
