//! What a source offers, as somebody looks through it.

use super::{About, Asks, identity::Identity};
use crate::{
    ask::{Method, Request, Trouble},
    origins::{Asked, Decision, OFFER, OFFERS, Offer, Only, Titles},
};
use std::collections::BTreeSet;
use uuid::Uuid;

/// So many titles come at once. If there are fewer, that was the end.
const PAGE: usize = 100;
/// The server has mostly done by then what somebody decided, in milliseconds.
const SOON: i64 = 3_000;
/// Nobody looks longer than that what became of it.
const LONG: i64 = 60_000;

/// What somebody does in a catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Shows series instead of films.
    Series(bool),
    /// Shows one section by its key, or all.
    Section(Option<String>),
    /// Shows titles in a certain state, or all.
    Only(Option<Only>),
    /// Shows titles with these words.
    Find(String),
    /// Shows more of them.
    More,
    /// Takes a title or leaves it out, whatever the rules say. Without a
    /// decision they count again.
    Decide(Uuid, Option<bool>),
    /// Looks for the title that an entry really is, or no longer.
    Another(Uuid, bool),
    /// Something was typed into the search for it.
    Words(String),
    /// Looks for titles with that.
    Search,
    /// Says which title an entry is, by its number at TMDB.
    Is(Uuid, u64),
}

/// The titles that fit what somebody looks for.
#[derive(Debug, Default)]
pub struct Catalogue {
    asked: Asked,
    offers: Vec<Offer>,
    more: bool,
    /// The question that has no answer yet.
    waits: Option<u64>,
    trouble: Option<String>,
    /// Titles whose decision is on its way to the server.
    deciding: BTreeSet<Uuid>,
    /// Those whose decision it still has to carry out.
    open: BTreeSet<Uuid>,
    /// When to look what became of them, and until when.
    look_at: i64,
    look_until: i64,
    /// Which title an entry is, as somebody looks for it.
    pub identity: Identity,
}

impl Catalogue {
    /// The catalogue of a source that has so much.
    pub(super) fn of(titles: Option<Titles>) -> Self {
        let only_series =
            |titles: Titles| titles.films == 0 && titles.series > 0;
        Self {
            asked: Asked {
                series: titles.is_some_and(only_series),
                ..Asked::default()
            },
            ..Self::default()
        }
    }

    /// The titles that fit, by their names.
    pub fn offers(&self) -> &[Offer] {
        &self.offers
    }

    /// The one with this id.
    pub fn offer(&self, id: Uuid) -> Option<&Offer> {
        self.offers.iter().find(|one| one.id == id)
    }

    /// Whether it shows series instead of films.
    pub fn has_series(&self) -> bool {
        self.asked.series
    }

    /// The section that it shows, by its key, unless it shows all.
    pub fn section(&self) -> Option<&str> {
        self.asked.section.as_deref()
    }

    /// The state that the titles are in, unless any will do.
    pub fn only(&self) -> Option<Only> {
        self.asked.only
    }

    /// The words that they have to have.
    pub fn words(&self) -> &str {
        self.asked.words.as_deref().unwrap_or_default()
    }

    /// Whether somebody looks for some of them only.
    pub fn is_narrowed(&self) -> bool {
        let Asked { section, only, .. } = &self.asked;
        section.is_some() || only.is_some() || !self.words().is_empty()
    }

    /// Whether there are more to ask for.
    pub fn has_more(&self) -> bool {
        self.more
    }

    /// Whether some are on their way.
    pub fn is_waiting(&self) -> bool {
        self.waits.is_some()
    }

    /// Why the last question has no answer.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Whether a decision about a title is on its way.
    pub fn is_deciding(&self, id: Uuid) -> bool {
        self.deciding.contains(&id)
    }

    /// The word on the button for whoever knows better which title an entry
    /// is, and what it does. Until anybody knows that at all, there is
    /// nothing to go back to.
    pub fn turn(&self, offer: &Offer) -> Option<(&'static str, Action)> {
        let is_open = self.identity.is_open(offer.id);
        let word = match (is_open, offer.waits_for_title()) {
            (true, true) => return None,
            (true, false) => "Leave it as it is",
            (false, true) => "Choose its title",
            (false, false) => "It is another title",
        };
        Some((word, Action::Another(offer.id, !is_open)))
    }

    /// Somebody looks at an entry. If nobody knows which title it is, that is
    /// the first thing to find out.
    pub(super) fn look_at(
        &mut self,
        id: Uuid,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        let mut all = self.offers.iter();
        let offer = all.find(|one| one.id == id);
        match offer.filter(|one| one.waits_for_title()) {
            Some(offer) => self.identity.open(offer, asks),
            None => {
                self.identity.close();
                None
            }
        }
    }

    /// Whether nobody has gone on to more titles yet.
    pub(super) fn is_at_its_beginning(&self) -> bool {
        self.offers.len() <= PAGE
    }

    pub(super) fn act(
        &mut self,
        action: Action,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        let before = self.asked.clone();
        match action {
            Action::Series(series) => {
                // Each has sections of its own.
                if series != self.asked.series {
                    self.asked.section = None;
                }
                self.asked.series = series;
            }
            Action::Section(section) => self.asked.section = section,
            Action::Only(only) => self.asked.only = only,
            Action::Find(words) => {
                self.asked.words = Some(words).filter(|one| !one.is_empty());
            }
            Action::More if self.more && self.waits.is_none() => {
                return Some(self.ask(asks));
            }
            Action::More => return None,
            Action::Decide(id, take) => {
                return self.decide(id, take, None, asks);
            }
            Action::Another(id, true) => {
                let offer = self.offers.iter().find(|one| one.id == id)?;
                return self.identity.open(offer, asks);
            }
            Action::Another(_, false) => {
                self.identity.close();
                return None;
            }
            Action::Words(words) => {
                self.identity.write(words);
                return None;
            }
            Action::Search => return self.identity.search(asks),
            Action::Is(id, tmdb) => {
                // What was decided about it before still counts.
                let take = self.offer(id)?.take;
                return self.decide(id, take, Some(tmdb), asks);
            }
        }
        (self.asked != before).then(|| self.look(asks))
    }

    /// Asks for the first titles that fit.
    pub(super) fn look(&mut self, asks: &mut Asks<'_>) -> Request {
        self.offers.clear();
        self.more = false;
        self.ask(asks)
    }

    fn ask(&mut self, asks: &mut Asks<'_>) -> Request {
        let last = self.offers.last().map(|one| one.id);
        let (number, request) = asks.get(About::Offers, &self.address(last));
        self.waits = Some(number);
        self.trouble = None;
        request
    }

    /// Where the titles are that come after this one.
    fn address(&self, after: Option<Uuid>) -> String {
        let after = after.map(|id| id.to_string());
        let words = Some(self.words().trim()).filter(|one| !one.is_empty());
        let mut path = format!("{OFFERS}?series={}", self.asked.series);
        for (name, value) in [
            ("section", self.section()),
            ("only", self.only().map(Only::name)),
            ("words", words),
            ("after", after.as_deref()),
        ] {
            if let Some(value) = value {
                path += &format!("&{name}={}", crate::escape(value));
            }
        }
        path
    }

    pub(super) fn hear(
        &mut self,
        number: u64,
        titles: Result<Vec<Offer>, Trouble>,
    ) {
        // Somebody already looks for something else.
        if self.waits != Some(number) {
            return;
        }
        self.waits = None;
        match titles {
            Ok(titles) => {
                self.more = titles.len() >= PAGE;
                self.offers.extend(titles);
            }
            Err(trouble) => self.trouble = Some(trouble.message),
        }
    }

    fn decide(
        &mut self,
        id: Uuid,
        take: Option<bool>,
        tmdb: Option<u64>,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        if !self.deciding.insert(id) {
            return None;
        }
        let about = About::Decision(id, take, tmdb);
        let route = OFFER.replace("{offer}", &id.to_string());
        let body = serde_json::to_string(&Decision { take, tmdb }).ok();
        Some(asks.send(about, Method::Put, &route, body).1)
    }

    /// The server knows of a decision, or not. Until it is carried out, the
    /// title stays where it is. Returns what an entry is called now that
    /// somebody has said so.
    pub(super) fn decided(
        &mut self,
        id: Uuid,
        take: Option<bool>,
        tmdb: Option<u64>,
        is_known: bool,
        now: i64,
    ) -> Option<String> {
        self.deciding.remove(&id);
        let mut all = self.offers.iter_mut();
        let offer = all.find(|one| one.id == id).filter(|_| is_known)?;
        offer.take = take;
        self.open.insert(id);
        (self.look_at, self.look_until) = (now + SOON, now + LONG);
        let tmdb = tmdb?;
        offer.is_doubtful = false;
        offer.tmdb_id = i64::try_from(tmdb).ok();
        let name = self.identity.name_of(tmdb);
        self.identity.close();
        name
    }

    /// Asks what became of a decision, once it is time for that.
    pub(super) fn news(
        &mut self,
        now: i64,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        let is_time = (self.look_at..self.look_until).contains(&now);
        if !is_time || !self.deciding.is_empty() {
            return None;
        }
        let mut all = self.offers.iter();
        let at = all.position(|one| self.open.contains(&one.id))?;
        self.look_at = now + SOON;
        // The titles that came along with it are asked for once more.
        let first = at / PAGE * PAGE;
        let before = first.checked_sub(1).map(|at| self.offers[at].id);
        Some(asks.get(About::News, &self.address(before)).1)
    }

    /// Some of the titles as they are now.
    pub(super) fn update(&mut self, news: Vec<Offer>) {
        // What is on its way to the server is newer than that.
        if !self.deciding.is_empty() {
            return;
        }
        for new in news {
            if new.take == Some(new.is_taken) || new.is_doubtful {
                self.open.remove(&new.id);
            }
            let mut all = self.offers.iter_mut();
            if let Some(known) = all.find(|one| one.id == new.id) {
                *known = new;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ask::Ask,
        origins::{Origin, Section},
        page::Tab,
        sample,
        sources::SourcesDesk,
    };

    /// A desk with the catalogue of the first source, and what it asked.
    fn desk() -> (SourcesDesk, Vec<Request>) {
        let mut desk = SourcesDesk::default();
        assert_eq!(desk.show(Tab::Catalogue), [], "nobody knows a source yet");
        let requests = desk.hear_all(sample::origins());
        (desk, requests)
    }

    fn answer(
        desk: &mut SourcesDesk,
        request: Request,
        data: &impl serde::Serialize,
    ) {
        let Ask::Source(number, about) = request.ask else {
            panic!("{request:?}")
        };
        let answer = Ok((200, sample::answer(data)));
        assert_eq!(desk.hear(number, about, answer, 0), None);
    }

    /// As many titles as somebody wants, from this number on.
    fn titles(from: u128, count: usize) -> Vec<Offer> {
        let heat = sample::offers().remove(0);
        let all = (from..).take(count).map(|id| Offer {
            id: Uuid::from_u128(id),
            take: None,
            is_taken: false,
            ..heat.clone()
        });
        all.collect()
    }

    fn act(desk: &mut SourcesDesk, action: Action) -> Request {
        desk.browse(action).pop().expect("a request")
    }

    #[test]
    fn only_the_latest_question_about_titles_counts() {
        let (mut desk, mut requests) = desk();
        let all = requests.pop().unwrap();
        assert!(all.path.ends_with("/offers?series=false"), "{}", all.path);
        let find = act(&mut desk, Action::Find(" he & at ".into()));
        assert!(find.path.ends_with("&words=he%20%26%20at"), "{}", find.path);
        assert_eq!(desk.browse(Action::Find(" he & at ".into())), []);
        answer(&mut desk, all, &titles(1, 3));
        assert_eq!(desk.catalogue.offers(), [], "nobody asks that any more");
        answer(&mut desk, find, &titles(1, 100));

        let more = act(&mut desk, Action::More);
        let last = Uuid::from_u128(100);
        assert!(more.path.ends_with(&format!("&after={last}")));
        assert_eq!(desk.browse(Action::More), [], "one page at a time");
        answer(&mut desk, more, &titles(101, 7));
        assert_eq!(desk.catalogue.offers().len(), 107);
        assert!(!desk.catalogue.has_more());

        // Films and series have sections of their own.
        act(&mut desk, Action::Section(Some("4".into())));
        let series = act(&mut desk, Action::Series(true));
        assert!(!series.path.contains("section"), "{}", series.path);
        assert!(series.path.contains("words="), "{}", series.path);
    }

    #[test]
    fn what_became_of_a_decision_is_seen_without_asking() {
        let (mut desk, mut requests) = desk();
        let id = Uuid::from_u128(102);
        answer(&mut desk, requests.pop().unwrap(), &titles(1, 100));
        let more = act(&mut desk, Action::More);
        answer(&mut desk, more, &titles(101, 5));
        let take = act(&mut desk, Action::Decide(id, Some(true)));
        assert_eq!(take.body.as_deref(), Some(r#"{"take":true}"#));
        assert!(desk.catalogue.is_deciding(id));
        assert_eq!(desk.browse(Action::Decide(id, None)), [], "one at a time");
        answer(&mut desk, take, &());
        let known = |desk: &SourcesDesk| {
            let one = desk.catalogue.offer(id).unwrap();
            (one.take, one.is_taken)
        };
        assert_eq!(known(&desk), (Some(true), false));

        assert_eq!(desk.news(SOON - 1), None);
        let news = desk.news(SOON).unwrap();
        let before = Uuid::from_u128(100);
        assert!(news.path.ends_with(&format!("&after={before}")));
        assert_eq!(desk.news(SOON), None, "that is on its way");
        let mut page = titles(101, 5);
        (page[1].take, page[1].is_taken) = (Some(true), true);
        answer(&mut desk, news, &page);
        assert_eq!(known(&desk), (Some(true), true));
        assert_eq!(desk.catalogue.offers().len(), 105);
        assert_eq!(desk.news(3 * SOON), None, "it is done");
    }

    #[test]
    fn an_entry_that_nobody_can_name_gets_its_title() {
        let (mut desk, mut requests) = desk();
        let all = sample::offers();
        answer(&mut desk, requests.pop().unwrap(), &all);
        let (heat, fall) = (all[0].id, all[3].id);
        assert_eq!(desk.look_at(heat), [], "that one is clear");
        let look = desk.look_at(fall).pop().unwrap();
        let words = "/titles?for=The%20Fall%20%282008%29";
        assert!(look.path.ends_with(words), "{}", look.path);
        let offer = desk.catalogue.offer(fall).unwrap();
        assert_eq!(desk.catalogue.turn(offer), None, "it comes first");

        // Whoever goes through many only asks about the one where they stop.
        assert_eq!(desk.look_at(heat), []);
        assert_eq!(desk.look_at(fall), []);
        let hear = |desk: &mut SourcesDesk, request: Request| {
            let Ask::Source(number, About::Titles) = request.ask else {
                panic!("{request:?}")
            };
            let found = Ok((200, sample::answer(&sample::titles())));
            desk.hear_titles(number, found)
        };
        let again = hear(&mut desk, look).pop().unwrap();
        assert_eq!(desk.catalogue.identity.found(), None, "it was too late");
        assert_eq!(hear(&mut desk, again), []);
        let found = desk.catalogue.identity.found().unwrap();
        assert_eq!(found, sample::titles());

        let is = act(&mut desk, Action::Is(fall, 14_784));
        let body = r#"{"take":null,"tmdb":14784}"#;
        assert_eq!(is.body.as_deref(), Some(body));
        let Ask::Source(number, about) = is.ask else {
            panic!()
        };
        let done = Ok((200, sample::answer(&())));
        let told = desk.hear(number, about, done, 0).unwrap();
        assert_eq!(told.text, "It is The Fall (2006) now");
        let offer = desk.catalogue.offer(fall).unwrap();
        assert!(!offer.waits_for_title() && offer.tmdb_id == Some(14_784));
        assert!(!desk.catalogue.identity.is_open(fall));

        // Somebody may know better than Ferrex as well.
        let other = Action::Another(heat, true);
        assert!(act(&mut desk, other).path.contains("for=Heat"));
        assert_eq!(desk.browse(Action::Words(" 949 ".into())), []);
        let search = act(&mut desk, Action::Search);
        assert!(search.path.ends_with("?for=949"), "{}", search.path);
    }

    #[test]
    fn a_catalogue_fills_when_the_first_look_through_it_ends() {
        let mut desk = SourcesDesk::default();
        let mut all: Vec<Origin> = sample::origins();
        all.remove(0);
        let source = all[0].id;
        assert!(all[0].is_looked_through());
        desk.show(Tab::Catalogue);
        let first = desk.hear_all(all.clone());
        assert_eq!(first.len(), 3, "its sections, rules and titles");
        for request in first {
            assert!(request.path.contains(&source.to_string()));
            match request.ask {
                Ask::Source(_, About::Sections) => {
                    answer(&mut desk, request, &Vec::<Section>::new());
                }
                _ => answer(&mut desk, request, &Vec::<Offer>::new()),
            }
        }
        assert_eq!(desk.hear_all(all.clone()), [], "it still goes on");
        let refresh = all[0].refresh.as_mut().unwrap();
        refresh.ended_at = Some(refresh.began_at.clone());
        assert_eq!(desk.hear_all(all.clone()).len(), 3);
        assert_eq!(desk.hear_all(all), [], "once is enough");
    }
}
