//! Anime release evidence. A file's episode label and chosen order are
//! presentation data. Neither is a provider ID or a playback identity.
use super::{Candidate, StreamFacts, clean, path::read_bounded};
use crate::{
    api::types::catalog::{AnimeTags, Marker, MarkerKind},
    domain::media::tv_parser::{EpisodeAddress, TvParser},
};
use regex::Regex;
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub(super) mod automatic;
mod profile;
pub(in crate::domain::scan) use profile::{
    film_names, profile_episode, profile_film, profile_names,
};
mod release;
#[cfg(test)]
mod release_tests;

static GROUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*\[([^\]]{1,96})\]\s*").unwrap());
static BRACKET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)\[[^\]]*\]|\((?:[0-9]{3,4}p?|[0-9]{3,4}x[0-9]{3,4}|bd|web[- ]?dl|hevc|av1|x26[45])[^)]*\)"
).unwrap()
});
static SEASON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:^|[ ._-])s(?:eason)?[ ._]*(\d{1,3})(?:[ ._-]*e(?:p(?:isode)?)?[ ._-]*|[ ._]*-[ ._]*)(\d{1,5}(?:\.\d{1,3})?)(?:(?:\s*-\s*e?|e)(\d{1,5}))?(?:v(\d{1,3}))?(?:\b|_)"
).unwrap()
});
static ABSOLUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:^\s*|[ ._]+-[ ._]*|(?:^|[ ._-])(?:ep(?:isode)?|e|#)[ ._-]*)(\d{1,5}(?:\.\d{1,3})?)(?:\s*-\s*(\d{1,5}))?(?:v(\d{1,3}))?(?:$|[ ._-])"
).unwrap()
});
static SPECIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:^|[ ._-])(ova|oad|ona|special|sp|ncop|nced|op|ed|pv|trailer|recap)[ ._-]*(\d{1,4})?(?:v(\d{1,3}))?(?:\b|_)"
).unwrap()
});
static VIDEO_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[ ._-])(movie|film)(?:\b|_)").unwrap()
});
static LOW_CONFIDENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:19\d\d|20\d\d|360|480|576|720|1080|1440|2160|4320)$")
        .unwrap()
});

fn number(raw: &str) -> Option<u16> {
    raw.trim().parse().ok()
}

fn label(first: &str, last: Option<&str>) -> Option<String> {
    let first = if let Some((a, b)) = first.split_once('.') {
        if b.len() > 3 || !b.bytes().all(|v| v.is_ascii_digit()) || b.is_empty()
        {
            return None;
        }
        format!("{}.{b}", number(a)?)
    } else {
        number(first)?.to_string()
    };
    if let Some(last) = last {
        let n = number(&first)?;
        let end = number(last)?;
        if end < n || end - n >= EpisodeAddress::MAX_RANGE_MEMBERS {
            return None;
        }
        return Some(format!("{n}-{end}"));
    }
    Some(first)
}

fn plain_title(s: &str) -> Option<String> {
    clean(
        s.trim_matches([' ', '.', '-', '_'])
            .replace('_', " ")
            .as_str(),
        512,
    )
}

pub(super) fn series_folder(path: &Path) -> Option<&Path> {
    let parent = path.parent()?;
    let basename = parent.file_name()?.to_str()?;
    if TvParser::parse_season_folder(basename).is_some()
        || matches!(
            basename.to_ascii_lowercase().as_str(),
            "specials" | "extras" | "ovas"
        )
    {
        parent.parent()
    } else {
        Some(parent)
    }
}

fn from_path(path: &Path) -> AnimeTags {
    let mut result = AnimeTags::default();
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return result;
    };
    result.group = GROUP.captures(stem).and_then(|caps| clean(&caps[1], 96));
    let normal = release::normalize(stem);
    let text = BRACKET.replace_all(&normal, " ");
    let text = text.trim();
    let directory = series_folder(path)
        .and_then(|p| p.file_name())
        .and_then(|p| p.to_str())
        .and_then(plain_title);
    let mut prefix = None;
    let folder_season = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|p| p.to_str())
        .and_then(TvParser::parse_season_folder);
    let text = release::separated(
        text,
        result.group.is_some() || folder_season.is_some(),
    );
    let text = text.as_ref();
    let format = if let Some(parts) = SEASON.captures(text) {
        result.season = number(&parts[1]);
        result.episode = label(&parts[2], parts.get(3).map(|s| s.as_str()));
        result.version = parts.get(4).and_then(|s| number(s.as_str()));
        prefix = plain_title(&text[..parts.get(0).unwrap().start()]);
        result.optional = result.season == Some(0);
        if result.optional { "Special" } else { "Series" }
    } else if let Some(parts) = SPECIAL.captures(text) {
        let kind = parts[1].to_uppercase();
        let n = parts.get(2).and_then(|s| number(s.as_str())).unwrap_or(1);
        result.season = Some(0);
        result.episode = Some(format!("{kind} {n}"));
        result.optional = true;
        result.version = parts.get(3).and_then(|s| number(s.as_str()));
        prefix = plain_title(&text[..parts.get(0).unwrap().start()]);
        result.format = Some(kind);
        "Special"
    } else if VIDEO_LABEL.is_match(text)
        || path.parent().and_then(|p| p.file_name()).is_some_and(|p| {
            matches!(
                p.to_string_lossy().to_lowercase().as_str(),
                "movies" | "films"
            )
        })
    {
        "Film"
    } else if let Some(parts) = ABSOLUTE.captures(text) {
        let explicit = parts
            .get(0)
            .unwrap()
            .as_str()
            .chars()
            .any(|c| matches!(c, 'e' | 'E' | '#'));
        if explicit || !LOW_CONFIDENCE.is_match(&parts[1]) {
            result.episode = label(&parts[1], parts.get(2).map(|s| s.as_str()));
            result.absolute = folder_season
                .is_none()
                .then(|| result.episode.clone())
                .flatten();
            result.season = Some(folder_season.unwrap_or(1));
            result.version = parts.get(3).and_then(|s| number(s.as_str()));
            prefix = plain_title(&text[..parts.get(0).unwrap().start()]);
        }
        "Series"
    } else if let Some(EpisodeAddress::Numbered {
        season,
        first,
        last,
    }) = EpisodeAddress::from_path(path)
        .filter(|_| TvParser::has_numbered_episode_address(path))
    {
        result.episode = label(
            &first.to_string(),
            (first != last).then(|| last.to_string()).as_deref(),
        );
        result.season = Some(season);
        "Series"
    } else {
        "Film"
    };
    if result.episode.is_some() {
        result.series = prefix.or(directory);
        result.format.get_or_insert_with(|| format.to_string());
    } else {
        result.season = None;
        result.format = Some("Film".into());
    }
    result
}

/// A provider needs an exact integer coordinate. Keep fractional episodes
/// and unverified specials in Review instead of rounding to a neighbor.
pub(in crate::domain::scan) fn profile_address(
    path: &Path,
    season: Option<u16>,
) -> Option<EpisodeAddress> {
    let tags = from_path(path);
    let label = tags.episode.as_deref()?;
    let (first, last) = label.split_once('-').unwrap_or((label, label));
    let first = number(first)?;
    let last = number(last)?;
    if tags.absolute.is_some() && season.is_none() {
        return (first == last && first > 0)
            .then_some(EpisodeAddress::Absolute { number: first });
    }
    let season = if tags.absolute.is_some() {
        season?
    } else {
        tags.season?
    };
    (first > 0
        && first <= last
        && last - first < EpisodeAddress::MAX_RANGE_MEMBERS)
        .then_some(EpisodeAddress::Numbered {
            season,
            first,
            last,
        })
}

fn add(values: &mut Vec<String>, value: String, limit: usize) {
    if values.len() < limit && !values.contains(&value) {
        values.push(value);
    }
}

fn show_key(provider: &str, external_id: &str) -> Option<String> {
    let provider = provider.to_ascii_lowercase();
    if !matches!(
        provider.as_str(),
        "tvdb" | "tmdb" | "anidb" | "anilist" | "shoko" | "mal"
    ) {
        return None;
    }
    let id = external_id.parse::<u64>().ok().filter(|v| *v > 0)?;
    Some(format!("{provider}:{id}"))
}

fn reference_type(name: &str) -> Option<&'static str> {
    match name {
        "uniqueid" | "id" => Some("unknown"),
        "tmdbid" | "tmdb_id" => Some("tmdb"),
        "tvdbid" | "tvdb_id" => Some("tvdb"),
        "imdbid" | "imdb_id" => Some("imdb"),
        "anidbid" | "anidb_id" => Some("anidb"),
        "anilistid" | "anilist_id" => Some("anilist"),
        "malid" | "mal_id" => Some("mal"),
        _ => None,
    }
}

fn nfo(
    bytes: &[u8],
    tags: &mut AnimeTags,
    title: &mut Option<String>,
    show: bool,
) -> Result<Vec<String>, ()> {
    let text = std::str::from_utf8(bytes).map_err(|_| ())?;
    let doc = roxmltree::Document::parse(text).map_err(|_| ())?;
    let root = doc.root_element();
    match (show, root.tag_name().name()) {
        (true, "tvshow") | (false, "episodedetails") | (false, "movie") => {}
        _ => return Err(()),
    }
    let subject = if show {
        "series"
    } else if root.has_tag_name("movie") {
        "film"
    } else {
        "episode"
    };
    let mut ids = Vec::new();
    for node in root.children().filter(roxmltree::Node::is_element) {
        let key = node.tag_name().name().to_ascii_lowercase();
        if let Some(default) = reference_type(&key)
            && let Some(value) =
                node.text().map(str::trim).filter(|v| !v.is_empty())
        {
            if ids.len() >= 32 {
                return Err(());
            }
            let provider = if key == "uniqueid" {
                node.attribute("type").unwrap_or(default)
            } else {
                default
            };
            let token = |s: &str| {
                !s.is_empty()
                    && s.len() <= 48
                    && s.bytes().all(|b| {
                        b.is_ascii_alphanumeric()
                            || matches!(b, b'-' | b'_' | b'.')
                    })
            };
            let label = if token(provider) && token(value) {
                format!("{} {value}", provider.to_ascii_lowercase())
            } else {
                // Compare changes without reflecting arbitrary text in Review.
                use sha2::{Digest, Sha256};
                let mut digest = Sha256::new();
                digest.update(provider);
                digest.update([0]);
                digest.update(value);
                format!("unrecognized {:x}", digest.finalize())
            };
            ids.push(format!("{subject} {label}"));
        }
        if node.has_tag_name("actor") {
            if let Some(name) = node
                .children()
                .find(|c| c.has_tag_name("name"))
                .and_then(|c| c.text())
                .and_then(|v| clean(v, 256))
            {
                add(&mut tags.cast, name, 48);
            }
            continue;
        }
        // A series description belongs to the series, never to each
        // episode. A plot wins over an outline in either element order.
        if !show && (node.has_tag_name("plot") || node.has_tag_name("outline"))
        {
            if (node.has_tag_name("plot") || tags.synopsis.is_none())
                && let Some(text) =
                    node.text().and_then(AnimeTags::synopsis_text)
            {
                tags.synopsis = Some(text);
            }
            continue;
        }
        let Some(value) = node.text().and_then(|v| clean(v, 512)) else {
            continue;
        };
        match node.tag_name().name() {
            "title" if show => tags.series = Some(value),
            "title" => *title = Some(value),
            "showtitle" => tags.series = Some(value),
            "originaltitle" | "sorttitle" | "alternatetitle"
            | "romanizedtitle" => {
                if tags.aliases.len() < 32 && !tags.aliases.contains(&value) {
                    tags.aliases.push(value);
                }
            }
            "studio" => add(&mut tags.studios, value, 16),
            "genre" => add(&mut tags.genres, value, 24),
            "director" => add(&mut tags.directors, value, 12),
            "credits" | "writer" => add(&mut tags.writers, value, 16),
            "uniqueid" if show => {
                if let Some(key) = node
                    .attribute("type")
                    .and_then(|source| show_key(source, &value))
                    && (tags.series_key.is_none()
                        || node.attribute("default") == Some("true"))
                {
                    tags.series_key = Some(key);
                }
            }
            "tvdbid" if show && tags.series_key.is_none() => {
                tags.series_key = show_key("tvdb", &value)
            }
            "year" => tags.year = number(&value),
            "aired" | "premiered" | "releasedate" if !show => {
                if let Ok(date) = value.parse() {
                    tags.released = Some(date);
                }
            }
            "season" if !show => tags.season = number(&value),
            "episode" if !show => tags.episode = label(&value, None),
            "absolute_number" if !show => tags.absolute = label(&value, None),
            _ => {}
        }
    }
    if !show && root.tag_name().name() == "movie" {
        tags.episode = None;
        tags.absolute = None;
        tags.season = None;
        tags.format = Some("Film".into());
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// Explicit credit for an opening, ending or insert. A name or fingerprint
/// never associates a movie with another library on its own.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    pub role: String,
    pub recording: String,
    pub release_track_id: Option<uuid::Uuid>,
}

fn validate_themes(links: &mut [Theme]) -> Result<(), ()> {
    if links.len() > 8 {
        return Err(());
    }
    for link in links.iter_mut() {
        if !matches!(
            link.role.as_str(),
            "opening" | "ending" | "insert" | "theme"
        ) || link.release_track_id.is_some_and(|v| v.is_nil())
        {
            return Err(());
        }
        link.recording = clean(&link.recording, 128).ok_or(())?;
    }
    if links
        .iter()
        .enumerate()
        .any(|(index, link)| links[..index].contains(link))
    {
        return Err(());
    }
    Ok(())
}

/// A stable source key and an explicitly supplied half-open time interval.
/// Numbers and display titles are mutable. Keys belong to the file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodeSlice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub themes: Option<Vec<Theme>>,
    pub key: String,
    pub episode: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub title: Option<String>,
    pub season: Option<u16>,
    pub absolute: Option<String>,
    pub order: Option<u32>,
    pub episode_key: Option<String>,
}

fn validated_episodes(
    episodes: &mut [EpisodeSlice],
    duration: Option<i64>,
) -> Result<(), ()> {
    if episodes.is_empty() {
        return Ok(());
    }
    let length = u64::try_from(duration.ok_or(())?).map_err(|_| ())?;
    if !(2..=32).contains(&episodes.len()) {
        return Err(());
    }
    let mut keys = std::collections::BTreeSet::new();
    let mut prior = 0;
    for e in episodes {
        if let Some(links) = &mut e.themes {
            validate_themes(links)?;
        }
        e.key = clean(&e.key, 128).ok_or(())?;
        e.episode = clean(&e.episode, 64).ok_or(())?;
        e.title = accepted(e.title.take())?;
        e.episode_key = accepted(e.episode_key.take())?;
        e.absolute = accepted(e.absolute.take())?;
        if !keys.insert(e.key.clone())
            || e.start_ms < prior
            || e.start_ms >= e.end_ms
            || e.end_ms > length
        {
            return Err(());
        }
        prior = e.end_ms;
    }
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Override {
    title: Option<String>,
    synopsis: Option<String>,
    series: Option<String>,
    aliases: Vec<String>,
    studios: Vec<String>,
    series_key: Option<String>,
    episode_key: Option<String>,
    cut: Option<String>,
    timeline: Option<String>,
    preferred_cut: bool,
    genres: Vec<String>,
    cast: Vec<String>,
    directors: Vec<String>,
    writers: Vec<String>,
    episode: Option<String>,
    absolute: Option<String>,
    season: Option<u16>,
    format: Option<String>,
    optional: Option<bool>,
    franchise: Option<String>,
    order: Option<u32>,
    broadcast: Option<u32>,
    disc_order: Option<u32>,
    chronological: Option<u32>,
    released: Option<chrono::NaiveDate>,
    markers: Option<Vec<Marker>>,
    themes: Vec<Theme>,
    episodes: Vec<EpisodeSlice>,
}

fn accepted(value: Option<String>) -> Result<Option<String>, ()> {
    value.map(|v| clean(&v, 512).ok_or(())).transpose()
}

fn apply(
    value: Override,
    tags: &mut AnimeTags,
    title: &mut Option<String>,
    markers: &mut Vec<Marker>,
    length: Option<i64>,
) -> Result<(), ()> {
    *title = accepted(value.title)?.or_else(|| title.take());
    if let Some(description) = value.synopsis {
        tags.synopsis = AnimeTags::synopsis_text(&description);
    }
    tags.series = accepted(value.series)?.or_else(|| tags.series.take());
    tags.franchise = accepted(value.franchise)?;
    tags.episode_key = accepted(value.episode_key)?;
    tags.cut = accepted(value.cut)?;
    tags.timeline = accepted(value.timeline)?;
    tags.preferred_cut = value.preferred_cut;
    if (tags.timeline.is_some() || tags.preferred_cut)
        && tags.episode_key.is_none()
    {
        return Err(());
    }
    tags.order = value.order;
    tags.broadcast = value.broadcast;
    tags.disc_order = value.disc_order;
    tags.chronological = value.chronological;
    if value.released.is_some() {
        tags.released = value.released;
    }
    if value.aliases.len() > 32 || value.studios.len() > 16 {
        return Err(());
    }
    for alias in value.aliases {
        let name = clean(&alias, 512).ok_or(())?;
        if !tags.aliases.contains(&name) && tags.aliases.len() < 32 {
            tags.aliases.push(name);
        }
    }
    if let Some(key) = accepted(value.series_key)? {
        tags.series_key = Some(key);
    }
    for (input, dest, limit) in [
        (value.studios, &mut tags.studios, 16),
        (value.genres, &mut tags.genres, 24),
        (value.cast, &mut tags.cast, 48),
        (value.directors, &mut tags.directors, 12),
        (value.writers, &mut tags.writers, 16),
    ] {
        if input.len() > limit {
            return Err(());
        }
        for person in input {
            add(dest, clean(&person, 256).ok_or(())?, limit);
        }
    }
    if let Some(format) = accepted(value.format)? {
        if format.eq_ignore_ascii_case("film")
            || format.eq_ignore_ascii_case("movie")
        {
            tags.episode = None;
            tags.absolute = None;
            tags.season = None;
        }
        tags.format = Some(format);
    }
    if let Some(episode) = value.episode {
        tags.episode = Some(clean(&episode, 64).ok_or(())?);
    }
    tags.absolute = accepted(value.absolute)?.or_else(|| tags.absolute.take());
    tags.season = value.season.or(tags.season);
    tags.optional = value.optional.unwrap_or(tags.optional);
    if let Some(mut replacement) = value.markers {
        replacement.sort_by_key(|m| m.start_ms);
        if replacement.len() > 64
            || replacement.iter().any(|m| {
                m.end_ms <= m.start_ms
                    || length.is_none_or(|d| m.end_ms > d as u64)
            })
            || replacement.windows(2).any(|p| p[0].end_ms > p[1].start_ms)
        {
            return Err(());
        }
        *markers = replacement;
    }
    Ok(())
}

/// Read exactly the metadata used for classification and bind the proposal
/// to the bytes we parsed. Include absences so new sidecars also invalidate it.
struct ReleaseInputs {
    show: Option<Vec<u8>>,
    file: Option<Vec<u8>>,
    sidecar: Option<Vec<u8>>,
    revision: String,
}

async fn release_inputs(
    root: &Path,
    file: &Path,
    paths: &mut Vec<PathBuf>,
) -> Result<ReleaseInputs, ()> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    let mut read = async |path: PathBuf, cap| -> Result<Option<Vec<u8>>, ()> {
        let bytes = read_bounded(root, &path, cap).await.map_err(|_| ())?;
        paths.push(path);
        if let Some(data) = &bytes {
            digest.update((data.len() as u64).to_be_bytes());
            digest.update(data);
        } else {
            digest.update(u64::MAX.to_be_bytes());
        }
        Ok(bytes)
    };
    let show = match series_folder(file) {
        Some(folder) => read(folder.join("tvshow.nfo"), 512 * 1024).await?,
        None => None,
    };
    let local = read(file.with_extension("nfo"), 512 * 1024).await?;
    let sidecar = read(file.with_extension("ferrex.json"), 128 * 1024).await?;
    Ok(ReleaseInputs {
        show,
        file: local,
        sidecar,
        revision: format!("{:x}", digest.finalize()),
    })
}

pub(crate) async fn release_revision(
    root: &Path,
    file: &Path,
) -> Result<String, ()> {
    Ok(release_inputs(root, file, &mut Vec::new()).await?.revision)
}

pub(super) async fn load(
    candidate: &Candidate,
    facts: &StreamFacts,
    title: &mut Option<String>,
    paths: &mut Vec<PathBuf>,
) -> Result<
    (
        AnimeTags,
        Vec<Marker>,
        Vec<EpisodeSlice>,
        Vec<Theme>,
        Vec<String>,
        String,
    ),
    (),
> {
    let path = &candidate.relative;
    let mut tags = from_path(path);
    let mut episodes = Vec::new();
    let mut themes = Vec::new();
    tags.languages.clone_from(&facts.notes.languages);
    tags.subtitles.clone_from(&facts.notes.subtitles);
    let mut markers = facts.notes.markers.clone();
    let inputs = release_inputs(&candidate.root, path, paths).await?;
    let mut ids = Vec::new();
    if let Some(bytes) = inputs.show {
        ids.extend(nfo(&bytes, &mut tags, title, true)?);
    }
    if let Some(bytes) = inputs.file {
        ids.extend(nfo(&bytes, &mut tags, title, false)?);
    }
    if let Some(bytes) = inputs.sidecar {
        let mut value: Override =
            serde_json::from_slice(&bytes).map_err(|_| ())?;
        validated_episodes(&mut value.episodes, facts.duration_ms)?;
        episodes = std::mem::take(&mut value.episodes);
        validate_themes(&mut value.themes)?;
        themes = std::mem::take(&mut value.themes);
        apply(value, &mut tags, title, &mut markers, facts.duration_ms)?;
    }
    if !episodes.is_empty() {
        let head = &episodes[0].episode;
        let last = &episodes[episodes.len() - 1].episode;
        tags.episode = Some(format!("{head}–{last}"));
        if tags.episode_key.is_some() {
            return Err(());
        }
    }
    if tags.episode.is_some() {
        tags.series = tags.series.or_else(|| {
            series_folder(path)
                .and_then(|p| p.file_name())
                .and_then(|p| p.to_str())
                .and_then(plain_title)
        });
        if tags.series.is_none() {
            return Err(());
        }
        if tags.format.as_deref() == Some("Film") {
            tags.format = Some("Series".into());
        }
        tags.season.get_or_insert(1);
    }
    Ok((tags, markers, episodes, themes, ids, inputs.revision))
}

pub(super) fn chapter(
    title: &str,
    begin: &str,
    end: &str,
    duration: Option<i64>,
) -> Option<Marker> {
    let kind = match title.trim().to_lowercase().as_str() {
        "op" | "opening" | "opening credits" | "opening theme"
        | "オープニング" => MarkerKind::Opening,
        "ed" | "ending" | "ending credits" | "ending theme"
        | "エンディング" => MarkerKind::Ending,
        "recap" | "previously" | "前回までのあらすじ" => {
            MarkerKind::Recap
        }
        "preview" | "next episode" | "次回予告" => MarkerKind::Preview,
        "post-credits" | "post credits" | "after credits" => {
            MarkerKind::PostCredits
        }
        _ => return None,
    };
    let ms = |raw: &str| {
        let s: f64 = raw.parse().ok()?;
        (s.is_finite() && (0.0..=86400.).contains(&s))
            .then(|| (1000. * s).round() as u64)
    };
    let (start_ms, end_ms) = (ms(begin)?, ms(end)?);
    if end_ms <= start_ms
        || end_ms - start_ms > 600_000
        || end_ms > duration? as u64
    {
        return None;
    }
    Some(Marker {
        kind,
        start_ms,
        end_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_show_names_and_people_are_bounded_and_ids_use_only_show_evidence()
     {
        let mut tags = AnimeTags::default();
        let mut title = None;
        nfo(br#"<tvshow><title>A</title><plot>Whole series</plot><uniqueid type="tvdb">8</uniqueid>
            <uniqueid type="anidb" default="true">31</uniqueid><genre>Drama</genre>
            <actor><name>Sample</name><role>Guest</role></actor></tvshow>"#,&mut tags,&mut title,true).unwrap();
        assert!(tags.synopsis.is_none());
        nfo(br#"<episodedetails><title>B</title><outline>Short</outline>
            <plot>One
                episode &amp; a sequel</plot><outline>Other outline</outline><uniqueid type="anidb">999</uniqueid>
            <director>Test</director><actor><name>Sample</name></actor></episodedetails>"#,
             &mut tags, &mut title, false).unwrap();
        assert_eq!(tags.synopsis.as_deref(), Some("One episode & a sequel"));
        assert_eq!(tags.series_key.as_deref(), Some("anidb:31"));
        assert_eq!(tags.cast, ["Sample"]);
        assert_eq!(tags.directors, ["Test"]);
        assert_eq!(tags.genres, ["Drama"]);
        assert_eq!(tags.series.as_deref(), Some("A"));
        assert_eq!(title.as_deref(), Some("B"));
    }

    #[test]
    fn anime_release_numbers_are_evidence() {
        for (name, show, season, label, version) in [
            (
                "[Studio] Night - 1034v2 [1080p][C45398FA].mkv",
                "Night",
                1,
                "1034",
                Some(2),
            ),
            ("Night - 12.5 [HEVC].mkv", "Night", 1, "12.5", None),
            ("Night S02E01E02 [BD].mkv", "Night", 2, "1-2", None),
            ("Night S00E03.mkv", "Night", 0, "3", None),
            ("Night OVA 2.mkv", "Night", 0, "OVA 2", None),
            ("Night/Season 2/03.mkv", "Night", 2, "3", None),
        ] {
            let tags = from_path(Path::new(name));
            assert_eq!(tags.series.as_deref(), Some(show), "{name}");
            assert_eq!(tags.season, Some(season), "{name}");
            assert_eq!(tags.episode.as_deref(), Some(label), "{name}");
            assert_eq!(tags.version, version, "{name}");
        }
        for film in [
            "Night [2160p].mkv",
            "Night - 1080.mkv",
            "Night (2023).mkv",
            "Night Movie 02.mkv",
        ] {
            assert!(from_path(Path::new(film)).episode.is_none(), "{film}");
        }
    }

    #[test]
    fn opening_cannot_swallow_cold_open_or_post_credits() {
        let marker = chapter("OP", "30", "120", Some(140_000)).unwrap();
        assert_eq!((marker.start_ms, marker.end_ms), (30_000, 120_000));
        assert!(chapter("Cold open", "0", "30", Some(140_000)).is_none());
        assert!(chapter("ED", "120", "145", Some(140_000)).is_none());
        assert!(chapter("OP + dialogue", "0", "120", Some(140_000)).is_none());
    }
}

#[test]
fn catalog_review_synopsis_is_plain_bounded_utf8() {
    assert_eq!(AnimeTags::synopsis_text("  \t\n"), None);
    assert_eq!(AnimeTags::synopsis_text("a\u{0}b"), None);
    let story = "海".repeat(1400);
    let value = AnimeTags::synopsis_text(&story).unwrap();
    assert!(value.ends_with('…') && value.len() <= 2048);
    assert_eq!(AnimeTags::synopsis_text(&value).as_ref(), Some(&value));
    let mut tags = AnimeTags::default();
    nfo(
        b"<movie><outline>Low tide</outline></movie>",
        &mut tags,
        &mut None,
        false,
    )
    .unwrap();
    assert_eq!(tags.synopsis.as_deref(), Some("Low tide"));
}
