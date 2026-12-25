use crate::{
    domain::media::extras::ExtrasParser,
    domain::media::tv_parser::TvParser,
    types::{
        files::{ParsedEpisodeInfo, ParsedMediaInfo, ParsedMovieInfo},
        library::LibraryType,
    },
};
use regex::{Captures, Regex};
use std::{path::Path, sync::LazyLock};
use tracing::info;

// Patterns in the names of films. When somebody decides about a film, the
// names of all files beside it are read, so these are compiled only once.
static FILM_EXTENSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\.(mkv|mp4|avi|mov|wmv|flv|webm|m4v|mpg|mpeg)$")
        .expect("film extension pattern")
});
// Only a dash after a digit or a closing bracket counts, so a hyphenated
// title such as "Spider-Man" keeps its last word.
static FILM_RELEASE_GROUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"([0-9\)\]])-\w+$").expect("film release group pattern")
});
static IN_BRACKETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[.*?\]").expect("bracket pattern"));
static IN_PARENTHESES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\([^()]*\)").expect("parenthesis pattern"));
// Each indicator must stand between delimiters, so short ones like "TS" or
// "DV" do not cut titles such as "Boogie Nights" mid-word.
static QUALITY_CUTOFF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)[\s._\-\(\[]+(?:BluRay|Bluray|BDRip|BRRip|WEBRip|WEB-DL|WEBDL-1080p|WebDl|SDTV|HDTV|DVDRip|CAM|TS|HC|HDCAM|HDRip|dvd|dvdrip|xvid|divx|x264|x265|h264|h265|hevc|10bit|10\s*bit|HDR|HDR10|DV|AC3|AAC|DTS|FLAC|Remux|REMUX|1080p|720p|480p|2160p|4K|UHD|\d{3,4}p)(?:[\s._\-\)\]]|$).*$"
    )
    .expect("quality pattern")
});
// Edition cues require an explicit tag or a delimited suffix.
static EDITION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\s*(?:\{edition-[^}]+\}|\s+-\s+(?:unrated|extended(?: cut| edition)?|director'?s?\s*cut|theatrical(?: cut| edition)?|special\s*edition|ultimate\s*edition|final\s*cut|remastered|uncut))\s*$"
    )
    .expect("edition pattern")
});
static YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:19|20)\d{2}").expect("year pattern"));
static FOUR_DIGITS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b\d{4}\b").expect("number pattern"));
static RELEASE_GROUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-(\w+)(?:\.\w+)?$").expect("release group pattern")
});

#[derive(Debug, Clone, Default)]
pub struct FilenameParser {
    library_type: Option<LibraryType>,
}

impl FilenameParser {
    pub fn new() -> Self {
        Self { library_type: None }
    }

    pub fn with_library_type(library_type: LibraryType) -> Self {
        Self {
            library_type: Some(library_type),
        }
    }

    pub fn set_library_type(&mut self, library_type: Option<LibraryType>) {
        self.library_type = library_type;
    }

    /// Parse filename with library type context
    pub fn parse_filename_with_type<P: AsRef<Path>>(
        &self,
        file_path: P,
    ) -> Option<ParsedMediaInfo> {
        let file_path = file_path.as_ref();

        if self.library_type.is_none() && ExtrasParser::is_extra(file_path) {
            return None;
        }

        let episode = self.try_parse_episode(file_path);
        let movie = self.try_parse_movie(file_path);

        match self.library_type {
            Some(LibraryType::Series) => episode.or(movie),
            Some(LibraryType::Movies) => movie.or(episode),
            None => episode.or(movie),
        }
    }

    fn try_parse_episode(&self, file_path: &Path) -> Option<ParsedMediaInfo> {
        let filename = file_path.file_stem()?.to_str()?;
        let info = TvParser::parse_episode_info(file_path)?;
        let episode_title = TvParser::extract_episode_title(file_path)
            .and_then(|title| self.clean_episode_title(&title));

        let raw_show_name = self
            .preferred_series_name(file_path)
            .unwrap_or_else(|| self.clean_filename(filename));
        let show_name = self.clean_series_name(&raw_show_name);

        Some(ParsedMediaInfo::Episode(ParsedEpisodeInfo {
            show_name,
            season: info.season,
            episode: info.episode,
            episode_title,
            year: self.extract_year(filename),
            resolution: self.extract_resolution(filename),
            source: self.extract_source(filename),
            release_group: self.extract_release_group(filename),
        }))
    }

    fn try_parse_movie(&self, file_path: &Path) -> Option<ParsedMediaInfo> {
        let filename = file_path.file_stem()?.to_str()?;

        if TvParser::has_numbered_episode_address(file_path)
            || TvParser::parse_episode_info(file_path).is_some()
        {
            return None;
        }

        self.parse_as_movie(filename, file_path)
    }

    fn preferred_series_name(&self, file_path: &Path) -> Option<String> {
        TvParser::extract_series_name(file_path).or_else(|| {
            file_path
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str())
                .map(|s| s.to_string())
        })
    }

    fn clean_series_name(&self, raw: &str) -> String {
        let mut name = raw.replace(['.', '_'], " ");
        let year_pattern = Regex::new(r"\s*\(\d{4}\)\s*$").unwrap();
        name = year_pattern.replace(&name, "").to_string();

        let indicators = [
            r"(?i)[\s_-]s\d{1,3}e\d{1,3}",
            r"(?i)[\s_-]\d{1,2}x\d{1,3}",
            r"(?i)[\s_-]episode\s*\d{1,3}",
            r"(?i)[\s_-]part\s*\d{1,3}",
            r"(?i)[\s_-]chapter\s*\d{1,3}",
            r"(?i)[\s_-]\d{2,3}\s*-",
        ];

        let mut cutoff = name.len();
        for pattern in indicators {
            if let Some(m) = Regex::new(pattern).unwrap().find(&name) {
                cutoff = cutoff.min(m.start());
            }
        }
        name.truncate(cutoff);

        let release_suffix = Regex::new(r"\s*-\s*\w+$").unwrap();
        name = release_suffix.replace(&name, "").to_string();

        let cleaned = name.split_whitespace().collect::<Vec<_>>().join(" ");
        cleaned
            .trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '_')
            .to_string()
    }

    fn clean_episode_title(&self, raw: &str) -> Option<String> {
        let mut title = raw.replace(['.', '_'], " ");

        let noise_tokens = [
            "1080p", "720p", "2160p", "4K", "BluRay", "Bluray", "WEB-DL",
            "WEBRip", "WEBDL", "HDRip", "HDTV", "DVDRip", "x264", "x265",
            "HEVC", "10bit", "AAC", "DTS", "FLAC",
        ];
        for token in noise_tokens {
            let pattern = Regex::new(&format!(r"(?i)\b{}\b", token)).unwrap();
            title = pattern.replace_all(&title, "").to_string();
        }

        let release_suffix = Regex::new(r"\s*-\s*\w+$").unwrap();
        title = release_suffix.replace(&title, "").to_string();

        let cleaned = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    /// Force parse as movie (used when we know from folder structure)
    fn parse_as_movie(
        &self,
        filename: &str,
        file_path: &Path,
    ) -> Option<ParsedMediaInfo> {
        // First, try to parse the parent folder name
        if let Some(parent) = file_path.parent()
            && let Some(folder_name) = parent.file_name()
            && let Some(folder_str) = folder_name.to_str()
        {
            info!("Trying to parse movie from folder name: {}", folder_str);

            // Try to match "movie_name (year)" pattern in folder name
            let folder_regex = Regex::new(r"^(.+?)\s*\((\d{4})\)\s*$").ok();
            if let Some(regex) = folder_regex
                && let Some(captures) = regex.captures(folder_str)
                && let (Some(title_match), Some(year_match)) =
                    (captures.get(1), captures.get(2))
            {
                let title = title_match.as_str().trim().to_string();
                if let Ok(year) = year_match.as_str().parse::<u16>()
                    && (1900..=2100).contains(&year)
                {
                    info!(
                        "Successfully parsed movie from folder: {} ({})",
                        title, year
                    );
                    return Some(ParsedMediaInfo::Movie(ParsedMovieInfo {
                        title,
                        year: Some(year),
                        resolution: self.extract_resolution(filename),
                        source: self.extract_source(filename),
                        release_group: self.extract_release_group(filename),
                    }));
                }
            }
        }

        self.parse_movie_basename(filename)
    }

    pub(crate) fn parse_movie_basename(
        &self,
        filename: &str,
    ) -> Option<ParsedMediaInfo> {
        // Extract year from original filename first (before any modifications)
        let year = self.extract_year(filename);

        // Remove file extension first before any processing
        let mut cleaned_title = filename.to_string();
        cleaned_title = FILM_EXTENSION.replace(&cleaned_title, "").to_string();

        // Remove a trailing release group ("Movie.2019-GRP", "x264-GRP").
        cleaned_title = FILM_RELEASE_GROUP
            .replace(&cleaned_title, "${1}")
            .to_string();

        // Remove year from the title if present
        if let Some(y) = year {
            cleaned_title = cleaned_title.replace(&format!(" {y}"), "");
            cleaned_title = cleaned_title.replace(&format!("({y})"), "");
            cleaned_title = cleaned_title.replace(&format!(".{y}"), ""); // Handle .2008 at end
            cleaned_title = cleaned_title.replace(&format!(".{y}."), " ");
            cleaned_title = cleaned_title.replace(&format!(" {y} "), " ");
        }

        // Now clean the title
        cleaned_title = self.clean_movie_title(&cleaned_title, year);

        Some(ParsedMediaInfo::Movie(ParsedMovieInfo {
            title: cleaned_title,
            year,
            resolution: self.extract_resolution(filename),
            source: self.extract_source(filename),
            release_group: self.extract_release_group(filename),
        }))
    }

    /// Clean movie title more aggressively for TMDB search
    pub(crate) fn clean_movie_title(
        &self,
        title: &str,
        year: Option<u16>,
    ) -> String {
        let mut cleaned = title.to_string();

        // Remove file extensions first (case-insensitive)
        cleaned = FILM_EXTENSION.replace(&cleaned, "").to_string();

        // First pass: Remove everything in square brackets
        cleaned = IN_BRACKETS.replace_all(&cleaned, " ").to_string();

        // Remove everything after the first occurrence of common quality/format indicators
        // This handles cases like "Movie Title (2014) (1080p..." by cutting at the second parenthesis
        cleaned = QUALITY_CUTOFF.replace(&cleaned, "").to_string();
        cleaned = EDITION.replace(&cleaned, "").to_string();

        // Now remove any remaining content in parentheses (but be careful about nested or unmatched)
        while cleaned.contains('(') || cleaned.contains(')') {
            let old_len = cleaned.len();
            cleaned = IN_PARENTHESES.replace_all(&cleaned, " ").to_string();
            // Also remove any lone parentheses
            cleaned = cleaned.replace(['(', ')'], " ");
            if cleaned.len() == old_len {
                break; // Prevent infinite loop
            }
        }

        // Replace dots and underscores with spaces
        cleaned = cleaned.replace(['.', '_'], " ");

        // Remove the detected year. Other year-like words belong to the
        // title ("1917", "Blade Runner 2049"), and a title that is its own
        // year ("1984 (1984)") keeps it.
        if let Some(y) = year {
            let year = y.to_string();
            let stripped = FOUR_DIGITS
                .replace_all(&cleaned, |found: &Captures<'_>| {
                    found[0].replace(&year, "")
                })
                .to_string();
            if !stripped.trim().is_empty() {
                cleaned = stripped;
            }
        }

        // Clean up extra whitespace and punctuation
        cleaned = cleaned.split_whitespace().collect::<Vec<&str>>().join(" ");

        // Final cleanup: remove any trailing punctuation
        cleaned = cleaned
            .trim_matches(|c: char| {
                c.is_whitespace() || c == '-' || c == '_' || c == '.'
            })
            .to_string();

        cleaned
    }

    /// Extract year from filename
    ///
    /// A title can look like a year itself ("1917.2019", "2001.A.Space...",
    /// "Blade.Runner.2049.2017"). So a year-like token at the very start is
    /// never the year, and of the first run of adjacent year-like tokens the
    /// last one is. A later year after other words, as in
    /// "Back.to.the.Future.1985.Remastered.2020", is not taken.
    pub fn extract_year(&self, filename: &str) -> Option<u16> {
        filename[self.find_year(filename)?].parse().ok()
    }

    /// Where the same year stands in the name.
    pub(crate) fn find_year(
        &self,
        filename: &str,
    ) -> Option<std::ops::Range<usize>> {
        let bytes = filename.as_bytes();
        // A year stands alone: no digit before it and no letter or digit
        // after it, so "1920x1080" is not a year.
        let mut candidates = YEAR.find_iter(filename).filter(|m| {
            m.start() > 0
                && !bytes[m.start() - 1].is_ascii_digit()
                && bytes
                    .get(m.end())
                    .is_none_or(|b| !b.is_ascii_alphanumeric())
        });

        let mut year = candidates.next()?;
        for next in candidates {
            let gap = &filename[year.end()..next.start()];
            if !gap
                .chars()
                .all(|c| c.is_whitespace() || "._-()[]".contains(c))
            {
                break;
            }
            year = next;
        }

        Some(year.range())
    }

    /// Extract resolution (e.g., 1080p, 720p, 4K)
    pub fn extract_resolution(&self, filename: &str) -> Option<String> {
        let resolutions = [
            "2160p", "4K", "UHD", "1080p", "720p", "480p", "576p", "360p",
        ];

        for res in resolutions {
            if filename.contains(res) {
                return Some(res.to_string());
            }
        }

        None
    }

    /// Extract source (e.g., BluRay, WEB-DL, HDTV)
    pub fn extract_source(&self, filename: &str) -> Option<String> {
        let sources = [
            "BluRay", "Bluray", "BDRip", "BRRip", "WEBRip", "WEB-DL", "WebDl",
            "HDTV", "SDTV", "DVDRip", "DVD", "CAM", "TS", "HC", "HDCAM",
            "HDRip",
        ];

        // Only a whole token counts, so a title word such as `CAMERA` is not a
        // camera rip and `HDCAM` is not reported as the shorter `CAM`.
        let delimiter =
            |c: Option<char>| c.is_none_or(|c| !c.is_ascii_alphanumeric());
        sources
            .into_iter()
            .find(|source| {
                filename.match_indices(source).any(|(at, _)| {
                    delimiter(filename[..at].chars().next_back())
                        && delimiter(
                            filename[at + source.len()..].chars().next(),
                        )
                })
            })
            .map(str::to_string)
    }

    /// Extract release group (usually at the end after a dash)
    pub fn extract_release_group(&self, filename: &str) -> Option<String> {
        // Look for pattern like "-GROUP" at the end of filename (before extension)
        if let Some(captures) = RELEASE_GROUP.captures(filename)
            && let Some(group_match) = captures.get(1)
        {
            return Some(group_match.as_str().to_string());
        }

        None
    }

    /// Clean filename by removing common artifacts
    pub fn clean_filename(&self, filename: &str) -> String {
        let mut cleaned = filename.to_string();

        // Remove file extensions
        cleaned = cleaned
            .replace(".mkv", "")
            .replace(".mp4", "")
            .replace(".avi", "")
            .replace(".mov", "")
            .replace(".wmv", "")
            .replace(".flv", "")
            .replace(".webm", "");

        // Replace dots and underscores with spaces
        cleaned = cleaned.replace(['.', '_'], " ");

        // Remove quality indicators
        let quality_indicators = [
            "1080p", "720p", "480p", "2160p", "4K", "BluRay", "BDRip",
            "WEBRip", "WEB-DL", "HDTV", "x264", "x265", "HEVC", "10bit", "HDR",
        ];

        for indicator in quality_indicators {
            cleaned = cleaned.replace(indicator, "");
        }

        // Remove brackets and their contents
        cleaned = Regex::new(r"\[.*?\]")
            .unwrap()
            .replace_all(&cleaned, "")
            .to_string();
        cleaned = Regex::new(r"\(.*?\)")
            .unwrap()
            .replace_all(&cleaned, "")
            .to_string();

        // Clean up extra whitespace
        cleaned = cleaned.split_whitespace().collect::<Vec<&str>>().join(" ");

        cleaned.trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_year() {
        let parser = FilenameParser::new();

        assert_eq!(parser.extract_year("Movie.2023.1080p.mkv"), Some(2023));
        assert_eq!(parser.extract_year("Movie (2023)"), Some(2023));
        assert_eq!(parser.extract_year("Movie 2023"), Some(2023));
        assert_eq!(parser.extract_year("Movie.mkv"), None);
        assert_eq!(parser.extract_year("12345.mkv"), None); // Not a valid year
        assert_eq!(parser.extract_year("1917.2019.1080p"), Some(2019));
        assert_eq!(
            parser.extract_year("Blade.Runner.2049.2017.1080p"),
            Some(2017)
        );
        assert_eq!(parser.extract_year("Movie (2019) 1920x1080"), Some(2019));
        assert_eq!(
            parser
                .extract_year("Back.to.the.Future.1985.Remastered.2020.1080p"),
            Some(1985)
        );
        assert_eq!(
            parser.extract_year(
                "Quantum.Leap.1989.S01E01.Genesis.September.13.1956.720p"
            ),
            Some(1989)
        );
        assert_eq!(parser.extract_year("1984"), None);
    }

    #[test]
    fn extract_source_matches_whole_tokens_only() {
        let parser = FilenameParser::new();
        let source = |name| parser.extract_source(name);

        assert_eq!(source("Movie.2019.HDCAM.x264.mkv"), Some("HDCAM".into()));
        assert_eq!(
            source("Hidden.CAMERA.2019.BluRay.mkv"),
            Some("BluRay".into())
        );
        assert_eq!(
            source("STATS.2020.1080p.WEB-DL.mkv"),
            Some("WEB-DL".into())
        );
        assert_eq!(source("Movie.2019.TS.mkv"), Some("TS".into()));
        assert_eq!(source("THE.CAMERAMAN.1928.mkv"), None);
    }

    #[test]
    fn test_extract_resolution() {
        let parser = FilenameParser::new();

        assert_eq!(
            parser.extract_resolution("Movie.1080p.BluRay.mkv"),
            Some("1080p".to_string())
        );
        assert_eq!(
            parser.extract_resolution("Movie.4K.WEB-DL.mkv"),
            Some("4K".to_string())
        );
        assert_eq!(parser.extract_resolution("Movie.mkv"), None);
    }

    #[test]
    fn test_try_parse_episode() {
        let parser = FilenameParser::new();

        // Test pattern 1
        let result = parser
            .try_parse_episode(Path::new(
                "Breaking.Bad.S01E01.Pilot.1080p.BluRay.mkv",
            ))
            .unwrap();
        if let ParsedMediaInfo::Episode(info) = result {
            assert_eq!(info.show_name, "Breaking Bad");
            assert_eq!(info.season, 1);
            assert_eq!(info.episode, 1);
            assert_eq!(info.episode_title, Some("Pilot".to_string()));
        } else {
            panic!("Expected Episode variant");
        }

        // Test pattern 2
        let result = parser
            .try_parse_episode(Path::new("Breaking Bad S01E01.mkv"))
            .unwrap();
        if let ParsedMediaInfo::Episode(info) = result {
            assert_eq!(info.show_name, "Breaking Bad");
            assert_eq!(info.season, 1);
            assert_eq!(info.episode, 1);
        } else {
            panic!("Expected Episode variant");
        }
    }

    #[test]
    fn rejected_episode_range_does_not_parse_as_a_movie() {
        let parser = FilenameParser::with_library_type(LibraryType::Movies);
        assert!(
            parser
                .parse_filename_with_type(Path::new(
                    "/movies/Show (2023) S02E18-35-36.mkv"
                ),)
                .is_none()
        );
    }

    #[test]
    fn test_parse_movie() {
        let parser = FilenameParser::new();

        let result = parser
            .parse_as_movie(
                "The.Dark.Knight.2008.1080p.BluRay.x264.mkv",
                Path::new(""),
            )
            .unwrap();
        if let ParsedMediaInfo::Movie(info) = result {
            assert_eq!(info.title, "The Dark Knight");
            assert_eq!(info.year, Some(2008));
            assert_eq!(info.resolution, Some("1080p".to_string()));
        } else {
            panic!("Expected Movie variant");
        }
    }

    #[test]
    fn parse_as_movie_keeps_titles_containing_quality_substrings() {
        let parser = FilenameParser::new();

        let cases = [
            (
                "Boogie.Nights.1997.1080p.BluRay.x264-GRP.mkv",
                "Boogie Nights",
            ),
            ("Cats.2019.1080p.WEB-DL.mkv", "Cats"),
            (
                "The.Adventures.of.Tintin.2011.1080p.BluRay.x264-GRP.mkv",
                "The Adventures of Tintin",
            ),
            ("Lights Out (2016).mkv", "Lights Out"),
            ("Movie_Title_2014_1080p_BluRay.mkv", "Movie Title"),
            ("Spider-Man.2002.1080p.BluRay.x264-GRP.mkv", "Spider-Man"),
            ("X-Men.2000.1080p.BluRay.mkv", "X-Men"),
            ("Ant-Man.2015.mkv", "Ant-Man"),
            ("Movie.2019-GRP.mkv", "Movie"),
            ("The Unknown (1927).mkv", "The Unknown"),
            (
                "Star Trek - First Contact (1996).mkv",
                "Star Trek - First Contact",
            ),
            ("Blade Runner (1982) - Final Cut.mkv", "Blade Runner"),
            (
                "Blade Runner (1982) {edition-Final Cut}.mkv",
                "Blade Runner",
            ),
        ];
        for (filename, expected) in cases {
            match parser.parse_as_movie(filename, Path::new("")) {
                Some(ParsedMediaInfo::Movie(info)) => {
                    assert_eq!(info.title, expected, "{filename}")
                }
                other => panic!("Expected Movie variant, got {other:?}"),
            }
        }
    }

    #[test]
    fn parse_as_movie_keeps_years_that_belong_to_the_title() {
        let parser = FilenameParser::new();

        let cases = [
            ("1917.2019.1080p.BluRay.x264-GRP.mkv", "1917", Some(2019)),
            (
                "Blade.Runner.2049.2017.1080p.BluRay.mkv",
                "Blade Runner 2049",
                Some(2017),
            ),
            ("1917 (2019).mkv", "1917", Some(2019)),
            (
                "2001.A.Space.Odyssey.1968.1080p.BluRay.mkv",
                "2001 A Space Odyssey",
                Some(1968),
            ),
            ("1984 (1984).mkv", "1984", Some(1984)),
            ("1984.mkv", "1984", None),
            (
                "Death.Race.2000.1975.1080p.mkv",
                "Death Race 2000",
                Some(1975),
            ),
        ];
        for (filename, title, year) in cases {
            match parser.parse_as_movie(filename, Path::new("")) {
                Some(ParsedMediaInfo::Movie(info)) => {
                    assert_eq!(info.title, title, "{filename}");
                    assert_eq!(info.year, year, "{filename}");
                }
                other => panic!("Expected Movie variant, got {other:?}"),
            }
        }
    }
}
