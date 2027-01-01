//! What an origin lists, before anybody decided that it belongs in a library.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use url::Url;

/// One film, series or episode in an origin's catalogue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    /// The origin's own name for it. Unique for its kind within the origin,
    /// and the only thing that later requests need.
    pub key: String,
    /// What it is.
    pub kind: OfferKind,
    /// The name as the origin writes it. [`crate::name::Name`] reads it.
    pub name: String,
    /// Year of the first release, if the origin says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
    /// First release or broadcast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released: Option<NaiveDate>,
    /// Who the origin says it is. Evidence, never proof.
    #[serde(default)]
    pub claims: Claims,
    /// Sections it is listed under, by [`Section::key`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<String>,
    /// What the origin says about the file.
    #[serde(default)]
    pub release: Release,
    /// Meant for adults only.
    #[serde(default)]
    pub adult: bool,
    /// Where its poster is, if the origin has one. Only this server goes
    /// there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// When the origin added or last changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<DateTime<Utc>>,
}

/// What an offer is, and where it belongs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfferKind {
    /// A film.
    Film,
    /// A whole series. It cannot be played, only its episodes can.
    Series,
    /// One episode.
    Episode {
        /// The series, by its [`Offer::key`].
        series: String,
        /// Season number. 0 holds the specials.
        season: u16,
        /// Number within the season.
        episode: u16,
    },
}

impl Offer {
    /// The same without anything that no file has. All of it goes into the
    /// library and from there to every player, whoever wrote it.
    pub fn tidy(mut self) -> Self {
        let Self {
            claims, release, ..
        } = &mut self;
        claims.tmdb = claims.tmdb.filter(|id| *id > 0);
        claims.imdb = claims.imdb.take().filter(|id| is_imdb(id));
        release.container = release.container.take().and_then(container);
        for codec in [&mut release.video, &mut release.audio] {
            *codec = codec.take().filter(|word| is_codec(word));
        }
        let day = 24 * 60 * 60 * 1000;
        release.duration_ms = release.duration_ms.filter(|ms| *ms < 7 * day);
        for side in [&mut release.width, &mut release.height] {
            *side = side.filter(|side| *side <= 1 << 16);
        }
        release.bit_rate = release.bit_rate.filter(|rate| *rate < 1 << 40);
        self.cover = self.cover.take().filter(|at| is_cover(at));
        self
    }
}

/// An address on the web and nothing else.
fn is_cover(at: &str) -> bool {
    let web = |at: &Url| matches!(at.scheme(), "http" | "https");
    at.len() <= 2_000 && Url::parse(at).is_ok_and(|at| web(&at))
}

/// `tt0083658`, and nothing that would lead a question at TMDB elsewhere.
pub(crate) fn is_imdb(id: &str) -> bool {
    let digits = id.strip_prefix("tt").unwrap_or_default();
    (5..=10).contains(&digits.len())
        && digits.bytes().all(|one| one.is_ascii_digit())
}

/// The extension of a file.
pub(crate) fn container(word: String) -> Option<String> {
    let word = word.trim_start_matches('.').to_ascii_lowercase();
    let plain = word.bytes().all(|one| one.is_ascii_alphanumeric());
    (plain && (1..=8).contains(&word.len())).then_some(word)
}

fn is_codec(word: &str) -> bool {
    let plain = |one: u8| one.is_ascii_alphanumeric() || b"-_.".contains(&one);
    (1..=32).contains(&word.len()) && word.bytes().all(plain)
}

/// Identities that an origin gives for a title. They can be wrong.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// Number at The Movie Database.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb: Option<u64>,
    /// Identity at IMDb, such as `tt0083658`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imdb: Option<String>,
}

/// What is known about one file without having opened it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Release {
    /// Extension of the file: `mkv`, `mp4`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// Running time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Width of the picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Height of the picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Shows more than standard brightness and colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hdr: Option<bool>,
    /// Codec of the picture, in FFmpeg's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<String>,
    /// Codec of the first soundtrack, in FFmpeg's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<String>,
    /// Channels of the first soundtrack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u16>,
    /// Bits per second of the whole file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u64>,
}

/// A part of an origin's catalogue that an administrator can choose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    /// The origin's own name for it. Unique together with `of`.
    pub key: String,
    /// Films or series.
    pub of: SectionOf,
    /// As the origin shows it.
    pub name: String,
}

/// What a section lists.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SectionOf {
    /// Films.
    Films,
    /// Series.
    Series,
}

/// What a login may do at its origin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    /// Streams that may run at once. Absent when the origin sets no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streams: Option<u32>,
    /// Streams running now, for anybody who uses the login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_use: Option<u32>,
    /// When the login ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<DateTime<Utc>>,
}
