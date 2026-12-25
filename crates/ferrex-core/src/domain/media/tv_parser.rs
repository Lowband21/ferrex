use chrono::NaiveDate;
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;
use tracing::debug;

/// Bracketed release tags such as `[HorribleSubs]`, `[720p]` or `(1080p)`.
static BRACKET_TAGS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\([^)]*\)").unwrap());

/// TV show parsing utilities for Jellyfin-compatible patterns
#[derive(Debug, Default, Clone, Copy)]
pub struct TvParser;

/// Represents parsed episode information
#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeInfo {
    pub season: u16,
    pub episode: u16,
    pub end_episode: Option<u16>, // For multi-episode files
    pub year: Option<u16>,        // For date-based episodes
    pub month: Option<u16>,
    pub day: Option<u16>,
    pub absolute_episode: Option<u16>, // For anime
    pub is_special: bool,              // Season 0 episodes
}

/// Local episode evidence, independent of the provider's aired coordinates.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EpisodeAddress {
    ExplicitIdentity,
    InvalidRange,
    Numbered { season: u16, first: u16, last: u16 },
    AirDate { date: NaiveDate },
    Absolute { number: u16 },
}

impl EpisodeAddress {
    pub const MAX_RANGE_MEMBERS: u16 = 32;

    pub fn from_info(info: &EpisodeInfo) -> Option<Self> {
        if let (Some(year), Some(month), Some(day)) =
            (info.year, info.month, info.day)
        {
            return NaiveDate::from_ymd_opt(
                year.into(),
                month.into(),
                day.into(),
            )
            .map(|date| Self::AirDate { date });
        }
        if let Some(number) = info.absolute_episode {
            return Some(Self::Absolute { number });
        }
        Some(Self::Numbered {
            season: info.season,
            first: info.episode,
            last: info.end_episode.unwrap_or(info.episode),
        })
    }

    /// Parse an episode address, preserving the full range when present.
    pub fn from_path(path: &Path) -> Option<Self> {
        Self::from_path_with_season(path, None)
    }

    pub(crate) fn from_path_with_season(
        path: &Path,
        directory_season: Option<u16>,
    ) -> Option<Self> {
        let stem = path.file_stem()?.to_str()?;
        Self::filename_range(stem).or_else(|| {
            TvParser::single_episode_info(path, directory_season)
                .as_ref()
                .and_then(Self::from_info)
        })
    }

    fn filename_range(stem: &str) -> Option<Self> {
        static SEASON_RANGE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(?:^|[^a-z0-9])s([0-9]+)e([0-9]+)((?:[\s_]*-[\s_]*(?:s[0-9]+)?e[0-9]+)+)(?:[^a-z0-9]|$)").unwrap()
        });
        static X_RANGE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(?:^|[^a-z0-9])([0-9]+)x([0-9]+)((?:[\s_]*-[\s_]*(?:[0-9]+)?x[0-9]+)+)(?:[^a-z0-9]|$)").unwrap()
        });
        static CONCATENATED: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"(?i)(?:^|[^a-z0-9])s([0-9]+)((?:e[0-9]+){2,})(?:[^a-z0-9]|$)",
            )
            .unwrap()
        });
        static COMPACT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(?:^|[^a-z0-9])(?:s([0-9]{1,3})e|([0-9]{1,2})x)([0-9]{1,3}(?:-[0-9]{1,3})+)(?:[^a-z0-9]|$)").unwrap()
        });

        for (pattern, marker) in
            [(&*SEASON_RANGE, ['e', 'E']), (&*X_RANGE, ['x', 'X'])]
        {
            if let Some(found) = pattern.captures(stem) {
                let Ok(season) = found[1].parse() else {
                    return Some(Self::InvalidRange);
                };
                let members = std::iter::once(found[2].parse().ok()).chain(
                    found[3].split('-').skip(1).map(|member| {
                        let (prefix, episode) = member
                            .trim_matches(|c: char| {
                                c.is_whitespace() || c == '_'
                            })
                            .split_once(marker)?;
                        let prefix = prefix.trim_start_matches(['s', 'S']);
                        if !prefix.is_empty()
                            && prefix.parse::<u16>().ok() != Some(season)
                        {
                            return None;
                        }
                        episode.parse().ok()
                    }),
                );
                return Some(Self::checked_filename_range(
                    season, members, true,
                ));
            }
        }

        if let Some(found) = CONCATENATED.captures(stem) {
            let Ok(season) = found[1].parse() else {
                return Some(Self::InvalidRange);
            };
            let members = found[2]
                .split(['e', 'E'])
                .skip(1)
                .map(|value| value.parse().ok());
            return Some(Self::checked_filename_range(season, members, false));
        }

        // A title can start with a number after the spaced " - " separator.
        // Require the unmarked range to be attached to the episode token.
        let found = COMPACT.captures(stem)?;
        let season = found
            .get(1)
            .or_else(|| found.get(2))?
            .as_str()
            .parse()
            .ok()?;
        let members = found[3].split('-').map(|value| value.parse().ok());
        Some(Self::checked_filename_range(season, members, true))
    }

    fn checked_filename_range(
        season: u16,
        members: impl Iterator<Item = Option<u16>>,
        two_endpoints_allowed: bool,
    ) -> Self {
        let Some(members) = members.collect::<Option<Vec<_>>>() else {
            return Self::InvalidRange;
        };
        let [first, .., last] = members.as_slice() else {
            return Self::InvalidRange;
        };
        if Self::numbers(*first, *last).is_none()
            || (!(two_endpoints_allowed && members.len() == 2)
                && !members
                    .windows(2)
                    .all(|pair| pair[0].checked_add(1) == Some(pair[1])))
        {
            return Self::InvalidRange;
        }
        Self::Numbered {
            season,
            first: *first,
            last: *last,
        }
    }

    pub fn numbers(
        first: u16,
        last: u16,
    ) -> Option<std::ops::RangeInclusive<u16>> {
        (last.checked_sub(first)? < Self::MAX_RANGE_MEMBERS)
            .then_some(first..=last)
    }
}

type NamedPattern = (&'static str, Regex);

static EPISODE_PATTERNS: LazyLock<Vec<NamedPattern>> = LazyLock::new(|| {
    vec![
        // Standard patterns with boundary checks
        (
            "s00e00",
            Regex::new(r"(?i)(?:^|[^a-z])s(\d{1,3})e(\d{1,3})(?:[^0-9]|$)").unwrap(),
        ),
        (
            "s00e00_dots",
            Regex::new(r"(?i)s(\d{1,3})\.e(\d{1,3})").unwrap(),
        ),
        (
            "season_episode",
            Regex::new(r"(?i)season\s*(\d{1,3})\s*episode\s*(\d{1,3})").unwrap(),
        ),
        (
            "s00_e00",
            Regex::new(r"(?i)s(\d{1,3})\s+e(\d{1,3})").unwrap(),
        ),
        (
            "0x00",
            Regex::new(r"(?i)(?:^|[^a-z0-9])(\d{1,2})x(\d{1,3})(?:[^0-9]|$)").unwrap(),
        ),
        // Episode patterns with word boundaries
        (
            "ep000",
            Regex::new(r"(?i)(?:^|[^a-z])(?:ep|episode)(?:\s|\.)*(\d{1,3})(?:[^0-9]|$)")
                .unwrap(),
        ),
        (
            "e00",
            Regex::new(r"(?i)(?:^|[^a-z])e(\d{1,3})(?:[^0-9]|$)").unwrap(),
        ),
        // Season folder with episode number only
        (
            "folder_episode",
            Regex::new(r"(?:^|[^0-9])(\d{1,3})(?:\s*-|\.|\s|_|$)").unwrap(),
        ),
        // Part/Chapter patterns
        (
            "part",
            Regex::new(r"(?i)(?:^|[^a-z])(?:part|pt)\.?\s*(\d{1,3})")
                .unwrap(),
        ),
        (
            "chapter",
            Regex::new(r"(?i)(?:^|[^a-z])(?:chapter|ch)\.?\s*(\d{1,3})")
                .unwrap(),
        ),
        // Absolute episode number (common in anime)
        (
            "absolute_3digit",
            Regex::new(r"(?:^|[^0-9])(\d{3})(?:[^0-9]|$)").unwrap(),
        ),
        (
            "absolute_2digit",
            Regex::new(r"(?:^|[^0-9])(\d{2})(?:[^0-9]|$)").unwrap(),
        ),
    ]
});

static DATE_PATTERNS: LazyLock<Vec<NamedPattern>> = LazyLock::new(|| {
    vec![
        // YYYY-MM-DD or YYYY.MM.DD
        (
            "date_ymd",
            Regex::new(r"(?:^|[^0-9])(\d{4})[ ._-](\d{1,2})[ ._-](\d{1,2})(?:[^a-zA-Z0-9]|$)").unwrap(),
        ),
        // DD-MM-YYYY or DD.MM.YYYY
        (
            "date_dmy",
            Regex::new(r"(?:^|[^0-9])(\d{1,2})[ ._-](\d{1,2})[ ._-](\d{4})(?:[^a-zA-Z0-9]|$)").unwrap(),
        ),
        // YYYYMMDD
        (
            "date_compact",
            Regex::new(r"(?:^|[^0-9])(\d{4})(\d{2})(\d{2})(?:[^a-zA-Z0-9]|$)").unwrap(),
        ),
    ]
});

static SEASON_FOLDER_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        Regex::new(r"(?i)^(?:season|series|staffel|saison|temporada|stagione|seizoen|säsong|sesong|sæson|sezon|sezóna|сезон|シーズン)[\s._-]*([0-9]{1,3})$").unwrap(),
        Regex::new(r"(?i)^s([0-9]{1,3})$").unwrap(),
        Regex::new(r"^第\s*([0-9]{1,3})\s*[季期]$").unwrap(),
    ]
});

/// Episode-number patterns tried when the parent folder names the season
static FOLDER_EPISODE_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        // Episode patterns with various formats; the marker must start a
        // word so "The 4th" or "Since 1999" do not match
        Regex::new(r"(?i)(?:^|[^a-z])(?:e|ep|episode)(?:\s|\.)*(\d{1,3})")
            .unwrap(),
        Regex::new(r"^\s*(\d{1,3})\s*(?:[-_]|\.[^0-9])").unwrap(),
        Regex::new(r"^(\d{1,3})\s").unwrap(), // "01 Title"
        Regex::new(r"^(\d{1,3})$").unwrap(),  // Just "01" or "05"
    ]
});

/// Patterns that strip the episode marker to leave the episode title
static EPISODE_TITLE_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        // S01E01 - Title
        Regex::new(r"^.*?[Ss]\d+[Ee]\d+(?:[Ee]\d+)?\s*-\s*(.+)$").unwrap(),
        // 1x01 - Title
        Regex::new(r"^.*?\d+[xX]\d+\s*-\s*(.+)$").unwrap(),
        // 01 - Title
        Regex::new(r"^\d+\s*-\s*(.+)$").unwrap(),
        // S01E01.Title format (dot separator)
        Regex::new(r"^.*?[Ss]\d+[Ee]\d+\.(.+)$").unwrap(),
    ]
});

impl TvParser {
    /// Single-episode naming patterns in order of preference
    /// Based on Jellyfin's episode parsing logic with enhanced robustness
    pub fn episode_patterns() -> &'static [NamedPattern] {
        &EPISODE_PATTERNS
    }

    /// Date-based episode patterns
    pub fn date_patterns() -> &'static [NamedPattern] {
        &DATE_PATTERNS
    }

    /// Season folder patterns
    pub fn season_folder_patterns() -> &'static [Regex] {
        &SEASON_FOLDER_PATTERNS
    }

    /// Extract detailed episode information from a file path
    pub fn parse_episode_info(path: &Path) -> Option<EpisodeInfo> {
        match EpisodeAddress::filename_range(path.file_stem()?.to_str()?) {
            Some(EpisodeAddress::Numbered {
                season,
                first,
                last,
            }) => Some(EpisodeInfo {
                season,
                episode: first,
                end_episode: Some(last),
                year: None,
                month: None,
                day: None,
                absolute_episode: None,
                is_special: season == 0,
            }),
            Some(EpisodeAddress::InvalidRange) => None,
            _ => Self::single_episode_info(path, None),
        }
    }

    fn single_episode_info(
        path: &Path,
        directory_season: Option<u16>,
    ) -> Option<EpisodeInfo> {
        let season =
            || directory_season.or_else(|| Self::parse_season_from_path(path));
        let filename = path.file_stem()?.to_str()?;

        // First, try date-based patterns (common for daily shows)
        for (pattern_name, pattern) in Self::date_patterns() {
            if let Some(captures) = pattern.captures(filename) {
                // An air date next to an explicit marker, as in
                // "Show - S01E05 - 2019-01-15 - Title", is not the episode.
                if Self::has_explicit_episode_marker(filename) {
                    break;
                }

                let (year, month, day) = match *pattern_name {
                    "date_ymd" | "date_compact" => (
                        captures[1].parse::<u16>().ok()?,
                        captures[2].parse::<u16>().ok()?,
                        captures[3].parse::<u16>().ok()?,
                    ),
                    "date_dmy" => (
                        captures[3].parse::<u16>().ok()?,
                        captures[2].parse::<u16>().ok()?,
                        captures[1].parse::<u16>().ok()?,
                    ),
                    _ => continue,
                };

                // Audio/resolution tags like "5.1.1080p" also look like
                // dates, so only accept plausible air-date years.
                if !(1900..=2100).contains(&year) {
                    continue;
                }

                // Validate date
                if NaiveDate::from_ymd_opt(
                    year as i32,
                    month as u32,
                    day as u32,
                )
                .is_some()
                {
                    debug!(
                        "Parsed date-based episode: {}-{:02}-{:02} from {}",
                        year, month, day, filename
                    );
                    return Some(EpisodeInfo {
                        season: year,
                        episode: (month * 100 + day), // Encode as MMDD
                        end_episode: None,
                        year: Some(year),
                        month: Some(month),
                        day: Some(day),
                        absolute_episode: None,
                        is_special: false,
                    });
                }
            }
        }

        // Try standard episode patterns
        for (pattern_name, pattern) in Self::episode_patterns() {
            if let Some(captures) = pattern.captures(filename) {
                match *pattern_name {
                    "absolute_3digit" | "absolute_2digit" => {
                        // Only use absolute numbering if no other pattern matched
                        // and we're in an anime-like structure. Bracketed tags
                        // carry resolution/codec numbers ([720p], [x264]), so
                        // the episode number is taken from outside them.
                        let untagged = BRACKET_TAGS.replace_all(filename, " ");
                        if Self::is_likely_anime(path)
                            && let Some(abs) = pattern.captures(&untagged)
                            && let Ok(abs_ep) = abs[1].parse::<u16>()
                            && abs_ep > 0
                            && abs_ep < 10000
                        {
                            // If we're in a season folder, use that season
                            let season = season().unwrap_or(1);

                            debug!(
                                "Parsed absolute episode: {} from {}",
                                abs_ep, filename
                            );
                            return Some(EpisodeInfo {
                                season,
                                episode: abs_ep,
                                end_episode: None,
                                year: None,
                                month: None,
                                day: None,
                                absolute_episode: Some(abs_ep),
                                is_special: season == 0,
                            });
                        }
                    }
                    "ep000" | "e00" => {
                        if captures.len() >= 2
                            && let Ok(episode) = captures[1].parse::<u16>()
                        {
                            // If we're in a season folder, use that season
                            let season = season().unwrap_or(1);

                            debug!(
                                "Parsed episode: S{:02}E{:02} from {}",
                                season, episode, filename
                            );
                            return Some(EpisodeInfo {
                                season,
                                episode,
                                end_episode: None,
                                year: None,
                                month: None,
                                day: None,
                                absolute_episode: None,
                                is_special: season == 0,
                            });
                        }
                    }
                    "part" | "chapter" => {
                        if captures.len() >= 2
                            && let Ok(episode) = captures[1].parse::<u16>()
                        {
                            // For parts/chapters, assume season 1 unless in season folder
                            let season = season().unwrap_or(1);

                            debug!(
                                "Parsed part/chapter as episode: S{:02}E{:02} from {}",
                                season, episode, filename
                            );
                            return Some(EpisodeInfo {
                                season,
                                episode,
                                end_episode: None,
                                year: None,
                                month: None,
                                day: None,
                                absolute_episode: None,
                                is_special: season == 0,
                            });
                        }
                    }
                    _ => {
                        if captures.len() >= 3 {
                            let season: u16 = captures[1].parse().ok()?;
                            let episode: u16 = captures[2].parse().ok()?;
                            debug!(
                                "Parsed episode: S{:02}E{:02} from {}",
                                season, episode, filename
                            );
                            return Some(EpisodeInfo {
                                season,
                                episode,
                                end_episode: None,
                                year: None,
                                month: None,
                                day: None,
                                absolute_episode: None,
                                is_special: season == 0,
                            });
                        }
                    }
                }
            }
        }

        // Fallback to folder-based parsing
        Self::parse_from_folder_structure(path, season()?)
    }

    /// Whether the name carries an explicit SxxEyy-style season and episode
    fn has_explicit_episode_marker(filename: &str) -> bool {
        Self::episode_patterns().iter().any(|(name, pattern)| {
            matches!(
                *name,
                "s00e00"
                    | "s00e00_dots"
                    | "season_episode"
                    | "s00_e00"
                    | "0x00"
            ) && pattern.is_match(filename)
        })
    }

    /// Extract season and episode numbers from a file path (simplified version)
    pub fn parse_episode(path: &Path) -> Option<(u16, u16)> {
        Self::parse_episode_info(path).map(|info| (info.season, info.episode))
    }

    /// A flat show needs an explicit season and episode marker in the basename.
    pub fn has_numbered_episode_address(path: &Path) -> bool {
        path.file_stem()
            .and_then(|name| name.to_str())
            .is_some_and(|stem| {
                Self::has_explicit_episode_marker(stem)
                    || EpisodeAddress::filename_range(stem).is_some()
            })
    }

    pub fn has_flat_episode_address(path: &Path) -> bool {
        Self::has_numbered_episode_address(path)
            || Self::parse_episode_info(path).is_some_and(|info| {
                info.year.is_some() || info.absolute_episode.is_some()
            })
    }

    fn parse_numeric_season(value: &str) -> Option<u16> {
        (!value.is_empty()
            && value.len() <= 3
            && value.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| value.parse().ok())
        .flatten()
    }

    fn parse_series_child_season_number(
        series_name: &str,
        child_name: &str,
    ) -> Option<u16> {
        static RELEASE_YEAR: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\s*\((?:18|19|20|21)[0-9]{2}\)\s*$").unwrap()
        });
        let short_series_name = RELEASE_YEAR.replace(series_name, "");
        let normalize = |value: &str| -> String {
            value
                .chars()
                .filter(|ch| ch.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect()
        };
        let child = normalize(child_name);
        [series_name, short_series_name.as_ref()]
            .iter()
            .filter(|series| !series.trim().is_empty())
            .filter_map(|series| child.strip_prefix(&normalize(series)))
            .find_map(|suffix| {
                Self::parse_season_folder(suffix)
                    .or_else(|| Self::parse_numeric_season(suffix))
            })
    }

    pub(crate) fn parse_season_from_parent(parent: &Path) -> Option<u16> {
        let parent_name = parent.file_name()?.to_str()?;
        let series_name = parent
            .parent()
            .and_then(|gp| gp.file_name())
            .and_then(|name| name.to_str());
        Self::parse_season_folder_with_series(parent_name, series_name)
    }

    fn parse_season_from_path(path: &Path) -> Option<u16> {
        path.parent().and_then(Self::parse_season_from_parent)
    }

    /// Parse episode info from folder structure
    fn parse_from_folder_structure(
        path: &Path,
        season: u16,
    ) -> Option<EpisodeInfo> {
        let filename = path.file_stem()?.to_str()?;

        // Look for just episode number in filename.
        for pattern in FOLDER_EPISODE_PATTERNS.iter() {
            if let Some(captures) = pattern.captures(filename)
                && let Ok(episode) = captures[1].parse::<u16>()
            {
                debug!(
                    "Parsed episode: S{:02}E{:02} from folder+filename",
                    season, episode
                );
                return Some(EpisodeInfo {
                    season,
                    episode,
                    end_episode: None,
                    year: None,
                    month: None,
                    day: None,
                    absolute_episode: None,
                    is_special: season == 0,
                });
            }
        }

        None
    }

    /// Parse season number from folder name
    pub fn parse_season_folder(folder_name: &str) -> Option<u16> {
        let folder_name = folder_name.trim();
        // Check for specials folder
        if folder_name.to_lowercase() == "specials"
            || folder_name.to_lowercase() == "special"
        {
            return Some(0);
        }

        for pattern in Self::season_folder_patterns() {
            if let Some(captures) = pattern.captures(folder_name)
                && captures.len() >= 2
                && let Ok(season) = captures[1].parse::<u16>()
            {
                return Some(season);
            }
        }
        None
    }

    pub fn parse_season_folder_with_series(
        folder_name: &str,
        series_name: Option<&str>,
    ) -> Option<u16> {
        if let Some(season) = Self::parse_season_folder(folder_name) {
            return Some(season);
        }

        series_name.and_then(|series| {
            Self::parse_numeric_season(folder_name).or_else(|| {
                Self::parse_series_child_season_number(series, folder_name)
            })
        })
    }

    /// Extract series name from path
    /// Looks for the show folder (parent of season folder or grandparent of episode file)
    pub fn extract_series_name(path: &Path) -> Option<String> {
        // First, check if this is in a season folder
        if let Some(parent) = path.parent()
            && let Some(parent_name) = parent.file_name()
            && let Some(parent_str) = parent_name.to_str()
        {
            let series_name = parent
                .parent()
                .and_then(|gp| gp.file_name())
                .and_then(|name| name.to_str());

            if Self::parse_season_folder_with_series(parent_str, series_name)
                .is_some()
            {
                if let Some(grandparent) = parent.parent()
                    && let Some(show_name) = grandparent.file_name()
                {
                    let has_named_ancestor = grandparent
                        .parent()
                        .and_then(|ancestor| ancestor.file_name())
                        .is_some();

                    if has_named_ancestor {
                        return show_name.to_str().map(|s| s.to_string());
                    }
                }
            } else {
                return Some(parent_str.to_string());
            }
        }
        None
    }

    /// Check if a path is within a TV show folder structure
    pub fn is_in_tv_structure(path: &Path) -> bool {
        // Check parent for season folder
        if let Some(parent) = path.parent() {
            if Self::parse_season_from_parent(parent).is_some() {
                return true;
            }

            // Check grandparent path
            if let Some(grandparent) = parent.parent()
                && Self::parse_season_from_parent(grandparent).is_some()
            {
                return true;
            }
        }

        // Check filename for episode patterns
        if let Some(filename) = path.file_stem()
            && let Some(name_str) = filename.to_str()
        {
            // Quick check for common episode indicators
            let lower = name_str.to_lowercase();
            if lower.contains("s0")
                || lower.contains("s1")
                || lower.contains("e0")
                || lower.contains("e1")
                || lower.contains("x0")
                || lower.contains("x1")
            {
                return true;
            }
        }

        false
    }

    /// Check if path likely contains anime based on common patterns
    pub fn is_likely_anime(path: &Path) -> bool {
        let path_str = path.to_string_lossy().to_lowercase();

        // Common anime folder indicators
        let anime_indicators = vec![
            "anime", "[subbed]", "[dubbed]", "[bd]", "[dvd]", "[720p]",
            "[1080p]", "[hevc]", "[x264]", "[x265]",
        ];

        for indicator in anime_indicators {
            if path_str.contains(indicator) {
                return true;
            }
        }

        // Check for fansub group tags [GroupName]
        if let Some(filename) = path.file_stem()
            && let Some(name) = filename.to_str()
            && name.starts_with('[')
            && name.contains(']')
        {
            return true;
        }

        false
    }

    /// Extract episode title from filename
    pub fn extract_episode_title(path: &Path) -> Option<String> {
        let filename = path.file_stem()?.to_str()?;

        // Remove common patterns to get to the title
        for pattern in EPISODE_TITLE_PATTERNS.iter() {
            if let Some(captures) = pattern.captures(filename)
                && let Some(title) = captures.get(1)
            {
                let cleaned = title
                    .as_str()
                    .trim()
                    .trim_end_matches(['.', '_', '-'])
                    .replace(['_', '.'], " ");

                if !cleaned.is_empty() {
                    return Some(cleaned);
                }
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_parse_episode_s01e01() {
        let path =
            PathBuf::from("/media/Show Name/Season 1/S01E01 - Pilot.mkv");
        assert_eq!(TvParser::parse_episode(&path), Some((1, 1)));
    }

    #[test]
    fn test_parse_episode_1x01() {
        let path = PathBuf::from("/media/Show Name/1x01 - Pilot.mkv");
        assert_eq!(TvParser::parse_episode(&path), Some((1, 1)));
    }

    #[test]
    fn test_parse_episode_from_folder() {
        let path =
            PathBuf::from("/media/Show Name/Season 2/03 - Episode Name.mkv");
        assert_eq!(TvParser::parse_episode(&path), Some((2, 3)));
    }

    #[test]
    fn folder_fallback_ignores_title_words_ending_in_e() {
        let wall = PathBuf::from("/media/Show/Season 2/03 - The 4th Wall.mkv");
        assert_eq!(TvParser::parse_episode(&wall), Some((2, 3)));

        let since = PathBuf::from("/media/Show/Season 1/07 - Since 1999.mkv");
        assert_eq!(TvParser::parse_episode(&since), Some((1, 7)));
    }

    #[test]
    fn test_part_chapter_require_word_start() {
        let catch = PathBuf::from("/media/Show/Season 1/05 - Catch 22.mkv");
        assert_eq!(TvParser::parse_episode(&catch), Some((1, 5)));

        let script =
            PathBuf::from("/media/Show/Season 1/03 - The Script 2.mkv");
        assert_eq!(TvParser::parse_episode(&script), Some((1, 3)));

        let part = PathBuf::from("/media/Show/Season 1/Show.Part.2.mkv");
        assert_eq!(TvParser::parse_episode(&part), Some((1, 2)));

        let chapter =
            PathBuf::from("/media/Show/Season 1/Show - Chapter 3.mkv");
        assert_eq!(TvParser::parse_episode(&chapter), Some((1, 3)));
    }

    #[test]
    fn test_parse_multi_episode() {
        let path1 = PathBuf::from("/media/Show/S01E01-E02.mkv");
        let info1 = TvParser::parse_episode_info(&path1).unwrap();
        assert_eq!(info1.season, 1);
        assert_eq!(info1.episode, 1);
        assert_eq!(info1.end_episode, Some(2));

        let path2 = PathBuf::from("/media/Show/S01E01E02.mkv");
        let info2 = TvParser::parse_episode_info(&path2).unwrap();
        assert_eq!(info2.season, 1);
        assert_eq!(info2.episode, 1);
        assert_eq!(info2.end_episode, Some(2));
    }

    #[test]
    fn typed_ranges_handle_full_coordinates_and_complete_chains() {
        let address = |name: &str| EpisodeAddress::from_path(Path::new(name));
        assert_eq!(
            address("S01E02-S01E04.mkv"),
            Some(EpisodeAddress::Numbered {
                season: 1,
                first: 2,
                last: 4
            })
        );
        assert_eq!(
            address("S01E02E03E04.mkv"),
            Some(EpisodeAddress::Numbered {
                season: 1,
                first: 2,
                last: 4
            })
        );
        assert_eq!(
            address("S01E02E04.mkv"),
            Some(EpisodeAddress::InvalidRange)
        );
        assert_eq!(
            address("S01E02-S02E01.mkv"),
            Some(EpisodeAddress::InvalidRange)
        );
        assert_eq!(
            address("S01E02-720p.mkv"),
            Some(EpisodeAddress::Numbered {
                season: 1,
                first: 2,
                last: 2
            })
        );
        assert_eq!(address("/Shows/Series/Season 1/5.1.1080p.mkv"), None);
    }

    #[test]
    fn number_at_start_of_episode_title_is_not_a_range() {
        for (filename, season, episode) in [
            ("Show - S01E01 - 12-00 A.M. - 1-00 A.M.mkv", 1, 1),
            ("Show - S01E04 - 6 Days.mkv", 1, 4),
            ("Show - S03E03 - 4-5-1.mkv", 3, 3),
            ("Show - S01E01 - 3.33.mkv", 1, 1),
            ("Show - 1x01 - 12 Hours.mkv", 1, 1),
        ] {
            let path = Path::new(filename);
            assert_eq!(
                EpisodeAddress::from_path(path),
                Some(EpisodeAddress::Numbered {
                    season,
                    first: episode,
                    last: episode
                }),
                "{filename}"
            );
            assert!(
                TvParser::parse_episode_info(path)
                    .unwrap()
                    .end_episode
                    .is_none()
            );
        }
    }

    #[test]
    fn compact_chains_validate_every_member() {
        for (filename, first, last) in [
            ("Show S01E04-05-06 - Three episodes.mkv", 4, 6),
            ("Show S01E04-06 - Three episodes.mkv", 4, 6),
            ("Show S01E04 - E05 - E06.mkv", 4, 6),
            ("Show 1x04 - x06.mkv", 4, 6),
        ] {
            let path = Path::new(filename);
            assert_eq!(
                EpisodeAddress::from_path(path),
                Some(EpisodeAddress::Numbered {
                    season: 1,
                    first,
                    last
                }),
                "{filename}"
            );
            assert_eq!(
                TvParser::parse_episode_info(path).unwrap().end_episode,
                Some(last)
            );
        }
        for filename in [
            "Show S02E18-35-36.mkv",
            "Show S01E06-E08-E09.mkv",
            "Show S01E08-E09-S02E01.mkv",
        ] {
            let path = Path::new(filename);
            assert_eq!(
                EpisodeAddress::from_path(path),
                Some(EpisodeAddress::InvalidRange),
                "{filename}"
            );
            assert!(TvParser::parse_episode_info(path).is_none());
        }
    }

    #[test]
    fn explicit_range_never_degrades_to_its_first_member() {
        for filename in [
            "Show S01E01-E1000.mkv",
            "Show S01E01-S01E1000.mkv",
            "Show S01E01E1000.mkv",
        ] {
            assert_eq!(
                EpisodeAddress::from_path(Path::new(filename)),
                Some(EpisodeAddress::InvalidRange)
            );
        }
        assert_eq!(
            EpisodeAddress::from_path(Path::new("Show S01E01-2024.mkv")),
            Some(EpisodeAddress::Numbered {
                season: 1,
                first: 1,
                last: 1
            })
        );
    }

    #[test]
    fn test_parse_date_episode() {
        let path1 = PathBuf::from("/media/Daily Show/2024-01-15.mkv");
        let info1 = TvParser::parse_episode_info(&path1).unwrap();
        assert_eq!(info1.year, Some(2024));
        assert_eq!(info1.month, Some(1));
        assert_eq!(info1.day, Some(15));

        let path2 = PathBuf::from("/media/Daily Show/2024.01.15.mkv");
        let info2 = TvParser::parse_episode_info(&path2).unwrap();
        assert_eq!(info2.year, Some(2024));
        assert_eq!(info2.month, Some(1));
        assert_eq!(info2.day, Some(15));
    }

    #[test]
    fn audio_channel_tags_are_not_dates() {
        for name in [
            "Show.S01E02.DTS.5.1.1080p.mkv",
            "Show.S01E02.DDP5.1.1080p.WEB.mkv",
            "Show.S01E02.DD.5.1.2160p.HDR.mkv",
        ] {
            let path = PathBuf::from(format!("/media/Show/Season 1/{name}"));
            assert_eq!(TvParser::parse_episode(&path), Some((1, 2)), "{name}");
        }
    }

    #[test]
    fn explicit_episode_marker_wins_over_air_date() {
        for name in [
            "Show - S01E05 - 2019-01-15 - Title.mkv",
            "Show.S01E05.2019.01.15.mkv",
        ] {
            let path = PathBuf::from(format!("/media/Show/Season 01/{name}"));
            assert_eq!(TvParser::parse_episode(&path), Some((1, 5)), "{name}");
        }

        // A four-digit season is not an explicit marker; the date still wins
        let daily = PathBuf::from(
            "/media/Daily/Season 2019/Daily - S2019E15 - 2019-01-15.mkv",
        );
        assert_eq!(TvParser::parse_episode_info(&daily).unwrap().season, 2019);
    }

    #[test]
    fn test_parse_special_episode() {
        let path = PathBuf::from(
            "/media/Show/Specials/S00E01 - Christmas Special.mkv",
        );
        let info = TvParser::parse_episode_info(&path).unwrap();
        assert_eq!(info.season, 0);
        assert_eq!(info.episode, 1);
        assert!(info.is_special);
    }

    #[test]
    fn test_extract_series_name() {
        let path = PathBuf::from("/media/Breaking Bad/Season 1/S01E01.mkv");
        assert_eq!(
            TvParser::extract_series_name(&path),
            Some("Breaking Bad".to_string())
        );
    }

    #[test]
    fn test_parse_season_folder() {
        assert_eq!(TvParser::parse_season_folder("Season 1"), Some(1));
        assert_eq!(TvParser::parse_season_folder("S01"), Some(1));
        assert_eq!(TvParser::parse_season_folder("season01"), Some(1));
        assert_eq!(TvParser::parse_season_folder("Specials"), Some(0));
        assert_eq!(TvParser::parse_season_folder("Series 2"), Some(2));
        assert_eq!(TvParser::parse_season_folder("Random Folder"), None);
    }

    #[test]
    fn test_parse_season_folder_with_series_variants() {
        assert_eq!(
            TvParser::parse_season_folder_with_series(
                "The Office Season 02",
                Some("The Office")
            ),
            Some(2)
        );
        assert_eq!(
            TvParser::parse_season_folder_with_series(
                "The Office S03",
                Some("The Office")
            ),
            Some(3)
        );
        assert_eq!(
            TvParser::parse_season_folder_with_series(
                "The Office 4",
                Some("The Office")
            ),
            Some(4)
        );
        assert_eq!(
            TvParser::parse_season_folder_with_series(
                "The Office Extras",
                Some("The Office")
            ),
            None
        );
    }

    #[test]
    fn test_extract_series_name_with_prefixed_season_folder() {
        let path =
            PathBuf::from("/media/The Office/The Office S02/Episode.mkv");
        assert_eq!(
            TvParser::extract_series_name(&path),
            Some("The Office".to_string())
        );
    }

    #[test]
    fn test_is_in_tv_structure() {
        let tv_path =
            PathBuf::from("/media/Shows/Breaking Bad/Season 1/S01E01.mkv");
        assert!(TvParser::is_in_tv_structure(&tv_path));

        let movie_path = PathBuf::from("/media/Movies/The Matrix (1999).mkv");
        assert!(!TvParser::is_in_tv_structure(&movie_path));
    }

    #[test]
    fn test_extract_episode_title() {
        let path1 = PathBuf::from("/media/Show/S01E01 - Pilot Episode.mkv");
        assert_eq!(
            TvParser::extract_episode_title(&path1),
            Some("Pilot Episode".to_string())
        );

        let path2 = PathBuf::from("/media/Show/1x01 - The Beginning.mkv");
        assert_eq!(
            TvParser::extract_episode_title(&path2),
            Some("The Beginning".to_string())
        );

        let path3 = PathBuf::from("/media/Show/01 - First Episode.mkv");
        assert_eq!(
            TvParser::extract_episode_title(&path3),
            Some("First Episode".to_string())
        );
    }

    #[test]
    fn test_is_likely_anime() {
        let anime_path1 = PathBuf::from(
            "/media/Anime/Attack on Titan/[HorribleSubs] AOT - 01 [720p].mkv",
        );
        assert!(TvParser::is_likely_anime(&anime_path1));

        let anime_path2 =
            PathBuf::from("/media/Shows/Naruto [Dubbed]/Episode 001.mkv");
        assert!(TvParser::is_likely_anime(&anime_path2));

        let regular_path =
            PathBuf::from("/media/Shows/Breaking Bad/S01E01.mkv");
        assert!(!TvParser::is_likely_anime(&regular_path));
    }

    #[test]
    fn anime_absolute_number_ignores_bracket_tags() {
        let cases = [
            ("[HorribleSubs] Attack on Titan - 01 [720p].mkv", 1),
            ("[SubsPlease] Show - 05 (1080p) [x264].mkv", 5),
            ("[Group] Show - 105 [480p].mkv", 105),
        ];
        for (name, episode) in cases {
            let path = PathBuf::from(format!("/media/Anime/Show/{name}"));
            let info = TvParser::parse_episode_info(&path).unwrap();
            assert_eq!(info.episode, episode, "{name}");
            assert_eq!(info.absolute_episode, Some(episode), "{name}");
        }
    }

    #[test]
    fn anime_absolute_number_takes_season_from_folder() {
        let season3 = PathBuf::from(
            "/media/Anime/Show/Season 3/[Subs] Show S3 - 01 (1080p).mkv",
        );
        let info = TvParser::parse_episode_info(&season3).unwrap();
        assert_eq!((info.season, info.episode), (3, 1));
        assert_eq!(info.absolute_episode, Some(1));
        assert!(!info.is_special);

        let special = PathBuf::from(
            "/media/Anime/Show/Specials/[Group] Show - 01 [720p].mkv",
        );
        let info = TvParser::parse_episode_info(&special).unwrap();
        assert_eq!((info.season, info.episode), (0, 1));
        assert!(info.is_special);
    }
}
