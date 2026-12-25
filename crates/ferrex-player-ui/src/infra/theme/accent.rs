//! The user's accent, from the shared kit, so that its square components and
//! this crate's views read the same saved color.
use iced::Color;

pub use ferrex_player_kit::accent::*;

/// A restored palette has passed through HSLuv and the packed RGB store.
/// Compare both representations so restoring defaults keeps the same buttons.
pub(crate) fn is_default(color: Color) -> bool {
    static RESTORED: std::sync::LazyLock<Color> =
        std::sync::LazyLock::new(|| {
            stored(
                ferrex_player_settings::AccentColorConfig::default()
                    .primary_color(),
            )
        });
    color == DEFAULT_ACCENT || color == *RESTORED
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_default_is_identified_after_storage() {
        let saved = ferrex_player_settings::AccentColorConfig::default()
            .primary_color();
        assert!(is_default(DEFAULT_ACCENT));
        assert!(is_default(stored(saved)));
        assert!(!is_default(Color::from_rgb8(84, 136, 198)));
    }
}
