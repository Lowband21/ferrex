//! How things play on this device.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackState {
    /// Whether the next episode starts by itself.
    pub auto_play_next: bool,
    /// This device only. Hiding the pause card never changes account history.
    #[serde(default)]
    pub hide_story_on_pause: bool,
    /// How large subtitles are, from 0.5 to 2.
    pub subtitle_font_scale: f32,
}

impl Default for PlaybackState {
    fn default() -> Self {
        Self {
            auto_play_next: true,
            hide_story_on_pause: false,
            subtitle_font_scale: 1.0,
        }
    }
}
