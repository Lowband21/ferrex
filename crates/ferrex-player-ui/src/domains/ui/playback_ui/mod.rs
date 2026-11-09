pub mod ordinary;
pub(crate) mod origin;
pub(crate) mod start;
pub mod update;

use crate::domains::ui::messages::UiMessage;
use ferrex_core::player_prelude::{MediaID, SeriesID};

pub use update::update_playback_ui;

#[derive(Clone)]
pub enum PlaybackMessage {
    Ordinary(ordinary::Message),
    PreparedOverlay {
        attempt: u64,
    },
    NoPlayableEpisode {
        attempt: u64,
        epoch: uuid::Uuid,
        server_url: String,
    },
    ResolvedOrdinary {
        attempt: u64,
        epoch: uuid::Uuid,
        server_url: String,
        media_id: MediaID,
    },
    ContinueMedia {
        media_id: MediaID,
        mode: ferrex_player_playback::update::PlaybackStartMode,
        attempt: u64,
    },
    NavigateAfterPlayback {
        attempt: u64,
        home: bool,
    },
    PlayMediaWithOptions {
        id: MediaID,
        position: f32,
        start_paused: bool,
    },
    PlayMediaWithId(MediaID),
    PlayMediaWithIdFromStart(MediaID),
    /// Resume the exact episode at the offset presented by the action.
    PlayMediaWithIdAt(MediaID, f32),
    PlayMediaWithIdInMpv(MediaID),
    PlayMediaWithIdExternally(MediaID),
    PlaySeriesNextEpisode(SeriesID),
}

impl From<PlaybackMessage> for UiMessage {
    fn from(msg: PlaybackMessage) -> Self {
        UiMessage::Playback(msg)
    }
}

impl PlaybackMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Ordinary(_) => "UI::IdentifiedOrdinary",
            Self::PreparedOverlay { .. } => "UI::PreparedOverlay",
            Self::NoPlayableEpisode { .. } => "UI::NoPlayableEpisode",
            Self::ResolvedOrdinary { .. } => "UI::ResolvedOrdinary",
            Self::ContinueMedia { .. } => "UI::ContinueMedia",
            Self::NavigateAfterPlayback { .. } => "UI::NavigateAfterPlayback",
            Self::PlayMediaWithOptions { .. } => "UI::PlayMediaWithOptions",
            Self::PlayMediaWithId(_) => "UI::PlayMediaWithId",
            Self::PlayMediaWithIdAt(_, _) => "UI::PlayMediaWithIdAt",
            Self::PlayMediaWithIdFromStart(_) => "UI::PlayMediaWithIdFromStart",
            Self::PlayMediaWithIdInMpv(_) => "UI::PlayMediaWithIdInMpv",
            Self::PlayMediaWithIdExternally(_) => {
                "UI::PlayMediaWithIdExternally"
            }
            Self::PlaySeriesNextEpisode(_) => "UI::PlaySeriesNextEpisode",
        }
    }
}

impl std::fmt::Debug for PlaybackMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ordinary(value) => f
                .debug_tuple("UI::IdentifiedOrdinary")
                .field(value)
                .finish(),
            Self::PreparedOverlay { attempt } => {
                write!(f, "UI::PreparedOverlay({attempt})")
            }
            Self::NoPlayableEpisode { attempt, .. } => {
                write!(f, "UI::NoPlayableEpisode({attempt})")
            }
            Self::ResolvedOrdinary { epoch, .. } => {
                write!(f, "UI::ResolvedOrdinary({epoch})")
            }
            Self::ContinueMedia { attempt, .. } => {
                write!(f, "UI::ContinueMedia({attempt})")
            }
            Self::NavigateAfterPlayback { attempt, .. } => {
                write!(f, "UI::NavigateAfterPlayback({attempt})")
            }
            Self::PlayMediaWithOptions {
                id,
                position,
                start_paused,
            } => f
                .debug_tuple("UI::PlayMediaWithOptions")
                .field(id)
                .field(position)
                .field(start_paused)
                .finish(),
            Self::PlayMediaWithId(id) => {
                write!(f, "UI::PlayMediaWithId({:?})", id)
            }
            Self::PlayMediaWithIdAt(id, position) => {
                write!(f, "UI::PlayMediaWithIdAt({id:?}, {position})")
            }
            Self::PlayMediaWithIdFromStart(id) => {
                write!(f, "UI::PlayMediaWithIdFromStart({:?})", id)
            }
            Self::PlayMediaWithIdInMpv(id) => {
                write!(f, "UI::PlayMediaWithIdInMpv({:?})", id)
            }
            Self::PlayMediaWithIdExternally(id) => {
                write!(f, "UI::PlayMediaWithIdExternally({:?})", id)
            }
            Self::PlaySeriesNextEpisode(series) => {
                write!(f, "UI::PlaySeriesNextEpisode({:?})", series)
            }
        }
    }
}

#[cfg(test)]
mod origin_tests;
