//! Color manipulation utilities for accent color variants and square surfaces.
//!
//! Provides helpers for deriving hover, glow, and other color variants
//! from a base accent color, and for mixing colors as the drawings do.

use iced::Color;

/// Apply alpha to a base color
pub fn with_alpha(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
}

/// Brighten a color by adding to RGB components
///
/// This is a simple additive brightening that works well for accent colors.
pub fn brighten(color: Color, amount: f32) -> Color {
    Color {
        r: (color.r + amount).clamp(0.0, 1.0),
        g: (color.g + amount).clamp(0.0, 1.0),
        b: (color.b + amount).clamp(0.0, 1.0),
        a: color.a,
    }
}

/// Lighten a color by increasing its luminance (HSL-based)
///
/// This provides more perceptually uniform lightening than simple RGB addition.
pub fn lighten(color: Color, amount: f32) -> Color {
    let (h, s, l) = rgb_to_hsl(color.r, color.g, color.b);
    let new_l = (l + amount).clamp(0.0, 1.0);
    let (r, g, b) = hsl_to_rgb(h, s, new_l);
    Color {
        r,
        g,
        b,
        a: color.a,
    }
}

/// Darken a color by decreasing its luminance (HSL-based)
pub fn darken(color: Color, amount: f32) -> Color {
    lighten(color, -amount)
}

/// Mixes `amount` of another color into a base, in sRGB as a browser does.
pub fn mix(base: Color, other: Color, amount: f32) -> Color {
    let amount = amount.clamp(0.0, 1.0);
    let channel = |from: f32, to: f32| from + (to - from) * amount;
    Color {
        r: channel(base.r, other.r),
        g: channel(base.g, other.g),
        b: channel(base.b, other.b),
        a: channel(base.a, other.a),
    }
}

/// The same hue with a share of its light and a share of its strength.
///
/// Darkening in sRGB turns a color gray. This works in OKLab, where equal
/// steps look equal, so a ramp of one hue stays that hue down to its end.
pub fn step(color: Color, light: f32, strength: f32) -> Color {
    let [r, g, b, a] = color.into_linear();
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let lightness =
        light * (0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s);
    let green_red =
        strength * (1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s);
    let blue_yellow =
        strength * (0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s);
    let cube = |green_red_share: f32, blue_yellow_share: f32| {
        (lightness
            + green_red_share * green_red
            + blue_yellow_share * blue_yellow)
            .powi(3)
    };
    let l = cube(0.396_337_78, 0.215_803_76);
    let m = cube(-0.105_561_346, -0.063_854_17);
    let s = cube(-0.089_484_18, -1.291_485_5);
    let inside = |channel: f32| channel.clamp(0.0, 1.0);
    Color::from_linear_rgba(
        inside(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s),
        inside(-1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s),
        inside(-0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s),
        a,
    )
}

/// A see-through color that looks like mixing `amount` of it into `base`.
///
/// The renderer blends in linear light. There a light color with a low alpha
/// comes out far brighter than [`mix`], and a black one far weaker. This finds
/// the alpha that looks the same on `base` and close to it on nearby tones.
pub fn veil(base: Color, color: Color, amount: f32) -> Color {
    let wanted = mix(base, color, amount).into_linear();
    let (from, to) = (base.into_linear(), color.into_linear());
    let (mut along, mut across) = (0.0, 0.0);
    for channel in 0..3 {
        let span = to[channel] - from[channel];
        along += (wanted[channel] - from[channel]) * span;
        across += span * span;
    }
    let alpha = if across > f32::EPSILON {
        (along / across).clamp(0.0, 1.0)
    } else {
        amount
    };
    Color { a: alpha, ..color }
}

/// Convert RGB (0.0-1.0) to HSL (h: 0-360, s: 0-1, l: 0-1)
fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;

    if (max - min).abs() < f32::EPSILON {
        // Achromatic (gray)
        return (0.0, 0.0, l);
    }

    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };

    let h = if (max - r).abs() < f32::EPSILON {
        let mut h = (g - b) / d;
        if g < b {
            h += 6.0;
        }
        h * 60.0
    } else if (max - g).abs() < f32::EPSILON {
        ((b - r) / d + 2.0) * 60.0
    } else {
        ((r - g) / d + 4.0) * 60.0
    };

    (h, s, l)
}

/// Convert HSL (h: 0-360, s: 0-1, l: 0-1) to RGB (0.0-1.0)
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s.abs() < f32::EPSILON {
        // Achromatic (gray)
        return (l, l, l);
    }

    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let h_norm = h / 360.0;

    let r = hue_to_rgb(p, q, h_norm + 1.0 / 3.0);
    let g = hue_to_rgb(p, q, h_norm);
    let b = hue_to_rgb(p, q, h_norm - 1.0 / 3.0);

    (r, g, b)
}

fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }

    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 1.0 / 2.0 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_with_alpha() {
        let color = Color::from_rgb(1.0, 0.5, 0.0);
        let result = with_alpha(color, 0.5);
        assert!((result.a - 0.5).abs() < f32::EPSILON);
        assert!((result.r - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn test_brighten() {
        let color = Color::from_rgb(0.5, 0.5, 0.5);
        let result = brighten(color, 0.2);
        assert!((result.r - 0.7).abs() < 0.01);
    }

    #[test]
    fn a_veil_blended_in_linear_light_looks_like_the_mix() {
        let panel = Color::from_rgb8(17, 28, 37);
        for (color, amount) in [
            (Color::from_rgb8(133, 198, 200), 0.16),
            (Color::BLACK, 0.45),
        ] {
            let veil = veil(panel, color, amount);
            let (over, under) = (veil.into_linear(), panel.into_linear());
            let blend = |i: usize| over[i] * veil.a + under[i] * (1. - veil.a);
            let seen =
                Color::from_linear_rgba(blend(0), blend(1), blend(2), 1.0);
            let wanted = mix(panel, color, amount);
            for (seen, wanted) in
                [(seen.r, wanted.r), (seen.g, wanted.g), (seen.b, wanted.b)]
            {
                assert!((seen - wanted).abs() < 0.03, "{seen} for {wanted}");
            }
        }
    }

    #[test]
    fn a_step_down_a_ramp_keeps_the_hue() {
        let teal = Color::from_rgb8(133, 198, 200);
        let colors = [
            teal,
            Color::from_rgb8(150, 12, 20),
            Color::from_rgb8(255, 176, 0),
            Color::WHITE,
            Color::BLACK,
        ];
        for color in colors {
            let same = step(color, 1.0, 1.0);
            for (is, was) in
                [(same.r, color.r), (same.g, color.g), (same.b, color.b)]
            {
                assert!((is - was).abs() < 0.005, "{same} for {color}");
            }
        }
        // Mixed with a dark surface in sRGB it would be nearly gray here.
        let deep = step(teal, 0.6, 0.85);
        assert!(deep.g - deep.r > 0.15 && (deep.g - deep.b).abs() < 0.05);
    }

    #[test]
    fn test_brighten_clamped() {
        let color = Color::from_rgb(0.9, 0.9, 0.9);
        let result = brighten(color, 0.5);
        assert!((result.r - 1.0).abs() < f32::EPSILON);
    }
}
