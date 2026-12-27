//! The user's accent, from the shared kit, so that its square components and
//! this crate's views read the same saved color.
pub use ferrex_player_kit::accent::*;
use iced::Color;

/// Sets the accent of the app, and of the player with its own styles.
pub fn set_accent(color: Color) {
    ferrex_player_kit::accent::set_accent(color);
    ferrex_player_playback::theme::set_accent(color);
}

/// Goes back to the accent from before anybody chose one.
pub fn reset_accent() {
    set_accent(DEFAULT_ACCENT);
}
