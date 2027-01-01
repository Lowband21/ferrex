//! What a source offers, as somebody looks through it and chooses.

use super::{
    About, Asks,
    shown::{kind, number},
};
use crate::{
    ask::{Method, Request, Trouble},
    clock::count,
    origins::{
        About as Details, Asked, Decision, Many, NUMBERS, Numbers, OFFER,
        OFFERS, Offer, Only, Standing, Title, Titles, Why,
    },
};
use std::collections::BTreeSet;
use uuid::Uuid;

/// So many titles come at once. If there are fewer, that was the end.
pub(crate) const PAGE: usize = 100;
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
    /// Shows those alone that this keeps out, or all.
    Why(Option<Why>),
    /// Shows the newest first, or goes by title.
    Newest(bool),
    /// Shows titles with these words.
    Find(String),
    /// Shows more of them.
    More,
    /// Chooses a title, or no longer.
    Tick(Uuid, bool),
    /// Chooses everything that fits, also what nobody sees yet.
    All,
    /// Chooses nothing.
    Clear,
    /// Says which library titles go to, where no rule says that.
    Into(Uuid),
    /// Takes those that are chosen or leaves them out, whatever the rules
    /// say. Without a decision they count again.
    Many(Option<bool>),
    /// Decides the same about one title.
    Decide(Uuid, Option<bool>),
}

/// The titles that somebody has chosen to decide about.
#[derive(Debug, Clone, Default)]
struct Picks {
    /// Everything that fits, and not these.
    all: bool,
    some: BTreeSet<Uuid>,
}

impl Picks {
    fn has(&self, id: Uuid) -> bool {
        self.all != self.some.contains(&id)
    }

    fn tick(&mut self, id: Uuid, on: bool) {
        if on == self.all {
            self.some.remove(&id);
        } else {
            self.some.insert(id);
        }
    }

    fn is_empty(&self) -> bool {
        !self.all && self.some.is_empty()
    }
}

/// What a decision is about that is on its way to the server.
#[derive(Debug)]
struct Sent {
    picks: Picks,
    /// What they were chosen from.
    from: Asked,
}

/// What the bar below the titles says about those that are chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    /// `3 films chosen`.
    pub title: String,
    /// `Choose all 1,840`, unless they are.
    pub all: Option<String>,
    /// `Take 3 films`.
    pub take: String,
}

/// The title that the details are about.
#[derive(Debug)]
pub(super) struct Looked {
    pub(super) id: Uuid,
    pub(super) offer: Option<Offer>,
    pub(super) details: Option<Details>,
    /// The question about it that has no answer yet.
    waits: Option<u64>,
}

/// The titles that fit what somebody looks for.
#[derive(Debug, Default)]
pub struct Catalogue {
    asked: Asked,
    offers: Vec<Offer>,
    more: bool,
    /// The question that has no answer yet, and whether it is about the
    /// first titles that fit.
    waits: Option<(u64, bool)>,
    trouble: Option<String>,
    /// How many fit, in each state.
    numbers: Option<Numbers>,
    counts: Option<u64>,
    picks: Picks,
    /// Where titles go, if somebody had to say so.
    pub(super) into: Option<Uuid>,
    /// Titles whose decision is on its way to the server.
    deciding: BTreeSet<Uuid>,
    /// The one about several, if it is.
    sent: Option<Sent>,
    /// Those whose decision it still has to carry out.
    open: BTreeSet<Uuid>,
    /// When to look what became of them, and until when.
    look_at: i64,
    look_until: i64,
    pub(super) looked: Option<Looked>,
}

/// What counts more than what somebody chooses here.
pub const COUNTS: &str = "This counts more than the rules.";

impl Asked {
    /// Every title of a kind, the newest first.
    pub fn newest(series: bool) -> Self {
        Self {
            series,
            newest: true,
            ..Self::default()
        }
    }

    /// What finds a title of a catalogue in it.
    pub fn of(offer: &Offer) -> Self {
        Self {
            words: Some(offer.title.clone()),
            ..Self::newest(offer.series)
        }
    }

    /// What finds a title of a library in the catalogue that it came from,
    /// where it can have another name.
    pub fn like(title: &Title) -> Self {
        let name = title.listed.as_ref().unwrap_or(&title.title);
        Self {
            words: Some(name.clone()),
            ..Self::newest(title.series)
        }
    }
}

impl Offer {
    /// Somebody has decided about it. The server carries that out a moment
    /// later.
    fn decide(&mut self, take: Option<bool>) {
        self.take = take;
        self.standing = match (self.standing, take) {
            (Some(Standing::In { .. } | Standing::Unclear), Some(true))
            | (Some(Standing::In { .. }), Some(false))
            | (None, _)
            | (_, None) => self.standing,
            (_, Some(true)) if self.is_doubtful => Some(Standing::Unclear),
            (_, Some(true)) => Some(Standing::Soon),
            (_, Some(false)) => Some(Standing::LeftOut),
        };
    }

    /// Whether the server has carried out what somebody decided.
    fn is_settled(&self) -> bool {
        match self.take {
            Some(true) => self.is_taken || self.is_unclear(),
            Some(false) => !self.is_taken,
            None => self.standing != Some(Standing::Soon),
        }
    }
}

impl Catalogue {
    /// The catalogue of a source that has so much.
    pub(super) fn of(titles: Option<Titles>) -> Self {
        let only_series =
            |titles: Titles| titles.films == 0 && titles.series > 0;
        Self {
            asked: Asked::newest(titles.is_some_and(only_series)),
            ..Self::default()
        }
    }

    /// The titles that fit, as far as somebody has asked for them.
    pub fn offers(&self) -> &[Offer] {
        &self.offers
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

    /// What keeps them out, if somebody wants to see those alone.
    pub fn why(&self) -> Option<Why> {
        self.asked.why
    }

    /// Whether the newest come first.
    pub fn is_by_age(&self) -> bool {
        self.asked.newest
    }

    /// The words that they have to have.
    pub fn words(&self) -> &str {
        self.asked.words.as_deref().unwrap_or_default()
    }

    /// Whether somebody looks for some of them only.
    pub(super) fn is_narrowed(&self) -> bool {
        let Asked {
            section, only, why, ..
        } = &self.asked;
        section.is_some()
            || only.is_some()
            || why.is_some()
            || !self.words().is_empty()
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

    /// How many fit, in each state, once somebody knows.
    pub fn numbers(&self) -> Option<Numbers> {
        self.numbers
    }

    /// Whether a decision is on its way, about this title or about several.
    pub fn is_deciding(&self, id: Option<Uuid>) -> bool {
        id.map_or(self.sent.is_some(), |id| self.deciding.contains(&id))
    }

    /// Whether somebody has chosen this one.
    pub fn is_picked(&self, id: Uuid) -> bool {
        self.picks.has(id)
    }

    /// How many fit in the state that somebody looks at.
    fn fits(&self) -> Option<i64> {
        let all = self.numbers.filter(|_| self.why().is_none())?;
        Some(match self.only() {
            None => all.all,
            Some(Only::Taken) => all.taken,
            Some(Only::Doubtful) => all.unclear,
            Some(Only::Decided) => all.decided,
        })
    }

    /// What to say about those that are chosen, if any are.
    pub fn picked(&self) -> Option<Picked> {
        if self.picks.is_empty() {
            return None;
        }
        let series = self.has_series();
        let some = self.picks.some.len() as i64;
        let fits = self.fits();
        let chosen = match self.picks.all {
            true => fits.map(|all| (all - some).max(0)),
            false => Some(some),
        };
        let all = fits.filter(|all| chosen.is_some_and(|some| some < *all));
        Some(Picked {
            title: match chosen {
                Some(chosen) => format!("{} chosen", kind(chosen, series)),
                None => "All of them are chosen".into(),
            },
            all: (!self.picks.all).then(|| match all {
                Some(all) => format!("Choose all {}", count(number(all))),
                None => "Choose all of them".into(),
            }),
            take: match chosen {
                Some(chosen) => format!("Take {}", kind(chosen, series)),
                None => "Take them".into(),
            },
        })
    }

    /// Whether nobody has gone on to more titles yet.
    pub(super) fn is_at_its_beginning(&self) -> bool {
        self.offers.len() <= PAGE
    }

    /// Each kind has sections and libraries of its own, and nobody decides
    /// about both at once.
    fn turn_kind(&mut self, series: bool) {
        if series != self.asked.series {
            self.asked.section = None;
            self.picks = Picks::default();
            self.into = None;
            self.looked = None;
        }
        self.asked.series = series;
    }

    /// Whoever had chosen everything meant what fitted until now.
    fn choose_anew(&mut self) {
        if self.picks.all {
            self.picks = Picks::default();
        }
    }

    /// Shows what somebody wants to see of it, from another page.
    pub(super) fn turn_to(&mut self, asked: Asked) {
        self.turn_kind(asked.series);
        self.choose_anew();
        self.asked = Asked {
            after: None,
            ..asked
        };
        self.looked = None;
    }

    /// Somebody does something here. `waits` if what they take has to wait
    /// for the first rule of its kind.
    pub(super) fn act(
        &mut self,
        action: Action,
        waits: bool,
        asks: &mut Asks<'_>,
    ) -> Vec<Request> {
        let before = self.asked.clone();
        match action {
            Action::Series(series) => self.turn_kind(series),
            Action::Section(section) => self.asked.section = section,
            Action::Only(only) => {
                (self.asked.only, self.asked.why) = (only, None);
            }
            Action::Why(why) => {
                (self.asked.only, self.asked.why) = (None, why);
            }
            Action::Newest(newest) => self.asked.newest = newest,
            Action::Find(words) => {
                self.asked.words = Some(words).filter(|one| !one.is_empty());
            }
            Action::More if self.has_more() && self.waits.is_none() => {
                return vec![self.ask(false, asks)];
            }
            Action::More => {}
            Action::Tick(id, on) => self.picks.tick(id, on),
            Action::All => {
                self.picks.all = true;
                self.picks.some.clear();
            }
            Action::Clear => self.picks = Picks::default(),
            Action::Into(library) => self.into = Some(library),
            Action::Many(take) => {
                let sent = self.decide_many(take, waits, asks);
                return sent.into_iter().collect();
            }
            Action::Decide(id, take) => {
                return self.decide(id, take, asks).into_iter().collect();
            }
        }
        if self.asked == before {
            return Vec::new();
        }
        self.choose_anew();
        let counts = (before.series, &before.words, &before.section)
            != (self.asked.series, &self.asked.words, &self.asked.section);
        let counts = counts.then(|| self.count(asks));
        counts.into_iter().chain([self.ask(true, asks)]).collect()
    }

    /// Asks for the first titles that fit, and how many there are.
    pub(super) fn look(&mut self, asks: &mut Asks<'_>) -> [Request; 2] {
        [self.count(asks), self.ask(true, asks)]
    }

    pub(super) fn count(&mut self, asks: &mut Asks<'_>) -> Request {
        let path = self.address(NUMBERS, false, None);
        let (number, request) = asks.get(About::Numbers, &path);
        self.counts = Some(number);
        request
    }

    /// Until the first ones come, those from before stay.
    fn ask(&mut self, is_first: bool, asks: &mut Asks<'_>) -> Request {
        let last = self.offers.last().filter(|_| !is_first);
        let path = self.address(OFFERS, true, last.map(|one| one.id));
        let (number, request) = asks.get(About::Offers, &path);
        self.waits = Some((number, is_first));
        self.trouble = None;
        request
    }

    /// Where the titles are that come after this one, or how many there are
    /// whatever their state.
    fn address(
        &self,
        route: &str,
        with_state: bool,
        after: Option<Uuid>,
    ) -> String {
        let after = after.map(|id| id.to_string());
        let words = Some(self.words().trim()).filter(|one| !one.is_empty());
        let state = |name| Some(name).filter(|_| with_state);
        let mut path = format!("{route}?series={}", self.asked.series);
        for (name, value) in [
            ("section", self.section()),
            ("only", self.only().map(Only::name).and_then(state)),
            ("why", self.why().map(Why::name).and_then(state)),
            ("newest", self.is_by_age().then_some("true").and_then(state)),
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
        let asked = self.waits.filter(|(asked, _)| *asked == number);
        let Some((_, is_first)) = asked else {
            return;
        };
        self.waits = None;
        match titles {
            Ok(titles) => {
                self.more = titles.len() >= PAGE;
                if is_first {
                    self.offers.clear();
                }
                self.offers.extend(titles);
            }
            Err(trouble) => self.trouble = Some(trouble.message),
        }
    }

    pub(super) fn hear_numbers(
        &mut self,
        number: u64,
        numbers: Result<Numbers, Trouble>,
    ) {
        if self.counts == Some(number) {
            self.counts = None;
            // An older server does not count them.
            self.numbers = numbers.ok();
        }
    }

    /// Somebody looks at a title. What the list says about it is there at
    /// once.
    pub(super) fn look_at(&mut self, id: Uuid, asks: &mut Asks<'_>) -> Request {
        let listed = self.offers.iter().find(|one| one.id == id).cloned();
        let before = self.looked.take().filter(|one| one.id == id);
        let path = OFFER.replace("{offer}", &id.to_string());
        let (number, request) = asks.get(About::Title, &path);
        let (offer, details) = before
            .map(|one| (one.offer, one.details))
            .unwrap_or_default();
        self.looked = Some(Looked {
            id,
            offer: listed.or(offer),
            details,
            waits: Some(number),
        });
        request
    }

    pub(super) fn hear_title(
        &mut self,
        number: u64,
        details: Result<Details, Trouble>,
    ) {
        let looked = self.looked.as_mut();
        let looked = looked.filter(|one| one.waits == Some(number));
        if let Some(looked) = looked {
            looked.waits = None;
            if let Ok(details) = details {
                looked.offer = Some(details.offer.clone());
                looked.details = Some(details);
            }
        }
    }

    fn decide(
        &mut self,
        id: Uuid,
        take: Option<bool>,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        if !self.deciding.insert(id) {
            return None;
        }
        let about = About::Decision(id, take);
        let route = OFFER.replace("{offer}", &id.to_string());
        let decision = Decision { take, tmdb: None };
        let body = serde_json::to_string(&decision).ok();
        Some(asks.send(about, Method::Put, &route, body).1)
    }

    /// The server knows of a decision, or not. Until it is carried out, the
    /// title stays where it is.
    pub(super) fn decided(
        &mut self,
        id: Uuid,
        take: Option<bool>,
        is_known: bool,
        now: i64,
    ) {
        self.deciding.remove(&id);
        if is_known {
            self.take_in(&BTreeSet::from([id]), take, now);
        }
    }

    fn take_in(&mut self, ids: &BTreeSet<Uuid>, take: Option<bool>, now: i64) {
        let looked = self.looked.as_mut().and_then(|one| one.offer.as_mut());
        let all = self.offers.iter_mut().chain(looked);
        for offer in all.filter(|one| ids.contains(&one.id)) {
            offer.decide(take);
            self.open.insert(offer.id);
        }
        (self.look_at, self.look_until) = (now + SOON, now + LONG);
    }

    fn decide_many(
        &mut self,
        take: Option<bool>,
        waits: bool,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        if self.sent.is_some() || self.picks.is_empty() {
            return None;
        }
        self.sent = Some(Sent {
            picks: self.picks.clone(),
            from: self.asked.clone(),
        });
        let mut all = self.picks.all.then(|| self.asked.clone());
        // The rule that says where they go comes first. It is about no
        // section, and that is why all of them stay out from then on.
        if let Some(all) = all.as_mut().filter(|_| waits)
            && all.why == Some(Why::NoRule)
        {
            all.why = Some(Why::Section);
        }
        let many = Many {
            offers: self.picks.some.iter().copied().collect(),
            all,
            take,
        };
        let body = serde_json::to_string(&many).ok();
        let about = About::Many(take);
        Some(asks.send(about, Method::Put, OFFERS, body).1)
    }

    /// The same about several. What somebody has chosen since stays chosen.
    /// Returns what to tell.
    pub(super) fn decided_many(
        &mut self,
        take: Option<bool>,
        many: Option<i64>,
        now: i64,
    ) -> Option<String> {
        let Sent { picks, from } = self.sent.take()?;
        let many = many?;
        // Everything that fitted is not what fits something else by now.
        let is_here = !picks.all || from == self.asked;
        let all = self.offers.iter().map(|one| one.id);
        let ids = all.filter(|id| is_here && picks.has(*id)).collect();
        self.take_in(&ids, take, now);
        if !picks.all && !self.picks.all {
            self.picks.some.retain(|id| !picks.some.contains(id));
        } else if picks.all && is_here {
            self.picks = Picks::default();
        }
        let (some, is_one) = (kind(many, from.series), many == 1);
        Some(match take {
            Some(true) if is_one => format!("{some} comes in within minutes"),
            Some(true) => format!("{some} come in within minutes"),
            Some(false) if is_one => format!("{some} stays out"),
            Some(false) => format!("{some} stay out"),
            None => format!("The rules decide about {some} again"),
        })
    }

    /// Asks what became of a decision, once it is time for that.
    pub(super) fn news(
        &mut self,
        now: i64,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        let is_time = (self.look_at..self.look_until).contains(&now);
        if !is_time || !self.deciding.is_empty() || self.sent.is_some() {
            return None;
        }
        let mut all = self.offers.iter();
        let at = all.position(|one| self.open.contains(&one.id))?;
        self.look_at = now + SOON;
        // The titles that came along with it are asked for once more.
        let first = at / PAGE * PAGE;
        let before = first.checked_sub(1).map(|at| self.offers[at].id);
        let path = self.address(OFFERS, true, before);
        Some(asks.get(About::News, &path).1)
    }

    /// Some of the titles as they are now. Returns whether the one that
    /// somebody looks at is another by now.
    pub(super) fn update(&mut self, news: Vec<Offer>) -> bool {
        // What is on its way to the server is newer than that.
        if !self.deciding.is_empty() || self.sent.is_some() {
            return false;
        }
        let mut is_other = false;
        for new in news {
            if new.is_settled() {
                self.open.remove(&new.id);
            }
            let looked = self.looked.as_mut().and_then(|one| {
                let offer = one.offer.as_mut();
                offer.filter(|one| one.id == new.id)
            });
            if let Some(looked) = looked.filter(|one| **one != new) {
                *looked = new.clone();
                is_other = true;
            }
            let mut all = self.offers.iter_mut();
            if let Some(known) = all.find(|one| one.id == new.id) {
                *known = new;
            }
        }
        is_other
    }
}
