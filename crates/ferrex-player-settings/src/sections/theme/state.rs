//! The colors of this device, and what is behind the pages.

use ferrex_design::palette::{Colors, Pairing, Palette, Rgb};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeState {
    /// The one color that somebody picked, and what goes with it.
    pub colors: Colors,
    /// The number of the wallpaper behind the pages.
    pub wallpaper: u32,
    /// How much of it shows, in percent.
    pub wallpaper_shows: f32,
}

impl Default for ThemeState {
    fn default() -> Self {
        Self {
            colors: Colors::default(),
            wallpaper: 0,
            wallpaper_shows: 50.0,
        }
    }
}

impl ThemeState {
    /// Every color of the interface.
    pub fn palette(&self) -> Palette {
        self.colors.into()
    }
}

/// The accent, as it was kept before all colors followed from it (HSLuv).
#[derive(Debug, Clone, Deserialize)]
pub struct Accent {
    pub primary_hue: f64,
    pub primary_saturation: f64,
    pub lightness: f64,
    /// What went with it on the wheel of back then.
    #[serde(default)]
    pub harmony_mode: Option<String>,
}

impl From<Accent> for Colors {
    fn from(accent: Accent) -> Self {
        let (r, g, b) = hsluv::hsluv_to_rgb(
            accent.primary_hue.rem_euclid(360.0),
            accent.primary_saturation.clamp(0.0, 100.0),
            accent.lightness.clamp(0.0, 100.0),
        );
        let color = Rgb([r, g, b]
            .map(|channel| (255.0 * channel).round().clamp(0.0, 255.0) as u8));
        let pairing = match accent.harmony_mode.as_deref() {
            Some("SplitComplementary") => Pairing::Split,
            Some("Triadic") => Pairing::Three,
            _ => Pairing::Opposite,
        };
        // The usual one was never chosen.
        if color == Palette::DRAWN.first {
            return Self::default();
        }
        Self {
            seed: color.into(),
            pairing,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accent(hue: f64, saturation: f64, lightness: f64) -> Colors {
        Accent {
            primary_hue: hue,
            primary_saturation: saturation,
            lightness,
            harmony_mode: None,
        }
        .into()
    }

    #[test]
    fn an_accent_of_the_past_becomes_the_seed_of_all_colors() {
        // The usual one, as it was written to the file.
        let (h, s, l) =
            hsluv::rgb_to_hsluv(133.0 / 255.0, 198.0 / 255.0, 200.0 / 255.0);
        assert_eq!(accent(h, s, l), Colors::default());
        // A violet one that somebody chose.
        let violet = Rgb::hex(0xb9a7e8);
        let [r, g, b] = violet.0.map(|channel| f64::from(channel) / 255.0);
        let (h, s, l) = hsluv::rgb_to_hsluv(r, g, b);
        let colors = accent(h, s, l);
        assert_eq!(colors.pairing, Pairing::Opposite);
        for (is, was) in colors.seed.color().0.into_iter().zip(violet.0) {
            assert!(is.abs_diff(was) <= 1);
        }
        let theme = ThemeState {
            colors,
            ..ThemeState::default()
        };
        let palette = theme.palette();
        assert_ne!(palette.panel, Palette::DRAWN.panel);
    }

    #[test]
    fn what_went_with_the_accent_goes_with_the_seed() {
        for (harmony, pairing) in [
            ("None", Pairing::Opposite),
            ("Complementary", Pairing::Opposite),
            ("Triadic", Pairing::Three),
            ("SplitComplementary", Pairing::Split),
            ("Something else", Pairing::Opposite),
        ] {
            let accent = Accent {
                primary_hue: 12.0,
                primary_saturation: 80.0,
                lightness: 60.0,
                harmony_mode: Some(harmony.to_owned()),
            };
            assert_eq!(Colors::from(accent).pairing, pairing, "{harmony}");
        }
    }

    #[test]
    fn an_accent_beyond_all_ends_becomes_a_color() {
        for far in [
            accent(-4000.0, 900.0, -3.0),
            accent(720.5, -20.0, 400.0),
            accent(f64::NAN, 50.0, 50.0),
        ] {
            assert_eq!(far, far.valid());
        }
    }
}
