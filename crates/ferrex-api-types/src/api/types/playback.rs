//! What administrators can see about playback.

use chrono::{DateTime, Utc};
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
