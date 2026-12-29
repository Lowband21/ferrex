//! Colors that are made from others: see-through, or mixed as the drawings mix
//! them.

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
}
