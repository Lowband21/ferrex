//! The accent that the user chose.
//!
//! Any thread can read it. It is stored atomically, so that the functions of a
//! theme read it without a lock.

use std::sync::atomic::{AtomicU32, Ordering};

use iced::Color;

// =============================================================================
// Default Accent Color
// =============================================================================

/// Approved F01/N01 focus accent; saved user preferences still override it.
pub const DEFAULT_ACCENT: Color = Color::from_rgb8(133, 198, 200);

// =============================================================================
// Atomic Accent Color Storage
// =============================================================================

/// Packed RGB as u32: 0x00RRGGBB (each channel 0-255)
static ACCENT_RGB: AtomicU32 = AtomicU32::new(pack_color_const(DEFAULT_ACCENT));

/// Pack a Color into u32 at compile time
const fn pack_color_const(color: Color) -> u32 {
    let r = (color.r * 255.0) as u32;
    let g = (color.g * 255.0) as u32;
    let b = (color.b * 255.0) as u32;
    (r << 16) | (g << 8) | b
}

/// Pack a Color into u32 at runtime
fn pack_color(color: Color) -> u32 {
    let r = (color.r * 255.0) as u32;
    let g = (color.g * 255.0) as u32;
    let b = (color.b * 255.0) as u32;
    (r << 16) | (g << 8) | b
}

/// Unpack u32 into Color
fn unpack_color(packed: u32) -> Color {
    let r = ((packed >> 16) & 0xFF) as u8;
    let g = ((packed >> 8) & 0xFF) as u8;
    let b = (packed & 0xFF) as u8;
    Color::from_rgb8(r, g, b)
}

// =============================================================================
// Public API - Accent Color Access
// =============================================================================

/// Focus can sit directly over reflected art. Keep the selected accent
/// whenever it clears the darkest and brightest desktop reading surfaces.
/// Only tint the stroke, never the stored colour or primary action.
pub fn focus_on_slate(accent: Color) -> Color {
    // Slightly brighter than the reflection's luminance ceiling of 0.07.
    let slate = Color::from_rgb8(76, 76, 76);
    let mut stroke = accent;
    for _ in 0..8 {
        if stroke.relative_contrast(slate) >= 3.0 {
            break;
        }
        stroke = Color::from_rgb(
            stroke.r + (1. - stroke.r) * 0.15,
            stroke.g + (1. - stroke.g) * 0.15,
            stroke.b + (1. - stroke.b) * 0.15,
        );
    }
    stroke
}

/// The same hue, at most as light as `luminance` says, so that words can lie
/// on it.
pub fn no_lighter_than(color: Color, luminance: f32) -> Color {
    let [r, g, b, alpha] = color.into_linear();
    let scale = (luminance / color.relative_luminance()).min(1.0);
    Color::from_linear_rgba(scale * r, scale * g, scale * b, alpha)
}

/// Set the global accent color
///
/// This updates the atomic storage that all theme functions read from.
/// Call this when the user changes their accent color preference.
pub fn set_accent(color: Color) {
    ACCENT_RGB.store(pack_color(color), Ordering::Relaxed);
}

/// Get the current accent color
///
/// This is a lock-free atomic read, safe to call from any thread.
pub fn accent() -> Color {
    unpack_color(ACCENT_RGB.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_stays_visible_with_a_custom_dark_accent() {
        assert_eq!(focus_on_slate(DEFAULT_ACCENT), DEFAULT_ACCENT);
        for accent in [
            Color::BLACK,
            Color::from_rgb8(16, 48, 72),
            Color::from_rgb8(150, 12, 20),
        ] {
            let stroke = focus_on_slate(accent);
            for surface in
                [Color::from_rgb8(76, 76, 76), Color::from_rgb8(17, 27, 35)]
            {
                assert!(stroke.relative_contrast(surface) >= 3.);
            }
        }
    }

    #[test]
    fn test_pack_unpack_roundtrip() {
        let color = Color::from_rgb8(0xDD, 0x00, 0xDD);
        let packed = pack_color(color);
        let unpacked = unpack_color(packed);
        assert!((color.r - unpacked.r).abs() < 0.01);
        assert!((color.g - unpacked.g).abs() < 0.01);
        assert!((color.b - unpacked.b).abs() < 0.01);
    }

    #[test]
    fn test_set_and_get_accent() {
        let custom = Color::from_rgb8(0x00, 0x80, 0xFF);
        set_accent(custom);
        let result = accent();
        assert!((result.r - custom.r).abs() < 0.01);
        assert!((result.g - custom.g).abs() < 0.01);
        assert!((result.b - custom.b).abs() < 0.01);

        // Reset for other tests
        set_accent(DEFAULT_ACCENT);
    }
}
