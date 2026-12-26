//! Local application preferences, deliberately separate from account credentials.
use super::sections::{
    display::DisplayState, performance::PerformanceState,
    playback::PlaybackState, theme::ThemeState,
};
use crate::{infra::runtime_config::RuntimeConfig, state::State};
use serde::{Deserialize, Serialize};
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    scale: f32,
    display: DisplayState,
    playback: PlaybackState,
    theme: ThemeState,
    performance: PerformanceState,
    runtime: RuntimeConfig,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            scale: 1.0,
            display: Default::default(),
            playback: Default::default(),
            theme: Default::default(),
            performance: Default::default(),
            runtime: Default::default(),
        }
    }
}
fn path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|p| p.join("ferrex-player/preferences.json"))
}
pub fn save(state: &State) -> Result<(), String> {
    let path = path().ok_or("Application settings directory unavailable")?;
    let settings = &state.domains.settings;
    let prefs = Preferences {
        scale: state.domains.ui.state.scaling_context.user_scale,
        display: settings.display.clone(),
        playback: settings.playback.clone(),
        theme: settings.theme.clone(),
        performance: settings.performance.clone(),
        runtime: state.runtime_config.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&prefs).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(path.parent().unwrap())
        .map_err(|e| e.to_string())?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(temporary, path).map_err(|e| e.to_string())
}
/// Banner after a settings change that took effect but was not written.
pub const APPLIED_NOT_SAVED: &str = "Settings applied but could not be saved";
/// Banner after a runtime setting that was not written.
pub const NOT_SAVED: &str = "Settings could not be saved";

/// Show a failed save in the settings banner, or clear a stale save failure
/// once a later save succeeds; every save writes the whole file. Other
/// banners, such as auto-login errors, are left alone.
pub fn record_save(
    error: &mut Option<String>,
    saved: Result<(), String>,
    failure: &str,
) {
    match saved {
        Ok(()) => {
            if error.as_deref().is_some_and(|e| {
                e.starts_with(APPLIED_NOT_SAVED) || e.starts_with(NOT_SAVED)
            }) {
                *error = None;
            }
        }
        Err(e) => *error = Some(format!("{failure}: {e}")),
    }
}
pub fn restore(state: &mut State) {
    let Some(path) = path() else {
        return;
    };
    let prefs = match std::fs::read(path) {
        Ok(bytes) => match decode(&bytes) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("Local preferences could not be read: {e}");
                return;
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            log::warn!("Local preferences unavailable: {e}");
            return;
        }
    };
    let mut prefs = prefs;
    normalize(&mut prefs);
    let scale = if prefs.scale.is_finite() {
        prefs.scale.clamp(0.5, 3.0)
    } else {
        1.0
    };
    let s = &mut state.domains.settings;
    s.display = prefs.display;
    s.playback = prefs.playback;
    s.theme = prefs.theme;
    s.performance = prefs.performance;
    s.preferences.user_scale =
        ferrex_core::player_prelude::UserScale::Custom(scale);
    state.runtime_config = prefs.runtime;
    state.domains.player.state.seek_amounts =
        state.runtime_config.seek_amounts();
    state.domains.ui.state.scaling_context.set_user_scale(scale);
    state.domains.ui.state.scale_text_input = format!("{scale:.2}");
    crate::infra::theme::set_accent(s.theme.effective_accent());
    crate::infra::shader_widgets::poster::set_hover_scale(
        state.runtime_config.animation_hover_scale(),
    );
    crate::infra::shader_widgets::poster::set_hover_transition_ms(
        state.runtime_config.animation_hover_transition_ms(),
    );
    crate::infra::shader_widgets::poster::set_hover_scale_down_delay_ms(
        state.runtime_config.animation_hover_scale_down_delay_ms(),
    );
    super::update::refresh_scaled_runtime(state);
}

fn decode(bytes: &[u8]) -> Result<Preferences, serde_json::Error> {
    // Merge known fields onto current defaults so newly added section fields do
    // not discard an older user's saved scale or playback preferences.
    fn merge(default: &mut serde_json::Value, saved: &serde_json::Value) {
        if let (Some(dst), Some(src)) =
            (default.as_object_mut(), saved.as_object())
        {
            for (k, v) in dst {
                if let Some(saved) = src.get(k) {
                    merge(v, saved)
                }
            }
        } else {
            *default = saved.clone();
        }
    }
    let saved: serde_json::Value = serde_json::from_slice(bytes)?;
    let mut defaults = serde_json::to_value(Preferences::default())?;
    merge(&mut defaults, &saved);
    serde_json::from_value(defaults)
}
fn normalize(p: &mut Preferences) {
    let d = &mut p.display;
    d.poster_base_width = d.poster_base_width.clamp(100., 500.);
    d.poster_base_height = d.poster_base_height.clamp(150., 750.);
    d.poster_corner_radius = d.poster_corner_radius.clamp(0., 50.);
    d.poster_text_area_height = d.poster_text_area_height.clamp(0., 200.);
    d.grid_poster_gap = d.grid_poster_gap.clamp(0., 100.);
    d.grid_row_spacing = d.grid_row_spacing.clamp(0., 200.);
    d.grid_viewport_padding = d.grid_viewport_padding.clamp(0., 200.);
    d.grid_top_padding = d.grid_top_padding.clamp(0., 200.);
    d.grid_bottom_padding = d.grid_bottom_padding.clamp(0., 300.);
    d.scrollbar_scroller_min_length_px =
        d.scrollbar_scroller_min_length_px.clamp(2., 120.);
    d.animation_hover_scale = d.animation_hover_scale.clamp(1., 1.5);
    d.animation_default_duration_ms =
        d.animation_default_duration_ms.clamp(100, 2000);
    d.animation_texture_fade_ms = d.animation_texture_fade_ms.min(5000);
    d.animation_texture_fade_initial_ms =
        d.animation_texture_fade_initial_ms.min(5000);
    let b = &mut p.playback;
    b.seek_forward_coarse = b.seek_forward_coarse.clamp(0., 120.);
    b.seek_backward_coarse = b.seek_backward_coarse.clamp(0., 120.);
    b.seek_forward_fine = b.seek_forward_fine.clamp(0., 60.);
    b.seek_backward_fine = b.seek_backward_fine.clamp(0., 60.);
    b.subtitle_font_scale = b.subtitle_font_scale.clamp(0.5, 2.);
    let f = &mut p.performance;
    f.scroll_tick_ns = f.scroll_tick_ns.clamp(1_000_000, 33_333_333);
    f.scroll_debounce_ms = f.scroll_debounce_ms.clamp(5, 200);
    f.scroll_decay_tau_ms = f.scroll_decay_tau_ms.clamp(50, 1000);
    f.scroll_base_velocity = f.scroll_base_velocity.clamp(0.1, 20.);
    f.scroll_max_velocity = f.scroll_max_velocity.clamp(1., 20.);
    f.scroll_min_stop_velocity = f.scroll_min_stop_velocity.clamp(0., 2.);
    f.scroll_ramp_ms = f.scroll_ramp_ms.min(5000);
    f.scroll_boost_multiplier = f.scroll_boost_multiplier.clamp(1., 10.);
    f.texture_max_uploads_per_frame =
        f.texture_max_uploads_per_frame.clamp(1, 128);
    f.prefetch_rows_above = f.prefetch_rows_above.min(10);
    f.prefetch_rows_below = f.prefetch_rows_below.min(10);
    f.prefetch_keep_alive_ms = f.prefetch_keep_alive_ms.clamp(1000, 300000);
    f.carousel_prefetch_items = f.carousel_prefetch_items.min(128);
    f.carousel_base_velocity = f.carousel_base_velocity.clamp(0.1, 20.);
    f.carousel_max_velocity = f.carousel_max_velocity.clamp(0.1, 40.);
    f.carousel_boost_multiplier = f.carousel_boost_multiplier.clamp(1., 10.);
    f.carousel_ramp_ms = f.carousel_ramp_ms.min(5000);
    f.carousel_decay_tau_ms = f.carousel_decay_tau_ms.clamp(50, 5000);
    f.carousel_item_snap_ms = f.carousel_item_snap_ms.min(5000);
    f.carousel_page_snap_ms = f.carousel_page_snap_ms.min(5000);
    f.carousel_hold_tap_threshold_ms =
        f.carousel_hold_tap_threshold_ms.min(2000);
    f.carousel_snap_epsilon = f.carousel_snap_epsilon.clamp(0., 1.);
    f.carousel_anchor_settle_ms = f.carousel_anchor_settle_ms.min(1000);
    f.animation_hover_scale = f.animation_hover_scale.clamp(1., 1.2);
    f.animation_hover_transition_ms =
        f.animation_hover_transition_ms.clamp(50, 500);
    f.animation_hover_scale_down_delay_ms =
        f.animation_hover_scale_down_delay_ms.min(500);
    // Runtime overrides use the same valid envelope as their visible controls.
    let r = &mut p.runtime;
    macro_rules! bound {
        ($field:ident,$min:expr,$max:expr) => {
            r.$field = r.$field.map(|v| v.clamp($min, $max));
        };
    }
    bound!(scroll_debounce_ms, 5, 200);
    bound!(scroll_base_velocity, 0.1, 20.);
    bound!(scroll_max_velocity, 1., 20.);
    bound!(scroll_decay_tau_ms, 50, 5000);
    bound!(scroll_ramp_ms, 0, 5000);
    bound!(scroll_boost_multiplier, 1., 10.);
    bound!(carousel_base_velocity, 0.1, 20.);
    bound!(carousel_max_velocity, 0.1, 40.);
    bound!(carousel_decay_tau_ms, 50, 5000);
    bound!(carousel_ramp_ms, 0, 5000);
    bound!(carousel_boost_multiplier, 1., 10.);
    bound!(snap_item_duration_ms, 0, 5000);
    bound!(snap_page_duration_ms, 0, 5000);
    bound!(snap_hold_threshold_ms, 0, 2000);
    bound!(snap_epsilon_fraction, 0., 1.);
    bound!(animation_hover_scale, 1., 1.2);
    bound!(animation_hover_transition_ms, 50, 500);
    bound!(animation_hover_scale_down_delay_ms, 0, 500);
    bound!(animation_default_duration_ms, 0, 5000);
    bound!(animation_texture_fade_initial_ms, 0, 5000);
    bound!(animation_texture_fade_ms, 0, 5000);
    bound!(texture_max_uploads, 1, 128);
    bound!(prefetch_rows_above, 0, 10);
    bound!(prefetch_rows_below, 0, 10);
    bound!(carousel_prefetch_items, 0, 128);
    bound!(carousel_background_items, 0, 128);
    bound!(keep_alive_ms, 1000, 300000);
    bound!(image_cache_disk_ttl_days, 1, 3650);
    bound!(seek_forward_coarse, 0., 120.);
    bound!(seek_backward_coarse, 0., 120.);
    bound!(seek_forward_fine, 0., 60.);
    bound!(seek_backward_fine, 0., 60.);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn older_preferences_retain_scale_and_missing_fields_use_defaults() {
        let mut p=decode(br#"{"scale":1.5,"display":{"grid_poster_gap":37.0},"playback":{"subtitles_enabled":true},"future_field":"ignored"}"#).unwrap();
        normalize(&mut p);
        assert_eq!(p.scale, 1.5);
        assert_eq!(p.display.grid_poster_gap, 37.);
        assert!(p.playback.subtitles_enabled);
        assert_eq!(
            p.display.scrollbar_scroller_min_length_px,
            DisplayState::default().scrollbar_scroller_min_length_px
        );
        assert!(!p.display.reduce_poster_motion);
        p.display.reduce_poster_motion = true;
        let encoded = serde_json::to_vec(&p).unwrap();
        let saved = decode(&encoded).unwrap();
        assert_eq!(saved.scale, 1.5);
        assert!(saved.display.reduce_poster_motion);
    }
    #[test]
    fn story_card_visibility_is_a_local_preference_with_no_dialogue_or_enrollment()
     {
        let mut settings =
            decode(br#"{"playback":{"subtitles_enabled":true}}"#).unwrap();
        assert!(!settings.playback.hide_story_on_pause);
        let before = serde_json::to_value(&settings).unwrap();
        settings.playback.hide_story_on_pause = true;
        let mut saved =
            decode(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert!(saved.playback.hide_story_on_pause);
        assert!(saved.playback.subtitles_enabled);
        saved.playback.hide_story_on_pause = false;
        assert_eq!(serde_json::to_value(&saved).unwrap(), before);
    }

    #[test]
    fn a_later_successful_save_clears_only_the_save_failure_banner() {
        let mut error = None;
        record_save(&mut error, Err("disk full".into()), APPLIED_NOT_SAVED);
        assert_eq!(
            error.as_deref(),
            Some("Settings applied but could not be saved: disk full")
        );
        record_save(&mut error, Ok(()), NOT_SAVED);
        assert_eq!(error, None);
        record_save(&mut error, Err("read-only".into()), NOT_SAVED);
        record_save(&mut error, Ok(()), APPLIED_NOT_SAVED);
        assert_eq!(error, None);
        let mut error = Some("auth failed".to_owned());
        record_save(&mut error, Ok(()), NOT_SAVED);
        assert_eq!(error.as_deref(), Some("auth failed"));
    }
}
