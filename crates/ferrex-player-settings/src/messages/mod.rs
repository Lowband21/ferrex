//! Settings domain messages.
//!
//! Messages describe navigation, changes of the password form, the PIN and the
//! preferences, and what sections do, without depending on app-shell state.

use ferrex_core::player_prelude::UserScale;

use crate::ScalePreset;
use crate::sections::{
    display::DisplayMessage, playback::PlaybackMessage, theme::ThemeMessage,
};
use crate::state::SettingsSection;

#[derive(Debug, Clone)]
pub enum SettingsMessage {
    // Navigation (new unified sidebar)
    NavigateToSection(SettingsSection),

    // Sub-domain routing (new)
    Playback(PlaybackMessage),
    Display(DisplayMessage),
    Theme(ThemeMessage),

    // Preferences - UI Scale
    SetUserScale(UserScale),
    SetScalePreset(ScalePreset),

    // Security - Password
    ShowChangePassword,
    TogglePasswordVisibility,
    CancelPasswordChange,

    // Security - PIN
    CheckUserHasPin,
    UserHasPinResult(bool),
    ShowSetPin,
    ShowChangePin,
    UpdatePinCurrent(String),
    UpdatePinNew(String),
    UpdatePinConfirm(String),
    SubmitPinChange,
    SubmitPinRemoval,
    PinChangeResult(Result<(), String>),
    PinRemovalResult(Result<(), String>),
    CancelPinChange,

    // Preferences - Auto-login
    ToggleAutoLogin(bool),
    AutoLoginToggled(Result<bool, String>),
}

impl SettingsMessage {
    pub fn name(&self) -> &'static str {
        match self {
            // Navigation (new)
            Self::NavigateToSection(_) => "Settings::NavigateToSection",

            // Sub-domain routing (new)
            Self::Playback(msg) => msg.name(),
            Self::Display(msg) => msg.name(),
            Self::Theme(msg) => msg.name(),

            // Security - Password
            Self::ShowChangePassword => "Settings::ShowChangePassword",
            Self::TogglePasswordVisibility => {
                "Settings::TogglePasswordVisibility"
            }
            Self::CancelPasswordChange => "Settings::CancelPasswordChange",

            // Security - PIN
            Self::CheckUserHasPin => "Settings::CheckUserHasPin",
            Self::UserHasPinResult(_) => "Settings::UserHasPinResult",
            Self::ShowSetPin => "Settings::ShowSetPin",
            Self::ShowChangePin => "Settings::ShowChangePin",
            Self::UpdatePinCurrent(_) => "Settings::UpdatePinCurrent",
            Self::UpdatePinNew(_) => "Settings::UpdatePinNew",
            Self::UpdatePinConfirm(_) => "Settings::UpdatePinConfirm",
            Self::SubmitPinChange => "Settings::SubmitPinChange",
            Self::SubmitPinRemoval => "Settings::SubmitPinRemoval",
            Self::PinChangeResult(_) => "Settings::PinChangeResult",
            Self::PinRemovalResult(_) => "Settings::PinRemovalResult",
            Self::CancelPinChange => "Settings::CancelPinChange",

            // Preferences
            Self::ToggleAutoLogin(_) => "Settings::ToggleAutoLogin",
            Self::AutoLoginToggled(_) => "Settings::AutoLoginToggled",
            Self::SetUserScale(_) => "Settings::SetUserScale",
            Self::SetScalePreset(_) => "Settings::SetScalePreset",
        }
    }
}

impl std::fmt::Display for SettingsMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name())
    }
}

// Conversion to DomainMessage is already handled in messages/mod.rs
