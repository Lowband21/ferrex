//! What a console says about one title of a catalogue.

use super::{
    languages,
    shown::{join, number},
};
use crate::{
    Facts, Mood,
    clock::{count, many},
    origins::{Doubt, Here, Offer, Only, Plays, Standing, Unsure, Why},
};
use ferrex_model::playback::names;
use uuid::Uuid;

/// What stands where a source leaves something out.
const UNTOLD: &str = "It does not say";

/// `Two`, as long as that is shorter than it is strange.
fn few(some: usize) -> String {
    let words = [
        "No", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight",
        "Nine", "Ten",
    ];
    words
        .get(some)
        .map_or_else(|| count(some as u64), |word| (*word).to_owned())
}

/// `1:57`, for how long something is.
pub(crate) fn length(minutes: u32) -> String {
    format!("{}:{:02}", minutes / 60, minutes % 60)
}

/// `4K HDR`.
pub(crate) fn picture(height: Option<i32>, hdr: bool) -> String {
    let height = height.and_then(|height| u32::try_from(height).ok());
    let size = height.map(names::size);
    let hdr = hdr.then(|| "HDR".to_owned());
    size.into_iter().chain(hdr).collect::<Vec<_>>().join(" ")
}

impl Only {
    /// Those to choose from.
    pub const ALL: [Self; 3] = [Self::Taken, Self::Doubtful, Self::Decided];

    /// What to call them.
    pub fn title(self) -> &'static str {
        match self {
            Self::Taken => "In your libraries",
            Self::Doubtful => "To decide",
            Self::Decided => "Your picks",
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
}

impl Why {
    /// What keeps titles out, for a line about all of them.
    pub fn title(self, is_series: bool) -> &'static str {
        match (self, is_series) {
            (Self::NoRule, false) => "No rule takes films",
            (Self::NoRule, true) => "No rule takes series",
            (Self::Section, _) => "In sections that no rule takes",
            (Self::Adult, _) => "For adults only",
            (Self::Language, _) => "Spoken in another language",
            (Self::Small, _) => "The picture is too small",
            (Self::NoLanguage, _) => "Tells no language",
            (Self::NoPicture, _) => "Tells no picture",
            (Self::Unknown, _) => "For another reason",
        }
    }

    /// Its name in addresses.
    pub fn name(self) -> &'static str {
        match self {
            Self::NoRule => "no_rule",
            Self::Section => "section",
            Self::Adult => "adult",
            Self::Language => "language",
            Self::Small => "small",
            Self::NoLanguage => "no_language",
            Self::NoPicture => "no_picture",
            Self::Unknown => "unknown",
        }
    }
}

impl Doubt {
    /// Why nobody can be sure, as a line: `Two films have this title`.
    pub fn say(&self, is_series: bool) -> String {
        let (one, more) = match is_series {
            true => ("series", "series"),
            false => ("film", "films"),
        };
        match self.why {
            Unsure::Several if self.namesakes > 1 => {
                format!("{} {more} have this title", few(self.namesakes))
            }
            Unsure::Several => format!("Several {more} have this title"),
            Unsure::Nothing => format!("No {one} has this title"),
            Unsure::CutShort => "Its name was cut short".into(),
            Unsure::Length => {
                format!("No {one} of this title has its length")
            }
            Unsure::Unknown => format!("It is not clear which {one} this is"),
        }
    }

    /// The same for a narrow list: `Three have this title`.
    pub fn brief(&self, is_series: bool) -> String {
        match (self.why, self.namesakes) {
            (Unsure::Several, 2) if !is_series => self.say(is_series),
            (Unsure::Several, 0 | 1) => "Several have this title".into(),
            (Unsure::Several, some) => {
                format!("{} have this title", few(some))
            }
            (Unsure::Length, _) if is_series => "Its length fits none".into(),
            (Unsure::Length, _) => "Its length fits no film".into(),
            (Unsure::Unknown, _) => "It is not clear".into(),
            (Unsure::Nothing | Unsure::CutShort, _) => self.say(is_series),
        }
    }

    /// What helps to decide, in two short lines: `2006` and `fits its
    /// length`.
    pub fn hint(&self) -> (String, String) {
        let year = self.likely.as_ref().and_then(|one| one.year);
        match (year, self.minutes, self.expected) {
            (Some(year), ..) => (year.to_string(), "fits its length".into()),
            (None, Some(long), Some(other)) => {
                (length(long), format!("instead of {}", length(other)))
            }
            _ => ("Nothing".into(), "to go by".into()),
        }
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

    /// `French`, if its source tells that.
    pub fn speaks(&self) -> Option<String> {
        self.language.as_deref().map(languages::name)
    }

    /// `4K HDR`.
    pub fn picture(&self) -> String {
        picture(self.height, self.hdr)
    }

    /// `4K HDR \u{b7} French`.
    pub fn tags(&self) -> String {
        let picture = Some(self.picture()).filter(|one| !one.is_empty());
        let all = picture.into_iter().chain(self.speaks());
        all.collect::<Vec<_>>().join(" \u{b7} ")
    }

    /// Whether it stays out of the libraries until somebody has said which
    /// title it is.
    pub fn is_unclear(&self) -> bool {
        match self.standing {
            Some(standing) => standing == Standing::Unclear,
            None => {
                self.is_doubtful && !self.is_taken && self.take != Some(false)
            }
        }
    }

    /// The library that it is in, unless it is in none or an older server
    /// does not tell which one.
    pub fn library(&self) -> Option<Uuid> {
        match self.standing {
            Some(Standing::In { library, .. }) => Some(library),
            _ => None,
        }
    }

    /// Where it stands in a word or two, and why. `library` is what the one
    /// is called that it is in.
    pub fn stands(&self, library: Option<&str>) -> (String, Mood, String) {
        let quiet = |words: &str| (words.to_owned(), Mood::Quiet);
        let is_taken = self.standing.is_none() && self.is_taken;
        let ((words, mood), why) = match self.standing {
            _ if self.is_unclear() => {
                let words = match self.series {
                    true => "Which series?",
                    false => "Which film?",
                };
                let doubt = self.doubt.as_ref();
                let why = doubt.map(|doubt| doubt.say(self.series));
                ((words.into(), Mood::Wrong), why)
            }
            Some(Standing::In { .. }) if self.take == Some(false) => {
                (("Leaves soon".into(), Mood::Busy), None)
            }
            Some(Standing::In { beside_own, .. }) => {
                let library = library.unwrap_or("your libraries");
                let words = (format!("In {library}"), Mood::Busy);
                (words, beside_own.then(|| "Beside your own file".into()))
            }
            None if is_taken && self.take == Some(false) => {
                (("Leaves soon".into(), Mood::Busy), None)
            }
            None if is_taken => {
                (("In your libraries".into(), Mood::Busy), None)
            }
            Some(Standing::Soon) => (("On its way".into(), Mood::Busy), None),
            None if self.take == Some(true) => {
                (("On its way".into(), Mood::Busy), None)
            }
            Some(Standing::LeftOut) => (quiet("You left it out"), None),
            None if self.take == Some(false) => {
                (quiet("You left it out"), None)
            }
            Some(Standing::Out { why }) => {
                (quiet("Stays out"), Some(self.keeps_out(why)))
            }
            _ => (quiet("Stays out"), None),
        };
        (words, mood, why.unwrap_or_default())
    }

    /// What keeps it out, in a word or two.
    fn keeps_out(&self, why: Why) -> String {
        match why {
            Why::Language => match self.speaks() {
                Some(language) => format!("In {language}"),
                None => "In another language".into(),
            },
            Why::Section => "No rule for its section".into(),
            Why::Small => "Too small a picture".into(),
            why => why.title(self.series).to_owned(),
        }
    }

    /// What there is to know about it that no other line says.
    pub fn facts(&self, sections: &[&str]) -> Facts {
        let told = |text: String| match text.is_empty() {
            true => UNTOLD.to_owned(),
            false => text,
        };
        vec![
            ("Listed as", self.name.clone()),
            ("Sections", told(sections.join(", "))),
            ("Spoken in", told(self.speaks().unwrap_or_default())),
            ("Picture", told(self.picture())),
        ]
    }
}

impl Plays {
    /// `4K HDR, German and English`, or how many episodes.
    fn edition(&self) -> String {
        let picture = Some(picture(self.height, self.hdr));
        let spoken: Vec<_> = self
            .languages
            .iter()
            .map(|one| languages::name(one))
            .collect();
        let spoken = Some(join(&spoken, "and"));
        let all = picture.into_iter().chain(spoken);
        let all: Vec<_> = all.filter(|one| !one.is_empty()).collect();
        match all.is_empty() {
            true => "It tells nothing about it".into(),
            false => all.join(", "),
        }
    }
}

/// An edition of a title with everything that plays it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edition {
    /// `4K HDR, German`.
    pub name: String,
    /// What plays it: whether that is a file of this server, its name, and a
    /// word about it.
    pub sources: Vec<(bool, String, Option<String>)>,
}

impl Here {
    /// The editions of a title, and what plays them. The one that plays
    /// unless somebody picks another comes first.
    pub fn editions(&self, library: Option<&str>) -> Vec<Edition> {
        let mut all: Vec<Edition> = Vec::new();
        for (place, one) in self.plays.iter().enumerate() {
            let is_own = one.from.is_none();
            let name = match (&one.from, library) {
                (Some(source), _) => source.clone(),
                (None, Some(library)) => format!("Your own file, in {library}"),
                (None, None) => "Your own file".into(),
            };
            let episodes = one
                .episodes
                .map(|some| many(number(some), "episode", "episodes"));
            let first = place == 0 && self.plays.len() > 1;
            let note = match (episodes, first) {
                (Some(some), true) => Some(format!("{some}, plays first")),
                (None, true) => Some("plays first".into()),
                (episodes, false) => episodes,
            };
            let source = (is_own, name, note);
            let edition = one.edition();
            match all.iter_mut().find(|known| known.name == edition) {
                Some(known) => known.sources.push(source),
                None => all.push(Edition {
                    name: edition,
                    sources: vec![source],
                }),
            }
        }
        all
    }
}
