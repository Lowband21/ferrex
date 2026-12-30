//! Turn local evidence into a small catalog question. The provider never
//! receives a path, release group, codec, plot, account or playback record.
use super::super::Inspection;
use super::*;
use crate::api::types::catalog::{
    AnimeLookup, ItemKind, LibraryId, LocalCorrection, TmdbIssue,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EpisodeNumber {
    pub season: u16,
    pub number: u16,
    pub tmdb: Option<u64>,
}

/// A search title identifies a film or the show, never an individual episode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimeQuery {
    pub name: String,
    pub year: Option<u16>,
    pub tmdb: Option<u64>,
    pub episode: Option<EpisodeNumber>,
    /// Local cross-checks only. Do not put these in search requests or
    /// cache a decision for a different file from the same show.
    pub other_names: Vec<String>,
    pub episode_name: Option<String>,
}

impl AnimeQuery {
    fn corroborate(&mut self, raw: &str) -> Option<()> {
        let (other, date) = title(raw)?;
        if let Some(date) = date {
            agree(&mut self.year, date)?;
        }
        if !other.eq_ignore_ascii_case(&self.name)
            && !self.other_names.contains(&other)
        {
            if self.other_names.len() >= 4 {
                return None;
            }
            self.other_names.push(other);
        }
        Some(())
    }

    fn episode_label(&mut self, raw: &str) -> Option<()> {
        let name = clean(raw, 512)?;
        if self.episode_name.as_ref().is_some_and(|old| old != &name) {
            return None;
        }
        self.episode_name = Some(name);
        Some(())
    }
}

pub trait AnimeDirectory: std::fmt::Debug + Send + Sync {
    /// A fresh cache for this inventory. The current database snapshot
    /// must authorize automatic provider calls for this library.
    fn begin(
        &self,
        library: LibraryId,
        policy: AnimeLookup,
        generation: i64,
    ) -> Option<Box<dyn AnimePass>>;
}

#[async_trait::async_trait]
pub trait AnimePass: Send + Sync {
    async fn identify(
        &mut self,
        query: &AnimeQuery,
    ) -> Result<LocalCorrection, TmdbIssue>;
}

static YEAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?x)^(?P<name>.+?)[\s._-]+(?P<year>(?:19|20)\d{2})[\s._-]*$")
        .unwrap()
});
static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:\b(?:https?|www|file|mkv|mp4|m2ts|web[- ]?dl|bdremux|bluray|blu-ray|hevc|av1|[xh]26[45]|(?:480|576|720|1080|2160)p|aac|flac|10bit|hdr|remux|specials?|extras?|samples?|trailer|creditless|ncop|nced|op|ed|ova|oad|recap|complete|part[ ]*\d+|cd[ ]*\d+|[0-9a-f]{8,})\b|[/?\\@#&=<>%{}]|\d{6,})"
).unwrap()
});

fn title(name: &str) -> Option<(String, Option<u16>)> {
    if name.len() > 512 || name.chars().any(char::is_control) {
        return None;
    }
    let ungrouped = GROUP.replace(name.trim(), "");
    // General release parsing discards numeric brackets as resolution
    // labels. A movie date is necessary evidence for this lookup.
    let stripped =
        BRACKET.replace_all(&ungrouped, |m: &regex::Captures<'_>| {
            let token = &m[0];
            if token.len() == 6
                && let Some(year) = token
                    .get(1..5)
                    .and_then(number)
                    .filter(|y| (1900..=2099).contains(y))
            {
                return format!(" {year} ");
            }
            " ".to_owned()
        });
    let raw = stripped.trim();
    let split = YEAR.captures(raw);
    let year = split.as_ref().and_then(|cap| number(&cap["year"]));
    let rest = split
        .as_ref()
        .map_or(raw, |cap| cap.name("name").unwrap().as_str());
    let clean = rest
        .replace(['.', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let clean = clean.trim_matches([' ', '-']);
    if clean.is_empty()
        || clean.len() > 180
        || clean.contains(['[', ']', '(', ')'])
        || !clean.chars().any(char::is_alphanumeric)
        || NOISE.is_match(clean)
    {
        return None;
    }
    Some((clean.to_owned(), year))
}

fn agree<T: Eq + Copy>(slot: &mut Option<T>, value: T) -> Option<()> {
    if slot.is_some_and(|old| old != value) {
        return None;
    }
    *slot = Some(value);
    Some(())
}

/// A conflicting local reference cannot be resolved by trying a second
/// provider or silently changing the episode number. Such files need Review.
fn evidence(bytes: &[u8], kind: &str, query: &mut AnimeQuery) -> Option<()> {
    let document =
        roxmltree::Document::parse(std::str::from_utf8(bytes).ok()?).ok()?;
    let root = document.root_element();
    if !root.has_tag_name(kind) {
        return None;
    }
    let episode = kind == "episodedetails";
    for node in root.children().filter(roxmltree::Node::is_element) {
        let name = node.tag_name().name().to_ascii_lowercase();
        let value = node.text().map(str::trim).unwrap_or_default();
        match name.as_str() {
            "uniqueid"
                if !node
                    .attribute("type")
                    .is_some_and(|v| v.eq_ignore_ascii_case("tmdb")) =>
            {
                if !value.is_empty() {
                    return None;
                }
            }
            "uniqueid" | "tmdbid" | "tmdb_id" => {
                let id = value.parse::<u64>().ok().filter(|&n| n > 0)?;
                if episode {
                    agree(&mut query.episode.as_mut()?.tmdb, id)?;
                } else {
                    agree(&mut query.tmdb, id)?;
                }
            }
            key if reference_type(key).is_some() && !value.is_empty() => {
                return None;
            }
            "title" if episode => query.episode_label(value)?,
            "title" | "showtitle" => query.corroborate(value)?,
            "originaltitle" if !episode && !value.is_empty() => {
                query.corroborate(value)?
            }
            "absolute" | "absoluteepisode" | "absoluteepisodeindex"
                if episode =>
            {
                return None;
            }
            "year" if !episode => agree(&mut query.year, number(value)?)?,
            "absolute_number" if episode => return None,
            "season" if episode && number(value)? != query.episode?.season => {
                return None;
            }
            "episode" if episode && number(value)? != query.episode?.number => {
                return None;
            }
            _ => {}
        }
    }
    Some(())
}

static DATE_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\(((?:19|20)\d{2})\)|\[((?:19|20)\d{2})\])").unwrap()
});

fn dates(value: &str, year: &mut Option<u16>) -> Option<()> {
    for found in DATE_TOKEN.captures_iter(value) {
        let date = found.get(1).or_else(|| found.get(2))?;
        agree(year, number(date.as_str())?)?;
    }
    Some(())
}

static PROVIDER_HINT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:^|[\s._{\[(\-])(?:(?:tmdb|themoviedb|tvdb|thetvdb|imdb|anidb|anilist|mal)(?:id)?[\s._:#=\-]*(?:tt)?\d+|tt\d{6,})"
).unwrap()
});

// Keep roles in brackets until after eligibility is settled. The
// display parser can drop [Part 2] as if it were just [1080p].
static ROLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:^|[\W_])(?:(?:specials?|extra[s]?|bonus|featurettes?|previews?|trailers?|samples?|creditless|ncop|nced|op|ed|ova|oad|ona|sp|recap|pv)(?:[ ._-]*\d+)?|(?:part|pt|cd|disc|disk)[ ._-]*(?:\d+|[ivx]+)|(?:director.s|extended|alternate|theatrical)[ ._-]*(?:cut|edition)|uncut|unrated)(?:$|[\W_])"
).unwrap()
});

static ADDITIONAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:\b(?:s\d{1,3}e|e(?:p(?:isode)?)?|part|cd|[0-9]{1,2}x)[ ._-]*\d+|^\s*[+&/,–~-]\s*\d+|^[ ._]+\d{1,3}(?:$|[\s._-]))"
).unwrap()
});

// A subtitle in the filename is local evidence too. Compare it after
// retrieving the season, without sending the subtitle to a provider.
static ENCODING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)^(?:[ ._-]*(?:(?:480|576|720|1080|1440|2160|4320)[pi]|[248]k|(?:8|10|12)[ -]?bit|bd(?:rip|remux)?|blu[ -]?ray|web(?:[ -]?(?:dl|rip))?|hevc|av1|[xh][ .]?26[45]|aac|flac|opus|hdr(?:10)?|remux|[0-9a-f]{8}))*$"
).unwrap()
});
fn single_episode(
    path: &Path,
    season: u16,
    query: &mut AnimeQuery,
) -> Option<()> {
    let name = path.file_stem()?.to_str()?;
    // Preserve bracketed years before the general parser removes
    // resolution-like numeric fields. The normalized marker can be
    // 2x03 or a Japanese season/episode pair as well as S02E03.
    let dated = DATE_TOKEN.replace_all(name, "($1$2)");
    let expanded = release::normalize(&dated);
    let release = expanded.replace(['[', ']', '(', ')'], " ");
    if SPECIAL.is_match(&release) {
        return None;
    }
    if let Some(parts) = SEASON.captures(&release) {
        let segment = parts.get(0)?;
        let tail = release[segment.end()..].replace('_', " ");
        let tail = tail.as_str();
        if parts.get(3).is_some()
            || SEASON.is_match(tail)
            || ADDITIONAL.is_match(tail)
        {
            return None;
        }
        // A year in an episode subtitle can describe the story. The
        // series year belongs to the name before the season marker.
        dates(expanded.get(..segment.start())?, &mut query.year)?;
        let raw = expanded
            .get(segment.end()..)?
            .trim_start_matches([']', ')']);
        let rest = BRACKET.replace_all(raw, " ");
        let rest = rest.trim_matches([' ', '.', '_', '-']);
        if !rest.is_empty() && !ENCODING.is_match(rest) {
            query.episode_label(&rest.replace(['.', '_'], " "))?;
        }
    }
    if let Some(parent) = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
    {
        if matches!(
            parent.to_ascii_lowercase().as_str(),
            "specials" | "extras" | "ovas"
        ) || TvParser::parse_season_folder(parent)
            .is_some_and(|n| n != season)
        {
            return None;
        }
    }
    if let Some(folder) = series_folder(path)
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
    {
        dates(folder, &mut query.year)?;
    }
    Some(())
}

fn request(
    path: &Path,
    local: &super::super::LocalItem,
    inputs: &ReleaseInputs,
) -> Option<AnimeQuery> {
    let fields = &local.fields;
    let tags = fields.notes.as_ref()?.anime.as_ref()?;
    if local.metadata_invalid
        || !fields.episodes.is_empty()
        || tags.optional
        || tags.absolute.is_some()
        || tags.episode_key.is_some()
        || tags.cut.is_some()
        || tags.preferred_cut
        || tags.timeline.is_some()
        || tags.catalog_match.is_some()
        || local.release_revision.as_ref() != Some(&inputs.revision)
    {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    if ROLE.is_match(stem)
        || path
            .parent()
            .and_then(Path::file_name)
            .and_then(|v| v.to_str())
            .is_some_and(|v| ROLE.is_match(v))
    {
        return None;
    }
    let parsed = from_path(path);
    let mut tmdb = None;
    let (label, episode) = match local.kind {
        ItemKind::Episode if tags.format.as_deref() == Some("Series") => {
            let season = tags.season.filter(|&n| n > 0)?;
            let address = tags.episode.as_deref()?;
            let episode = number(address).filter(|&n| n > 0)?;
            if parsed.episode.is_some() {
                if parsed.absolute.is_some()
                    || parsed.season != Some(season)
                    || parsed.episode.as_deref().and_then(number)
                        != Some(episode)
                {
                    return None;
                }
            }
            let visible = release::normalize(path.file_stem()?.to_str()?)
                .replace(['[', ']', '(', ')'], " ");
            if parsed.episode.is_none() || !SEASON.is_match(&visible) {
                // A season folder can contain absolute episode numbers.
                // load() supplies season one for browsing. That default is
                // insufficient for automatic publication.
                let explicit = inputs
                    .sidecar
                    .as_deref()
                    .and_then(|data| {
                        serde_json::from_slice::<Override>(data).ok()
                    })
                    .is_some_and(|v| {
                        v.season == Some(season)
                            && v.episode.as_deref().and_then(number)
                                == Some(episode)
                    });
                let nfo = inputs
                    .file
                    .as_deref()
                    .and_then(|data| std::str::from_utf8(data).ok())
                    .and_then(|s| roxmltree::Document::parse(s).ok())
                    .is_some_and(|doc| {
                        let root = doc.root_element();
                        ["season", "episode"].iter().all(|name| {
                            root.children().any(|node| node.has_tag_name(*name))
                        })
                    });
                if !explicit && !nfo {
                    return None;
                }
            }
            if let Some(key) = &tags.series_key {
                tmdb = Some(
                    key.strip_prefix("tmdb:")?
                        .parse::<u64>()
                        .ok()
                        .filter(|&n| n > 0)?,
                );
            }
            (
                tags.series.as_deref()?,
                Some(EpisodeNumber {
                    season,
                    number: episode,
                    tmdb: None,
                }),
            )
        }
        ItemKind::Movie
            if parsed.episode.is_none()
                && tags.series_key.is_none()
                && tags.series.is_none()
                && tags.episode.is_none()
                && tags.format.as_deref() == Some("Film") =>
        {
            (fields.title.as_deref()?, None)
        }
        _ => return None,
    };
    let (name, year) = title(label)?;
    let mut query = AnimeQuery {
        name,
        year,
        tmdb,
        episode,
        other_names: vec![],
        episode_name: None,
    };
    // The general filename reader drops bracketed release labels. Never
    // drop a provider hint and then match on the remaining words alone.
    if path
        .iter()
        .filter_map(|v| v.to_str())
        .any(|v| PROVIDER_HINT.is_match(v))
    {
        return None;
    }
    if let Some(sidecar) = &inputs.sidecar {
        let direct: Override = serde_json::from_slice(sidecar).ok()?;
        if let Some(value) = &direct.title {
            if episode.is_some() {
                query.episode_label(value)?;
            } else {
                query.corroborate(value)?;
            }
        }
        if let Some(show) = &direct.series {
            query.corroborate(show)?;
        }
    }
    if let Some(address) = episode {
        single_episode(path, address.season, &mut query)?;
        if let Some(folder) = series_folder(path)
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            && (DATE_TOKEN.is_match(folder)
                || path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .and_then(TvParser::parse_season_folder)
                    .is_some())
        {
            query.corroborate(folder)?;
        }
    }
    if let Some(original) = parsed.series.as_ref()
        && episode.is_some()
    {
        let (local, year) = title(original)?;
        if !local.eq_ignore_ascii_case(&query.name)
            && !tags
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(&local))
        {
            return None;
        }
        if let Some(y) = year {
            agree(&mut query.year, y)?;
        }
        query.corroborate(original)?;
    }
    if episode.is_none()
        && let Some(stem) = path.file_stem().and_then(|name| name.to_str())
        && let Some((local, Some(date))) = title(stem)
    {
        if !local.eq_ignore_ascii_case(&query.name)
            && !tags
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(&local))
        {
            return None;
        }
        agree(&mut query.year, date)?;
        query.corroborate(stem)?;
    } else if episode.is_none()
        && let Some(stem) = path.file_stem().and_then(|v| v.to_str())
        && !matches!(stem.to_ascii_lowercase().as_str(), "movie" | "film")
    {
        query.corroborate(stem)?;
    }
    if let Some(show) = &inputs.show {
        query.episode?;
        evidence(show, "tvshow", &mut query)?;
    }
    if let Some(file) = &inputs.file {
        evidence(
            file,
            if episode.is_some() {
                "episodedetails"
            } else {
                "movie"
            },
            &mut query,
        )?;
    }
    if episode.is_none() {
        if let Some(folder) = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|v| v.to_str())
            && DATE_TOKEN.is_match(folder)
        {
            query.corroborate(folder)?;
        }
        if let Some(date) = tags.released {
            agree(
                &mut query.year,
                u16::try_from(chrono::Datelike::year(&date)).ok()?,
            )?;
        }
        if query.year.is_none() && query.tmdb.is_none() {
            return None;
        }
    }
    if query.year.is_some_and(|y| !(1888..=2100).contains(&y)) {
        return None;
    }
    if query
        .tmdb
        .into_iter()
        .chain(query.episode.and_then(|e| e.tmdb))
        .any(|v| v == 0 || v > i32::MAX as u64)
    {
        return None;
    }
    Some(query)
}

impl Inspection {
    pub(crate) async fn anime_query(&self) -> Option<AnimeQuery> {
        let c = &self.candidate;
        let item = self.item.as_ref()?;
        let inputs = release_inputs(&c.root, &c.relative, &mut Vec::new())
            .await
            .ok()?;
        request(&c.relative, item, &inputs)
    }
    pub(crate) async fn verify_anime_query(&self) -> bool {
        let c = &self.candidate;
        let Some(stamp) =
            self.item.as_ref().and_then(|v| v.release_revision.as_ref())
        else {
            return false;
        };
        super::super::path::observe(&c.root, &c.relative)
            .await
            .is_ok_and(|now| now == c.observed)
            && release_revision(&c.root, &c.relative).await.as_ref()
                == Ok(stamp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_review_automatic_title_extracts_only_bounded_names() {
        assert_eq!(
            title("[Releaser] Quiet.Waters (2022) [1080p] [ABCD1234]"),
            Some(("Quiet Waters".into(), Some(2022)))
        );
        assert_eq!(title("港の朝"), Some(("港の朝".into(), None)));
        for raw in [
            "",
            "   ",
            "https://house.invalid",
            "/movie/owner",
            "show\\file",
            "Title.2160p.AAC",
            "Archive - ED 2",
            "Movie [group",
            "person@example.org",
            "A\nB",
            "Sample",
        ] {
            assert_eq!(title(raw), None, "{raw}");
        }
    }

    #[test]
    fn catalog_review_automatic_requires_one_consistent_episode() {
        let mut query = AnimeQuery {
            name: "Harbor".into(),
            year: None,
            tmdb: None,
            other_names: Vec::new(),
            episode_name: None,
            episode: Some(EpisodeNumber {
                season: 2,
                number: 1,
                tmdb: None,
            }),
        };
        single_episode(
            Path::new("Harbor (2021)/Season 02/Harbor S02E01 [1080p].mkv"),
            2,
            &mut query,
        )
        .unwrap();
        assert_eq!(query.year, Some(2021));
        assert_eq!(
            title("Quiet Waters [2022] [1080p]"),
            Some(("Quiet Waters".into(), Some(2022)))
        );
        for item in [
            "S02E01_E02",
            "S02E01 & 02",
            "S02E01.E02",
            "S02E01 S02E02",
            "S02E01-E02",
            "S02E01 [OVA]",
            "S02E01+02",
            "S02E01 - NCOP1",
            "Season 01/S02E01",
            "(2006) S02E01",
        ] {
            let path = format!("Harbor/{item}.mkv");
            assert!(
                single_episode(Path::new(&path), 2, &mut query.clone())
                    .is_none(),
                "{item}"
            );
        }
    }

    #[test]
    fn catalog_review_automatic_release_queries_keep_ambiguous_labels_local() {
        use crate::{
            api::types::catalog::MediaNotes,
            domain::scan::catalog::{LocalFields, LocalItem},
        };
        let inputs = ReleaseInputs {
            show: None,
            file: None,
            sidecar: None,
            revision: "snapshot".into(),
        };
        let read = |label: &str| {
            let path = Path::new(label);
            let tags = from_path(path);
            let kind = if tags.episode.is_some() {
                ItemKind::Episode
            } else {
                ItemKind::Movie
            };
            let fields = LocalFields {
                title: Some(
                    path.file_stem().unwrap().to_str().unwrap().to_owned(),
                ),
                notes: Some(MediaNotes {
                    anime: Some(tags),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let item = LocalItem {
                kind,
                fields,
                metadata_invalid: false,
                release_revision: Some("snapshot".into()),
                sidecars: vec![],
                artwork: vec![],
            };
            request(path, &item, &inputs)
        };
        // This is a parser and disclosure test, not a measurement of
        // matching accuracy on a reference catalog. Never contact a service.
        let mut proposed = 0;
        let mut held = 0;
        for n in 1u16..=100 {
            let season = 1 + n % 5;
            let ep = 1 + (n * 7) % 24;
            let year = 1981 + n % 40;
            let expected = EpisodeNumber {
                season,
                number: ep,
                tmdb: None,
            };
            for (path, series, date) in [
                (
                    format!(
                        "[Group] Harbor S{season:02}E{ep:02}v2 [1080p][A0BB34D4].mkv"
                    ),
                    "Harbor",
                    None,
                ),
                (
                    format!(
                        "Harbor ({year})/Season {season}/Harbor S{season:02}E{ep:02}.mp4"
                    ),
                    "Harbor",
                    Some(year),
                ),
                (
                    format!("Harbor {season}x{ep:02} [720p].mkv"),
                    "Harbor",
                    None,
                ),
                (
                    format!("[Group] 港 第{season}期 第{ep:02}話 [WEB-DL].mp4"),
                    "港",
                    None,
                ),
                (
                    format!("Harbor ({year}) S{season:02}E{ep:02}.mkv"),
                    "Harbor",
                    Some(year),
                ),
            ] {
                let lookup = read(&path)
                    .unwrap_or_else(|| panic!("no query for {path}"));
                assert_eq!(
                    (lookup.name.as_str(), lookup.year, lookup.episode),
                    (series, date, Some(expected)),
                    "{path}"
                );
                proposed += 1;
            }
            let film = format!("[Desk] Driftwood Movie ({year}) [1080p].mkv");
            let found = read(&film).unwrap();
            assert_eq!(
                (found.name.as_str(), found.year, found.episode),
                ("Driftwood Movie", Some(year), None)
            );
            proposed += 1;
            for path in [
                format!("[Group] Harbor - {n:03}v2 [1080p].mkv"),
                format!("Harbor {season}x{ep:02}-{:02}.mkv", ep + 1),
                format!("Harbor S{season:02}E{ep:02}E{:02}.mkv", ep + 1),
                format!("Harbor - {ep:03}.5 [BD].mkv"),
                format!("Harbor S00E{ep:02}.mkv"),
                format!("Harbor S{season:02}E{ep:02} - SP.mkv"),
                format!("港 [第{n:03}集] [AAC].mkv"),
                format!("Harbor S{season:02}E{ep:02} + 03.mkv"),
                format!("Harbor/Season 09/Harbor S{season:02}E{ep:02}.mkv"),
                format!("Driftwood Movie [1080p][Group{n}].mkv"),
            ] {
                assert_eq!(read(&path), None, "{path}");
                held += 1;
            }
        }
        assert_eq!((proposed, held), (600, 1000));
        for path in [
            "Harbor [tmdb-92] S02E01.mkv",
            "Moon (2020) [imdbid-tt1234567].mkv",
            "Moon [anidb:413] (2021).mkv",
            "[tmdbid-123] Harbor S02E01.mkv",
            "Harbor (2001)/Season 2/Harbor (2020) S02E01.mkv",
            "Harbor 2x01 2x02.mkv",
            "Harbor S02E01 02.mkv",
            "Harbor S02E01 [Part II].mkv",
            "Harbor S02E01 [CD1].mkv",
            "Harbor S02E01 [Alternate Cut].mkv",
            "Moon Movie (2021) [Part 1].mkv",
            "Moon Movie (2021) [OVA].mkv",
            "Trailers/Moon Movie (2021).mkv",
            "Extras/Moon Movie (2021).mkv",
            "Moon (1998)/Moon Movie (2021).mkv",
        ] {
            assert!(read(path).is_none(), "{path}");
        }
        for name in ["Harbor - 013", "Harbor [13]", "Harbor E13", "Harbor 13"] {
            assert!(
                read(&format!("Harbor/Season 2/{name}.mkv")).is_none(),
                "{name}"
            );
        }
        for name in [
            "Harbor (2021) 2x01",
            "Harbor [2021] S02E01",
            "Harbor [2021] 2x01",
        ] {
            assert_eq!(
                read(&format!("{name}.mkv")).and_then(|q| q.year),
                Some(2021),
                "{name}"
            );
        }
        assert_eq!(
            read("Harbor S02E01 - Wrong Title [1080p].mkv")
                .unwrap()
                .episode_name
                .as_deref(),
            Some("Wrong Title")
        );
        assert_eq!(
            read("Harbor.S02E01.Arrival.mkv")
                .unwrap()
                .episode_name
                .as_deref(),
            Some("Arrival")
        );
        assert_eq!(
            read("Harbor S02E01.1080p.WEB-DL.x265.mkv")
                .unwrap()
                .episode_name,
            None
        );
        let label =
            read("Other Show (2021)/Season 2/Harbor S02E01.mkv").unwrap();
        assert_eq!(label.other_names, ["Other Show"]);
    }

    #[test]
    fn catalog_review_automatic_rejects_conflicting_sidecar_identifiers() {
        let mut film = AnimeQuery {
            other_names: vec![],
            episode_name: None,
            name: "Moon".into(),
            year: Some(2020),
            tmdb: None,
            episode: None,
        };
        assert!(
            evidence(
                br#"<movie><uniqueid type="tmdb">92</uniqueid></movie>"#,
                "movie",
                &mut film
            )
            .is_some()
        );
        assert_eq!(film.tmdb, Some(92));
        for nfo in [
            "<movie><tmdbid>93</tmdbid></movie>",
            "<movie><year>1991</year></movie>",
            "<tvshow/>",
            "<movie><imdbid>tt12</imdbid></movie>",
            "<movie><tmdbid>92</tmdbid><imdbid>tt12</imdbid></movie>",
            r#"<movie><uniqueid type="tvdb">3</uniqueid><tmdbid>92</tmdbid></movie>"#,
        ] {
            assert!(evidence(nfo.as_bytes(), "movie", &mut film).is_none());
        }
        let mut episode = AnimeQuery {
            other_names: vec![],
            episode_name: None,
            name: "Harbor".into(),
            year: None,
            tmdb: Some(91),
            episode: Some(EpisodeNumber {
                season: 2,
                number: 1,
                tmdb: None,
            }),
        };
        assert!(evidence(b"<episodedetails><episode>1</episode><episode>2</episode></episodedetails>",
            "episodedetails",&mut episode).is_none());
    }
}
