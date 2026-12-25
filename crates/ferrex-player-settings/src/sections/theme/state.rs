//! The colors of this device.

use iced_core::Color;
use serde::{Deserialize, Serialize};

use crate::color::AccentColorConfig;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ThemeState {
    pub accent_color: AccentColorConfig,
}

impl ThemeState {
    /// The accent as it is drawn.
    pub fn effective_accent(&self) -> Color {
        self.accent_color.primary_color()
    }
}
