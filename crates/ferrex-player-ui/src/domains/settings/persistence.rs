//! Local application preferences, deliberately separate from account credentials.
use super::{
    sections::{
        display::DisplayState,
        playback::PlaybackState,
        theme::{Look, state::Accent},
    },
    shared_look::Belongs,
};
use crate::{
    infra::{
        cache::PlayerDiskImageCacheLimits, panes, runtime_config::RuntimeConfig,
    },
    state::State,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

const FILE: &str = "preferences.json";
/// What [`FILE`] ends with instead of `json` once nobody could read it.
const UNREAD: &str = "json.unread";
/// The sizes of the panes of the settings and of the search.
pub const PANES: &str = "panes-settings.json";

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    scale: f32,
    display: DisplayState,
    playback: PlaybackState,
    theme: Look,
    look: Belongs,
    runtime: RuntimeConfig,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            scale: 1.0,
            display: Default::default(),
            playback: Default::default(),
            theme: Default::default(),
            look: Default::default(),
            runtime: Default::default(),
        }
    }
}
/// A folder that nobody has. It comes into being with its first file.
pub(super) fn apart() -> PathBuf {
    let name = format!("ferrex-player-{}", uuid::Uuid::new_v4());
    std::env::temp_dir().join(name)
}
/// Reads what somebody chose on this device, and keeps it there from now on.
pub fn use_default_store(state: &mut State) {
    let folder = dirs::config_dir().map(|folder| folder.join("ferrex-player"));
    open(state, folder);
}
/// Reads the settings in this folder, and keeps them there from now on.
pub fn open(state: &mut State, folder: Option<PathBuf>) {
    state.domains.settings.folder = folder;
    restore(state);
    limit_caches(state);
}
/// Limits the caches of pictures as somebody chose it. Less than before throws
/// pictures away.
pub(crate) fn limit_caches(state: &State) {
    let config = &state.runtime_config;
    let ram = config.image_cache_ram_max_bytes();
    state.image_service.set_ram_max_bytes(ram);
    if let Some(cache) = &state.disk_image_cache {
        cache.set_limits_and_enforce(PlayerDiskImageCacheLimits {
            max_bytes: config.image_cache_disk_max_bytes(),
            ttl: config.image_cache_disk_ttl(),
            ..PlayerDiskImageCacheLimits::defaults()
        });
    }
}
pub fn save(state: &State) -> Result<(), String> {
    let settings = &state.domains.settings;
    let folder = settings.folder.as_ref();
    let folder = folder.ok_or("Application settings directory unavailable")?;
    let prefs = Preferences {
        scale: state.domains.ui.state.scaling_context.user_scale,
        display: settings.display.clone(),
        playback: settings.playback.clone(),
        theme: settings.theme,
        look: settings.look.belongs.clone(),
        runtime: state.runtime_config.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&prefs).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let path = folder.join(FILE);
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(temporary, path).map_err(|e| e.to_string())
}
/// Error after a settings change that took effect but was not written.
pub const APPLIED_NOT_SAVED: &str = "Settings applied but could not be saved";
/// Error after a runtime setting that was not written.
pub const NOT_SAVED: &str = "Settings could not be saved";

/// Report a failed save, or clear a stale save failure
/// once a later save succeeds; every save writes the whole file. Other
/// errors, such as those from auto-login, are left alone.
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
fn restore(state: &mut State) {
    let settings = &mut state.domains.settings;
    let Some(folder) = &settings.folder else {
        return;
    };
    settings.panes = panes::stored(Some(folder), PANES);
    let path = folder.join(FILE);
    // What cannot be read is left under another name, because the next change
    // is saved over it.
    let put_aside = || {
        if let Err(e) = std::fs::rename(&path, path.with_extension(UNREAD)) {
            log::warn!("Local preferences could not be put aside: {e}");
        }
    };
    let prefs = match std::fs::read(&path) {
        Ok(bytes) => match decode(&bytes) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("Local preferences could not be read: {e}");
                put_aside();
                return;
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            log::warn!("Local preferences unavailable: {e}");
            put_aside();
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
    s.look.belongs = prefs.look;
    s.preferences.user_scale =
        ferrex_core::player_prelude::UserScale::Custom(scale);
    state.runtime_config = prefs.runtime;
    state.domains.player.state.seek_amounts =
        state.runtime_config.seek_amounts();
    state.domains.ui.state.scaling_context.set_user_scale(scale);
    let colors = s.theme.colors;
    super::update::apply_colors(state, colors);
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
    let saved: Value = serde_json::from_slice(bytes)?;
    let mut all = serde_json::to_value(Preferences::default())?;
    take_over(&mut all, "", &saved);
    let mut read = Preferences::deserialize(&all)?;
    // Before all colors followed from one, there was only an accent.
    let theme = &saved["theme"];
    if theme.get("colors").is_none()
        && let Some(accent) = theme.get("accent_color")
        && let Ok(accent) = Accent::deserialize(accent)
    {
        read.theme.colors = accent.into();
    }
    Ok(read)
}
/// Puts what was saved on the defaults, field by field. So a field that is new,
/// or that another version of the app wrote in its own way, has its default and
/// takes nothing else with it.
fn take_over(all: &mut Value, path: &str, saved: &Value) {
    let Some(place) = all.pointer_mut(path) else {
        return;
    };
    if let (Some(known), Some(saved)) = (place.as_object(), saved.as_object()) {
        let known: Vec<_> = known.keys().cloned().collect();
        for name in known {
            if let Some(saved) = saved.get(&name) {
                take_over(all, &format!("{path}/{name}"), saved);
            }
        }
        return;
    }
    let default = std::mem::replace(place, saved.clone());
    if let Err(error) = Preferences::deserialize(&*all) {
        log::warn!("Local preference {path} could not be read: {error}");
        if let Some(place) = all.pointer_mut(path) {
            *place = default;
        }
    }
}
fn normalize(p: &mut Preferences) {
    p.theme = p.theme.valid();
    let d = &mut p.display;
    d.grid_poster_gap = d.grid_poster_gap.clamp(0., 100.);
    d.scrollbar_scroller_min_length_px =
        d.scrollbar_scroller_min_length_px.clamp(2., 120.);
    // Runtime overrides use the same valid envelope as their visible controls.
    let r = &mut p.runtime;
    macro_rules! bound {
        ($field:ident,$min:expr,$max:expr) => {
            r.$field = r.$field.map(|v| v.clamp($min, $max));
        };
    }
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
    bound!(animation_texture_fade_initial_ms, 0, 5000);
    bound!(animation_texture_fade_ms, 0, 5000);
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
    use crate::{
        domains::settings::tuning::CACHES, infra::cache::PlayerDiskImageCache,
    };
    use ferrex_core::infra::cache::ImageCacheRoot;
    use ferrex_design::palette::{Pairing, Seed};
    use ferrex_player_foundation::units::ByteSize;
    use std::sync::Arc;

    #[tokio::test]
    async fn settings_come_back_from_their_folder_and_from_no_other() {
        let start = || State::new("http://127.0.0.1:9".into());
        let mut first = start();
        let folder = first.domains.settings.folder.clone().unwrap();
        assert!(folder.starts_with(std::env::temp_dir()));
        first.domains.settings.display.grid_poster_gap = 37.;
        save(&first).unwrap();

        let mut second = start();
        assert_ne!(second.domains.settings.folder.as_ref(), Some(&folder));
        assert_ne!(second.domains.settings.display.grid_poster_gap, 37.);
        open(&mut second, Some(folder.clone()));
        assert_eq!(second.domains.settings.display.grid_poster_gap, 37.);
        std::fs::remove_dir_all(folder).unwrap();
    }
    #[tokio::test]
    async fn a_file_that_nobody_can_read_is_put_aside() {
        let mut state = State::new("http://127.0.0.1:9".into());
        let folder = state.domains.settings.folder.clone().unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(FILE), "{\"scale\": 1.").unwrap();
        open(&mut state, Some(folder.clone()));
        save(&state).unwrap();
        let aside = folder.join(FILE).with_extension(UNREAD);
        assert_eq!(std::fs::read_to_string(aside).unwrap(), "{\"scale\": 1.");
        std::fs::remove_dir_all(folder).unwrap();
    }
    #[tokio::test]
    async fn the_caches_keep_their_limits_after_the_next_start() {
        let start = || State::new("http://127.0.0.1:9".into());
        let mut first = start();
        let folder = first.domains.settings.folder.clone().unwrap();
        for (cache, amount) in CACHES.iter().zip([0.5, 20.0, 90.0]) {
            cache.set(&mut first.runtime_config, Some(amount));
        }
        save(&first).unwrap();

        let mut second = start();
        let root = ImageCacheRoot::new(folder.join("images"));
        let usual = PlayerDiskImageCacheLimits::defaults();
        let disk = PlayerDiskImageCache::try_new_for_root(root, usual);
        second.disk_image_cache = Some(Arc::new(disk.unwrap()));
        open(&mut second, Some(folder.clone()));
        let config = &first.runtime_config;
        let ram = ByteSize::from_bytes(second.image_service.ram_max_bytes());
        assert_eq!(ram, config.image_cache_ram_max_bytes());
        let (room, time) = second.disk_image_cache.as_ref().unwrap().limits();
        assert_eq!(room, config.image_cache_disk_max_bytes());
        assert_eq!(time, config.image_cache_disk_ttl());
        std::fs::remove_dir_all(folder).unwrap();
    }
    #[test]
    fn older_preferences_retain_scale_and_missing_fields_use_defaults() {
        let mut p=decode(br#"{"scale":1.5,"display":{"grid_poster_gap":37.0},"playback":{"auto_play_next":false},"future_field":"ignored"}"#).unwrap();
        normalize(&mut p);
        assert_eq!(p.scale, 1.5);
        assert_eq!(p.display.grid_poster_gap, 37.);
        assert!(!p.playback.auto_play_next);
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
    fn skips_default_to_manual_without_spoilers_and_never_store_seen_themes() {
        use ferrex_client_core::playback::cues::{Mode, Preferences};
        let mut old =
            decode(br#"{"playback":{"auto_play_next":false}}"#).unwrap();
        assert_eq!(old.playback.cues, Preferences::default());
        assert_eq!(old.playback.cues.opening, Mode::Ask);
        assert!(!old.playback.cues.hints);
        old.playback.cues.opening = Mode::AfterFirst;
        old.playback.cues.recap = false;
        old.playback.cues.hints = true;
        let saved = serde_json::to_vec(&old).unwrap();
        assert_eq!(decode(&saved).unwrap().playback.cues, old.playback.cues);
        let encoded: serde_json::Value =
            serde_json::from_slice(&saved).unwrap();
        assert_eq!(
            encoded["playback"]["cues"],
            serde_json::json!({
                "opening": "after_first", "recap": false, "ending": true,
                "credits": true, "hints": true,
            })
        );
    }

    #[test]
    fn story_card_visibility_is_a_local_preference_with_no_dialogue_or_enrollment()
     {
        let mut settings =
            decode(br#"{"playback":{"auto_play_next":false}}"#).unwrap();
        assert!(!settings.playback.hide_story_on_pause);
        let before = serde_json::to_value(&settings).unwrap();
        settings.playback.hide_story_on_pause = true;
        let mut saved =
            decode(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert!(saved.playback.hide_story_on_pause);
        assert!(!saved.playback.auto_play_next);
        saved.playback.hide_story_on_pause = false;
        assert_eq!(serde_json::to_value(&saved).unwrap(), before);
    }

    #[test]
    fn preferences_with_settings_of_the_past_still_load() {
        let old = br#"{
            "scale": 1.2,
            "display": {
                "theme": "Dark",
                "poster_corner_radius": 12.0,
                "grid_row_spacing": 50.0,
                "library_poster_quality": "W342"
            },
            "playback": {
                "resume_behavior": "Ask",
                "seek_forward_coarse": 30.0,
                "skip_intro_duration": 0,
                "subtitle_font_scale": 1.5
            },
            "runtime": {
                "scroll_debounce_ms": 40,
                "animation_default_duration_ms": 300,
                "prefetch_rows_above": 2,
                "prefetch_rows_below": 5,
                "keep_alive_ms": 9000
            },
            "theme": {
                "accent_color": {
                    "primary_hue": 12.0,
                    "primary_saturation": 80.0,
                    "lightness": 60.0,
                    "harmony_mode": "Triadic"
                }
            },
            "performance": {"scroll_debounce_ms": 20}
        }"#;
        let read = decode(old).unwrap();
        assert_eq!(read.scale, 1.2);
        // The accent of back then is the seed of all colors now.
        let colors = read.theme.colors;
        assert_eq!(colors.pairing, Pairing::Three);
        assert_ne!(colors.seed, Seed::SEA);
        let again = decode(&serde_json::to_vec(&read).unwrap()).unwrap();
        assert_eq!(again.theme, read.theme);
        assert_eq!(
            read.display.library_poster_quality,
            ferrex_model::PosterSize::W342
        );
        assert_eq!(read.runtime.keep_alive_ms, Some(9000));
        let written = serde_json::to_string(&read).unwrap();
        for gone in [
            "corner_radius",
            "accent",
            "harmony",
            "resume",
            "performance",
            "subtitle",
            "debounce",
            "default_duration",
            "prefetch_rows",
        ] {
            assert!(!written.contains(gone), "{gone}");
        }
    }
    #[test]
    fn what_cannot_be_read_takes_nothing_else_with_it() {
        let mut chosen = Preferences {
            scale: 1.5,
            ..Preferences::default()
        };
        chosen.theme.colors.seed.hue = 12.0;
        chosen.theme.colors.pairing = Pairing::Split;
        chosen.theme.wallpaper = 7;
        chosen.playback.auto_play_next = false;
        let whole = serde_json::to_value(&chosen).unwrap();
        assert_eq!(whole["theme"]["wallpaper"], 7);
        for (path, odd) in [
            ("/theme/wallpaper", Value::from(-1)),
            ("/theme/wallpaper", Value::from(1.5)),
            ("/theme/wallpaper", Value::from(1_u64 << 40)),
            ("/theme/wallpaper", Value::Null),
            ("/theme/colors/pairing", Value::from("Of a later version")),
            ("/theme/colors/seed", Value::from("teal")),
            ("/display", Value::from("small")),
            ("/runtime/keep_alive_ms", Value::from("soon")),
        ] {
            let mut saved = whole.clone();
            *saved.pointer_mut(path).unwrap() = odd.clone();
            let read = decode(saved.to_string().as_bytes()).unwrap();
            let read = serde_json::to_value(&read).unwrap();
            let mut expected = whole.clone();
            *expected.pointer_mut(path).unwrap() =
                serde_json::to_value(Preferences::default())
                    .unwrap()
                    .pointer(path)
                    .unwrap()
                    .clone();
            assert_eq!(read, expected, "{path} is {odd}");
        }
        assert!(decode(b"{\"scale\": 1.5").is_err());
    }
    #[test]
    fn a_later_successful_save_clears_only_the_save_failure() {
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
