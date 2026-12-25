//! Unified settings state and section enums.
//!
//! State in this module is UI-renderable but UI-framework agnostic, allowing
//! settings reducers to own form values, validation flags, and section grouping.

use ferrex_core::player_prelude::UserScale;

use ferrex_player_auth::security::secure_credential::SecureCredential;

/// One page of the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsSection {
    /// The name of the account, and signing out.
    #[default]
    Profile,
    /// Password, PIN and signing in by itself.
    Security,
    /// Where the account is signed in.
    Devices,
    /// The server that the app talks to.
    Connection,
    /// Subtitles, the next episode and skipping.
    Playback,
    /// Recordings of one's own, and who else may watch them.
    PersonalVideos,
    /// Size, accent and background of the app.
    Theme,
    /// Posters, their motion and the scroll bars.
    Display,
    /// Caches, and how lists move and load.
    Performance,
    /// How much a demonstration shows. Only an app that is built for one lists
    /// it.
    Demo,
}

impl SettingsSection {
    /// What belongs to the person or to this app, in named groups.
    pub const GROUPS: [(&'static str, &'static [Self]); 3] = [
        (
            "Account",
            &[
                Self::Profile,
                Self::Security,
                Self::Devices,
                Self::Connection,
            ],
        ),
        ("Watching", &[Self::Playback, Self::PersonalVideos]),
        (
            "This app",
            &[Self::Theme, Self::Display, Self::Performance, Self::Demo],
        ),
    ];

    /// The name people see.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Profile => "Profile",
            Self::Security => "Sign-in",
            Self::Devices => "Devices",
            Self::Connection => "Connection",
            Self::Playback => "Playback",
            Self::PersonalVideos => "Personal videos",
            Self::Theme => "Appearance",
            Self::Display => "Posters and lists",
            Self::Performance => "Performance",
            Self::Demo => "Demo",
        }
    }
}

impl std::fmt::Display for SettingsSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.label())
    }
}

/// Security settings state
#[derive(Debug, Clone)]
pub struct SecurityState {
    /// Whether the form for a new password is open. The app keeps what is
    /// typed into it with the request that it sends.
    pub showing_password_change: bool,
    pub password_show: bool,

    // PIN change fields
    pub pin_current: SecureCredential,
    pub pin_new: SecureCredential,
    pub pin_confirm: SecureCredential,
    pub pin_error: Option<String>,
    pub pin_loading: bool,
    pub showing_pin_change: bool,

    // Device has PIN?
    pub has_pin: bool,
    pub checking_pin_status: bool,
}

/// Preferences state
#[derive(Debug, Clone)]
pub struct PreferencesState {
    pub auto_login_enabled: bool,
    /// UI grid size / scale preference
    pub user_scale: UserScale,
    pub loading: bool,
    pub error: Option<String>,
}

impl Default for PreferencesState {
    fn default() -> Self {
        Self {
            auto_login_enabled: false,
            user_scale: UserScale::Medium, // Default to medium scale
            loading: false,
            error: None,
        }
    }
}

impl Default for SecurityState {
    fn default() -> Self {
        Self {
            showing_password_change: false,
            password_show: false,
            pin_current: SecureCredential::from(""),
            pin_new: SecureCredential::from(""),
            pin_confirm: SecureCredential::from(""),
            pin_error: None,
            pin_loading: false,
            showing_pin_change: false,
            has_pin: false,
            checking_pin_status: false,
        }
    }
}

impl SecurityState {
    /// Clear all sensitive data
    pub fn clear_sensitive_data(&mut self) {
        self.pin_current = SecureCredential::from("");
        self.pin_new = SecureCredential::from("");
        self.pin_confirm = SecureCredential::from("");
    }
}
