use std::path::{Component, Path};

use regex::Regex;

use crate::domain::media::tv_parser::EpisodeAddress;
use crate::error::{MediaError, Result};

use super::identity_evidence::read_sidecar;

#[derive(
    Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
pub struct EpisodeSidecar {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anime: Option<Box<crate::api::types::catalog::AnimeTags>>,
    pub address: Option<EpisodeAddress>,
    pub title: Option<String>,
    pub tmdb_id: Option<u64>,
    pub imdb_id: Option<String>,
    pub tvdb_id: Option<u64>,
    pub local_key: Option<String>,
    pub season_tmdb_id: Option<u64>,
    pub directory_season: Option<u16>,
    pub airs_before_season: Option<u16>,
    pub airs_before_episode: Option<u16>,
    pub airs_after_season: Option<u16>,
}

impl EpisodeSidecar {
    pub fn has_catalog_id(&self) -> bool {
        self.tmdb_id.is_some()
            || self.imdb_id.is_some()
            || self.tvdb_id.is_some()
    }
}

fn numeric(value: &str) -> Result<u16> {
    value.trim().parse().map_err(|_| {
        MediaError::InvalidMedia("invalid local episode number".into())
    })
}

fn episode_coordinate(value: &str, season: u16) -> Result<(u16, u16)> {
    let value = value.trim().to_ascii_lowercase();
    if let Some(number) = value.strip_prefix("sp") {
        return Ok((0, numeric(number)?));
    }
    if let Some((season, number)) = value
        .strip_prefix('s')
        .and_then(|value| value.split_once('e'))
    {
        return Ok((numeric(season)?, numeric(number)?));
    }
    Ok((season, numeric(value.strip_prefix('e').unwrap_or(&value))?))
}

fn explicit_range(value: &str, season: u16) -> Result<EpisodeAddress> {
    let (start, end) = value
        .split_once('-')
        .map_or((value, None), |(start, end)| (start, Some(end)));
    let (season, first) = episode_coordinate(start, season)?;
    let (last_season, last) = end
        .map(|end| episode_coordinate(end, season))
        .transpose()?
        .unwrap_or((season, first));
    if last_season != season || EpisodeAddress::numbers(first, last).is_none() {
        return Err(MediaError::InvalidMedia("invalid_episode_range".into()));
    }
    Ok(EpisodeAddress::Numbered {
        season,
        first,
        last,
    })
}

fn directive(line: &str) -> Option<(&str, &str)> {
    let line = line.trim().trim_start_matches('\u{feff}');
    if line.starts_with('#') {
        return None;
    }
    line.split_once(':')
        .map(|(name, arg)| (name.trim(), arg.trim()))
}

fn plexmatch_season(text: &str) -> Result<Option<u16>> {
    text.lines()
        .filter_map(directive)
        .find(|(name, _)| name.eq_ignore_ascii_case("season"))
        .map(|(_, value)| numeric(value))
        .transpose()
}

async fn local_plexmatch(directory: &Path) -> Result<Option<String>> {
    read_sidecar(&directory.join(".plexmatch")).await
}

pub(in crate::domain::scan) async fn season_hint(
    directory: &Path,
) -> Result<Option<u16>> {
    if let Some(text) = local_plexmatch(directory).await?
        && let Some(number) = plexmatch_season(&text)?
    {
        return Ok(Some(number));
    }
    Ok(season_nfo(directory).await?.0)
}

async fn season_nfo(directory: &Path) -> Result<(Option<u16>, Option<u64>)> {
    let Some(xml) = read_sidecar(&directory.join("season.nfo")).await? else {
        return Ok((None, None));
    };
    let doc = parse_nfo(&xml, "season")?;
    let (mut number, mut tmdb_id) = (None, None);
    for field in doc
        .root_element()
        .children()
        .filter(roxmltree::Node::is_element)
    {
        let Some(value) = field.text().map(str::trim).filter(|s| !s.is_empty())
        else {
            continue;
        };
        match field.tag_name().name().to_ascii_lowercase().as_str() {
            "seasonnumber" => set_id(&mut number, numeric(value)?)?,
            "tmdb" | "tmdbid" => set_id(&mut tmdb_id, positive_id(value)?)?,
            "uniqueid"
                if field
                    .attribute("type")
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("tmdb")) =>
            {
                set_id(&mut tmdb_id, positive_id(value)?)?;
            }
            _ => {}
        }
    }
    Ok((number, tmdb_id))
}

fn parse_nfo<'a>(
    text: &'a str,
    expected: &str,
) -> Result<roxmltree::Document<'a>> {
    let doc = roxmltree::Document::parse(text).map_err(|_| {
        MediaError::InvalidMedia("invalid episode NFO XML".into())
    })?;
    if !doc
        .root_element()
        .tag_name()
        .name()
        .eq_ignore_ascii_case(expected)
    {
        return Err(MediaError::InvalidMedia(
            "episode NFO has the wrong item type".into(),
        ));
    }
    Ok(doc)
}

fn positive_id(value: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| {
            MediaError::InvalidMedia("invalid episode provider ID".into())
        })
}

fn set_id<T: PartialEq>(slot: &mut Option<T>, value: T) -> Result<()> {
    if slot.as_ref().is_some_and(|known| known != &value) {
        return Err(MediaError::Conflict("episode_identity_conflict".into()));
    }
    *slot = Some(value);
    Ok(())
}

fn read_episode_nfo(
    xml: &str,
    default_season: Option<u16>,
) -> Result<EpisodeSidecar> {
    let doc = parse_nfo(xml, "episodedetails")?;
    let mut evidence = EpisodeSidecar::default();
    let mut season = default_season;
    let mut number = None;
    let mut aired = None;
    for field in doc
        .root_element()
        .children()
        .filter(roxmltree::Node::is_element)
    {
        let Some(value) = field
            .text()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let name = field.tag_name().name().to_ascii_lowercase();
        let name = if name == "uniqueid" {
            field
                .attribute("type")
                .unwrap_or_default()
                .to_ascii_lowercase()
        } else {
            name
        };
        match name.as_str() {
            "ferrex" => {
                if value.len() > 96
                    || !value.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric()
                            || matches!(byte, b'-' | b'_' | b'.')
                    })
                {
                    return Err(MediaError::InvalidMedia(
                        "invalid Ferrex local episode key".into(),
                    ));
                }
                set_id(&mut evidence.local_key, value.to_owned())?;
            }
            "title" => evidence.title = Some(value.into()),
            "season" => season = Some(numeric(value)?),
            "episode" => number = Some(value.to_owned()),
            "aired" => {
                aired = Some(
                    chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
                        .map_err(|_| {
                            MediaError::InvalidMedia(
                                "invalid local episode air date".into(),
                            )
                        })?,
                )
            }
            "tmdb" | "tmdbid" => {
                set_id(&mut evidence.tmdb_id, positive_id(value)?)?
            }
            "tvdb" | "tvdbid" => {
                set_id(&mut evidence.tvdb_id, positive_id(value)?)?
            }
            "imdb" | "imdbid" => {
                let digits = value.strip_prefix("tt").unwrap_or(value);
                if digits.len() < 7
                    || !digits.bytes().all(|digit| digit.is_ascii_digit())
                {
                    return Err(MediaError::InvalidMedia(
                        "invalid episode IMDb ID".into(),
                    ));
                }
                set_id(&mut evidence.imdb_id, format!("tt{digits}"))?;
            }
            "airsbefore_season" | "displayseason" => {
                evidence.airs_before_season = Some(numeric(value)?)
            }
            "airsbefore_episode" | "displayepisode" => {
                evidence.airs_before_episode = Some(numeric(value)?)
            }
            "airsafter_season" => {
                evidence.airs_after_season = Some(numeric(value)?)
            }
            _ => {}
        }
    }
    evidence.address = if let (Some(number), Some(season)) = (number, season) {
        Some(explicit_range(&number, season)?)
    } else {
        aired.map(|date| EpisodeAddress::AirDate { date })
    };
    Ok(evidence)
}

#[derive(Clone, Copy)]
enum TokenKind {
    Season,
    Episode,
    Special,
    Combined,
}

struct PatternToken {
    kind: TokenKind,
    low: u16,
    high: u16,
    offset: i32,
    digits: u8,
}

impl PatternToken {
    fn parse(value: &str) -> Option<Self> {
        let mut parts = value.split(',').map(str::trim);
        let kind = match parts.next()?.to_ascii_lowercase().as_str() {
            "s" | "se" | "season" => TokenKind::Season,
            "e" | "ep" | "episode" => TokenKind::Episode,
            "sp" | "special" => TokenKind::Special,
            "see" => TokenKind::Combined,
            _ => return None,
        };
        let mut token = Self {
            kind,
            low: 0,
            high: u16::MAX,
            offset: 0,
            digits: 4,
        };
        for part in parts {
            if let Some(digits) = part.strip_prefix('l') {
                token.digits = digits.parse().ok()?;
                if !(1..=5).contains(&token.digits) {
                    return None;
                }
            } else if part.starts_with(['+', '-']) {
                token.offset = part.parse().ok()?;
            } else {
                let (low, high) = part.split_once('-')?;
                token.low = low.parse().ok()?;
                token.high = high.parse().ok()?;
            }
        }
        Some(token)
    }
}

fn pattern_match(
    pattern: &str,
    path: &str,
    default_season: u16,
) -> Option<EpisodeAddress> {
    let mut expression = String::from("^");
    let mut tokens = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '*' => expression.push_str("[^/]*"),
            '\\' => {
                expression.push_str(&regex::escape(&chars.next()?.to_string()))
            }
            '{' => {
                let text: String =
                    chars.by_ref().take_while(|ch| *ch != '}').collect();
                let token = PatternToken::parse(&text)?;
                expression.push_str(&format!("([0-9]{{1,{}}})", token.digits));
                tokens.push(token);
            }
            value => expression.push_str(&regex::escape(&value.to_string())),
        }
    }
    expression.push('$');
    let captures = Regex::new(&expression).ok()?.captures(path)?;
    let mut season = default_season;
    let mut episode = None;
    let mut special = false;
    for (index, token) in tokens.iter().enumerate() {
        let value = captures.get(index + 1)?.as_str().parse::<u16>().ok()?;
        if !(token.low..=token.high).contains(&value) {
            return None;
        }
        let value =
            u16::try_from(i32::from(value).checked_add(token.offset)?).ok()?;
        match token.kind {
            TokenKind::Season => season = value,
            TokenKind::Episode if episode.is_none() => episode = Some(value),
            TokenKind::Special if episode.is_none() => {
                special = true;
                episode = Some(value);
            }
            TokenKind::Combined if episode.is_none() && value >= 100 => {
                season = value / 100;
                episode = Some(value % 100);
            }
            _ => return None,
        }
    }
    let first = episode?;
    Some(EpisodeAddress::Numbered {
        season: if special { 0 } else { season },
        first,
        last: first,
    })
}

fn plexmatch_address(
    contents: &str,
    path: &Path,
    default_season: u16,
) -> Result<Option<EpisodeAddress>> {
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Ok(None);
    }
    let path = path.to_str().unwrap_or_default();
    let default_season = plexmatch_season(contents)?.unwrap_or(default_season);
    let mut pattern = None;
    for (name, arg) in contents.lines().filter_map(directive) {
        if name.eq_ignore_ascii_case("ep")
            || name.eq_ignore_ascii_case("episode")
        {
            if let Some((episode, filename)) = arg.split_once(':')
                && filename.trim() == path
            {
                return explicit_range(episode, default_season).map(Some);
            }
        } else if pattern.is_none()
            && (name.eq_ignore_ascii_case("pt")
                || name.eq_ignore_ascii_case("pattern"))
        {
            pattern = pattern_match(arg, path, default_season);
        }
    }
    Ok(pattern)
}

pub(in crate::domain::scan) async fn episode_sidecar(
    path: &Path,
    series_root: &Path,
    season: Option<u16>,
) -> Result<EpisodeSidecar> {
    let mut result =
        if let Some(xml) = read_sidecar(&path.with_extension("nfo")).await? {
            read_episode_nfo(&xml, season)?
        } else {
            EpisodeSidecar::default()
        };
    if let Some(directory) =
        path.parent().filter(|directory| *directory != series_root)
    {
        let (number, tmdb_id) = season_nfo(directory).await?;
        result.season_tmdb_id = tmdb_id;
        if tmdb_id.is_some() {
            result.directory_season = number.or(season);
        }
    }
    let default_season = season.unwrap_or(1);
    if let Some(directory) =
        path.parent().filter(|directory| *directory != series_root)
        && let Some(text) = local_plexmatch(directory).await?
        && let Some(filename) = path.file_name()
        && let Some(address) =
            plexmatch_address(&text, Path::new(filename), default_season)?
    {
        result.address = Some(address);
    } else if let Ok(relative) = path.strip_prefix(series_root)
        && let Some(text) = local_plexmatch(series_root).await?
        && let Some(address) =
            plexmatch_address(&text, relative, default_season)?
    {
        result.address = Some(address);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_episode_hints_resolve_exact_files_patterns_and_specials() {
        let hints = "ep: SP02: Season 1/Bonus.mkv\nPattern: Season 1/Chapter {ep,1-3,+4,l1}.mkv\nep: S01E02-E03: Season 1/Combined.mkv";
        let address =
            |path: &str| plexmatch_address(hints, Path::new(path), 1).unwrap();
        assert_eq!(
            address("Season 1/Bonus.mkv"),
            Some(EpisodeAddress::Numbered {
                season: 0,
                first: 2,
                last: 2
            })
        );
        assert_eq!(
            address("Season 1/Chapter 3.mkv"),
            Some(EpisodeAddress::Numbered {
                season: 1,
                first: 7,
                last: 7
            })
        );
        assert_eq!(address("Season 1/Chapter 4.mkv"), None);
        assert_eq!(
            address("Season 1/Combined.mkv"),
            Some(EpisodeAddress::Numbered {
                season: 1,
                first: 2,
                last: 3
            })
        );
        assert_eq!(address("Season 2/Combined.mkv"), None);
        assert!(explicit_range("S01E20-S02E01", 1).is_err());
    }

    #[test]
    fn episode_nfo_keeps_episode_ids_and_special_placement_separate() {
        let evidence = read_episode_nfo("<episodedetails><season>0</season><episode>3</episode><uniqueid type='tmdb'>42</uniqueid><airsbefore_season>2</airsbefore_season><airsbefore_episode>5</airsbefore_episode><actor><tmdbid>99</tmdbid></actor></episodedetails>", None).unwrap();
        assert_eq!(evidence.tmdb_id, Some(42));
        assert_eq!(evidence.airs_before_season, Some(2));
        assert_eq!(
            evidence.address,
            Some(EpisodeAddress::Numbered {
                season: 0,
                first: 3,
                last: 3
            })
        );
    }
}

/// Prefer MP4 episode tags only for libraries or series that opt in.
pub(in crate::domain::scan) async fn embedded_enabled(
    series_root: &Path,
) -> Result<bool> {
    for directory in [Some(series_root), series_root.parent()]
        .into_iter()
        .flatten()
    {
        if let Some(contents) =
            read_sidecar(&directory.join(".ferrex-embedded-episodes")).await?
        {
            return match contents.trim() {
                "true" => Ok(true),
                "false" => Ok(false),
                _ => Err(MediaError::InvalidMedia("invalid .ferrex-embedded-episodes (expected true or false)".into())),
            };
        }
    }
    Ok(false)
}

pub(in crate::domain::scan) async fn embedded_episode(
    path: &Path,
    series_root: &Path,
) -> Option<EpisodeAddress> {
    if !path.extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("mp4") || ext.eq_ignore_ascii_case("m4v")
    }) {
        return None;
    }
    let path = path.to_path_buf();
    let root = series_root.file_name()?.to_str()?.to_owned();
    tokio::task::spawn_blocking(move || {
        ffmpeg_next::init().ok()?;
        let input = ffmpeg_next::format::input(&path).ok()?;
        let tags = input.metadata();
        if let Some(show) = tags.get("show") {
            let declared = root.split(" (").next().unwrap_or(&root);
            if !declared.trim().eq_ignore_ascii_case(show.trim()) {
                return None;
            }
        }
        let season: u16 = tags
            .get("season_number")
            .or_else(|| tags.get("tvsn"))?
            .parse()
            .ok()?;
        let number: u16 = tags
            .get("episode_sort")
            .or_else(|| tags.get("tves"))?
            .parse()
            .ok()?;
        if number == 0 {
            return None;
        }
        Some(EpisodeAddress::Numbered {
            season,
            first: number,
            last: number,
        })
    })
    .await
    .ok()
    .flatten()
}

/// A directory outside the normal season layout may be traversed for explicit
/// series-scoped episode hints. No wildcard walks beyond the bounded depth.
pub(in crate::domain::scan) async fn has_descendant_hint(
    root: &Path,
    directory: &Path,
) -> Result<bool> {
    let Ok(relative) = directory.strip_prefix(root) else {
        return Ok(false);
    };
    let Some(relative) = relative.to_str() else {
        return Ok(false);
    };
    let depth = relative.split('/').count();
    if relative.is_empty() || depth > 3 {
        return Ok(false);
    }
    let Some(contents) = local_plexmatch(root).await? else {
        return Ok(false);
    };
    for (name, value) in contents.lines().filter_map(directive) {
        if name.eq_ignore_ascii_case("ep")
            || name.eq_ignore_ascii_case("episode")
        {
            if let Some((_, file)) = value.split_once(':')
                && let Some(rest) = file
                    .trim()
                    .strip_prefix(relative)
                    .and_then(|part| part.strip_prefix('/'))
                && !rest.is_empty()
            {
                return Ok(true);
            }
        } else if name.eq_ignore_ascii_case("pt")
            || name.eq_ignore_ascii_case("pattern")
        {
            let path: Vec<_> = value.split('/').collect();
            if path.len() > depth {
                let prefix = path[..depth].join("/");
                if !prefix.contains('{')
                    && let Ok(glob) = globset::GlobBuilder::new(&prefix)
                        .literal_separator(true)
                        .build()
                    && glob.compile_matcher().is_match(relative)
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}
