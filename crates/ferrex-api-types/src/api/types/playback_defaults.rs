//! Account and library defaults delivered with authorized playback preparation.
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
