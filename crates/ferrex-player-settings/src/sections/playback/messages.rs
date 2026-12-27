//! What can change about playback.

#[derive(Debug, Clone)]
pub enum PlaybackMessage {
    /// Whether the next episode starts by itself.
    SetAutoPlayNext(bool),
}

impl PlaybackMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::SetAutoPlayNext(_) => "Playback::SetAutoPlayNext",
        }
    }
}
