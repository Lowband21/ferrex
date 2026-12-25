//! Colors that are made from others: see-through, mixed as the drawings mix
//! them, or a step down a ramp of the same hue.

use iced::Color;

/// Apply alpha to a base color
pub fn with_alpha(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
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
}
