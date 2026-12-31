//! What a film file or the folder of a series says about itself, and how that
//! fits a title of the catalog.

use std::{collections::HashSet, mem};

use chrono::Datelike;
use ferrex_transcode::language;
use serde::{Deserialize, Serialize};
use tmdb_api::{movie::MovieShort, tvshow::TVShowShort};

use crate::{
    api::types::search::fold_search_accents,
    domain::scan::orchestration::series::collapse_whitespace,
    error::{MediaError, Result},
    types::details::{EnhancedMovieDetails, EnhancedSeriesDetails},
};

/// What gets a title of its own.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    /// One file is one film.
    Film,
    /// One folder is one series.
    Series,
}

/// Where something is said.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Name,
    Folder,
    Nfo,
    Ferrex,
    Plexmatch,
    /// The program that put it there.
    Program,
    /// Somebody, about another file in the same folder.
    Somebody,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Told<T> {
    pub value: T,
    pub from: Source,
}

/// A title by the number that a provider has for it.
#[derive(
    Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Tmdb(u64),
    Imdb(String),
    Tvdb(u64),
}

impl ProviderId {
    pub(super) fn parse(provider: &str, value: &str) -> Result<Self> {
        fn positive_number(value: &str) -> Option<u64> {
            if !value.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            value.parse::<u64>().ok().filter(|number| *number > 0)
        }
        let value = value.trim();
        let id = match provider {
            "tmdb" => positive_number(value).map(Self::Tmdb),
            "tvdb" => positive_number(value).map(Self::Tvdb),
            "imdb" => {
                let lower = value.to_ascii_lowercase();
                let digits = lower.strip_prefix("tt").unwrap_or(&lower);
                positive_number(digits)
                    .map(|_| Self::Imdb(format!("tt{digits}")))
            }
            _ => None,
        };
        id.ok_or_else(|| {
            MediaError::InvalidMedia(format!("invalid explicit {provider} ID"))
        })
    }
}

/// Numbers, each with the title at TMDB that it leads to. Nothing stands for
/// one that TMDB does not know.
pub type LookedUp = Vec<(ProviderId, Option<u64>)>;

/// A title and a year, as a name can be read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reading {
    pub title: String,
    pub year: Option<u16>,
    pub from: Source,
}

impl Reading {
    /// Whether another name can mean the same film.
    pub(in crate::domain::scan) fn agrees_with(&self, other: &Self) -> bool {
        Name::new(&self.title).sounds_like(&Name::new(&other.title))
            && year_fit(self.year, other.year) != Fit::Different
    }

    /// Whether its title has no other words than another one.
    pub(super) fn is_part_of(&self, other: &Self) -> bool {
        let words = Name::new(&other.title).words;
        let mut mine = Name::new(&self.title).words.into_iter();
        mine.all(|word| words.contains(&word))
    }
}

/// What a film file or the folder of a series says about itself.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Said {
    /// The exact local file or series submitted to Review. Never a provider ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_item: Option<uuid::Uuid>,
    /// Episode proposals apply to one file and one reviewed local series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_episode_of: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Told<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<Told<u16>>,
    /// How else its name can be read, the likeliest first.
    #[serde(skip)]
    pub otherwise: Vec<Reading>,
    /// What else it is called, as a file and its folder can disagree.
    #[serde(skip)]
    pub also: Vec<Reading>,
    /// The ways to read both without what hardly belongs to a title, for
    /// names that lead nowhere as they are.
    #[serde(skip)]
    pub shorter: [Vec<Reading>; 2],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<Told<ProviderId>>,
    /// Those of the numbers that somebody has looked up.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub looked_up: LookedUp,
    /// How long it is. Unknown until somebody has looked into the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    /// What is spoken in it, as `en`. Unknown in the same way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spoken: Vec<String>,
}

impl Said {
    /// What another system calls a title, the likeliest name first.
    pub fn of_names(names: &[(String, Option<u16>)]) -> Self {
        let from = Source::Name;
        let mut names = names.iter().map(|(title, year)| Reading {
            title: title.clone(),
            year: *year,
            from,
        });
        let first = names.next();
        Self {
            year: first
                .as_ref()
                .and_then(|name| name.year)
                .map(|value| Told { value, from }),
            title: first.map(|name| Told {
                value: name.title,
                from,
            }),
            otherwise: names.collect(),
            ..Self::default()
        }
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_ref().map(|title| title.value.as_str())
    }

    pub fn year(&self) -> Option<u16> {
        self.year.as_ref().map(|year| year.value)
    }

    /// Every way to read its name, the likeliest first.
    pub(super) fn readings(&self) -> Vec<Reading> {
        let first = self.title.clone().map(|title| Reading {
            title: title.value,
            year: self.year(),
            from: title.from,
        });
        let otherwise = self.otherwise.iter().cloned();
        first.into_iter().chain(otherwise).collect()
    }

    /// Takes the title and the year from one of its names.
    pub(super) fn read_as(&mut self, name: &Reading) {
        let title = Some(name.title.as_str());
        // It may say so already, and know the year from somewhere else.
        if self.title() == title && self.year() == name.year {
            return;
        }
        let known = Name::new(self.title().unwrap_or_default());
        let (value, from) = (name.title.clone(), name.from);
        self.year = match name.year {
            // The same title without a year takes back no other year.
            None if known.sounds_like(&Name::new(&value)) => self.year.take(),
            year => year.map(|value| Told { value, from }),
        };
        self.title = (!value.is_empty()).then_some(Told { value, from });
    }

    /// Reads its names as the title that it has, if one of them can be.
    pub(super) fn read_like(&mut self, about: &About) {
        let shorter = self.shorter.concat();
        let names = [self.readings(), self.also.clone(), shorter].concat();
        let fitting = names.iter().find(|name| {
            let title = title_fit(Some(&name.title), about);
            matches!(title, Fit::Same | Fit::Close)
                && year_fit(name.year, about.title.year) != Fit::Different
        });
        if let Some(name) = fitting {
            self.read_as(name);
        }
    }

    /// Something better says the title or the year.
    pub(super) fn forget_other_names(&mut self) {
        self.otherwise.clear();
        self.also.clear();
        self.shorter = Default::default();
    }

    /// Takes in the numbers of the program that put it there. Somebody chose
    /// the title in that program, so they come first.
    pub fn add_hint(&mut self, ids: Vec<ProviderId>) {
        let from = Source::Program;
        let hint = ids.into_iter().map(|value| Told { value, from });
        self.ids = hint.chain(mem::take(&mut self.ids)).collect();
    }

    /// The numbers of the program that put it there, and all others.
    pub(super) fn numbers(&self) -> [Vec<&ProviderId>; 2] {
        [true, false].map(|hinted| {
            let ids = self.ids.iter();
            let ids = ids.filter(|id| (id.from == Source::Program) == hinted);
            ids.map(|id| &id.value).collect()
        })
    }

    /// The title at TMDB that a number leads to, as far as anybody knows.
    pub fn title_of(&self, id: &ProviderId) -> Option<u64> {
        let mut asked = self.looked_up.iter();
        match (asked.find(|(known, _)| known == id), id) {
            (Some((_, title)), _) => *title,
            (None, ProviderId::Tmdb(number)) => Some(*number),
            (None, _) => None,
        }
    }

    /// Whether somebody asked TMDB for a number, and there is no such title.
    pub fn is_unknown(&self, id: &ProviderId) -> bool {
        let mut asked = self.looked_up.iter();
        asked.any(|(known, title)| known == id && title.is_none())
    }
}

/// A title as a search in the catalog shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Title {
    pub tmdb_id: u64,
    pub name: String,
    pub original_name: String,
    pub year: Option<u16>,
    /// The language it was made in, as `en`.
    pub language: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub votes: u64,
    pub popularity: f64,
}

impl From<MovieShort> for Title {
    fn from(movie: MovieShort) -> Self {
        let movie = movie.inner;
        Self {
            tmdb_id: movie.id,
            name: movie.title,
            original_name: movie.original_title,
            year: movie.release_date.map(|date| date.year() as u16),
            language: Some(movie.original_language),
            poster_path: movie.poster_path,
            backdrop_path: movie.backdrop_path,
            votes: movie.vote_count,
            popularity: movie.popularity,
        }
    }
}

impl From<TVShowShort> for Title {
    fn from(series: TVShowShort) -> Self {
        let series = series.inner;
        Self {
            tmdb_id: series.id,
            name: series.name,
            original_name: series.original_name,
            year: series.first_air_date.map(|date| date.year() as u16),
            language: Some(series.original_language),
            poster_path: series.poster_path,
            backdrop_path: series.backdrop_path,
            votes: series.vote_count,
            popularity: series.popularity,
        }
    }
}

/// Everything about a title that helps to tell it from others.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub title: Title,
    /// What it is called elsewhere.
    pub other_names: Vec<String>,
    /// How long the film is, or an episode as a rule.
    pub minutes: Option<u32>,
    /// What is spoken in it, as `en`.
    pub spoken: Vec<String>,
    /// Who directed the film or created the series.
    pub by: Vec<String>,
    /// Its numbers at other providers, as far as anybody asked for them.
    pub numbers: Vec<ProviderId>,
}

/// The year in a date as the catalog writes it.
pub(super) fn year_of(date: &str) -> Option<u16> {
    date.get(..4)?.parse().ok()
}

impl From<&EnhancedMovieDetails> for About {
    fn from(film: &EnhancedMovieDetails) -> Self {
        let alternative =
            film.alternative_titles.iter().map(|title| &title.title);
        let translated = film
            .translations
            .iter()
            .filter_map(|one| one.title.as_ref());
        Self {
            title: Title {
                tmdb_id: film.id,
                name: film.title.clone(),
                original_name: film.original_title.clone().unwrap_or_default(),
                year: film.release_date.as_deref().and_then(year_of),
                language: film.original_language.clone(),
                poster_path: film.poster_path.clone(),
                backdrop_path: film.backdrop_path.clone(),
                votes: film.vote_count.unwrap_or_default().into(),
                popularity: film.popularity.unwrap_or_default().into(),
            },
            other_names: alternative.chain(translated).cloned().collect(),
            minutes: film.runtime,
            spoken: film
                .spoken_languages
                .iter()
                .filter_map(|language| language.iso_639_1.clone())
                .collect(),
            by: film
                .crew
                .iter()
                .filter(|person| person.job == "Director")
                .map(|person| person.name.clone())
                .collect(),
            numbers: Vec::new(),
        }
    }
}

impl From<&EnhancedSeriesDetails> for About {
    fn from(series: &EnhancedSeriesDetails) -> Self {
        Self {
            title: Title {
                tmdb_id: series.id,
                name: series.name.clone(),
                original_name: series.original_name.clone().unwrap_or_default(),
                year: series.first_air_date.as_deref().and_then(year_of),
                language: series.original_language.clone(),
                poster_path: series.poster_path.clone(),
                backdrop_path: series.backdrop_path.clone(),
                votes: series.vote_count.unwrap_or_default().into(),
                popularity: series.popularity.unwrap_or_default().into(),
            },
            spoken: series
                .spoken_languages
                .iter()
                .filter_map(|language| language.iso_639_1.clone())
                .collect(),
            ..Self::default()
        }
    }
}

/// How something that was said fits a title.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    Same,
    /// Not the same, and still no reason to doubt it: the title is called
    /// that elsewhere, the year is one off, the length is that of another
    /// cut, or the film is dubbed.
    Close,
    Different,
    /// One of the two is not known.
    #[default]
    Unknown,
}

impl Fit {
    /// The better of two answers to the same question.
    pub fn or(self, other: Self) -> Self {
        let rank = |fit| match fit {
            Self::Same => 0,
            Self::Close => 1,
            Self::Different => 2,
            Self::Unknown => 3,
        };
        if rank(other) < rank(self) {
            other
        } else {
            self
        }
    }
}

const SMALL_WORDS: [&str; 14] = [
    "the", "a", "an", "to", "of", "and", "or", "for", "in", "on", "at", "with",
    "from", "by",
];

/// A name as it is compared, however it is written.
#[derive(Clone, Debug)]
pub(in crate::domain::scan) struct Name {
    /// Without case and punctuation.
    pub plain: String,
    /// Without accents, and with the letters that some keyboards lack spelled
    /// out: `uber` and `ueber`.
    spellings: [String; 2],
    /// Without the small words that people leave out.
    pub words: Vec<String>,
}

impl Name {
    pub fn new(raw: &str) -> Self {
        let mut plain = String::with_capacity(raw.len());
        for letter in raw.chars() {
            if letter.is_alphanumeric() {
                plain.extend(letter.to_lowercase());
            } else {
                plain.push(' ');
            }
        }
        let plain = collapse_whitespace(&plain);
        let mut spelled = String::with_capacity(plain.len());
        for letter in plain.chars() {
            match letter {
                'ä' | 'æ' => spelled.push_str("ae"),
                'ö' | 'ø' => spelled.push_str("oe"),
                'ü' => spelled.push_str("ue"),
                'å' => spelled.push_str("aa"),
                'ß' => spelled.push_str("ss"),
                other => spelled.push(other),
            }
        }
        let spellings =
            [fold_search_accents(&plain), fold_search_accents(&spelled)];
        let words = plain
            .split_whitespace()
            .filter(|word| !SMALL_WORDS.contains(word))
            .map(str::to_owned)
            .collect();
        Self {
            plain,
            spellings,
            words,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.plain.is_empty()
    }

    /// The same but for spelling, small words and spaces. The names of
    /// downloads leave out apostrophes, as in `Oceans Eleven`.
    pub fn sounds_like(&self, other: &Self) -> bool {
        let same_words = self.words.len().min(other.words.len()) >= 2
            && self.words.concat() == other.words.concat();
        let letters = |one: &String| one.replace(' ', "");
        let theirs = other.spellings.each_ref().map(letters);
        let mut mine = self.spellings.iter().map(letters);
        !self.is_empty()
            && (same_words || mine.any(|one| theirs.contains(&one)))
    }

    /// Whether the other name begins with this one and goes on.
    fn is_beginning_of(&self, other: &Self) -> bool {
        self.plain.chars().count() >= 4
            && self.spellings.iter().any(|mine| {
                other.spellings.iter().any(|theirs| {
                    theirs
                        .strip_prefix(mine.as_str())
                        .is_some_and(|rest| rest.starts_with(' '))
                })
            })
    }
}

/// Whether what was said is only the beginning of the title.
pub(super) fn cut_short(said: &str, title: &Title) -> bool {
    let said = Name::new(said);
    [&title.name, &title.original_name]
        .into_iter()
        .any(|name| said.is_beginning_of(&Name::new(name)))
}

/// Words for a file that has a film in it, or a part of one.
const PARTS: [&str; 15] = [
    "cd", "disc", "disk", "dvd", "file", "film", "films", "movie", "movies",
    "of", "part", "untitled", "video", "videos", "volume",
];

/// Words for what comes with a film.
const EXTRAS: [&str; 16] = [
    "bonus",
    "clip",
    "deleted",
    "extra",
    "extras",
    "featurette",
    "featurettes",
    "interview",
    "interviews",
    "making",
    "sample",
    "scenes",
    "teaser",
    "teasers",
    "trailer",
    "trailers",
];

/// Whether a name says no more than that something belongs to a film.
pub(super) fn says_nothing(name: &str) -> bool {
    has_only(name, |word| PARTS.contains(&word) || EXTRAS.contains(&word))
}

/// Whether a name does not even say that, such as `film` or `disc 2`.
pub(super) fn is_no_name(name: &str) -> bool {
    let number = &name[name.trim_end_matches(char::is_numeric).len()..];
    // There is a film called `Movie 43`.
    number.parse().unwrap_or(0) < 20
        && has_only(name, |word| PARTS.contains(&word))
}

/// Whether a name speaks of an extra, such as `Making Of`. Films can have such
/// words in their name too, like `The Interview`.
pub(in crate::domain::scan) fn is_of_extra(name: &str, film: &str) -> bool {
    let film = Name::new(film).words;
    let mut words = Name::new(name).words.into_iter();
    words.any(|word| EXTRAS.contains(&word.as_str()) && !film.contains(&word))
}

/// Whether a name has only such words, with numbers after them as in `cd1`.
fn has_only(name: &str, is_such: impl Fn(&str) -> bool) -> bool {
    let name = Name::new(name);
    let words = name.plain.split(' ');
    let mut words = words.map(|word| word.trim_end_matches(char::is_numeric));
    words.next().is_some_and(&is_such)
        && words.all(|word| word.is_empty() || is_such(word))
}

pub(super) fn title_fit(said: Option<&str>, about: &About) -> Fit {
    let Some(said) = said.map(Name::new).filter(|said| !said.is_empty()) else {
        return Fit::Unknown;
    };
    let fits = |name: &String| said.sounds_like(&Name::new(name));
    let title = &about.title;
    if [&title.name, &title.original_name].into_iter().any(fits) {
        Fit::Same
    } else if about.other_names.iter().any(fits) {
        Fit::Close
    } else {
        Fit::Different
    }
}

pub(super) fn year_fit(said: Option<u16>, title: Option<u16>) -> Fit {
    match said.zip(title).map(|(said, title)| said.abs_diff(title)) {
        None => Fit::Unknown,
        Some(0) => Fit::Same,
        // Festivals and cinemas are often a winter apart.
        Some(1) => Fit::Close,
        Some(_) => Fit::Different,
    }
}

/// Television plays films 4% faster, and credits are cut. That is the same
/// length. A longer cut is close, up to a point.
pub(super) fn length_fit(said: Option<u32>, title: Option<u32>) -> Fit {
    let Some((said, title)) = said.zip(title.filter(|minutes| *minutes > 0))
    else {
        return Fit::Unknown;
    };
    let apart = said.abs_diff(title);
    let percent = apart * 100 / title;
    if apart <= 3 || percent <= 5 {
        Fit::Same
    } else if apart > 10 && percent > 15 {
        Fit::Different
    } else {
        Fit::Close
    }
}

/// Languages that many files of a library are in. Whoever collects dubbed
/// films has them in one of these, and that says nothing about the film.
pub type Household = HashSet<String>;

pub(super) fn spoken_fit<'a>(
    said: &[String],
    title: impl Iterator<Item = &'a String>,
    household: &Household,
) -> Fit {
    let title: HashSet<String> = title
        .filter_map(|language| spoken(language))
        .map(|language| kin(&language))
        .collect();
    if said.is_empty() || title.is_empty() {
        return Fit::Unknown;
    }
    if said.iter().any(|language| title.contains(&kin(language))) {
        Fit::Same
    } else if said.iter().any(|language| household.contains(language)) {
        Fit::Close
    } else {
        Fit::Different
    }
}

/// A language as files and the catalog write it, as `en`. `None` if nothing
/// is said, or if it is no language.
pub fn spoken(language: &str) -> Option<String> {
    let short = language::short(language.trim())?.to_ascii_lowercase();
    // The catalog has `xx` for silent films. Files have the rest for tracks
    // that nobody labelled.
    let none = ["", "xx", "und", "mis", "mul", "zxx", "unknown"];
    (!none.contains(&short.as_str())).then_some(short)
}

/// Languages that files and the catalog call by each other's names.
fn kin(language: &str) -> String {
    match language {
        "cn" | "yue" | "cmn" => "zh",
        "nb" | "nn" => "no",
        "hr" | "sr" | "bs" | "cnr" => "sh",
        "fil" => "tl",
        other => other,
    }
    .to_owned()
}
