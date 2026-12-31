//! Which title an entry of a catalogue is, for whoever knows better than
//! Ferrex, or knows it at all.

use super::{About, Asks};
use crate::{
    ask::{Request, Trouble},
    origins::{Offer, TITLES},
    review::Candidate,
};
use uuid::Uuid;

/// The words above the titles that it could be.
pub const WHICH: &str = "Which title is it?";

/// The titles that an entry could be, as somebody looks for them.
#[derive(Debug, Default)]
pub struct Identity {
    /// The entry.
    of: Option<Uuid>,
    words: String,
    found: Option<Vec<Candidate>>,
    /// The question that has no answer yet.
    waits: Option<u64>,
    /// Whether that one is about something else by now.
    is_late: bool,
    trouble: Option<String>,
}

impl Identity {
    /// Whether somebody looks for the title of this entry.
    pub fn is_open(&self, offer: Uuid) -> bool {
        self.of == Some(offer)
    }

    /// What stands in the search.
    pub fn words(&self) -> &str {
        &self.words
    }

    /// The titles that fit that, once somebody knows them.
    pub fn found(&self) -> Option<&[Candidate]> {
        self.found.as_deref()
    }

    /// Whether they are on their way.
    pub fn is_searching(&self) -> bool {
        self.waits.is_some()
    }

    /// Why nobody knows them.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Begins with the name that the entry has.
    pub(super) fn open(
        &mut self,
        offer: &Offer,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        self.close();
        self.of = Some(offer.id);
        self.words = offer.named();
        self.ask(asks)
    }

    pub(super) fn close(&mut self) {
        *self = Self {
            waits: self.waits,
            is_late: self.waits.is_some(),
            ..Self::default()
        };
    }

    pub(super) fn write(&mut self, words: String) {
        self.words = words;
    }

    /// Looks for what stands there. Nobody waits for an older question.
    pub(super) fn search(&mut self, asks: &mut Asks<'_>) -> Option<Request> {
        self.waits = None;
        self.ask(asks)
    }

    /// Whoever goes through many entries only asks about the one where they
    /// stop, because the server has to ask TMDB each time.
    fn ask(&mut self, asks: &mut Asks<'_>) -> Option<Request> {
        self.is_late = self.waits.is_some();
        let words = self.words.trim();
        let is_free = !self.is_late && !words.is_empty();
        let offer = self.of.filter(|_| is_free)?;
        let path = TITLES.replace("{offer}", &offer.to_string());
        let path = format!("{path}?for={}", crate::escape(words));
        let (number, request) = asks.get(About::Titles, &path);
        self.waits = Some(number);
        self.trouble = None;
        Some(request)
    }

    /// Takes an answer. Returns what to ask instead if it comes too late.
    pub(super) fn hear(
        &mut self,
        number: u64,
        titles: Result<Vec<Candidate>, Trouble>,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        if self.waits != Some(number) {
            return None;
        }
        self.waits = None;
        if self.is_late {
            return self.ask(asks);
        }
        match titles {
            Ok(titles) => self.found = Some(titles),
            Err(trouble) => self.trouble = Some(trouble.message),
        }
        None
    }

    /// What a title that was found is called.
    pub(super) fn name_of(&self, tmdb: u64) -> Option<String> {
        let mut all = self.found.iter().flatten();
        all.find(|one| one.tmdb == tmdb).map(Candidate::name)
    }

    /// Where the artwork is that it shows.
    pub(super) fn pictures(&self) -> impl Iterator<Item = &String> {
        let all = self.found.iter().flatten();
        all.filter_map(|one| one.poster.as_ref())
    }
}
