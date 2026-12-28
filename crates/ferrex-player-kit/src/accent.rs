//! The first color as somebody chose it, and how it becomes a line over
//! pictures or a ground below words.

use crate::tokens::palette;
use ferrex_design::palette::{Palette, Rgb};
use iced::Color;

/// The one that the app was drawn with.
pub const DEFAULT_ACCENT: Color = shown(Palette::DRAWN.first);

const fn shown(Rgb([r, g, b]): Rgb) -> Color {
    Color::from_rgb8(r, g, b)
}

/// The first color, as it was chosen.
///
/// It can be too dark for a line or a word. [`Kit::mark`] has more light where
/// it needs some, and so has [`focus_on_slate`].
///
/// [`Kit::mark`]: crate::Kit::mark
pub fn accent() -> Color {
    shown(palette().first)
}

/// The third color, as it was chosen, for what fills a slider or shows how far
/// something has come.
pub fn amount() -> Color {
    shown(palette().third)
}

/// Focus can sit directly over reflected art. Keep the selected accent
/// whenever it clears the darkest and brightest desktop reading surfaces.
/// Only tint the stroke, never the stored colour or primary action.
pub fn focus_on_slate(accent: Color) -> Color {
    // Slightly brighter than the reflection's luminance ceiling of 0.07.
    let slate = Color::from_rgb8(76, 76, 76);
    let mut stroke = accent;
    for _ in 0..8 {
        if stroke.relative_contrast(slate) >= 3.0 {
            break;
        }
        stroke = Color::from_rgb(
            stroke.r + (1. - stroke.r) * 0.15,
            stroke.g + (1. - stroke.g) * 0.15,
            stroke.b + (1. - stroke.b) * 0.15,
        );
    }
    stroke
}

/// The same hue, at most as light as `luminance` says, so that words can lie
/// on it.
pub fn no_lighter_than(color: Color, luminance: f32) -> Color {
    let [r, g, b, alpha] = color.into_linear();
    let scale = (luminance / color.relative_luminance()).min(1.0);
    Color::from_linear_rgba(scale * r, scale * g, scale * b, alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_stays_visible_with_a_custom_dark_accent() {
        assert_eq!(focus_on_slate(DEFAULT_ACCENT), DEFAULT_ACCENT);
        for accent in [
            Color::BLACK,
            Color::from_rgb8(16, 48, 72),
            Color::from_rgb8(150, 12, 20),
        ] {
            let stroke = focus_on_slate(accent);
            for surface in
                [Color::from_rgb8(76, 76, 76), Color::from_rgb8(17, 27, 35)]
            {
                assert!(stroke.relative_contrast(surface) >= 3.);
            }
        }
    }
}
