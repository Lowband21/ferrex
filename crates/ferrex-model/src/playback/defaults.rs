//! What a viewer usually wants to hear and read.

use serde::{Deserialize, Serialize};

/// A user's intent, independent of whether a subtitle is currently selected.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleMode {
    #[default]
    Auto,
    On,
    Off,
}

/// Resolved by the server for the authorized media file's library. Libraries
/// currently inherit the server metadata locale; clients never infer a language
/// from the country or from their own UI locale.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackDefaults {
    pub language: Option<String>,
    pub region: Option<String>,
    #[serde(default)]
    pub subtitle_mode: SubtitleMode,
}

/// What the viewer chose by hand for an earlier film and wants to go on with.
/// It comes before [`PlaybackDefaults`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle_language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle_mode: Option<SubtitleMode>,
    /// The listener has asked for audio descriptions on this device.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prefer_audio_description: bool,
}
