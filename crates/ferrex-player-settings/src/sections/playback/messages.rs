//! What can change about playback.

#[derive(Debug, Clone)]
pub enum PlaybackMessage {
    /// Whether the next episode starts by itself.
    SetAutoPlayNext(bool),
    SetOpening(ferrex_client_core::playback::cues::Mode),
    ShowRecaps(bool),
    ShowEndings(bool),
    ShowCredits(bool),
    ShowSceneHints(bool),
}

impl PlaybackMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::SetAutoPlayNext(_) => "Playback::SetAutoPlayNext",
            Self::SetOpening(_) => "Playback::SetOpening",
            Self::ShowRecaps(_) => "Playback::ShowRecaps",
            Self::ShowEndings(_) => "Playback::ShowEndings",
            Self::ShowCredits(_) => "Playback::ShowCredits",
            Self::ShowSceneHints(_) => "Playback::ShowSceneHints",
        }
    }
}
