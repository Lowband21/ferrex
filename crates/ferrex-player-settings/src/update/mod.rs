//! UI-agnostic settings reducers and effect descriptions.
//!
//! The desktop player maps these effects to runtime tasks and cross-domain
//! events, while this crate owns the settings state mutations and validation.

pub mod device_management;
pub mod navigation;
pub mod preferences;
pub mod profile;
pub mod security;

use ferrex_core::player_prelude::UserScale;
use ferrex_player_auth::{messages::AuthCommand, pin_policy::PinPolicyRules};
use iced_core::Color;
use uuid::Uuid;

use crate::{
    ScalePreset, SettingsMessage, SettingsSection,
    sections::{
        devices::state::DeviceManagementState,
        display::{DisplayMessage, DisplayState},
        playback::{PlaybackMessage, PlaybackState},
        theme::{ThemeMessage, ThemeState},
    },
    state::{PreferencesState, ProfileState, SecurityState},
};

/// Runtime inputs the reducer needs from adjacent domains.
#[derive(Debug, Clone, Copy)]
pub struct SettingsUpdateContext {
    /// Active PIN policy used to validate PIN submissions.
    pub pin_policy: PinPolicyRules,
}

impl Default for SettingsUpdateContext {
    fn default() -> Self {
        Self {
            pin_policy: PinPolicyRules::default(),
        }
    }
}

/// Mutable settings state borrowed by the top-level reducer.
#[derive(Debug)]
pub struct SettingsUpdateTarget<'a> {
    pub current_section: &'a mut SettingsSection,
    pub security: &'a mut SecurityState,
    pub profile: &'a mut ProfileState,
    pub preferences: &'a mut PreferencesState,
    pub device_management: &'a mut DeviceManagementState,
    pub playback: &'a mut PlaybackState,
    pub display: &'a mut DisplayState,
    pub theme: &'a mut ThemeState,
}

/// Side effects requested by settings reducers.
#[derive(Debug, Clone)]
pub enum SettingsEffect {
    /// Ask the auth service whether the active user has a PIN configured.
    CheckUserHasPin,
    /// Load the active user's trusted devices.
    LoadDevices,
    /// Revoke a trusted device through the settings service.
    RevokeDevice { device_id: Uuid, original: String },
    /// Persist auto-login scope changes through the auth service.
    ToggleAutoLogin { enabled: bool },
    /// Execute an auth-domain command through the shell event bus.
    AuthCommandRequested(AuthCommand),
    /// Apply a user scale change to app/UI runtime state.
    ApplyUserScale(UserScale),
    /// Apply a named scale preset to app/UI runtime state.
    ApplyScalePreset(ScalePreset),
    /// Recompute layout caches after settings changed grid dimensions.
    RefreshGridLayout,
    /// Apply a live accent color preview.
    ApplyAccentColor(Color),
    /// Submit profile changes through an app-provided profile service.
    SubmitProfileChanges,
}

/// Reducer result containing side effects for the app shell to run.
#[derive(Debug, Clone, Default)]
pub struct SettingsUpdate {
    pub effects: Vec<SettingsEffect>,
}

impl SettingsUpdate {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn effect(effect: SettingsEffect) -> Self {
        Self {
            effects: vec![effect],
        }
    }

    pub fn push(&mut self, effect: SettingsEffect) {
        self.effects.push(effect);
    }

    pub fn extend(&mut self, other: Self) {
        self.effects.extend(other.effects);
    }
}

/// Reduce a top-level settings message into state changes plus shell effects.
pub fn update_settings(
    target: SettingsUpdateTarget<'_>,
    message: SettingsMessage,
    context: SettingsUpdateContext,
) -> SettingsUpdate {
    match message {
        SettingsMessage::NavigateToSection(section) => navigation::navigate(
            target.current_section,
            target.security,
            section,
        ),
        SettingsMessage::Playback(message) => {
            reduce_playback(target.playback, message)
        }
        SettingsMessage::Display(message) => {
            reduce_display(target.display, message)
        }
        SettingsMessage::Theme(message) => reduce_theme(target.theme, message),
        SettingsMessage::SetUserScale(user_scale) => {
            preferences::set_user_scale(target.preferences, user_scale)
        }
        SettingsMessage::SetScalePreset(preset) => {
            preferences::set_scale_preset(preset)
        }
        SettingsMessage::ShowChangePassword => {
            security::show_change_password(target.security)
        }
        SettingsMessage::UpdatePasswordCurrent(value) => {
            security::update_password_current(target.security, value)
        }
        SettingsMessage::UpdatePasswordNew(value) => {
            security::update_password_new(target.security, value)
        }
        SettingsMessage::UpdatePasswordConfirm(value) => {
            security::update_password_confirm(target.security, value)
        }
        SettingsMessage::TogglePasswordVisibility => {
            security::toggle_password_visibility(target.security)
        }
        SettingsMessage::SubmitPasswordChange => {
            security::submit_password_change(target.security)
        }
        SettingsMessage::PasswordChangeResult(result) => {
            security::password_change_result(target.security, result)
        }
        SettingsMessage::CancelPasswordChange => {
            security::cancel_password_change(target.security)
        }
        SettingsMessage::CheckUserHasPin => security::check_user_has_pin(),
        SettingsMessage::UserHasPinResult(has_pin) => {
            security::user_has_pin_result(target.security, has_pin)
        }
        SettingsMessage::ShowSetPin => security::show_set_pin(target.security),
        SettingsMessage::ShowChangePin => {
            security::show_change_pin(target.security)
        }
        SettingsMessage::UpdatePinCurrent(value) => {
            security::update_pin_current(
                target.security,
                value,
                context.pin_policy,
            )
        }
        SettingsMessage::UpdatePinNew(value) => {
            security::update_pin_new(target.security, value, context.pin_policy)
        }
        SettingsMessage::UpdatePinConfirm(value) => {
            security::update_pin_confirm(
                target.security,
                value,
                context.pin_policy,
            )
        }
        SettingsMessage::SubmitPinChange => {
            security::submit_pin_change(target.security, context.pin_policy)
        }
        SettingsMessage::SubmitPinRemoval => {
            security::submit_pin_removal(target.security)
        }
        SettingsMessage::PinChangeResult(result) => {
            security::pin_change_result(target.security, result)
        }
        SettingsMessage::PinRemovalResult(result) => {
            security::pin_removal_result(target.security, result)
        }
        SettingsMessage::CancelPinChange => {
            security::cancel_pin_change(target.security)
        }
        SettingsMessage::ToggleAutoLogin(enabled) => {
            preferences::toggle_auto_login(target.preferences, enabled)
        }
        SettingsMessage::AutoLoginToggled(result) => {
            preferences::auto_login_toggled(target.preferences, result)
        }
        SettingsMessage::UpdateDisplayName(name) => {
            profile::update_display_name(target.profile, name)
        }
        SettingsMessage::UpdateEmail(email) => {
            profile::update_email(target.profile, email)
        }
        SettingsMessage::SubmitProfileChanges => {
            profile::submit_profile_changes(target.profile)
        }
        SettingsMessage::ProfileChangeResult(result) => {
            profile::profile_change_result(target.profile, result)
        }
        SettingsMessage::LoadDevices => {
            device_management::load_devices(target.device_management)
        }
        SettingsMessage::DevicesLoaded(result) => {
            device_management::devices_loaded(target.device_management, result)
        }
        SettingsMessage::RefreshDevices => {
            device_management::refresh_devices(target.device_management)
        }
        SettingsMessage::RevokeDevice(device_id) => {
            device_management::revoke_device(
                target.device_management,
                device_id,
            )
        }
        SettingsMessage::DeviceRevoked(result) => {
            device_management::device_revoked(target.device_management, result)
        }
    }
}

fn reduce_playback(
    playback: &mut PlaybackState,
    message: PlaybackMessage,
) -> SettingsUpdate {
    match message {
        PlaybackMessage::SetAutoPlayNext(enabled) => {
            playback.auto_play_next = enabled
        }
        PlaybackMessage::SetSubtitleFontScale(scale) => {
            playback.subtitle_font_scale = scale.clamp(0.5, 2.0);
        }
    }

    SettingsUpdate::none()
}

fn reduce_display(
    display: &mut DisplayState,
    message: DisplayMessage,
) -> SettingsUpdate {
    let mut update = SettingsUpdate::none();
    match message {
        DisplayMessage::SetReducePosterMotion(enabled) => {
            display.reduce_poster_motion = enabled
        }
        DisplayMessage::SetGridPosterGap(gap) => {
            display.grid_poster_gap = gap.clamp(0.0, 100.0);
            update.push(SettingsEffect::RefreshGridLayout);
        }
        DisplayMessage::SetLibraryPosterQuality(quality) => {
            display.library_poster_quality = quality;
        }
        DisplayMessage::SetDetailPosterQuality(quality) => {
            display.detail_poster_quality = quality;
        }
        DisplayMessage::SetScrollbarScrollerMinLength(length) => {
            display.scrollbar_scroller_min_length_px = length.clamp(2.0, 120.0);
        }
    }
    update
}

fn reduce_theme(
    theme: &mut ThemeState,
    message: ThemeMessage,
) -> SettingsUpdate {
    theme.accent_color = match message {
        ThemeMessage::SetAccent(accent) => accent.valid(),
        ThemeMessage::ResetToDefault => Default::default(),
    };
    SettingsUpdate::effect(SettingsEffect::ApplyAccentColor(
        theme.accent_color.primary_color(),
    ))
}
