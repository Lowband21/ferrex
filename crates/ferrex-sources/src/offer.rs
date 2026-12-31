//! What an origin lists, before anybody decided that it belongs in a library.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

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
    pub year: Option<u16>,
    /// First release or broadcast.
    pub released: Option<NaiveDate>,
    /// Who the origin says it is. Evidence, never proof.
    pub claims: Claims,
    /// Sections it is listed under, by [`Section::key`].
    pub sections: Vec<String>,
    /// What the origin says about the file.
    pub release: Release,
    /// Meant for adults only.
    pub adult: bool,
    /// When the origin added or last changed it.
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

/// Identities that an origin gives for a title. They can be wrong.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// Number at The Movie Database.
    pub tmdb: Option<u64>,
    /// Identity at IMDb, such as `tt0083658`.
    pub imdb: Option<String>,
}

/// What is known about one file without having opened it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Release {
    /// Extension of the file: `mkv`, `mp4`.
    pub container: Option<String>,
    /// Running time.
    pub duration_ms: Option<u64>,
    /// Width of the picture.
    pub width: Option<u32>,
    /// Height of the picture.
    pub height: Option<u32>,
    /// Shows more than standard brightness and colour.
    pub hdr: Option<bool>,
    /// Codec of the picture, in FFmpeg's words.
    pub video: Option<String>,
    /// Codec of the first soundtrack, in FFmpeg's words.
    pub audio: Option<String>,
    /// Channels of the first soundtrack.
    pub channels: Option<u16>,
    /// Bits per second of the whole file.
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
    pub streams: Option<u32>,
    /// Streams running now, for anybody who uses the login.
    pub in_use: Option<u32>,
    /// When the login ends.
    pub ends: Option<DateTime<Utc>>,
}
