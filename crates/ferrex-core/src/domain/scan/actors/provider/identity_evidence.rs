//! What names, NFO files and `.plexmatch` say about a film or a series.

use std::{borrow::Cow, iter::successors, path::Path, sync::LazyLock};

use regex::Regex;
use tokio::io::AsyncReadExt;

use super::{
    choice::is_no_title,
    evidence::{
        Name, ProviderId, Reading, Said, Source, Subject, Told, is_no_name,
        is_of_extra, says_nothing,
    },
    local_nfo::{add_nfo, single_movie_in_directory},
};
use crate::{
    domain::{
        media::tv_parser::TvParser,
        scan::orchestration::{
            context::SeriesHint, series::clean_series_title,
        },
    },
    error::{MediaError, Result},
    infra::media::metadata::FilenameParser,
    types::files::ParsedMediaInfo,
};

static PATH_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)([\[({])(tmdb|imdb|tvdb)(?:id)?[-=]([^\])}]*)([\])}])")
        .expect("provider tag pattern")
});
static TITLE_AND_YEAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.+?)\s*\(((?:18|19|20)\d{2})\)\s*$")
        .expect("film folder pattern")
});
/// The years of several films, as in `Rocky 1976-1990`.
static YEARS: LazyLock<Regex> = LazyLock::new(|| {
    let year = r"((?:19|20)\d{2})";
    let years = format!(r"(?:^|\D){year}(?:\s*[-–]\s*{year})+(?:\D|$)");
    Regex::new(&years).expect("years of films pattern")
});
/// What a folder has besides the film, as in `Dune (1984) + Extras`.
static WITH_EXTRAS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:[+&]|\b(?:incl|plus|with))[\s._]*(?:bonus|extras?)\b")
        .expect("film with extras pattern")
});
/// A last word about the release, as in `Rocky German DL`. A few titles end
/// like that, such as `Saw 3D`.
static OF_RELEASE: LazyLock<Regex> = LazyLock::new(|| {
    let cut = "(?:director'?s|extended|special|theatrical) (?:cut|edition)";
    let version = "3d|extended|imax|internal|limited|proper|remastered\
                   |repack|theatrical|uncut|unrated";
    let language = "dl|dubbed|french|german|hindi|italian|multi|russian\
                    |spanish|subbed|truefrench|vostfr";
    Regex::new(&format!("(?i)(?:^| )(?:{cut}|{version}|{language})$"))
        .expect("release word pattern")
});
/// What some put in front of a title: a site, a number or the year, as in
/// `01. Rocky`. A few titles begin like that, such as `127 Hours`.
static IN_FRONT: LazyLock<Regex> = LazyLock::new(|| {
    let site = r"\W*www\.[\w-]+\.\w{2,4}\W+";
    let number = r"\d{1,3}(?:\.\s+|\s*[-_]\s*)|0\d+[\s.]+";
    let year = r"((?:19|20)\d{2})[\s._-]+";
    Regex::new(&format!("(?i)^(?:{site}|{number}|{year})"))
        .expect("pattern for what is in front of a title")
});
const BRACKETS: [char; 4] = ['(', ')', '[', ']'];

impl Said {
    /// Fansub groups and technical tags are not part of the title. Keep the
    /// full readings as alternatives and never replace a local title or ID.
    pub(super) fn anime_release(&mut self, path: &Path, film: bool) {
        if !self.ids.is_empty()
            || self.title.as_ref().is_some_and(|title| {
                !matches!(title.from, Source::Folder | Source::Name)
            })
        {
            return;
        }
        let name = if film {
            path.file_stem()
        } else {
            path.file_name()
        };
        let Some(name) = name.and_then(|s| s.to_str()) else {
            return;
        };
        if !name.trim_start().starts_with('[') {
            return;
        }
        static RELEASE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^\s*(?:\[[^\]]{1,96}\]\s*)+").expect("release prefix")
        });
        static SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?:\s*\[[^\]]{1,96}\])+\s*$").expect("release suffix")
        });
        let stem = RELEASE.replace(name, "");
        let stem = SUFFIX.replace(&stem, "");
        let source = if film { Source::Name } else { Source::Folder };
        if stem.trim().is_empty() || stem == name {
            return;
        }
        let Some(mut best) = readings(&stem, source).into_iter().next() else {
            return;
        };
        best.year = best.year.or(self.year());
        if is_no_name(&best.title) || self.title() == Some(best.title.as_str())
        {
            return;
        }
        self.otherwise = self
            .readings()
            .into_iter()
            .filter(|item| *item != best)
            .collect();
        self.read_as(&best);
    }

    pub(super) async fn anime_film(&mut self, path: &Path) -> Result<()> {
        if !self.ids.is_empty()
            || self.title.as_ref().is_some_and(|t| {
                !matches!(t.from, Source::Name | Source::Folder)
            })
        {
            return Ok(());
        }
        if let Some((title, year)) =
            crate::domain::scan::catalog::profile_film(path)
                .await
                .map_err(|_| {
                    MediaError::InvalidMedia(
                        "invalid local film evidence".into(),
                    )
                })?
        {
            self.otherwise = self.readings();
            self.read_as(&Reading {
                title,
                year: year.or(self.year()),
                from: Source::Ferrex,
            });
        } else {
            self.anime_release(path, true);
        }
        Ok(())
    }

    /// What a film file says by its name, its folder and the files beside it.
    pub async fn of_film(path: &Path, own_folder: bool) -> Result<Self> {
        let mut said = Self::of_film_name(path, own_folder)?;
        let named_sidecar = read_sidecar(&path.with_extension("nfo")).await?;
        if let Some(xml) = named_sidecar {
            add_nfo(&mut said, &xml, "movie")?;
        } else if let Some(parent) = path.parent().filter(|_| own_folder)
            && let Some(xml) = read_sidecar(&parent.join("movie.nfo")).await?
            && single_movie_in_directory(path).await?
        {
            add_nfo(&mut said, &xml, "movie")?;
        }
        Ok(said)
    }

    /// The same without looking at the disk.
    pub fn of_film_name(path: &Path, own_folder: bool) -> Result<Self> {
        let mut said = Self::default();
        let file = path.file_stem().and_then(|name| name.to_str());
        let folder = path
            .parent()
            .filter(|_| own_folder)
            .and_then(|folder| folder.file_name()?.to_str());
        for (name, from) in [(file, Source::Name), (folder, Source::Folder)] {
            said.add_ids(name.unwrap_or_default(), from)?;
        }
        let file = file.unwrap_or_default();
        let names_by = |read: Read| match folder {
            Some(folder) => names_of_film(path, file, folder, read),
            None => (read(file, Source::Name), Vec::new()),
        };
        let (names, also) = names_by(readings);
        let known = [names.clone(), also.clone()].concat();
        let (short, short_also) = names_by(short_readings);
        said.shorter = [short, short_also].map(|mut all| {
            all.retain(|name| !known.contains(name));
            all
        });
        let mut names = names.into_iter();
        if let Some(likeliest) = names.next() {
            said.read_as(&likeliest);
        }
        said.otherwise = names.collect();
        said.also = also;
        Ok(said)
    }

    /// What the folder of a series says by its name and the files in it.
    pub async fn of_series(root: &Path, hint: &SeriesHint) -> Result<Self> {
        let mut said = Self::of_series_name(root, hint)?;
        if let Some(xml) = read_sidecar(&root.join("tvshow.nfo")).await? {
            add_nfo(&mut said, &xml, "tvshow")?;
        }
        if let Some(hints) = read_sidecar(&root.join(".plexmatch")).await? {
            said.add_plexmatch(&hints)?;
        }
        Ok(said)
    }

    /// The same without looking at the disk.
    pub(super) fn of_series_name(
        root: &Path,
        hint: &SeriesHint,
    ) -> Result<Self> {
        let mut said = Self::default();
        if let Some(name) = root.file_name().and_then(|name| name.to_str()) {
            said.add_ids(name, Source::Folder)?;
        }
        // The hint has words of its own for a folder that says nothing.
        if !is_no_title(Subject::Series, &hint.title) {
            said.add_name(&hint.title, hint.year, Source::Folder);
        }
        Ok(said)
    }

    pub(super) fn add_id(
        &mut self,
        provider: &str,
        value: &str,
        from: Source,
    ) -> Result<()> {
        let value = ProviderId::parse(provider, value)?;
        if !self.ids.iter().any(|known| known.value == value) {
            self.ids.push(Told { value, from });
        }
        Ok(())
    }

    /// Numbers in a name, such as `{tmdb-603}`.
    fn add_ids(&mut self, name: &str, from: Source) -> Result<()> {
        for tag in PATH_ID.captures_iter(name) {
            if !matches!(
                (&tag[1], &tag[4]),
                ("[", "]") | ("(", ")") | ("{", "}")
            ) {
                return Err(MediaError::InvalidMedia(
                    "mismatched brackets around explicit provider ID".into(),
                ));
            }
            self.add_id(&tag[2].to_ascii_lowercase(), &tag[3], from)?;
        }
        Ok(())
    }

    fn add_name(&mut self, title: &str, year: Option<u16>, from: Source) {
        let value = clean_series_title(&PATH_ID.replace_all(title, " "));
        self.title = (!value.is_empty()).then_some(Told { value, from });
        self.year = year.map(|value| Told { value, from });
    }

    fn add_plexmatch(&mut self, contents: &str) -> Result<()> {
        let from = Source::Plexmatch;
        for line in contents.trim_start_matches('\u{feff}').lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "title" | "show" if !value.is_empty() => {
                    let value = value.to_owned();
                    self.title = Some(Told { value, from });
                }
                "year" => {
                    let value = value
                        .parse::<u16>()
                        .ok()
                        .filter(|year| (1800..=2200).contains(year))
                        .ok_or_else(|| {
                            MediaError::InvalidMedia(
                                "invalid .plexmatch year".into(),
                            )
                        })?;
                    self.year = Some(Told { value, from });
                }
                "tmdbid" | "imdbid" | "tvdbid" => {
                    let provider = key.trim().to_ascii_lowercase();
                    let provider = provider.trim_end_matches("id");
                    self.add_id(provider, value, from)?;
                }
                "guid" => {
                    let (provider, id) =
                        value.split_once("://").ok_or_else(|| {
                            MediaError::InvalidMedia(
                                "invalid .plexmatch GUID".into(),
                            )
                        })?;
                    self.add_id(&provider.to_ascii_lowercase(), id, from)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// What the name of a film's file says by itself, such as `dune 1984`. Files
/// in the same folder that say the same are the same film.
pub(crate) fn name_says(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let (title, year) = parse_loose_file_name(&name);
    let title = clean_series_title(&PATH_ID.replace_all(&title, " "));
    match year {
        Some(year) => format!("{title} {year}").to_lowercase(),
        None => title.to_lowercase(),
    }
}

type Read = fn(&str, Source) -> Vec<Reading>;

/// What a film is called by its file or by the folder that it has for itself,
/// and what the other one of them says if that is something else. There can be
/// more films in such a folder, so it only counts if it is sure to mean one
/// film, or if the file says less.
fn names_of_film(
    path: &Path,
    file: &str,
    folder: &str,
    read: Read,
) -> (Vec<Reading>, Vec<Reading>) {
    let is_title = TITLE_AND_YEAR.is_match(&without_ids(folder));
    let of_many = if is_title { None } else { name_of_many(folder) };
    let means_one = of_many.is_none() && means_one_film(folder);
    let by_file = read(file, Source::Name);
    let by_folder = read(of_many.as_deref().unwrap_or(folder), Source::Folder);
    let (file, folder) = (&by_file[0], &by_folder[0]);
    let same = by_file.iter().find(|name| name.agrees_with(folder));
    let none = Vec::new();
    if folder.title.is_empty() {
        return (by_file, none);
    }
    if is_title {
        let disagrees = file.year.is_some() && same.is_none();
        return (by_folder, if disagrees { by_file } else { none });
    }
    if file.title.is_empty() || file.year.is_none() && is_no_name(&file.title) {
        return (by_folder, none);
    }
    // Something like `Movies 2020 1080p` has many of them.
    let means_one = means_one && !is_no_name(&folder.title);
    let says_less = file.year.is_none() && means_one && file.is_part_of(folder);
    // If the folder leads nowhere, the file still can.
    if says_less || same.is_some_and(|name| name.year.is_none()) {
        return (joined(by_folder, by_file), none);
    }
    if same.is_some() {
        return (joined(by_file, by_folder), none);
    }
    // An extra in the folder of a film is not that film.
    if is_of_extra(&file.title, &folder.title) {
        return (by_file, none);
    }
    if means_one {
        return if file.year.is_some() {
            (by_file, by_folder)
        } else {
            (by_folder, by_file)
        };
    }
    // The folder of `Das Boot part 1` can be called like the whole film.
    let is_part = TvParser::parse_episode_info(path).is_some();
    if is_part && !is_of_year(folder, file) {
        return (joined(by_file, by_folder), none);
    }
    (by_file, none)
}

/// The name of a folder that says that it has more than one film, without the
/// words that say so.
fn name_of_many(folder: &str) -> Option<String> {
    let folder = without_ids(folder);
    let mut name = WITH_EXTRAS.replace(&folder, " ").into_owned();
    let years = YEARS.captures(&name).and_then(|years| {
        let (first, last) = (years.get(1)?, years.get(2)?);
        // A film about some years has its own year after them.
        let later = FilenameParser::new().find_year(&name[last.end()..]);
        (first.as_str() < last.as_str() && later.is_none())
            .then_some(first.start()..last.end())
    });
    if let Some(years) = years {
        name.replace_range(years, " ");
    }
    (name != folder).then_some(name)
}

/// Whether a folder like `2010` has the films of that year. There is a film
/// called `2012`, too, but its file says little more, as in `2012 part 1`.
fn is_of_year(folder: &Reading, file: &Reading) -> bool {
    let year = folder.title.parse::<u16>();
    let rest = file.title.strip_prefix(&folder.title);
    let rest = rest.unwrap_or(&file.title).split_whitespace();
    year.is_ok_and(|year| (1900..2100).contains(&year)) && rest.count() > 2
}

/// Whether a folder has a name that only one film can have.
pub(in crate::domain::scan) fn is_of_one_film(folder: &str) -> bool {
    TITLE_AND_YEAR.is_match(&without_ids(folder))
        || name_of_many(folder).is_none() && means_one_film(folder)
}

/// Whether a folder has the name of one film, though not only that.
fn means_one_film(folder: &str) -> bool {
    let folder = without_ids(folder);
    let parser = FilenameParser::new();
    parser.find_year(&folder).is_some_and(|year| {
        folder[..year.start].ends_with(['(', '['])
            || parser.extract_resolution(&folder).is_some()
            || parser.extract_source(&folder).is_some()
    })
}

/// How the name of a film can be read, the likeliest way first.
pub(in crate::domain::scan) fn readings(
    name: &str,
    from: Source,
) -> Vec<Reading> {
    let name = without_ids(name);
    let mut all = Vec::new();
    let mut add = |title: &str, year| {
        let title = clean_series_title(title);
        add_reading(&mut all, Reading { title, year, from });
    };
    if let Some(found) = TITLE_AND_YEAR.captures(&name) {
        add(&found[1], found[2].parse().ok());
    }
    let (title, year) = parse_loose_file_name(&name);
    add(&title, year);

    let parser = FilenameParser::new();
    let clean = |part: &str| parser.clean_movie_title(part, None);
    let at = parser.find_year(&name).unwrap_or(name.len()..name.len());
    let before = name[..at.start].trim_end_matches(BRACKETS);
    let (title, after) = (clean(before), clean(&name[at.end..]));
    // What follows the year is often about the release, as in `Rocky 1976
    // Remastered`. But an extra of a film is not the film.
    if !is_of_extra(&after, &title) {
        add(&title, year);
        // Brackets can belong to the title, as in `(500) Days of Summer`.
        add(&clean(&before.replace(BRACKETS, " ")), year);
    }
    // The year can, too, as in `Wonder Woman 1984`.
    let whole = clean(&name);
    if whole.contains(&name[at]) {
        add(&whole, None);
    }
    if all.is_empty() {
        let title = String::new();
        all.push(Reading { title, year, from });
    }
    all
}

/// The same, and then with less and less of the name: without the last words
/// about the release, and without what stands in front of the title.
fn short_readings(name: &str, from: Source) -> Vec<Reading> {
    let mut all = readings(name, from);
    let (mut rest, mut year) = (name, None);
    loop {
        for reading in readings(rest, from) {
            let year = reading.year.or(year);
            let titles = successors(Some(reading.title.as_str()), |title| {
                Some(&title[..OF_RELEASE.find(title)?.start()])
            });
            let titles: Vec<_> = titles.collect();
            // Words about the release alone are no title.
            if titles.ends_with(&[""]) {
                continue;
            }
            let titles = titles.into_iter();
            for title in titles.filter(|title| says_enough(title, year)) {
                let title = title.to_owned();
                add_reading(&mut all, Reading { title, year, from });
            }
        }
        let Some(front) = IN_FRONT.captures(rest) else {
            return all;
        };
        let new = front.get(1).and_then(|year| year.as_str().parse().ok());
        year = new.or(year);
        rest = &rest[front[0].len()..];
    }
}

/// Whether a part of a name can be a title. A number alone can be anything.
fn says_enough(part: &str, year: Option<u16>) -> bool {
    (year.is_some() || part.contains(char::is_alphabetic))
        && !Name::new(part).words.is_empty()
        && !says_nothing(part)
}

/// Adds another way to read a name, if it says anything new.
fn add_reading(all: &mut Vec<Reading>, new: Reading) {
    let says = |one: &Reading| (Name::new(&one.title).plain, one.year);
    let what = says(&new);
    if !what.0.is_empty() && all.iter().all(|one| says(one) != what) {
        all.push(new);
    }
}

/// The ways to read two names, those of the first one first.
fn joined(mut first: Vec<Reading>, then: Vec<Reading>) -> Vec<Reading> {
    for name in then {
        add_reading(&mut first, name);
    }
    first
}

fn without_ids(name: &str) -> Cow<'_, str> {
    PATH_ID.replace_all(name, " ")
}

/// The title and the year in the name of a film's file.
fn parse_loose_file_name(name: &str) -> (String, Option<u16>) {
    match FilenameParser::new().parse_movie_basename(name) {
        Some(ParsedMediaInfo::Movie(film)) => (film.title, film.year),
        _ => (name.to_owned(), None),
    }
}

pub(super) async fn read_sidecar(path: &Path) -> Result<Option<String>> {
    let metadata = match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() {
        return Err(MediaError::InvalidMedia(
            "identity sidecar must be a regular file".into(),
        ));
    }

    const MAX_SIDECAR_BYTES: u64 = 1024 * 1024;
    let mut contents = String::new();
    tokio::fs::File::open(path)
        .await?
        .take(MAX_SIDECAR_BYTES + 1)
        .read_to_string(&mut contents)
        .await?;
    if contents.len() as u64 > MAX_SIDECAR_BYTES {
        return Err(MediaError::InvalidMedia(
            "identity sidecar is too large".into(),
        ));
    }
    Ok(Some(contents))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::scan::orchestration::series::DefaultSeriesResolver;

    #[test]
    fn numbers_survive_the_cleaning_of_the_title_and_compete() {
        let mut said = Said::default();
        said.add_ids(
            "Archer (2009) {tmdb-10283} [imdbid=tt1486217]",
            Source::Folder,
        )
        .unwrap();
        said.add_plexmatch("# a comment\nShow: Archer\nYear: 2009\nGUID: tvdb://110381\nTmdbId: 42").unwrap();
        assert_eq!((said.title(), said.year()), (Some("Archer"), Some(2009)));
        let ids: Vec<_> = said
            .ids
            .iter()
            .map(|id| (id.value.clone(), id.from))
            .collect();
        assert_eq!(
            ids,
            [
                (ProviderId::Tmdb(10283), Source::Folder),
                (ProviderId::Imdb("tt1486217".into()), Source::Folder),
                (ProviderId::Tvdb(110381), Source::Plexmatch),
                (ProviderId::Tmdb(42), Source::Plexmatch),
            ]
        );
        assert!(said.add_ids("Archer {tmdb-0}", Source::Folder).is_err());
    }

    #[test]
    fn a_film_is_called_like_its_own_folder_or_like_the_file() {
        use Source::*;
        for (path, title, year, from) in [
            ("The Fall (2006)/x.mkv", "The Fall", Some(2006), Folder),
            (
                "The Fall (2006) Remux/x.mkv",
                "The Fall",
                Some(2006),
                Folder,
            ),
            (
                "The.Fall.2006.1080p.WEB-DL-GRP/grp-tf.mkv",
                "The Fall",
                Some(2006),
                Folder,
            ),
            ("The Fall 2006/The Fall.mkv", "The Fall", Some(2006), Folder),
            ("The Fall/The.Fall.2006.mkv", "The Fall", Some(2006), Name),
            ("The Fall {tmdb-1984}/film.mkv", "The Fall", None, Folder),
            ("The Fall/cd1.mkv", "The Fall", None, Folder),
            // There can be other films in a folder.
            ("Rocky/Rocky II (1979).mkv", "Rocky II", Some(1979), Name),
            (
                "Rocky.1976-2006.1080p/Rocky.II.1979.mkv",
                "Rocky II",
                Some(1979),
                Name,
            ),
            ("Rocky/Movie 43.mkv", "Movie 43", None, Name),
            ("Rocky/Extras disc 3.mkv", "Extras disc 3", None, Name),
            ("Rocky (1976-1990) 1080p/film.mkv", "Rocky", None, Folder),
            // Or something else that belongs to it.
            (
                "Rocky (1976) + Extras (1080p x265)/Rocky.mkv",
                "Rocky",
                Some(1976),
                Folder,
            ),
            (
                "Rocky (1976) + Extras (1080p x265)/Stunts.mkv",
                "Stunts",
                None,
                Name,
            ),
            // This one is about some years.
            (
                "Stalingrad.1942-1943.1993.1080p/film.mkv",
                "Stalingrad 1942 1943",
                Some(1993),
                Folder,
            ),
        ] {
            let said = Said::of_film_name(Path::new(path), true).unwrap();
            assert_eq!(
                (said.title(), said.year()),
                (Some(title), year),
                "{path}"
            );
            assert_eq!(said.title.unwrap().from, from, "{path}");
        }
    }

    #[test]
    fn a_name_that_leads_nowhere_can_be_read_in_another_way() {
        for (path, own_folder, expected) in [
            ("The Fall (2006).mkv", false, vec![("The Fall", Some(2006))]),
            (
                "Rocky.1976.Remastered.1080p.mkv",
                false,
                vec![
                    ("Rocky Remastered", Some(1976)),
                    ("Rocky", Some(1976)),
                    ("Rocky 1976 Remastered", None),
                ],
            ),
            (
                "Wonder Woman 1984.mkv",
                false,
                vec![("Wonder Woman", Some(1984)), ("Wonder Woman 1984", None)],
            ),
            (
                "(500) Days of Summer (2009).mkv",
                false,
                vec![
                    ("(500) Days of Summer", Some(2009)),
                    ("Days of Summer", Some(2009)),
                ],
            ),
            (
                "(500) Days of Summer.mkv",
                false,
                vec![("Days of Summer", None), ("500 Days of Summer", None)],
            ),
            (
                "[REC].2007.1080p.mkv",
                false,
                vec![("REC", Some(2007)), ("2007", None)],
            ),
            // This is not the film.
            (
                "The Fall (2006) Making Of.mkv",
                false,
                vec![("The Fall Making Of", Some(2006))],
            ),
            // The folder can have the name of the whole film.
            (
                "Das Boot/Das Boot part 1.mkv",
                true,
                vec![("Das Boot part 1", None), ("Das Boot", None)],
            ),
            (
                "Blade Runner 2049/Blade Runner 2049 part 1.mkv",
                true,
                vec![
                    ("Blade Runner part 1", Some(2049)),
                    ("Blade Runner", Some(2049)),
                    ("Blade Runner 2049 part 1", None),
                    ("Blade Runner 2049", None),
                ],
            ),
            ("Dune/Rocky II.mkv", true, vec![("Rocky II", None)]),
            // The year of the folder can be wrong.
            (
                "Rocky (1990) [1080p]/Rocky.mkv",
                true,
                vec![("Rocky", Some(1990)), ("Rocky", None)],
            ),
            (
                "Rocky Set 1990 1080p/Rocky.mkv",
                true,
                vec![
                    ("Rocky Set", Some(1990)),
                    ("Rocky Set 1990", None),
                    ("Rocky", None),
                ],
            ),
            // This folder has the films of a year, or the one called so.
            ("2012/Rocky part 1.mkv", true, vec![("Rocky part 1", None)]),
            (
                "2012/2012 part 1.mkv",
                true,
                vec![("2012 part 1", None), ("2012", None)],
            ),
        ] {
            let path = Path::new(path);
            let said = Said::of_film_name(path, own_folder).unwrap();
            let names = said.readings();
            let names = names.iter();
            let names = names.map(|name| (name.title.as_str(), name.year));
            assert_eq!(names.collect::<Vec<_>>(), expected, "{path:?}");
        }
    }

    #[test]
    fn some_of_a_name_can_be_about_the_release() {
        for (path, expected) in [
            ("Rocky (1976).mkv", vec![]),
            (
                "Rocky.German.DL.1080p-GRP.mkv",
                vec![("Rocky German", None), ("Rocky", None)],
            ),
            (
                "Rocky.Director's.Cut.1976.1080p.mkv",
                vec![("Rocky", Some(1976))],
            ),
            ("01. Rocky (1976).mkv", vec![("Rocky", Some(1976))]),
            (
                "01 - 1976 - Rocky.mkv",
                vec![("1976 Rocky", None), ("Rocky", Some(1976))],
            ),
            (
                "www.Site.org - Rocky (1976).mkv",
                vec![("Rocky", Some(1976))],
            ),
            // Both names can have such words.
            (
                "Dune.German.1984.1080p/Rocky.German.1976.mkv",
                vec![("Rocky", Some(1976)), ("Dune", Some(1984))],
            ),
            ("01. Rocky (1976)/film.mkv", vec![("Rocky", Some(1976))]),
            // Without them, nothing is left that is a title.
            ("The.Italian.2005.mkv", vec![]),
            ("127.Hours.2010.mkv", vec![]),
            ("2012.LIMITED.DVDRip.mkv", vec![]),
            ("300 Uncut.mkv", vec![]),
            ("01 - Trailer.mkv", vec![]),
        ] {
            let own_folder = path.contains('/');
            let path = Path::new(path);
            let said = Said::of_film_name(path, own_folder).unwrap();
            let names = said.shorter.concat();
            let names = names.iter();
            let names = names.map(|name| (name.title.as_str(), name.year));
            assert_eq!(names.collect::<Vec<_>>(), expected, "{path:?}");
        }
    }

    #[test]
    fn a_film_can_have_another_name_in_a_folder_that_means_one() {
        for (path, name, also) in [
            (
                "Dune (1984)/Dune.2021.mkv",
                ("Dune", Some(1984)),
                Some(("Dune", Some(2021))),
            ),
            (
                "The.Fall.2006.1080p-GRP/rocky.mkv",
                ("The Fall", Some(2006)),
                Some(("rocky", None)),
            ),
            (
                "The.Fall.2006.1080p-GRP/Rocky.1976.mkv",
                ("Rocky", Some(1976)),
                Some(("The Fall", Some(2006))),
            ),
            // The same film, though one of them says less.
            (
                "The.Fall.2006.1080p-GRP/fall.mkv",
                ("The Fall", Some(2006)),
                None,
            ),
            (
                "Alien (1979)/Alien.1979.Remastered.mkv",
                ("Alien", Some(1979)),
                None,
            ),
            (
                "Blade Runner 2049 (2017)/Blade.Runner.2049.mkv",
                ("Blade Runner 2049", Some(2017)),
                None,
            ),
            // This is not that film.
            (
                "The.Fall.2006.1080p-GRP/the.fall.making.of.mkv",
                ("the fall making of", None),
                None,
            ),
            // But this can be the one that the folder says.
            (
                "The.Interview.2014.1080p-GRP/The Interview part 1.mkv",
                ("The Interview", Some(2014)),
                Some(("The Interview part 1", None)),
            ),
            // These folders are for many films.
            ("Kids/Rocky.1976.mkv", ("Rocky", Some(1976)), None),
            (
                "The Fall (2006-2019) 1080p/The.Fall.2006.mkv",
                ("The Fall", Some(2006)),
                None,
            ),
            (
                "Rocky.1976-1990.1080p-GRP/Rocky II.mkv",
                ("Rocky II", None),
                None,
            ),
            (
                "Movies 2020 1080p/Dune.2021.mkv",
                ("Dune", Some(2021)),
                None,
            ),
        ] {
            let said = Said::of_film_name(Path::new(path), true).unwrap();
            let other = said.also.first();
            let other = other.map(|name| (name.title.as_str(), name.year));
            assert_eq!(said.title(), Some(name.0), "{path}");
            assert_eq!((said.year(), other), (name.1, also), "{path}");
        }
    }

    #[test]
    fn a_folder_with_one_season_does_not_say_the_series() {
        for (folder, title) in [
            ("The Office (2005)", Some("The Office")),
            ("Season 1", None),
            ("Specials", None),
        ] {
            let hint = DefaultSeriesResolver::derive_hint_from_folder(folder);
            let said = Said::of_series_name(Path::new(folder), &hint).unwrap();
            assert_eq!(said.title(), title, "{folder}");
        }
    }

    #[tokio::test]
    async fn a_file_beside_the_film_knows_better_than_its_name() {
        let folder = tempfile::tempdir().unwrap();
        let film = folder.path().join("01. The Fall (2006)").join("film.mkv");
        std::fs::create_dir(film.parent().unwrap()).unwrap();
        std::fs::write(&film, b"synthetic").unwrap();
        let nfo = "<movie><title>S.W.A.T.</title><uniqueid type=\"tmdb\">9257</uniqueid></movie>";
        std::fs::write(film.with_file_name("movie.nfo"), nfo).unwrap();
        let said = Said::of_film(&film, true).await.unwrap();
        let from = Source::Nfo;
        // A title in such a file is written as it should be.
        assert_eq!(
            said.title,
            Some(Told {
                value: "S.W.A.T.".into(),
                from
            })
        );
        assert_eq!(
            said.ids,
            [Told {
                value: ProviderId::Tmdb(9257),
                from
            }]
        );
        assert_eq!(said.year(), Some(2006), "only the folder says it");
        assert_eq!(said.shorter.concat(), [], "nobody needs another name");
    }
}

#[cfg(test)]
mod anime_tests {
    use super::*;

    #[tokio::test]
    async fn catalog_profile_film_prefers_recorded_name_and_id() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("[Test] Old [BD].mkv");
        std::fs::write(
            file.with_extension("ferrex.json"),
            r#"{"title":"Moon Harbor","released":"2024-08-01"}"#,
        )
        .unwrap();
        let mut said = Said::default();
        said.anime_film(&file).await.unwrap();
        assert_eq!(said.title(), Some("Moon Harbor"));
        assert_eq!(said.year(), Some(2024));
        said.title = Some(Told {
            value: "Local".into(),
            from: Source::Nfo,
        });
        said.anime_film(&file).await.unwrap();
        assert_eq!(said.title(), Some("Local"));
    }

    #[test]
    fn release_tags_can_supply_a_name_but_never_override_a_known_title() {
        let mut said = Said::default();
        let file = Path::new("[Group] Moon Harbor [1080p] [0BADF00D].mkv");
        said.anime_release(file, true);
        assert_eq!(said.title(), Some("Moon Harbor"));
        said.title = Some(Told {
            value: "My local name".into(),
            from: Source::Nfo,
        });
        said.anime_release(file, true);
        assert_eq!(said.title(), Some("My local name"));
    }
}
