//! What picture sizes and bit rates are called on a screen.

/// Heights that sizes are named after.
const COMMON: [u32; 9] = [240, 360, 480, 576, 720, 1080, 1440, 2160, 4320];

/// The lines a picture counts as. A wide one of 1920 × 800 has 1080 all the
/// same: it fills such a screen from side to side.
pub fn lines((width, height): (u32, u32)) -> u32 {
    let (long, short) = (width.max(height), width.min(height));
    let lines = short.max(long * 9 / 16);
    let distance = |common: &u32| lines.abs_diff(*common);
    let nearest = COMMON.into_iter().min_by_key(distance);
    // The largest that cameras and discs call 4K is 4096 wide.
    let is_near = |common: &u32| distance(common) * 15 <= *common;
    nearest.filter(is_near).unwrap_or(lines)
}

/// `1080p`, `4K`.
pub fn size(lines: u32) -> String {
    match lines {
        2160 => "4K".into(),
        4320 => "8K".into(),
        lines => format!("{lines}p"),
    }
}

/// `62`, `1.5`: megabits in this many bits.
pub fn megabits(bits: u64) -> String {
    let tenths = (bits + 50_000) / 100_000;
    if tenths >= 100 || tenths.is_multiple_of(10) {
        format!("{}", (bits + 500_000) / 1_000_000)
    } else {
        format!("{}.{}", tenths / 10, tenths % 10)
    }
}

/// `62 Mb/s`.
pub fn rate(bits_per_second: u64) -> String {
    format!("{} Mb/s", megabits(bits_per_second))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_named_after_the_screen_it_fills() {
        for (picture, name) in [
            ((3840, 2160), "4K"),
            ((3840, 1600), "4K"),
            ((4096, 1716), "4K"),
            ((7680, 4320), "8K"),
            ((1920, 1080), "1080p"),
            ((1916, 1078), "1080p"),
            ((1920, 800), "1080p"),
            ((1440, 1080), "1080p"),
            ((1080, 1920), "1080p"),
            ((1280, 544), "720p"),
            ((720, 576), "576p"),
            ((640, 480), "480p"),
            ((704, 396), "396p"),
        ] {
            assert_eq!(size(lines(picture)), name, "{picture:?}");
        }
    }

    #[test]
    fn a_rate_has_only_the_digits_that_matter() {
        for (bits, name) in [
            (62_400_000, "62 Mb/s"),
            (9_960_000, "10 Mb/s"),
            (4_000_000, "4 Mb/s"),
            (1_540_000, "1.5 Mb/s"),
            (800_000, "0.8 Mb/s"),
        ] {
            assert_eq!(rate(bits), name);
        }
    }
}
