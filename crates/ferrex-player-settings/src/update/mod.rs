//! UI-agnostic settings reducers and effect descriptions.
//!
//! The desktop player maps these effects to runtime tasks and cross-domain
//! events, while this crate owns the settings state mutations and validation.

pub mod navigation;
pub mod preferences;
pub mod security;

use ferrex_core::player_prelude::UserScale;
use ferrex_design::palette::Colors;
use ferrex_player_auth::{messages::AuthCommand, pin_policy::PinPolicyRules};

use crate::{
    ScalePreset, SettingsMessage, SettingsSection,
    sections::{
        display::{DisplayMessage, DisplayState},
        playback::{PlaybackMessage, PlaybackState},
        theme::{Look, ThemeMessage},
    },
    state::{PreferencesState, SecurityState},
};

/// Runtime inputs the reducer needs from adjacent domains.
#[derive(Debug, Clone, Copy, Default)]
pub struct SettingsUpdateContext {
    /// Active PIN policy used to validate PIN submissions.
    pub pin_policy: PinPolicyRules,
}

/// Mutable settings state borrowed by the top-level reducer.
#[derive(Debug)]
pub struct SettingsUpdateTarget<'a> {
    pub current_section: &'a mut SettingsSection,
    pub security: &'a mut SecurityState,
    pub preferences: &'a mut PreferencesState,
    pub playback: &'a mut PlaybackState,
    pub display: &'a mut DisplayState,
    pub theme: &'a mut Look,
}

/// Side effects requested by settings reducers.
#[derive(Debug, Clone)]
pub enum SettingsEffect {
    /// Ask the auth service whether the active user has a PIN configured.
    CheckUserHasPin,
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
    /// Draw the app in these colors.
    ApplyColors(Colors),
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
        SettingsMessage::TogglePasswordVisibility => {
            security::toggle_password_visibility(target.security)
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
        PlaybackMessage::SetOpening(mode) => playback.cues.opening = mode,
        PlaybackMessage::ShowRecaps(enabled) => playback.cues.recap = enabled,
        PlaybackMessage::ShowEndings(enabled) => playback.cues.ending = enabled,
        PlaybackMessage::ShowCredits(enabled) => {
            playback.cues.credits = enabled
        }
        PlaybackMessage::ShowSceneHints(enabled) => {
            playback.cues.hints = enabled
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

fn reduce_theme(theme: &mut Look, message: ThemeMessage) -> SettingsUpdate {
    match message {
        ThemeMessage::Try(colors) | ThemeMessage::Choose(colors) => {
            theme.colors = colors.valid();
            let colors = SettingsEffect::ApplyColors(theme.colors);
            return SettingsUpdate::effect(colors);
        }
        ThemeMessage::Wallpaper(number) => theme.wallpaper = number,
        ThemeMessage::WallpaperShows(percent) => {
            theme.wallpaper_shows = percent.clamp(0.0, 100.0);
        }
        ThemeMessage::Keep => {}
    }
    SettingsUpdate::none()
}
