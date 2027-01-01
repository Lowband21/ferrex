//! What the details say about one title of a catalogue.

use super::{
    SourcesDesk,
    offered::{Edition, length},
};
use crate::{
    Facts, Mood,
    origins::{Offer, Standing, Why},
};
use uuid::Uuid;

/// Everything there is to say about one title.
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    /// The title.
    pub id: Uuid,
    /// What it is called.
    pub title: String,
    /// `2018 · 1:55 · Alex Garland`.
    pub line: String,
    /// Where a picture of it is, below the server's address, and whether
    /// that is a wide one.
    pub picture: Option<(String, bool)>,
    /// `It is in Films`.
    pub stands: String,
    /// Whether that is as it should be.
    pub mood: Mood,
    /// Why it stands there.
    pub why: String,
    /// What somebody can decide about it. There is nothing to decide before
    /// anybody knows which title it is.
    pub ways: Vec<Way>,
    /// What plays it, if it is in a library.
    pub editions: Vec<Edition>,
    /// What happens in it.
    pub story: Option<String>,
    /// What its source says about it.
    pub facts: Facts,
    /// What leads to a comparison with other titles: a question, and when to
    /// compare it.
    pub asks: [&'static str; 2],
    /// Whether a decision about it is on its way.
    pub is_deciding: bool,
}

const UNTIL: &str = "It stays out until you say that.";
const OTHER: &str = "If it is not this one, choose the right one.";

/// One of the ways to decide about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Way {
    /// Whether it belongs in a library, or what the rules say.
    pub take: Option<bool>,
    /// What to call it.
    pub name: &'static str,
    /// What comes of it.
    pub note: &'static str,
    /// Whether it is like that now.
    pub on: bool,
}

/// What somebody can decide about a title.
fn ways(offer: &Offer) -> Vec<Way> {
    let rules = match (offer.standing, offer.rule) {
        (None, _) => "",
        (_, Some(_)) => "In",
        (_, None) => "Out",
    };
    let all = [
        (None, "As the rules say", rules),
        (Some(true), "Always take it", ""),
        (Some(false), "Leave it out", ""),
    ];
    let way = |(take, name, note)| Way {
        take,
        name,
        note,
        on: offer.take == take,
    };
    all.map(way).into()
}

impl SourcesDesk {
    /// What a library is called.
    pub(super) fn home(&self, id: Uuid) -> Option<&str> {
        let home = self.homes.iter().find(|one| one.id == id);
        home.map(|one| one.name.as_str())
    }

    /// Where a title stands in a word or two, and why.
    pub fn stands(&self, offer: &Offer) -> (String, Mood, String) {
        offer.stands(offer.library().and_then(|id| self.home(id)))
    }

    /// What there is to say about the title that somebody looks at.
    pub fn looked(&self) -> Option<Detail> {
        let looked = self.catalogue.looked.as_ref()?;
        let offer = looked.offer.as_ref()?;
        let details = looked.details.as_ref();
        let year = offer.year.map(|year| year.to_string());
        let minutes = details.and_then(|one| one.minutes).map(length);
        let by = details.and_then(|one| one.by.clone());
        let line = year.into_iter().chain(minutes).chain(by);
        let wide = details.and_then(|one| one.backdrop.clone());
        let wide = wide.map(|path| (path, true));
        let cover = offer.cover.clone().map(|path| (path, false));
        let here = details.and_then(|one| one.here.as_ref());
        let home = here.and_then(|here| self.home(here.library));
        let (stands, mood, why) = self.says(offer);
        Some(Detail {
            id: looked.id,
            title: offer.title.clone(),
            line: line.collect::<Vec<_>>().join(" \u{b7} "),
            picture: wide.or(cover),
            stands,
            mood,
            why,
            ways: match offer.is_unclear() {
                true => Vec::new(),
                false => ways(offer),
            },
            editions: here.map(|one| one.editions(home)).unwrap_or_default(),
            story: details.and_then(|one| one.story.clone()),
            facts: offer.facts(&self.sections_of(offer)),
            asks: match (offer.is_unclear(), offer.series) {
                (true, _) => ["Which one is it?", UNTIL],
                (_, true) => ["Another series?", OTHER],
                (_, false) => ["Another film?", OTHER],
            },
            is_deciding: self.catalogue.is_deciding(Some(looked.id)),
        })
    }

    /// Where it stands, and why, in sentences.
    fn says(&self, offer: &Offer) -> (String, Mood, String) {
        let quiet = |words: &str| (words.to_owned(), Mood::Quiet);
        let what = if offer.series { "series" } else { "film" };
        let home = offer.library().and_then(|id| self.home(id));
        let home = home.unwrap_or("your libraries");
        let is_taken = offer.library().is_some() || offer.is_taken;
        let ((stands, mood), why) = match (offer.take, offer.standing) {
            _ if offer.is_unclear() => {
                let doubt = offer.doubt.as_ref();
                let doubt = doubt.map(|one| one.say(offer.series) + ". ");
                let why = doubt.unwrap_or_default()
                    + "It stays out until you say which one it is.";
                ((format!("Which {what} is it?"), Mood::Wrong), why)
            }
            (Some(false), _) if is_taken => (
                quiet("It leaves your libraries soon"),
                "You left it out, and that counts more than any rule.".into(),
            ),
            (Some(false), _) => (
                quiet("You left it out"),
                "That counts more than any rule.".into(),
            ),
            (take, _) if is_taken => {
                let words = format!("It is in {home}");
                (quiet(&words), self.brought(offer, take))
            }
            (Some(true), _) | (_, Some(Standing::Soon)) => (
                quiet("It is on its way"),
                "It comes into your libraries within a few minutes.".into(),
            ),
            (_, Some(Standing::Out { why })) => {
                (quiet("It stays out"), keeps_out(offer, why))
            }
            _ => (quiet("It is not in your libraries"), String::new()),
        };
        (stands, mood, why)
    }

    /// Why it is in a library.
    fn brought(&self, offer: &Offer, take: Option<bool>) -> String {
        if take == Some(true) {
            return "You took it, whatever the rules say.".into();
        }
        let sections = self.sections.as_deref().unwrap_or_default();
        let rule = offer.rule.and_then(|at| self.rules.name(at, sections));
        match (rule, offer.standing) {
            (Some(rule), _) => format!("The rule for {rule} takes it."),
            (None, None) => String::new(),
            (None, _) => "No rule takes it any more, so it leaves soon.".into(),
        }
    }
}

/// Why the rules leave a title out.
fn keeps_out(offer: &Offer, why: Why) -> String {
    let what = if offer.series { "series" } else { "films" };
    match why {
        Why::NoRule => format!("There is no rule for {what} yet."),
        Why::Section => "No rule is about a section that it is in.".into(),
        Why::Adult => "It is for adults only, and no rule takes that.".into(),
        Why::Language => match offer.speaks() {
            Some(language) => {
                format!("It is in {language}, which no rule takes.")
            }
            None => "No rule takes its language.".into(),
        },
        Why::Small => "Its picture is smaller than your rules ask for.".into(),
        Why::NoLanguage => {
            "Its source does not tell its language, and your rules leave \
             such titles out."
                .into()
        }
        Why::NoPicture => {
            "Its source does not tell how large its picture is, and your \
             rules leave such titles out."
                .into()
        }
        Why::Unknown => "Your rules leave it out.".into(),
    }
}
