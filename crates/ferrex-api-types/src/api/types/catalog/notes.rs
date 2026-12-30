//! Bounded local metadata exposed to authorized viewers. Source paths,
//! raw tags and credentials never belong in these records.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_NOTES_BYTES: usize = 120 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaNotes {
    /// Account-specific facts are added only after checking the viewer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viewer: Option<ViewerFacts>,
    /// Added by the application after resolving this account's room grants.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rooms: Vec<MusicRoom>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub music: Option<MusicTags>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anime: Option<AnimeTags>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<Lyrics>,
    /// Language of the primary sheet if it has an explicit language label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lyric_language: Option<String>,
    /// Other local sheets retain independent timing and word spans.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lyric_tracks: Vec<LyricTrack>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
    /// Other presentations in this library, resolved after authorization.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<RelatedMedia>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MusicTags {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cue_tracks: Vec<CueTrack>,
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
    pub genres: Vec<String>,
    pub composers: Vec<String>,
    pub performers: Vec<String>,
    pub conductors: Vec<String>,
    pub work: Option<String>,
    pub movement: Option<String>,
    pub album: Option<String>,
    pub year: Option<u16>,
    pub original_year: Option<u16>,
    pub disc: Option<u16>,
    pub track: Option<u16>,
    pub total_discs: Option<u16>,
    pub total_tracks: Option<u16>,
    pub compilation: bool,
    pub recording_id: Option<Uuid>,
    pub release_id: Option<Uuid>,
    pub release_group_id: Option<Uuid>,
    pub release_track_id: Option<Uuid>,
    pub artist_ids: Vec<Uuid>,
    pub album_artist_ids: Vec<Uuid>,
    pub edition: Option<String>,
    pub label: Option<String>,
    pub catalog_number: Option<String>,
    pub country: Option<String>,
    pub codec: Option<String>,
    pub sample_rate: Option<u32>,
    /// Whole source samples on the AAC track clock, excluding encoder padding.
    /// Only present for an MP4 track with an unambiguous presentation length.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aac_frames: Option<u64>,
    pub channels: Option<u16>,
    pub bits_per_sample: Option<u16>,
    pub bitrate: Option<u32>,
    pub duration_ms: Option<u64>,
    pub video: bool,
    /// ReplayGain adjustments in thousandths of a decibel.
    pub track_gain_mdb: Option<i32>,
    pub album_gain_mdb: Option<i32>,
    /// Maximum sample amplitude multiplied by one million.
    pub track_peak: Option<u32>,
    pub album_peak: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimeTags {
    /// Reference for a reviewed provider description. It never groups cuts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_match: Option<ReleaseMatch>,
    /// A description of this film or episode. Omitted for hidden titles.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synopsis: Option<String>,
    /// File-clock hints from a Series profile. Only a playback ticket
    /// can validate these against the actual file duration.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub candidate_markers: Vec<Marker>,
    pub series: Option<String>,
    pub aliases: Vec<String>,
    pub season: Option<u16>,
    /// A label can be fractional, cover multiple episodes or name a special.
    pub episode: Option<String>,
    pub absolute: Option<String>,
    pub version: Option<u16>,
    pub group: Option<String>,
    pub format: Option<String>,
    pub optional: bool,
    pub studios: Vec<String>,
    /// A disambiguator supplied with the show, never an inferred title.
    pub series_key: Option<String>,
    /// Confirmed source episode, independent of display numbering and file ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode_key: Option<String>,
    /// File label and an optional author-confirmed source clock. A matching
    /// episode key alone never licenses a seek between different edits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeline: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub preferred_cut: bool,
    pub genres: Vec<String>,
    pub cast: Vec<String>,
    pub directors: Vec<String>,
    pub writers: Vec<String>,
    pub year: Option<u16>,
    pub franchise: Option<String>,
    pub order: Option<u32>,
    pub broadcast: Option<u32>,
    pub disc_order: Option<u32>,
    pub chronological: Option<u32>,
    pub released: Option<chrono::NaiveDate>,
    pub languages: Vec<String>,
    pub subtitles: Vec<String>,
}

impl AnimeTags {
    /// Calendar quarter in the usual anime release season convention.
    pub fn release_season(&self) -> Option<String> {
        use chrono::Datelike;
        let date = self.released?;
        let season = ["Winter", "Spring", "Summer", "Fall"]
            [(date.month0() / 3) as usize];
        Some(format!("{season} {}", date.year()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerKind {
    Opening,
    Ending,
    Recap,
    Preview,
    PostCredits,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub kind: MarkerKind,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// An additional lyric sheet named by its language or script.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricTrack {
    pub language: String,
    pub sheet: Lyrics,
}

/// Accept bounded language labels such as ja, eng, zh-Hant and pt-BR.
/// They are untrusted display text, never names for a filesystem lookup.
pub fn lyric_language(label: &str) -> bool {
    let mut parts = label.split('-');
    label.len() <= 35
        && parts.next().is_some_and(|s| {
            (2..=3).contains(&s.len())
                && s.bytes().all(|b| b.is_ascii_alphabetic())
        })
        && parts.all(|s| {
            (1..=8).contains(&s.len())
                && s.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

/// Limit the work sent to each playback surface.
pub const MAX_LYRIC_TRACKS: usize = 6;

impl MediaNotes {
    pub fn valid_lyrics(&self) -> bool {
        let Some(sheet) = &self.lyrics else {
            return self.lyric_language.is_none()
                && self.lyric_tracks.is_empty();
        };
        if !sheet.valid() || self.lyric_tracks.len() > MAX_LYRIC_TRACKS {
            return false;
        }
        let mut seen = std::collections::BTreeSet::new();
        self.lyric_language
            .iter()
            .chain(self.lyric_tracks.iter().map(|t| &t.language))
            .all(|tag| {
                lyric_language(tag) && seen.insert(tag.to_ascii_lowercase())
            })
            && self.lyric_tracks.iter().all(|track| track.sheet.valid())
    }

    /// A language-only collection still has a default for earlier clients.
    pub fn ensure_primary_lyrics(&mut self) {
        if self.lyrics.is_none() {
            self.lyric_language = None;
            if !self.lyric_tracks.is_empty() {
                let track = self.lyric_tracks.remove(0);
                self.lyrics = Some(track.sheet);
                self.lyric_language = Some(track.language);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Lyrics {
    pub offset_ms: i32,
    pub lines: Vec<LyricLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    /// None for plain text.
    pub at_ms: Option<u64>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<LyricWord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricWord {
    pub at_ms: u64,
    /// UTF-8 byte range in the line. Preserve the exact supplied spacing.
    pub start: u32,
    pub end: u32,
}

impl Lyrics {
    /// Positive LRC offsets advance the displayed line. User adjustments
    /// share the same sign. The input is the actual presentation clock.
    pub fn line_at(&self, clock_ms: u64, adjustment_ms: i32) -> Option<usize> {
        let time = i128::from(clock_ms)
            + i128::from(self.offset_ms)
            + i128::from(adjustment_ms);
        self.lines
            .partition_point(|l| l.at_ms.is_some_and(|t| i128::from(t) <= time))
            .checked_sub(1)
    }

    pub fn seek_to(&self, line: usize, adjustment_ms: i32) -> Option<u64> {
        let at = self.lines.get(line)?.at_ms?;
        Some(at.saturating_add_signed(
            -i64::from(self.offset_ms) - i64::from(adjustment_ms),
        ))
    }

    pub fn valid(&self) -> bool {
        if self.lines.is_empty()
            || self.lines.len() > 2048
            || self.offset_ms.unsigned_abs() > 600_000
        {
            return false;
        }
        let timed = self.lines[0].at_ms.is_some();
        let mut previous = None;
        for line in &self.lines {
            if line.at_ms.is_some() != timed
                || line.at_ms < previous
                || line.text.len() > 4096
                || line.words.len() > 256
                || (!timed && !line.words.is_empty())
            {
                return false;
            }
            previous = line.at_ms;
            let mut start = 0;
            let mut time = line.at_ms.unwrap_or_default();
            for word in &line.words {
                if word.start < start
                    || word.end <= word.start
                    || word.at_ms < time
                    || line
                        .text
                        .get(word.start as usize..word.end as usize)
                        .is_none()
                {
                    return false;
                }
                start = word.end;
                time = word.at_ms;
            }
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedMedia {
    pub item: super::ItemId,
    pub title: String,
    pub video: bool,
    pub same_timeline: bool,
}

/// A rating of zero clears the user's rating. The server owns play counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerFacts {
    pub revision: i64,
    pub favorite: bool,
    pub rating: u8,
    pub plays: u64,
    pub position_ms: Option<u64>,
    pub finished: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_order: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_episode_titles: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited_dialogue: Option<String>,
    pub lyric_offset_ms: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewerEdit {
    pub target: super::ItemRef,
    pub revision: i64,
    pub favorite: bool,
    pub rating: u8,
    /// Audio language / reading language. Equal languages request signs
    /// and songs when the requested dub is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_order: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_episode_titles: Option<bool>,
    pub lyric_offset_ms: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewerRequest {
    pub expected: super::Scope,
    pub edit: ViewerEdit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackEvidence {
    pub lease: Uuid,
    /// Cumulative rendering time from the decoder's monotonic clock. A
    /// missing value from an older writer is never inferred from a seek.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub played_ms: Option<u64>,
    /// True only for a matching decoder EOF, never inferred from position zero.
    pub finished: bool,
}

/// One CD index on the original file's uninterrupted presentation clock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CueTrack {
    pub number: u16,
    pub title: String,
    pub performer: Option<String>,
    pub start_ms: u64,
}

impl MusicTags {
    pub fn valid_cues(&self) -> bool {
        self.cue_tracks.len() <= 99
            && self.cue_tracks.windows(2).all(|w| {
                w[0].number < w[1].number && w[0].start_ms < w[1].start_ms
            })
            && self.cue_tracks.iter().all(|t| {
                (1..=99).contains(&t.number)
                    && !t.title.trim().is_empty()
                    && t.title.len() <= 512
                    && !t.title.chars().any(char::is_control)
                    && t.performer.as_ref().is_none_or(|name| {
                        name.len() <= 512 && !name.chars().any(char::is_control)
                    })
                    && t.start_ms < self.duration_ms.unwrap_or(0)
                    && !self.video
            })
    }
}

pub fn valid_dialogue(value: &str) -> bool {
    let language = |s: &str| {
        (2..=3).contains(&s.len())
            && s.bytes().all(|b| b.is_ascii_lowercase())
            && s != "und"
    };
    value
        .split_once('/')
        .is_some_and(|(a, b)| language(a) && language(b))
}

pub fn anime_order(value: &str) -> bool {
    matches!(
        value,
        "story"
            | "broadcast"
            | "release"
            | "chronological"
            | "disc"
            | "absolute"
    )
}

/// A local display name and opaque selection. The player never receives
/// the provider address, access token or queue identifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicRoom {
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub volume: bool,
}

impl MusicRoom {
    pub fn valid(&self) -> bool {
        self.key.len() == 64
            && self.key.bytes().all(|c| c.is_ascii_hexdigit())
            && !self.name.trim().is_empty()
            && self.name.len() <= 96
            && !self.name.chars().any(char::is_control)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomAction {
    Replace,
    Append,
    Pause,
    Resume,
    Next,
    Stop,
    Previous,
    BackTen,
    ForwardTen,
    Quieter,
    Louder,
    Transfer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomRequest {
    pub expected: super::Scope,
    pub target: super::ItemRef,
    pub room: MusicRoom,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<MusicRoom>,
    pub action: RoomAction,
}

impl AnimeTags {
    /// Bound the UTF-8 payload before it enters the review and offline
    /// records. The display surfaces render this as plain text.
    pub fn synopsis_text(value: &str) -> Option<String> {
        let mut result = String::new();
        for word in value.split_whitespace() {
            if word.chars().any(char::is_control) {
                return None;
            }
            if !result.is_empty() {
                result.push(' ');
            }
            if result.len().saturating_add(word.len()) > 2048 {
                let at = word.floor_char_boundary(
                    2048usize.saturating_sub(result.len()),
                );
                result.push_str(&word[..at]);
                result.truncate(result.floor_char_boundary(2045));
                let length = result.trim_end().len();
                result.truncate(length);
                result.push('…');
                break;
            }
            result.push_str(word);
        }
        (!result.is_empty()).then_some(result)
    }
}

/// Where the reviewed description came from. A matching identifier
/// by itself has no effect on history, delivery or edition grouping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReleaseMatch {
    TmdbMovie {
        id: u64,
    },
    TmdbEpisode {
        series: u64,
        id: u64,
        season: u16,
        number: u16,
    },
    AniDb {
        anime: u32,
        episode: u32,
    },
}

impl ReleaseMatch {
    pub fn valid(self) -> bool {
        let id_ok = |id| (1..=i32::MAX as u64).contains(&id);
        match self {
            Self::TmdbMovie { id } => id_ok(id),
            Self::TmdbEpisode {
                series,
                id,
                season,
                number,
            } => {
                id_ok(series)
                    && id_ok(id)
                    && season <= i16::MAX as u16
                    && (1..=i16::MAX as u16).contains(&number)
            }
            Self::AniDb { anime, episode } => anime > 0 && episode > 0,
        }
    }
    pub fn reference(self) -> String {
        match self {
            Self::TmdbMovie { id } => format!("tmdb:movie:{id}"),
            Self::TmdbEpisode { id, .. } => format!("tmdb:episode:{id}"),
            Self::AniDb { episode, .. } => format!("anidb:episode:{episode}"),
        }
    }
}
