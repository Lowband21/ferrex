//! Compatibility shim for the extracted `ferrex-player-playback` domain.

pub(crate) mod cut;
pub(crate) mod followed_queue;
pub mod messages;
pub(crate) mod queue;
pub mod state;
pub(crate) mod story;
pub mod update;
pub mod view;

use crate::common::messages::CrossDomainEvent;
use ferrex_core::player_prelude::LibraryId;
use ferrex_player_playback::PlaybackExternalEvent;

pub use ferrex_player_playback::{PlayerDomain, TrackNotification};

impl PlaybackExternalEvent for CrossDomainEvent {
    fn session_ended(&self) -> bool {
        matches!(self, CrossDomainEvent::UserLoggedOut)
    }

    fn library_changed(&self) -> Option<LibraryId> {
        match self {
            CrossDomainEvent::LibraryChanged(library_id) => Some(*library_id),
            _ => None,
        }
    }
}

/// The focused native window must be the one presenting this movie.
/// Both Story and the end screen use this boundary for watched intervals.
fn foreground(state: &crate::state::State) -> bool {
    use crate::domains::ui::windows::PlayerOverlayWindowState;
    use ferrex_player_playback::contract::PresenterState;

    let player = &state.domains.player.state;
    let windows = &state.windows;
    windows.focused.is_some_and(|window| {
        player.playback_snapshot().is_some_and(|s| {
            if s.target.uses_native_presenter() {
                windows.is_player_overlay_window(window)
                    && windows.player_overlay_state()
                        == PlayerOverlayWindowState::Active
                    && s.presenter == PresenterState::Attached
            } else {
                windows.is_main_window(window)
                    && !matches!(
                        s.presenter,
                        PresenterState::Hidden
                            | PresenterState::Suspended
                            | PresenterState::Failed
                    )
            }
        })
    })
}
