//! Account and library defaults delivered with authorized playback preparation.
use serde::{Deserialize, Serialize};

/// A user's intent, independent of whether a subtitle is currently selected.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleMode {
    #[default]
    Auto,
    On,
    Off,
}

/// Resolved by the server for the authorized media file's library. Libraries
/// currently inherit the server metadata locale; clients never infer a language
/// from the country or from their own UI locale.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackDefaults {
    pub language: Option<String>,
    pub region: Option<String>,
    #[serde(default)]
    pub subtitle_mode: SubtitleMode,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::users::user::UserPreferences;

    #[test]
    fn legacy_profiles_keep_other_preferences_and_upgrade_subtitle_intent() {
        let mut profile =
            serde_json::to_value(UserPreferences::default()).unwrap();
        profile["language"] = "de".into();
        profile["auto_login_enabled"] = true.into();
        let old: UserPreferences =
            serde_json::from_value(profile.clone()).unwrap();
        assert_eq!(
            old.subtitle_preferences.effective_mode(),
            SubtitleMode::Auto
        );
        assert!(old.auto_login_enabled);
        assert_eq!(old.language, "de");
        profile["subtitle_preferences"]["enabled_by_default"] = true.into();
        let old: UserPreferences =
            serde_json::from_value(profile.clone()).unwrap();
        assert_eq!(old.subtitle_preferences.effective_mode(), SubtitleMode::On);
        profile["subtitle_preferences"]["mode"] = "off".into();
        let explicit: UserPreferences =
            serde_json::from_value(profile).unwrap();
        assert_eq!(
            explicit.subtitle_preferences.effective_mode(),
            SubtitleMode::Off
        );
        assert!(serde_json::from_str::<SubtitleMode>("\"invalid\"").is_err());
    }
}
