pub(crate) mod asked;
pub(crate) mod background;
pub use background::Action as BackgroundAction;
pub(crate) mod intent;
pub(crate) mod orders;
pub mod ordinary;
pub(crate) mod origin;
/// Main-window video placement for the GPU compositor.
pub mod picture;
pub mod plays_from;
pub(crate) mod start;
pub mod trailers;
pub mod update;

use crate::{domains::ui::messages::UiMessage, state::State};
use ferrex_core::player_prelude::{MediaID, SeriesID};

pub(crate) use ordinary::take_catch_up;
pub use start::Point;
pub(crate) use update::Starter;
pub use update::update_playback_ui;

/// A title was asked for and has not begun. Until the server admits it, the
/// player itself knows nothing of it.
pub(crate) fn waits(state: &State) -> bool {
    ordinary::awaited(state) || state.orders.waits()
}

#[derive(Clone)]
pub enum PlaybackMessage {
    Background(u64, background::Action),
    Order(Box<orders::Action>),
    Ordinary(ordinary::Message),
    CatchUp(Box<ordinary::CatchUp>),
    Trailers(trailers::Message),
    PlaysFrom(plays_from::Answer),
    /// A play-intent effect finished; the controller decides whether it
    /// still applies (I2).
    Intent {
        op: ferrex_presentation::OpId,
        result: ferrex_presentation::play_intent::EffectResult,
    },
    ContinueMedia {
        media_id: MediaID,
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
    PlaySeriesNextEpisode(SeriesID),
    /// A start that waited for a personal channel to close, for whoever asked.
    AfterChannel {
        starter: Starter,
        point: Point,
        start: Box<PlaybackMessage>,
    },
    /// A title that this device did not hold when its start came.
    Fetched(Box<update::Fetched>),
}

impl From<PlaybackMessage> for UiMessage {
    fn from(msg: PlaybackMessage) -> Self {
        UiMessage::Playback(msg)
    }
}

impl PlaybackMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Background(..) => "UI::BackgroundPlayback",
            Self::Order(_) => "UI::PlayOrder",
            Self::Ordinary(_) => "UI::IdentifiedOrdinary",
            Self::CatchUp(_) => "UI::CatchUp",
            Self::Trailers(_) => "UI::Trailers",
            Self::PlaysFrom(_) => "UI::PlaysFrom",
            Self::Intent { .. } => "UI::PlayIntent",
            Self::ContinueMedia { .. } => "UI::ContinueMedia",
            Self::NavigateAfterPlayback { .. } => "UI::NavigateAfterPlayback",
            Self::PlayMediaWithOptions { .. } => "UI::PlayMediaWithOptions",
            Self::PlayMediaWithId(_) => "UI::PlayMediaWithId",
            Self::PlayMediaWithIdAt(_, _) => "UI::PlayMediaWithIdAt",
            Self::PlayMediaWithIdFromStart(_) => "UI::PlayMediaWithIdFromStart",
            Self::PlaySeriesNextEpisode(_) => "UI::PlaySeriesNextEpisode",
            Self::AfterChannel { .. } => "UI::PlayAfterChannel",
            Self::Fetched(_) => "UI::PlayFetchedTitle",
        }
    }
}

impl std::fmt::Debug for PlaybackMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Background(..) => f.write_str("UI::BackgroundPlayback"),
            Self::Order(_) => f.write_str("UI::PlayOrder"),
            Self::Ordinary(value) => f
                .debug_tuple("UI::IdentifiedOrdinary")
                .field(value)
                .finish(),
            Self::Intent { op, .. } => write!(f, "UI::PlayIntent({})", op.0),
            Self::CatchUp(_) => f.write_str("UI::CatchUp"),
            Self::Trailers(value) => {
                f.debug_tuple("UI::Trailers").field(value).finish()
            }
            Self::PlaysFrom(_) => f.write_str("UI::PlaysFrom"),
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
            Self::PlaySeriesNextEpisode(series) => {
                write!(f, "UI::PlaySeriesNextEpisode({:?})", series)
            }
            Self::AfterChannel { starter, start, .. } => {
                write!(f, "UI::PlayAfterChannel({starter:?}, {start:?})")
            }
            Self::Fetched(_) => f.write_str("UI::PlayFetchedTitle"),
        }
    }
}

#[cfg(test)]
pub(crate) mod origin_tests;
