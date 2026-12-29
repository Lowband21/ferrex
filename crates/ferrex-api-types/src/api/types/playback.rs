//! What administrators can see about playback.

pub mod markers;

use chrono::{DateTime, Utc};
pub use ferrex_model::playback::conversion::{
    ConversionLimits, ConverterStatus,
};
use ferrex_model::playback::plan::{Reason, ReasonKind};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A device that has played something.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackDevice {
    pub id: Uuid,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub seen_at: DateTime<Utc>,
}

/// Who watches what, and what the server does for them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackActivity {
    pub watching: Vec<Watching>,
    /// Films whose picture is converted now.
    pub conversions: u32,
    /// About how many the server manages at the same time.
    pub room: u32,
    pub converters: Vec<ConverterStatus>,
    /// The converters are being tried, and what is said about them may change.
    pub testing: bool,
    pub limits: ConversionLimits,
}

/// One viewer of one film, to tell them apart and to stop them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WatchingKey {
    pub user: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<Uuid>,
    pub file: Uuid,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Watching {
    /// Missing from servers that cannot stop anyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<WatchingKey>,
    /// The film or episode in the library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Uuid>,
    /// The image behind its title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<Uuid>,
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub title: String,
    /// In seconds, as the app last reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// `Original`, `1080p HDR`, `Sound converted`.
    pub plays: String,
    /// Whether the picture is converted.
    pub converted: bool,
    /// `TrueHD cannot be played there`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// How many times faster than the film the picture is converted now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// Bits a second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u64>,
}

/// How the films of the library would play on one device.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaybackCoverage {
    pub original: u32,
    pub repackaged: u32,
    pub audio_converted: u32,
    pub video_converted: u32,
    pub unplayable: u32,
    /// Files the server has not looked at yet.
    pub waiting: u32,
    /// Files the server could not make sense of.
    pub unreadable: u32,
    /// Why films are not played as they are, the most common first.
    pub reasons: Vec<CoverageReason>,
    /// The first of those nothing plays.
    pub unplayable_files: Vec<UnplayableFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoverageReason {
    pub kind: ReasonKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub files: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnplayableFile {
    pub media_file_id: Uuid,
    pub filename: String,
    pub reasons: Vec<Reason>,
}
