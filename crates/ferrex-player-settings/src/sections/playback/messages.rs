//! What can change about playback.

#[derive(Debug, Clone)]
pub enum PlaybackMessage {
    /// Whether the next episode starts by itself.
    SetAutoPlayNext(bool),
    /// How large subtitles are.
    SetSubtitleFontScale(f32),
}

impl PlaybackMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::SetAutoPlayNext(_) => "Playback::SetAutoPlayNext",
            Self::SetSubtitleFontScale(_) => "Playback::SetSubtitleFontScale",
        }
    }
}
