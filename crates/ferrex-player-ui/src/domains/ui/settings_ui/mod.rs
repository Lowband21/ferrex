pub(crate) mod keyboard;
pub mod update;

use ferrex_core::player_prelude::UserScale;
use ferrex_model::{Library, LibraryId};
use ferrex_player_auth::messages::ServerRecoveryMessage;
pub use update::update_settings_ui;

use crate::domains::{
    library::media_root_browser,
    settings::sections::devices::state::UserDevice,
    settings::{
        sections::{
            display::messages::DisplayMessage, playback::PlaybackMessage,
            theme::messages::ThemeMessage,
        },
        state::SettingsSection,
        tuning::Tuning,
    },
    ui::{LibraryMaintenanceAction, messages::UiMessage},
};
use crate::infra::design_tokens::ScalePreset;

use uuid::Uuid;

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

    // Admin views
    /// Opens the server console.
    OpenConsole,
    ShowAdminDashboard,
    HideAdminDashboard,
    ShowLibraryManagement,
    HideLibraryManagement,
    ShowUserManagement,
    HideUserManagement,

    // Proxies to user management domain
    UserAdminDelete(Uuid),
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

    // Database maintenance UI
    ShowLibraryMaintenanceConfirm(LibraryMaintenanceAction),
    HideLibraryMaintenanceConfirm,
    ClearDatabase,
    DatabaseCleared(Result<(), String>),

    // User settings navigation
    ShowSettings,
    Logout,
    ResetLocalAuthState,

    // Security settings
    ShowChangePassword,
    UpdatePasswordCurrent(String),
    UpdatePasswordNew(String),
    UpdatePasswordConfirm(String),
    TogglePasswordVisibility,
    SubmitPasswordChange,
    PasswordChangeResult(Result<(), String>),
    CancelPasswordChange,

    ShowSetPin,
    ShowChangePin,
    UpdatePinCurrent(String),
    UpdatePinNew(String),
    UpdatePinConfirm(String),
    SubmitPinChange,
    SubmitPinRemoval,
    PinChangeResult(Result<(), String>),
    CancelPinChange,

    // Admin PIN unlock (UI proxy to Auth domain)
    EnableAdminPinUnlock,
    DisableAdminPinUnlock,

    // Device management - now proxies to cross-domain events
    LoadDevices,
    DevicesLoaded(Result<Vec<UserDevice>, String>),
    RevokeDevice(String),                  // device_id
    DeviceRevoked(Result<String, String>), // device_id or error
    RefreshDevices,

    // User preferences
    Story(crate::domains::settings::story::Message),
    SubtitlePreference(crate::domains::settings::subtitles::Message),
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
    /// Copies the accent as other programs write it.
    CopyAccent,
    Background(crate::domains::settings::sections::theme::background::Message),

    // Library management proxies
    ShowLibraryForm(Option<Library>), // Proxy for Library::ShowLibraryForm
    HideLibraryForm,                  // Proxy for Library::HideLibraryForm
    ScanLibrary(LibraryId),           // Proxy for Library::ScanLibrary_
    DeleteLibrary(LibraryId),         // Proxy for Library::DeleteLibrary
    UpdateLibraryFormName(String), // Proxy for Library::UpdateLibraryFormName
    UpdateLibraryFormType(String), // Proxy for Library::UpdateLibraryFormType
    UpdateLibraryFormPaths(String), // Proxy for Library::UpdateLibraryFormPaths
    UpdateLibraryFormScanInterval(String), // Proxy for Library::UpdateLibraryFormScanInterval
    ToggleLibraryFormEnabled, // Proxy for Library::ToggleLibraryFormEnabled
    ToggleLibraryFormAutoScan, // Proxy for Library::ToggleLibraryFormAutoScan
    ToggleLibraryFormWatchForChanges, // Proxy for Library::ToggleLibraryFormWatchForChanges
    ToggleLibraryFormStartScan, // Proxy for Library::ToggleLibraryFormStartScan
    SubmitLibraryForm,          // Proxy for Library::SubmitLibraryForm
    LibraryMediaRoot(media_root_browser::Message), // Proxy collection for media root browser actions
    PauseLibraryScan(LibraryId, Uuid), // Proxy for Library::PauseScan
    ResumeLibraryScan(LibraryId, Uuid), // Proxy for Library::ResumeScan
    CancelLibraryScan(LibraryId, Uuid), // Proxy for Library::CancelScan
    // Scanner metrics + admin actions
    FetchScanMetrics, // Proxy for Library::FetchScanMetrics
    ResetLibrary(LibraryId), // Proxy for Library::ResetLibrary
}

impl From<SettingsUiMessage> for UiMessage {
    fn from(msg: SettingsUiMessage) -> Self {
        UiMessage::Settings(msg)
    }
}

impl LibraryMaintenanceAction {
    /// Message dispatched only after the destructive confirmation is accepted.
    pub fn confirmation_message(self) -> SettingsUiMessage {
        match self {
            Self::Delete(library_id) => {
                SettingsUiMessage::DeleteLibrary(library_id)
            }
            Self::Reset(library_id) => {
                SettingsUiMessage::ResetLibrary(library_id)
            }
            Self::ClearAllData => SettingsUiMessage::ClearDatabase,
        }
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

            // Admin views
            Self::OpenConsole => "UI::OpenConsole",
            Self::ShowAdminDashboard => "UI::ShowAdminDashboard",
            Self::HideAdminDashboard => "UI::HideAdminDashboard",
            Self::ShowLibraryManagement => "UI::ShowLibraryManagement",
            Self::HideLibraryManagement => "UI::HideLibraryManagement",
            Self::ShowUserManagement => "UI::ShowUserManagement",
            Self::HideUserManagement => "UI::HideUserManagement",

            Self::UserAdminDelete(_) => "UI::UserAdminDelete",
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

            // Database maintenance UI
            Self::ShowLibraryMaintenanceConfirm(_) => {
                "UI::ShowLibraryMaintenanceConfirm"
            }
            Self::HideLibraryMaintenanceConfirm => {
                "UI::HideLibraryMaintenanceConfirm"
            }
            Self::ClearDatabase => "UI::ClearDatabase",
            Self::DatabaseCleared(_) => "UI::DatabaseCleared",

            // User settings navigation
            Self::ShowSettings => "UI::ShowSettings",
            Self::Logout => "UI::Logout",
            Self::ResetLocalAuthState => "UI::ResetLocalAuthState",

            // Security settings
            Self::ShowChangePassword => "UI::ShowChangePassword",
            Self::UpdatePasswordCurrent(_) => "UI::UpdatePasswordCurrent",
            Self::UpdatePasswordNew(_) => "UI::UpdatePasswordNew",
            Self::UpdatePasswordConfirm(_) => "UI::UpdatePasswordConfirm",
            Self::TogglePasswordVisibility => "UI::TogglePasswordVisibility",
            Self::SubmitPasswordChange => "UI::SubmitPasswordChange",
            Self::PasswordChangeResult(_) => "UI::PasswordChangeResult",
            Self::CancelPasswordChange => "UI::CancelPasswordChange",

            Self::ShowSetPin => "UI::ShowSetPin",
            Self::ShowChangePin => "UI::ShowChangePin",
            Self::UpdatePinCurrent(_) => "UI::UpdatePinCurrent",
            Self::UpdatePinNew(_) => "UI::UpdatePinNew",
            Self::UpdatePinConfirm(_) => "UI::UpdatePinConfirm",
            Self::SubmitPinChange => "UI::SubmitPinChange",
            Self::SubmitPinRemoval => "UI::SubmitPinRemoval",
            Self::PinChangeResult(_) => "UI::PinChangeResult",
            Self::CancelPinChange => "UI::CancelPinChange",

            // Admin PIN unlock
            Self::EnableAdminPinUnlock => "UI::EnableAdminPinUnlock",
            Self::DisableAdminPinUnlock => "UI::DisableAdminPinUnlock",

            // Device management
            Self::LoadDevices => "UI::LoadDevices",
            Self::DevicesLoaded(_) => "UI::DevicesLoaded",
            Self::RevokeDevice(_) => "UI::RevokeDevice",
            Self::DeviceRevoked(_) => "UI::DeviceRevoked",
            Self::RefreshDevices => "UI::RefreshDevices",

            // User preferences
            Self::Story(_) => "UI::StorySettings",
            Self::SubtitlePreference(_) => "UI::SubtitlePreference",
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
            Self::CopyAccent => "UI::CopyAccent",
            Self::Background(_) => "UI::Background",

            // Library management proxies
            Self::ShowLibraryForm(_) => "UI::ShowLibraryForm",
            Self::HideLibraryForm => "UI::HideLibraryForm",
            Self::ScanLibrary(_) => "UI::ScanLibrary_",
            Self::DeleteLibrary(_) => "UI::DeleteLibrary",
            Self::UpdateLibraryFormName(_) => "UI::UpdateLibraryFormName",
            Self::UpdateLibraryFormType(_) => "UI::UpdateLibraryFormType",
            Self::UpdateLibraryFormPaths(_) => "UI::UpdateLibraryFormPaths",
            Self::UpdateLibraryFormScanInterval(_) => {
                "UI::UpdateLibraryFormScanInterval"
            }
            Self::ToggleLibraryFormEnabled => "UI::ToggleLibraryFormEnabled",
            Self::ToggleLibraryFormAutoScan => "UI::ToggleLibraryFormAutoScan",
            Self::ToggleLibraryFormWatchForChanges => {
                "UI::ToggleLibraryFormWatchForChanges"
            }
            Self::ToggleLibraryFormStartScan => {
                "UI::ToggleLibraryFormStartScan"
            }
            Self::SubmitLibraryForm => "UI::SubmitLibraryForm",
            Self::LibraryMediaRoot(_) => "UI::LibraryMediaRoot",
            Self::PauseLibraryScan(_, _) => "UI::PauseLibraryScan",
            Self::ResumeLibraryScan(_, _) => "UI::ResumeLibraryScan",
            Self::CancelLibraryScan(_, _) => "UI::CancelLibraryScan",
            Self::FetchScanMetrics => "UI::FetchScanMetrics",
            Self::ResetLibrary(_) => "UI::ResetLibrary",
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
            SettingsUiMessage::OpenConsole => {
                write!(f, "UI::OpenConsole")
            }
            SettingsUiMessage::ShowAdminDashboard => {
                write!(f, "UI::ShowAdminDashboard")
            }
            SettingsUiMessage::HideAdminDashboard => {
                write!(f, "UI::HideAdminDashboard")
            }
            SettingsUiMessage::ShowLibraryManagement => {
                write!(f, "UI::ShowLibraryManagement")
            }
            SettingsUiMessage::HideLibraryManagement => {
                write!(f, "UI::HideLibraryManagement")
            }
            SettingsUiMessage::ShowUserManagement => {
                write!(f, "UI::ShowUserManagement")
            }
            SettingsUiMessage::HideUserManagement => {
                write!(f, "UI::HideUserManagement")
            }
            SettingsUiMessage::UserAdminDelete(uuid) => {
                write!(f, "UI::UserAdminDelete({})", uuid)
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
            SettingsUiMessage::ShowLibraryMaintenanceConfirm(action) => {
                write!(f, "UI::ShowLibraryMaintenanceConfirm({action:?})")
            }
            SettingsUiMessage::HideLibraryMaintenanceConfirm => {
                write!(f, "UI::HideLibraryMaintenanceConfirm")
            }
            SettingsUiMessage::ClearDatabase => write!(f, "UI::ClearDatabase"),
            SettingsUiMessage::DatabaseCleared(_) => {
                write!(f, "UI::DatabaseCleared")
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
            SettingsUiMessage::UpdatePasswordCurrent(_) => {
                write!(f, "UI::UpdatePasswordCurrent")
            }
            SettingsUiMessage::UpdatePasswordNew(_) => {
                write!(f, "UI::UpdatePasswordNew")
            }
            SettingsUiMessage::UpdatePasswordConfirm(_) => {
                write!(f, "UI::UpdatePasswordConfirm")
            }
            SettingsUiMessage::TogglePasswordVisibility => {
                write!(f, "UI::TogglePasswordVisibility")
            }
            SettingsUiMessage::SubmitPasswordChange => {
                write!(f, "UI::SubmitPasswordChange")
            }
            SettingsUiMessage::PasswordChangeResult(_) => {
                write!(f, "UI::PasswordChangeResult")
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
            SettingsUiMessage::PinChangeResult(_) => {
                write!(f, "UI::PinChangeResult")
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
            SettingsUiMessage::LoadDevices => write!(f, "UI::LoadDevices"),
            SettingsUiMessage::DevicesLoaded(result) => match result {
                Ok(devices) => write!(
                    f,
                    "UI::DevicesLoaded(Ok: {} devices)",
                    devices.len()
                ),
                Err(e) => write!(f, "UI::DevicesLoaded(Err: {})", e),
            },
            SettingsUiMessage::RevokeDevice(device_id) => {
                write!(f, "UI::RevokeDevice({})", device_id)
            }
            SettingsUiMessage::DeviceRevoked(result) => match result {
                Ok(device_id) => {
                    write!(f, "UI::DeviceRevoked(Ok: {})", device_id)
                }
                Err(e) => write!(f, "UI::DeviceRevoked(Err: {})", e),
            },
            SettingsUiMessage::RefreshDevices => {
                write!(f, "UI::RefreshDevices")
            }

            SettingsUiMessage::Story(_) => f.write_str("UI::StorySettings"),
            SettingsUiMessage::SubtitlePreference(_) => {
                write!(f, "UI::SubtitlePreference")
            }
            SettingsUiMessage::ToggleAutoLogin(_) => {
                write!(f, "UI::ToggleAutoLogin")
            }
            SettingsUiMessage::AutoLoginToggled(_) => {
                write!(f, "UI::AutoLoginToggled")
            }

            SettingsUiMessage::UpdateLibraryFormType(_) => {
                write!(f, "UI::UpdateLibraryFormType()")
            }
            SettingsUiMessage::UpdateLibraryFormPaths(_) => {
                write!(f, "UI::UpdateLibraryFormPaths()")
            }
            SettingsUiMessage::UpdateLibraryFormScanInterval(_) => {
                write!(f, "UI::UpdateLibraryFormScanInterval()")
            }
            SettingsUiMessage::ToggleLibraryFormEnabled => {
                write!(f, "UI::ToggleLibraryFormEnabled")
            }
            SettingsUiMessage::ToggleLibraryFormAutoScan => {
                write!(f, "UI::ToggleLibraryFormAutoScan")
            }
            SettingsUiMessage::ToggleLibraryFormWatchForChanges => {
                write!(f, "UI::ToggleLibraryFormWatchForChanges")
            }
            SettingsUiMessage::ToggleLibraryFormStartScan => {
                write!(f, "UI::ToggleLibraryFormStartScan")
            }
            SettingsUiMessage::SubmitLibraryForm => {
                write!(f, "UI::SubmitLibraryForm")
            }
            SettingsUiMessage::LibraryMediaRoot(message) => {
                write!(f, "UI::LibraryMediaRoot({:?})", message)
            }
            SettingsUiMessage::FetchScanMetrics => {
                write!(f, "UI::FetchScanMetrics")
            }
            SettingsUiMessage::ResetLibrary(id) => {
                write!(f, "UI::ResetLibrary({})", id)
            }
            SettingsUiMessage::ShowLibraryForm(lib) => {
                if let Some(l) = lib {
                    write!(f, "UI::ShowLibraryForm(Some: {})", l.name)
                } else {
                    write!(f, "UI::ShowLibraryForm(None)")
                }
            }
            SettingsUiMessage::UpdateLibraryFormName(name) => {
                write!(f, "UI::UpdateLibraryFormName({})", name)
            }
            SettingsUiMessage::HideLibraryForm => {
                write!(f, "UI::HideLibraryForm")
            }

            SettingsUiMessage::ScanLibrary(id) => {
                write!(f, "UI::ScanLibrary_({})", id)
            }
            SettingsUiMessage::DeleteLibrary(id) => {
                write!(f, "UI::DeleteLibrary({})", id)
            }
            SettingsUiMessage::PauseLibraryScan(library_id, scan_id) => {
                write!(f, "UI::PauseLibraryScan({}, {})", library_id, scan_id)
            }
            SettingsUiMessage::ResumeLibraryScan(library_id, scan_id) => {
                write!(f, "UI::ResumeLibraryScan({}, {})", library_id, scan_id)
            }
            SettingsUiMessage::CancelLibraryScan(library_id, scan_id) => {
                write!(f, "UI::CancelLibraryScan({}, {})", library_id, scan_id)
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
            SettingsUiMessage::Background(msg) => {
                write!(f, "UI::Background({:?})", msg)
            }
            SettingsUiMessage::Theme(msg) => {
                write!(f, "UI::Theme({:?})", msg)
            }
            SettingsUiMessage::CopyAccent => write!(f, "UI::CopyAccent"),
        }
    }
}
