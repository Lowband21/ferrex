//! The colors of the app, from the shared kit, so that its square components
//! and this crate's views read the same ones.
use ferrex_design::palette::{Palette, Rgb};
pub use ferrex_player_kit::accent::*;
use ferrex_player_kit::palette;
use iced::Color;

/// Draws the whole app with these colors from now on, and the player with its
/// own styles.
pub fn use_palette(palette: Palette) {
    ferrex_player_kit::use_palette(palette);
    ferrex_player_playback::theme::set_accent(accent());
}

/// Changes the first color and leaves all others as they are.
pub fn set_accent(color: Color) {
    let [r, g, b, _] = color.into_rgba8();
    use_palette(Palette {
        first: Rgb([r, g, b]),
        ..palette()
    });
}

/// Goes back to the colors from before anybody chose some.
pub fn reset_accent() {
    use_palette(Palette::DRAWN);
}
