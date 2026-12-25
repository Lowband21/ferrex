//! What names, NFO files and `.plexmatch` say about a film or a series.

use std::{path::Path, sync::LazyLock};

use regex::Regex;
use tokio::io::AsyncReadExt;

use super::{
    evidence::{ProviderId, Said, Source, Told},
    local_nfo::{add_nfo, single_movie_in_directory},
};
use crate::{
    domain::scan::orchestration::{
        context::SeriesHint, series::clean_series_title,
    },
    error::{MediaError, Result},
    infra::media::metadata::FilenameParser,
    types::files::ParsedMediaInfo,
};

static PATH_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)([\[({])(tmdb|imdb|tvdb)(?:id)?[-=]([^\])}]*)([\])}])")
        .expect("provider tag pattern")
});
static FOLDER_YEAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.+?)\s*\((\d{4})\)(?:\s.+)?\s*$")
        .expect("film folder pattern")
});
static FILE_YEAR_IN_PARENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.+?)\s*\((\d{4})\)").expect("film file pattern")
});
static FILE_YEAR_IN_DOTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.+?)[\.\s]+(\d{4})[\.\s]").expect("film file pattern")
});

impl Said {
    /// What a film file says by its name, its folder and the files beside it.
    /// The folder counts more than the file if the film has one of its own.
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
        let ((title, year), from) = match (folder, file) {
            (Some(name), _) if !name.trim().is_empty() => {
                (parse_folder_name(name), Source::Folder)
            }
            (_, Some(name)) if own_folder => {
                (parse_file_name(name), Source::Name)
            }
            (_, name) => (
                parse_loose_file_name(name.unwrap_or_default()),
                Source::Name,
            ),
        };
        said.add_name(&title, year, from);
        Ok(said)
    }

    /// What the folder of a series says by its name and the files in it.
    pub async fn of_series(root: &Path, hint: &SeriesHint) -> Result<Self> {
        let mut said = Self::default();
        if let Some(name) = root.file_name().and_then(|name| name.to_str()) {
            said.add_ids(name, Source::Folder)?;
        }
        said.add_name(&hint.title, hint.year, Source::Folder);
        if let Some(xml) = read_sidecar(&root.join("tvshow.nfo")).await? {
            add_nfo(&mut said, &xml, "tvshow")?;
        }
        if let Some(hints) = read_sidecar(&root.join(".plexmatch")).await? {
            said.add_plexmatch(&hints)?;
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

/// The title and the year in one of the names below.
type Parsed = (String, Option<u16>);

fn parse_folder_name(name: &str) -> Parsed {
    match FOLDER_YEAR.captures(name) {
        Some(found) => (found[1].trim().to_owned(), found[2].parse().ok()),
        None => (name.trim().to_owned(), None),
    }
}

/// A file in a folder that says nothing.
fn parse_file_name(name: &str) -> Parsed {
    let found = FILE_YEAR_IN_PARENS
        .captures(name)
        .or_else(|| FILE_YEAR_IN_DOTS.captures(name));
    match found {
        Some(found) => {
            let title = found[1].replace(['.', '_'], " ");
            (title.trim().to_owned(), found[2].parse().ok())
        }
        None => {
            let title = name.split(['[', '(', '{']).next().unwrap_or(name);
            (title.replace(['.', '_', '-'], " ").trim().to_owned(), None)
        }
    }
}

/// A file beside other films.
fn parse_loose_file_name(name: &str) -> Parsed {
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
        for (path, own_folder, title, year, from) in [
            (
                "/f/The Fall (2006) Remux/x.mkv",
                true,
                "The Fall",
                Some(2006),
                Source::Folder,
            ),
            (
                "/f/The.Fall.1080p/x.mkv",
                true,
                "The Fall 1080p",
                None,
                Source::Folder,
            ),
            (
                "/f/The Fall {tmdb-14784}/x.mkv",
                true,
                "The Fall",
                None,
                Source::Folder,
            ),
            (
                "/f/The.Fall.2006.1080p.mkv",
                false,
                "The Fall",
                Some(2006),
                Source::Name,
            ),
        ] {
            let said = Said::of_film_name(Path::new(path), own_folder).unwrap();
            assert_eq!(
                (said.title(), said.year()),
                (Some(title), year),
                "{path}"
            );
            assert_eq!(said.title.unwrap().from, from, "{path}");
        }
    }

    #[tokio::test]
    async fn a_file_beside_the_film_knows_better_than_its_name() {
        let folder = tempfile::tempdir().unwrap();
        let film = folder.path().join("The Fall (2006)").join("film.mkv");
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
    }
}
