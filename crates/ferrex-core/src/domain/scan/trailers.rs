//! Which videos are trailers, as far as names, sizes and lengths tell, and
//! what they belong to.
//!
//! A trailer is kept with its film or series and never becomes one itself. If
//! a name can also mean a film, nothing is decided here at first. The file is
//! sorted like all others then, until somebody has looked how long it is.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    actors::provider::{
        evidence::{Name, Reading, Source},
        identity_evidence::{is_of_one_film, name_says, readings},
    },
    orchestration::{context::FolderScanContext, problem::FileStamp},
};
use crate::{
    api::types::search::fold_search_accents,
    domain::media::{extras::ExtrasParser, tv_parser::TvParser},
    infra::media::metadata::FilenameParser,
};

/// Words for a trailer, without accents.
const TRAILERS: [&str; 4] = ["teaser", "teasers", "trailer", "trailers"];
/// Words that come with them.
const WITH_THEM: [&str; 13] = [
    "final",
    "first",
    "hd",
    "international",
    "main",
    "new",
    "official",
    "original",
    "second",
    "special",
    "theatrical",
    "uhd",
    "video",
];
/// Words for a part of a series.
const SEASONS: [&str; 7] = [
    "saison",
    "season",
    "seasons",
    "series",
    "staffel",
    "stagione",
    "temporada",
];
/// If there is no film to compare it with, a trailer is smaller than this.
const SMALL: u64 = 1_000_000_000;
/// No trailer is longer than this, in minutes.
pub const LONGEST: u32 = 10;

/// A trailer that a scan found.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FoundTrailer {
    pub path: String,
    pub stamp: FileStamp,
    /// The folder of its film or series, or the file of a film among others,
    /// without the ending. Nothing if nobody can tell that from its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<String>,
    /// The number of its film at TMDB, if the file was taken for that film
    /// until its length or somebody said what it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film: Option<u64>,
}

/// What is known about the files directly in a folder, whatever their names
/// say.
#[derive(Clone, Debug, Default)]
pub struct KnownTrailers {
    /// The trailers among them, by path.
    pub trailers: HashMap<String, KnownTrailer>,
    /// Those that somebody chose a film for.
    pub films: HashSet<String>,
}

/// A trailer because of its length, or because somebody said so.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KnownTrailer {
    /// How the file was then. Without this, it is one however it looks.
    pub size: Option<u64>,
    pub modified: Option<i64>,
    /// The number of its film at TMDB, as in [`FoundTrailer`].
    pub film: Option<u64>,
}

impl KnownTrailer {
    /// Whether the file is still the one that was a trailer.
    pub fn is(&self, stamp: FileStamp) -> bool {
        self.size.is_none_or(|size| size == stamp.size)
            && self.modified.is_none_or(|time| time == stamp.modified)
    }
}

/// A video in a folder that a scan reads.
#[derive(Clone, Debug)]
pub(in crate::domain::scan) struct Video {
    pub path: PathBuf,
    pub stamp: FileStamp,
}

impl Video {
    fn name(&self) -> &str {
        stem(&self.path)
    }

    fn size(&self) -> u64 {
        self.stamp.size
    }

    fn trailer_of(&self, owner: &Path) -> FoundTrailer {
        FoundTrailer {
            path: self.path.to_string_lossy().into_owned(),
            stamp: self.stamp,
            beside: Some(owner.to_string_lossy().into_owned()),
            film: None,
        }
    }

    /// The file of a film that has no folder for itself, without its ending.
    fn alone(&self) -> PathBuf {
        self.path.with_extension("")
    }
}

/// What the trailers in a folder can belong to.
#[derive(Clone, Copy, Debug)]
pub(in crate::domain::scan) enum Home<'a> {
    /// Films without folders of their own, directly in that of the library.
    Library,
    /// The folder of a film, or of a few.
    Films(&'a Path),
    /// The folder of a series.
    Series(&'a Path),
}

impl<'a> Home<'a> {
    pub fn of(context: &'a FolderScanContext) -> Self {
        match (context, context.series_root_path()) {
            (_, Some(root)) => Self::Series(Path::new(root.as_str())),
            (FolderScanContext::MovieLibraryRoot(_), _) => Self::Library,
            _ => Self::Films(Path::new(context.folder_path_norm())),
        }
    }

    /// The trailers among the videos of a folder, as far as it is certain.
    pub fn trailers(self, videos: &[Video]) -> Vec<FoundTrailer> {
        let title = self.title();
        let (called, films): (Vec<_>, Vec<_>) = videos
            .iter()
            .partition(|video| is_called_trailer(video.name(), title));
        if called.is_empty() {
            return Vec::new();
        }
        if let Self::Series(root) = self {
            let about_series = called.into_iter().filter(|video| {
                !TvParser::has_numbered_episode_address(&video.path)
                    && is_about_series(video.name(), title)
            });
            return about_series.map(|video| video.trailer_of(root)).collect();
        }
        let own = self.own_folder(films.iter().map(|film| &*film.path));
        let largest = films.iter().map(|film| film.size()).max();
        let films = Films::new(films);
        let names = videos.iter().map(|one| (one.name().to_lowercase(), one));
        let names: HashMap<_, _> = names.collect();
        let trailers = called.into_iter().filter_map(|video| {
            let (name, twice) = (video.name(), video.size().saturating_mul(2));
            if let Some(owner) = self.whose(name, &names) {
                return Some(video.trailer_of(own.unwrap_or(&owner)));
            }
            let Some(folder) = own else {
                let film = films.called_like(name)?;
                let fits = twice < film.size();
                return fits.then(|| video.trailer_of(&film.alone()));
            };
            let fits = match largest {
                Some(film) => twice < film,
                None => video.size() < SMALL && is_about_film(name, title),
            };
            fits.then(|| video.trailer_of(folder))
        });
        trailers.collect()
    }

    /// The trailers in a folder such as `Trailers` or `Extras` inside of this
    /// one, which has these `films` directly in it.
    pub fn trailers_in(
        self,
        folder: &Path,
        videos: &[Video],
        films: &[Video],
    ) -> Vec<FoundTrailer> {
        let title = self.title();
        let has_only_those = is_called_trailer(file_name(folder), title);
        let own = self.own_folder(films.iter().map(|film| &*film.path));
        let films = Films::new(films.iter().collect());
        let trailers = videos.iter().filter(|video| {
            has_only_those || is_called_trailer(video.name(), title)
        });
        let trailers = trailers.filter_map(|video| match (self, own) {
            (Self::Series(folder), _) | (_, Some(folder)) => {
                Some(video.trailer_of(folder))
            }
            (Self::Films(folder), None) => {
                let film = films.called_like(video.name());
                let film = film.map(Video::alone);
                Some(video.trailer_of(film.as_deref().unwrap_or(folder)))
            }
            (Self::Library, None) => None,
        });
        trailers.collect()
    }

    /// Whether a video is the trailer of an episode beside it, as in `Dark
    /// S01E01 Trailer`. An episode with such a name is as large as the others.
    pub fn is_of_episode(self, path: &Path, size: u64, largest: u64) -> bool {
        matches!(self, Self::Series(_))
            && size.saturating_mul(6) < largest
            && TvParser::has_numbered_episode_address(path)
            && is_called_trailer(stem(path), self.title())
    }

    /// The folder, if it is there for one film, going by the others in it.
    pub fn own_folder<'b>(
        self,
        films: impl Iterator<Item = &'b Path>,
    ) -> Option<&'a Path> {
        let Self::Films(folder) = self else {
            return None;
        };
        // A folder with such a name has the trailers of many films.
        if says_only_that(file_name(folder)) {
            return None;
        }
        let mut films = films.map(name_says);
        let is_one = films
            .next()
            .is_some_and(|first| films.all(|other| other == first));
        (is_one || is_of_one_film(file_name(folder))).then_some(folder)
    }

    /// Whose trailer something like `Dune-trailer` is: that of a film beside
    /// it, or of the one that the folder is named after.
    fn whose(
        self,
        name: &str,
        beside: &HashMap<String, &Video>,
    ) -> Option<PathBuf> {
        let owner = ExtrasParser::inline_extra_owner(name)?;
        let kind = name.trim_start().strip_prefix(owner)?;
        if times(kind) == 0 {
            return None;
        }
        if let Some(film) = beside.get(&owner.to_lowercase()) {
            return Some(film.alone());
        }
        let Self::Films(folder) = self else {
            return None;
        };
        file_name(folder)
            .eq_ignore_ascii_case(owner)
            .then(|| folder.to_owned())
    }

    /// The name that can have a word for a trailer in it and is none.
    fn title(self) -> &'a str {
        match self {
            Self::Library => "",
            Self::Films(folder) | Self::Series(folder) => file_name(folder),
        }
    }
}

/// The films in a folder, with their names as they are looked through.
struct Films<'a> {
    all: Vec<(String, &'a Video)>,
}

impl<'a> Films<'a> {
    fn new(films: Vec<&'a Video>) -> Self {
        let all = films.into_iter().map(|film| (letters(film.name()), film));
        Self { all: all.collect() }
    }

    /// The film that a trailer is named after, if it is certain which one that
    /// is.
    fn called_like(&self, trailer: &str) -> Option<&'a Video> {
        let about = readings(&film_name(trailer), Source::Name);
        let title = letters(&about.first()?.title);
        if title.is_empty() {
            return None;
        }
        let means = |film: &&Video| {
            let names = readings(film.name(), Source::Name);
            let is = |one: &Reading| about.iter().any(|it| it.agrees_with(one));
            names.iter().any(is)
        };
        let films = self.all.iter();
        let films = films.filter(|(name, _)| name.starts_with(&title));
        let mut films = films.map(|(_, film)| *film).filter(means);
        let film = films.next()?;
        // There can be more than one file of it.
        let same = name_says(&film.path);
        films
            .all(|other| name_says(&other.path) == same)
            .then_some(film)
    }
}

/// Whether a file that was taken for a film is a trailer. Somebody has looked
/// how many minutes it takes. `film` is what the film is called, and how long
/// that is.
pub fn is_trailer_of(
    path: &Path,
    minutes: u32,
    names: [&str; 2],
    film: Option<u32>,
) -> bool {
    let count = |name: &str| {
        let name = letters(name);
        name.matches("trailer").count() + name.matches("teaser").count()
    };
    let in_title = names.map(count).into_iter().max().unwrap_or_default();
    let folder = path.parent().map(file_name).unwrap_or_default();
    let film = film.filter(|film| *film > 0);
    minutes <= LONGEST
        && film.is_none_or(|film| film > 2 * minutes)
        && (count(stem(path)) > in_title
            || in_title == 0 && says_only_that(folder))
}

/// Whether a file is so much shorter than its film that it is most likely a
/// trailer or another extra.
pub fn is_likely_extra(minutes: u32, film: u32) -> bool {
    minutes <= LONGEST && film > 3 * minutes
}

/// Whether a trailer is a teaser, as far as its name tells.
pub fn is_teaser(path: &Path) -> bool {
    let words = words(stem(path));
    words.iter().any(|(_, word)| word.starts_with("teaser"))
}

/// Which season of a series a trailer is about, as its name or the `folder`
/// around it says.
pub fn season_of(path: &Path, folder: &Path) -> Option<u16> {
    let words = words(stem(path));
    let words: Vec<_> = words.iter().map(|(_, word)| word.as_str()).collect();
    let number = |word: &str| {
        let number = word.parse::<u16>().ok();
        number.filter(|season| *season < 100)
    };
    let mut short = words.iter().filter_map(|word| word.strip_prefix('s'));
    // It can be `Season 2` or `2. Staffel`.
    let long = |word: usize, other: usize| {
        let mut pairs = words.windows(2);
        pairs.find_map(|pair| {
            let season = is_season(pair[word]).then_some(pair[other]);
            season.and_then(number)
        })
    };
    short
        .find_map(number)
        .or_else(|| long(0, 1))
        .or_else(|| long(1, 0))
        .or_else(|| TvParser::parse_season_folder(file_name(folder)))
}

/// Whether a name says that something is a trailer. Films and series can have
/// the word in their title as well.
pub(in crate::domain::scan) fn is_called_trailer(
    name: &str,
    title: &str,
) -> bool {
    times(name) > times(title) || says_only_that(name) && !says_only_that(title)
}

/// How often a name speaks of a trailer.
fn times(name: &str) -> usize {
    let words = words(name).into_iter();
    words.filter(|(_, word)| is_trailer(word)).count()
}

/// Whether a name says that it is a trailer, and nothing about whose.
fn says_only_that(name: &str) -> bool {
    let words = words(name);
    words.iter().any(|(_, word)| is_trailer(word))
        && words.iter().all(|(_, word)| {
            is_trailer(word) || comes_with_one(word) || is_number(word)
        })
}

/// What a trailer is about, as its name says: `Dune` for `Dune Official
/// Trailer 2`. What comes last only counts if nothing else says it.
fn subject(name: &str) -> &str {
    let words = words(name);
    let Some(last) = words.iter().rposition(|(_, word)| is_trailer(word))
    else {
        return name;
    };
    let before = words[..last]
        .iter()
        .rposition(|(_, word)| !is_trailer(word) && !comes_with_one(word));
    let Some(before) = before else {
        return &name[words[last].0.end..];
    };
    name[..words[before + 1].0.start].trim_end_matches(|letter: char| {
        !letter.is_alphanumeric() && !")]}".contains(letter)
    })
}

/// What the film of a trailer is called: `Dune (2021)` for `Dune Trailer
/// (2021)`.
fn film_name(trailer: &str) -> String {
    let name = subject(trailer);
    let years = FilenameParser::new();
    let last = years.find_year(trailer);
    match last.filter(|_| years.find_year(name).is_none()) {
        Some(year) => format!("{name} ({})", &trailer[year]),
        None => name.to_owned(),
    }
}

/// The name that the file of a trailer would have if it was its film. Nothing
/// if it does not say which one that is.
pub(in crate::domain::scan) fn as_film(trailer: &Path) -> Option<PathBuf> {
    let name = stem(trailer);
    let is_about_film = times(name) > 0 && !says_only_that(name);
    is_about_film.then(|| format!("{}.mkv", film_name(name)).into())
}

/// Whether a trailer in the folder of a film is about that one, and not about
/// something else that is missing there.
fn is_about_film(name: &str, folder: &str) -> bool {
    if says_only_that(name) {
        return true;
    }
    let said: BTreeSet<_> =
        words(name).into_iter().map(|(_, word)| word).collect();
    let titles = readings(folder, Source::Folder);
    let title = titles.first().map(|title| Name::new(&title.title).words);
    let title = title.unwrap_or_default();
    !title.is_empty() && title.iter().all(|word| said.contains(&plain(word)))
}

/// Whether a trailer beside episodes is about the series or one of its seasons,
/// as in `Dark Season 2 Trailer`. All others can be the name of an episode.
fn is_about_series(name: &str, title: &str) -> bool {
    let all = words(name);
    let title: BTreeSet<_> =
        words(title).into_iter().map(|(_, word)| word).collect();
    let Some(at) = all.iter().position(|(_, word)| is_trailer(word)) else {
        return false;
    };
    let about = if at == 0 { &all[1..] } else { &all[..at] };
    // An episode begins with its number.
    let mut may_be_number = at == 0;
    about.iter().all(|(_, word)| {
        let has_number = word.strip_prefix('s').is_some_and(|number| {
            !number.is_empty() && number.chars().all(char::is_numeric)
        });
        let is_known = title.contains(word)
            || has_number
            || is_trailer(word)
            || comes_with_one(word)
            || is_season(word)
            || Name::new(word).words.is_empty();
        may_be_number |= is_known;
        is_known || may_be_number && is_number(word)
    })
}

/// `trailer` or `trailer2`.
fn is_trailer(word: &str) -> bool {
    TRAILERS.contains(&word.trim_end_matches(char::is_numeric))
}

fn comes_with_one(word: &str) -> bool {
    WITH_THEM.contains(&word)
}

fn is_season(word: &str) -> bool {
    SEASONS.contains(&word)
}

/// `2` or `1080p`.
fn is_number(word: &str) -> bool {
    word.starts_with(char::is_numeric)
}

/// The words of a name as they are compared, and where each of them is.
fn words(name: &str) -> Vec<(Range<usize>, String)> {
    let mut words = Vec::new();
    let mut begin = None;
    for (at, letter) in name.char_indices().chain([(name.len(), ' ')]) {
        // Some disks keep an accent as a letter of its own.
        let is_accent = ('\u{300}'..='\u{36f}').contains(&letter);
        match begin {
            None if letter.is_alphanumeric() => begin = Some(at),
            Some(from) if !letter.is_alphanumeric() && !is_accent => {
                words.push((from..at, plain(&name[from..at])));
                begin = None;
            }
            _ => {}
        }
    }
    words
}

/// Without case and accents.
fn plain(word: &str) -> String {
    fold_search_accents(&word.to_lowercase())
}

/// Nothing but the letters and numbers of a name.
fn letters(name: &str) -> String {
    words(name).into_iter().map(|(_, word)| word).collect()
}

pub(in crate::domain::scan) fn stem(path: &Path) -> &str {
    let stem = path.file_stem().and_then(|name| name.to_str());
    stem.unwrap_or_default()
}

pub(in crate::domain::scan) fn file_name(path: &Path) -> &str {
    let name = path.file_name().and_then(|name| name.to_str());
    name.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;

    fn videos(folder: &str, files: &[(&str, u64)]) -> Vec<Video> {
        let files = files.iter().map(|(name, size)| Video {
            path: Path::new(folder).join(name),
            stamp: FileStamp {
                size: *size,
                modified: 0,
            },
        });
        files.collect()
    }

    /// The name of each trailer and of what it belongs to.
    fn found(home: Home<'_>, videos: &[Video]) -> Vec<(String, String)> {
        let name = |path: &str| file_name(Path::new(path)).to_owned();
        let trailers = home.trailers(videos).into_iter();
        let trailers = trailers.map(|one| {
            (name(&one.path), name(&one.beside.unwrap_or_default()))
        });
        trailers.collect()
    }

    #[test]
    fn whatever_is_called_a_trailer_belongs_to_the_film_of_its_folder() {
        let folder = "/films/Dune (2021)";
        let home = Home::Films(Path::new(folder));
        let film = ("Dune.2021.2160p.mkv", 40 * GB);
        for (name, says_whose) in [
            ("Dune.2021.Official.Trailer.1080p.WEB-DL.mkv", true),
            ("Dune - Teaser 2.mp4", true),
            ("DUNE \u{2013} Tra\u{301}iler oficial.mp4", true),
            (" Dun\u{e9}-trailer.mp4", true),
            ("trailer.mkv", true),
            ("Trailer 2 [n9xhJrPXop4].mkv", false),
        ] {
            let trailer = (name, GB / 5);
            let expected = [(name.to_owned(), "Dune (2021)".to_owned())];
            let beside_film = videos(folder, &[film, trailer]);
            assert_eq!(found(home, &beside_film), expected, "{name}");
            // The film can be missing, and it is about something else then.
            let alone = found(home, &videos(folder, &[trailer]));
            assert_eq!(alone, expected[..usize::from(says_whose)], "{name}");
        }
        let films = [
            film,
            ("Dune Extended.mkv", GB / 10),
            ("Dune Trailer Edit.mkv", 30 * GB),
        ];
        assert!(found(home, &videos(folder, &films)).is_empty());
    }

    #[test]
    fn a_film_can_have_the_word_in_its_title() {
        let park = "/films/Trailer Park Boys (2006)";
        let film = ("Trailer.Park.Boys.2006.mkv", GB);
        for (folder, files, trailers) in [
            (park, vec![film], vec![]),
            (
                park,
                vec![
                    film,
                    ("Trailer Park Boys Trailer.mkv", GB / 9),
                    ("trailer.mkv", GB / 9),
                ],
                vec!["Trailer Park Boys Trailer.mkv", "trailer.mkv"],
            ),
            ("/films/TPB (2006)", vec![film], vec![]),
            ("/films/TPB", vec![film], vec![]),
            (
                "/films/TPB",
                vec![film, ("Trailer.Park.Boys.2006-trailer.mkv", GB)],
                vec!["Trailer.Park.Boys.2006-trailer.mkv"],
            ),
            (
                "/films/Trailer (2015)",
                vec![("Trailer.mkv", GB / 9)],
                vec![],
            ),
            // Nobody knows from here whose they are.
            (
                "/films/Trailers",
                vec![("Dune Trailer.mkv", GB / 9)],
                vec![],
            ),
            ("/films/Dune", vec![("Trailer.mkv", GB / 9)], vec![]),
        ] {
            let home = Home::Films(Path::new(folder));
            let found = found(home, &videos(folder, &files)).into_iter();
            let found: Vec<_> = found.map(|(trailer, _)| trailer).collect();
            assert_eq!(found, trailers, "{folder}");
        }
    }

    #[test]
    fn among_several_films_a_trailer_belongs_to_the_one_it_is_named_after() {
        let films = [
            ("Dune (1984).mkv", GB),
            ("Dune (2021).mkv", 9 * GB),
            ("Rocky (1976).mkv", GB),
            ("Rocky II (1979).mkv", GB),
            ("The Trailer Girl.mkv", GB),
        ];
        for folder in ["/films", "/films/Old and new"] {
            let home = match folder {
                "/films" => Home::Library,
                _ => Home::Films(Path::new(folder)),
            };
            for (trailer, film) in [
                ("Rocky II Trailer.mkv", Some("Rocky II (1979)")),
                ("Rocky (1976) - Official Trailer.mkv", Some("Rocky (1976)")),
                ("Rocky (1976)-trailer.mkv", Some("Rocky (1976)")),
                ("DUNE Trailer (2021).mkv", Some("Dune (2021)")),
                ("The Trailer Girl-trailer.mkv", Some("The Trailer Girl")),
                // Nobody knows which of the two it is.
                ("Dune Trailer.mkv", None),
                ("Rocky III Trailer.mkv", None),
                ("Trailer.mkv", None),
            ] {
                let all = [&films[..], &[(trailer, GB / 9)]].concat();
                let found = found(home, &videos(folder, &all));
                let found: Vec<_> = found
                    .iter()
                    .map(|(trailer, film)| (trailer.as_str(), film.as_str()))
                    .collect();
                let expected: Vec<_> =
                    film.into_iter().map(|film| (trailer, film)).collect();
                assert_eq!(found, expected, "{folder}/{trailer}");
            }
        }
    }

    #[test]
    fn folders_for_extras_have_trailers_of_the_film_around_them() {
        let folder = "/films/Dune (2021)";
        let films = videos(folder, &[("Dune.mkv", 9 * GB)]);
        for (extras, expected) in [
            ("Trailers", vec!["Sandworms.mkv", "Teaser.mkv"]),
            ("Extras", vec!["Teaser.mkv"]),
        ] {
            let extras = Path::new(folder).join(extras);
            let inside = [("Sandworms.mkv", GB), ("Teaser.mkv", GB)];
            let inside = videos(&extras.to_string_lossy(), &inside);
            for home in [
                Home::Films(Path::new(folder)),
                Home::Series(Path::new(folder)),
            ] {
                let found = home.trailers_in(&extras, &inside, &films);
                for one in &found {
                    assert_eq!(one.beside.as_deref(), Some(folder));
                }
                let found = found.iter().map(|one| Path::new(&one.path));
                let found: Vec<_> = found.map(file_name).collect();
                assert_eq!(found, expected, "{extras:?}");
            }
        }
    }

    #[test]
    fn a_trailer_of_a_series_is_no_episode() {
        let folder = "/series/Dark (2017)/Season 2";
        let home = Home::Series(Path::new("/series/Dark (2017)"));
        for (file, is_trailer) in [
            ("Trailer.mkv", true),
            ("Trailer 2 1080p.mkv", true),
            ("Dark Season 2 Trailer.mkv", true),
            ("Dark.S02.Teaser.1080p.WEB.mkv", true),
            ("Dark (2017) Official Trailer Netflix.mkv", true),
            // Any of these can be an episode.
            ("Dark S02E05 The Trailer.mkv", false),
            ("Dark S02E05-trailer.mkv", false),
            ("05 - Trailer.mkv", false),
            ("Trailer Trash.mkv", false),
            ("The Boy and the Trailer.mkv", false),
        ] {
            let found = found(home, &videos(folder, &[(file, GB)]));
            assert_eq!(!found.is_empty(), is_trailer, "{file}");
            for (_, series) in found {
                assert_eq!(series, "Dark (2017)");
            }
        }
    }

    #[test]
    fn a_trailer_of_a_series_says_which_season_it_is_about() {
        for (path, folder, season) in [
            ("Dark.S02.Teaser.1080p.mkv", "Dark (2017)", Some(2)),
            ("Dark Season 3 Trailer 2.mkv", "Dark (2017)", Some(3)),
            ("Dark 2. Staffel Trailer.mkv", "Dark (2017)", Some(2)),
            ("Trailer 4.mkv", "Season 1", Some(1)),
            ("Dark Season 2 Trailer.mkv", "Season 1", Some(2)),
            ("Trailer.mkv", "Specials", Some(0)),
            ("Dark Trailer 2.mkv", "Dark (2017)", None),
            ("Dark Season 2019 Trailer.mkv", "Dark (2017)", None),
            ("Season Trailer.mkv", "Dark (2017)", None),
        ] {
            let (path, folder) = (Path::new(path), Path::new(folder));
            assert_eq!(season_of(path, folder), season, "{path:?}");
        }
        assert!(is_teaser(Path::new("Dark.S02.Teaser.1080p.mkv")));
        assert!(!is_teaser(Path::new("Dark Season 3 Trailer 2.mkv")));
    }

    #[test]
    fn the_length_tells_whether_a_film_is_a_trailer() {
        let dune = ["Dune", "Dune"];
        for (path, minutes, names, film, expected) in [
            ("Dune/Dune Trailer.mkv", 2, dune, Some(155), true),
            ("Dune/dunetrailer1.mov", 2, dune, Some(155), true),
            ("Trailers/Dune.mkv", 2, dune, Some(155), true),
            ("Dune/Dune Trailer.mkv", 2, dune, None, true),
            ("Dune/Dune Trailer.mkv", 2, dune, Some(0), true),
            // It is long enough to be the film.
            ("Dune/Dune Trailer.mkv", 12, dune, Some(155), false),
            ("Dune/Dune Trailer.mkv", 9, dune, Some(15), false),
            ("Dune/Dune Promo.mkv", 2, dune, Some(155), false),
            (
                "Trailer Trash/Trailer Trash.mkv",
                4,
                ["Trailer Trash", ""],
                Some(90),
                false,
            ),
        ] {
            let path = Path::new("/films").join(path);
            let is_trailer = is_trailer_of(&path, minutes, names, film);
            assert_eq!(is_trailer, expected, "{path:?}");
        }
        assert!(is_likely_extra(2, 155));
        assert!(!is_likely_extra(5, 12) && !is_likely_extra(40, 155));
    }
}
