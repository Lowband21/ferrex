pub(crate) mod keyboard;
pub mod update;

use ferrex_console::page::Page;
use ferrex_core::player_prelude::UserScale;
use ferrex_design::palette::Rgb;
use ferrex_player_auth::messages::ServerRecoveryMessage;
pub use update::update_settings_ui;

use crate::domains::{
    settings::{
        sections::{
            display::messages::DisplayMessage, playback::PlaybackMessage,
            theme::messages::ThemeMessage,
        },
        state::SettingsSection,
        tuning::Tuning,
    },
    ui::messages::UiMessage,
};
use crate::infra::design_tokens::ScalePreset;

#[derive(Clone)]
pub enum SettingsUiMessage {
    Escape(iced::window::Id),
    Workspace(crate::domains::settings::workspace::Message),
    /// Opens a section.
    NavigateToSection(SettingsSection),
    /// Enter in an input of a form goes on to the next one.
    Onwards(iced::widget::Id),
    /// A seam was moved.
    Pane(ferrex_player_kit::Change),
    /// Something about the way to another server.
    Connection(ServerRecoveryMessage),

    /// Opens the server console, perhaps at a page.
    OpenConsole(Option<Page>),
    #[cfg(feature = "demo")]
    DemoMoviesTargetChanged(String),
    #[cfg(feature = "demo")]
    DemoSeriesTargetChanged(String),
    #[cfg(feature = "demo")]
    DemoApplySizing,
    /// Puts back the numbers that the server has.
    #[cfg(feature = "demo")]
    DemoDiscardSizing,
    #[cfg(feature = "demo")]
    DemoRefreshStatus,

    // User settings navigation
    ShowSettings,
    Logout,
    ResetLocalAuthState,

    // Security settings
    ShowChangePassword,
    TogglePasswordVisibility,
    CancelPasswordChange,

    ShowSetPin,
    ShowChangePin,
    UpdatePinCurrent(String),
    UpdatePinNew(String),
    UpdatePinConfirm(String),
    SubmitPinChange,
    SubmitPinRemoval,
    CancelPinChange,

    // Admin PIN unlock (UI proxy to Auth domain)
    EnableAdminPinUnlock,
    DisableAdminPinUnlock,

    // User preferences
    Story(crate::domains::settings::story::Message),
    SubtitlePreference(crate::domains::settings::subtitles::Message),
    Look(crate::domains::settings::shared_look::Message),
    ToggleAutoLogin(bool),
    AutoLoginToggled(Result<bool, String>), // Proxy for Auth::Logout
    SetUserScale(UserScale),                // Proxy for Settings::SetUserScale
    SetScalePreset(ScalePreset), // Proxy for Settings::SetScalePreset
    ScaleSliderPreview(f32),     // Preview during slider drag (UI-only)
    /// The slide ended, so that its size can count.
    ScaleSettled,
    /// Somebody types a size in percent.
    ScaleTyped(String),
    /// Shows or hides the amounts for the last percent.
    FineTuning,

    /// Sets an amount.
    Tune(&'static Tuning, f32),
    /// The amount is settled, so that it can be kept.
    Tuned(&'static Tuning),
    /// Leaves amounts to the app again.
    Untune(Vec<&'static Tuning>),

    Playback(PlaybackMessage),

    // Display settings (sub-router)
    Display(DisplayMessage),

    // Theme settings (sub-router)
    Theme(ThemeMessage),
    /// Somebody types the code of a color.
    ColorTyped(String),
    /// Copies a color as other programs write it.
    CopyColor(Rgb),
    Wallpaper(crate::infra::wallpaper::Message),
}

impl From<SettingsUiMessage> for UiMessage {
    fn from(msg: SettingsUiMessage) -> Self {
        UiMessage::Settings(msg)
    }
}

impl SettingsUiMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Escape(_) => "UI::SettingsEscape",
            Self::Workspace(_) => "UI::AccountWorkspace",
            Self::NavigateToSection(_) => "UI::NavigateToSection",
            Self::Onwards(_) => "UI::SettingsOnwards",
            Self::Pane(_) => "UI::SettingsPane",
            Self::Connection(_) => "UI::SettingsConnection",
            Self::OpenConsole(_) => "UI::OpenConsole",

            #[cfg(feature = "demo")]
            Self::DemoMoviesTargetChanged(_) => "UI::DemoMoviesTargetChanged",
            #[cfg(feature = "demo")]
            Self::DemoSeriesTargetChanged(_) => "UI::DemoSeriesTargetChanged",
            #[cfg(feature = "demo")]
            Self::DemoApplySizing => "UI::DemoApplySizing",
            #[cfg(feature = "demo")]
            Self::DemoDiscardSizing => "UI::DemoDiscardSizing",
            #[cfg(feature = "demo")]
            Self::DemoRefreshStatus => "UI::DemoRefreshStatus",

            // User settings navigation
            Self::ShowSettings => "UI::ShowSettings",
            Self::Logout => "UI::Logout",
            Self::ResetLocalAuthState => "UI::ResetLocalAuthState",

            // Security settings
            Self::ShowChangePassword => "UI::ShowChangePassword",
            Self::TogglePasswordVisibility => "UI::TogglePasswordVisibility",
            Self::CancelPasswordChange => "UI::CancelPasswordChange",

            Self::ShowSetPin => "UI::ShowSetPin",
            Self::ShowChangePin => "UI::ShowChangePin",
            Self::UpdatePinCurrent(_) => "UI::UpdatePinCurrent",
            Self::UpdatePinNew(_) => "UI::UpdatePinNew",
            Self::UpdatePinConfirm(_) => "UI::UpdatePinConfirm",
            Self::SubmitPinChange => "UI::SubmitPinChange",
            Self::SubmitPinRemoval => "UI::SubmitPinRemoval",
            Self::CancelPinChange => "UI::CancelPinChange",

            // Admin PIN unlock
            Self::EnableAdminPinUnlock => "UI::EnableAdminPinUnlock",
            Self::DisableAdminPinUnlock => "UI::DisableAdminPinUnlock",

            // User preferences
            Self::Story(_) => "UI::StorySettings",
            Self::SubtitlePreference(_) => "UI::SubtitlePreference",
            Self::Look(_) => "UI::Look",
            Self::ToggleAutoLogin(_) => "UI::ToggleAutoLogin",
            Self::AutoLoginToggled(_) => "UI::AutoLoginToggled",
            Self::SetUserScale(_) => "UI::SetUserScale",
            Self::SetScalePreset(_) => "UI::SetScalePreset",
            Self::ScaleSliderPreview(_) => "UI::ScaleSliderPreview",
            Self::ScaleSettled => "UI::ScaleSettled",
            Self::ScaleTyped(_) => "UI::ScaleTyped",
            Self::FineTuning => "UI::FineTuning",

            Self::Tune(..) => "UI::Tune",
            Self::Tuned(_) => "UI::Tuned",
            Self::Untune(_) => "UI::Untune",
            Self::Playback(msg) => msg.name(),

            // Display settings sub-router
            Self::Display(msg) => msg.name(),

            // Theme settings sub-router
            Self::Theme(msg) => msg.name(),
            Self::ColorTyped(_) => "UI::ColorTyped",
            Self::CopyColor(_) => "UI::CopyColor",
            Self::Wallpaper(_) => "UI::Wallpaper",
        }
    }
}

impl std::fmt::Debug for SettingsUiMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SettingsUiMessage::Escape(window) => {
                write!(f, "UI::SettingsEscape({window:?})")
            }
            SettingsUiMessage::Workspace(_) => {
                write!(f, "UI::AccountWorkspace")
            }
            SettingsUiMessage::NavigateToSection(section) => {
                write!(f, "UI::NavigateToSection({:?})", section)
            }
            SettingsUiMessage::Onwards(input) => {
                write!(f, "UI::SettingsOnwards({input:?})")
            }
            SettingsUiMessage::Pane(change) => {
                write!(f, "UI::SettingsPane({change:?})")
            }
            // It holds an address, or a link that lets people in.
            SettingsUiMessage::Connection(_) => {
                write!(f, "UI::SettingsConnection")
            }
            SettingsUiMessage::OpenConsole(page) => {
                write!(f, "UI::OpenConsole({page:?})")
            }
            #[cfg(feature = "demo")]
            SettingsUiMessage::DemoMoviesTargetChanged(value) => {
                write!(f, "UI::DemoMoviesTargetChanged({value})")
            }
            #[cfg(feature = "demo")]
            SettingsUiMessage::DemoSeriesTargetChanged(value) => {
                write!(f, "UI::DemoSeriesTargetChanged({value})")
            }
            #[cfg(feature = "demo")]
            SettingsUiMessage::DemoApplySizing => {
                write!(f, "UI::DemoApplySizing")
            }
            #[cfg(feature = "demo")]
            SettingsUiMessage::DemoDiscardSizing => {
                write!(f, "UI::DemoDiscardSizing")
            }
            #[cfg(feature = "demo")]
            SettingsUiMessage::DemoRefreshStatus => {
                write!(f, "UI::DemoRefreshStatus")
            }
            SettingsUiMessage::ShowSettings => {
                write!(f, "UI::ShowSettings")
            }
            SettingsUiMessage::Logout => write!(f, "UI::Logout"),
            SettingsUiMessage::ResetLocalAuthState => {
                write!(f, "UI::ResetLocalAuthState")
            }
            SettingsUiMessage::ShowChangePassword => {
                write!(f, "UI::ShowChangePassword")
            }
            SettingsUiMessage::TogglePasswordVisibility => {
                write!(f, "UI::TogglePasswordVisibility")
            }
            SettingsUiMessage::CancelPasswordChange => {
                write!(f, "UI::CancelPasswordChange")
            }
            SettingsUiMessage::ShowSetPin => write!(f, "UI::ShowSetPin"),
            SettingsUiMessage::ShowChangePin => write!(f, "UI::ShowChangePin"),
            SettingsUiMessage::UpdatePinCurrent(_) => {
                write!(f, "UI::UpdatePinCurrent")
            }
            SettingsUiMessage::UpdatePinNew(_) => write!(f, "UI::UpdatePinNew"),
            SettingsUiMessage::UpdatePinConfirm(_) => {
                write!(f, "UI::UpdatePinConfirm")
            }
            SettingsUiMessage::SubmitPinChange => {
                write!(f, "UI::SubmitPinChange")
            }
            SettingsUiMessage::SubmitPinRemoval => {
                write!(f, "UI::SubmitPinRemoval")
            }
            SettingsUiMessage::CancelPinChange => {
                write!(f, "UI::CancelPinChange")
            }
            SettingsUiMessage::EnableAdminPinUnlock => {
                write!(f, "UI::EnableAdminPinUnlock")
            }
            SettingsUiMessage::DisableAdminPinUnlock => {
                write!(f, "UI::DisableAdminPinUnlock")
            }

            SettingsUiMessage::Story(_) => f.write_str("UI::StorySettings"),
            SettingsUiMessage::SubtitlePreference(_) => {
                write!(f, "UI::SubtitlePreference")
            }
            SettingsUiMessage::Look(_) => write!(f, "UI::Look"),
            SettingsUiMessage::ToggleAutoLogin(_) => {
                write!(f, "UI::ToggleAutoLogin")
            }
            SettingsUiMessage::AutoLoginToggled(_) => {
                write!(f, "UI::AutoLoginToggled")
            }
            SettingsUiMessage::SetUserScale(size) => {
                write!(f, "UI::SetUserScale({:?})", size)
            }
            SettingsUiMessage::SetScalePreset(preset) => {
                write!(f, "UI::SetScalePreset({:?})", preset)
            }
            SettingsUiMessage::ScaleSliderPreview(v) => {
                write!(f, "UI::ScaleSliderPreview({:.2})", v)
            }
            SettingsUiMessage::ScaleSettled => {
                write!(f, "UI::ScaleSettled")
            }
            SettingsUiMessage::ScaleTyped(percent) => {
                write!(f, "UI::ScaleTyped({percent})")
            }
            SettingsUiMessage::FineTuning => {
                write!(f, "UI::FineTuning")
            }

            SettingsUiMessage::Tune(tuning, amount) => {
                write!(f, "UI::Tune({tuning:?}, {amount:?})")
            }
            SettingsUiMessage::Tuned(tuning) => {
                write!(f, "UI::Tuned({tuning:?})")
            }
            SettingsUiMessage::Untune(tunings) => {
                write!(f, "UI::Untune({tunings:?})")
            }
            SettingsUiMessage::Playback(msg) => {
                write!(f, "UI::Playback({msg:?})")
            }
            SettingsUiMessage::Display(msg) => {
                write!(f, "UI::Display({:?})", msg)
            }
            SettingsUiMessage::Wallpaper(msg) => {
                write!(f, "UI::Wallpaper({:?})", msg)
            }
            SettingsUiMessage::Theme(msg) => {
                write!(f, "UI::Theme({:?})", msg)
            }
            SettingsUiMessage::ColorTyped(code) => {
                write!(f, "UI::ColorTyped({code})")
            }
            SettingsUiMessage::CopyColor(color) => {
                write!(f, "UI::CopyColor({color})")
            }
        }
    }
}
