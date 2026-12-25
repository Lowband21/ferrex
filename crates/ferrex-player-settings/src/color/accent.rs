//! The one color that is the user's own.

use iced_core::Color;
use serde::{Deserialize, Serialize};

use super::HsluvColor;

/// The accent, as it is kept with the other settings of this device.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AccentColorConfig {
    /// Primary hue in degrees (0-360).
    pub primary_hue: f32,
    /// Primary saturation as percentage (0-100).
    pub primary_saturation: f32,
    /// Lightness as percentage (0-100).
    pub lightness: f32,
}

impl Default for AccentColorConfig {
    fn default() -> Self {
        // F01/N01 focus accent #85C6C8. Deserialized user choices are unchanged.
        Color::from_rgb8(133, 198, 200).into()
    }
}

impl From<Color> for AccentColorConfig {
    fn from(color: Color) -> Self {
        let color = HsluvColor::from_srgb(color);
        Self {
            primary_hue: color.hue,
            primary_saturation: color.saturation,
            lightness: color.lightness,
        }
    }
}

impl AccentColorConfig {
    /// What it looks like.
    pub fn primary_color(&self) -> Color {
        HsluvColor::new(
            self.primary_hue,
            self.primary_saturation,
            self.lightness,
        )
        .to_srgb()
    }

    /// The nearest one that can be shown.
    #[must_use]
    pub fn valid(self) -> Self {
        Self {
            primary_hue: self.primary_hue.rem_euclid(360.0),
            primary_saturation: self.primary_saturation.clamp(0.0, 100.0),
            lightness: self.lightness.clamp(0.0, 100.0),
        }
    }
}
