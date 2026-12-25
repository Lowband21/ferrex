//! What can change about the accent.

use crate::color::AccentColorConfig;

#[derive(Debug, Clone)]
pub enum ThemeMessage {
    SetAccent(AccentColorConfig),
    /// Gives the usual one back.
    ResetToDefault,
}

impl ThemeMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::SetAccent(_) => "Theme::SetAccent",
            Self::ResetToDefault => "Theme::ResetToDefault",
        }
    }
}
