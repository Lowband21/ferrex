//! Shows a small picture on a screen without HDR, in the colors of the film.
//!
//! mpv hands the numbers of a picture over as they are. Its better converter
//! would cut every channel of HDR off at 100 cd/m², and what is brighter would
//! lose its color: a blue sky turns white, and a flame yellow.

use std::sync::LazyLock;

/// What the numbers of a picture stand for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MpvFrameColor {
    /// Ordinary video. The screen shows it as it is.
    Sdr,
    /// The primaries of BT.2020, but no HDR. HLG is made to pass for this.
    Wide,
    /// HDR10: the primaries of BT.2020 with SMPTE ST 2084.
    Hdr10,
    /// Dolby Vision that is HDR10 underneath.
    DolbyVision,
}

/// The light of white paper in HDR video (ITU-R BT.2408), in cd/m². An
/// interface shows its white next to a film as bright as that.
const WHITE: f64 = 203.0;
/// Up to here a copy is as bright as the film, in parts of that white. All that
/// is brighter shares what is left.
const KNEE: f32 = 0.6;
/// Averages lie between the 256 values of a channel.
const PARTS: usize = 4;
/// How finely light is divided before it is encoded for the screen.
const STEPS: usize = 4096;

/// The light behind a signal of 0 to 255, in parts of white.
type Light = LazyLock<Vec<f32>>;

static HDR_LIGHT: Light = LazyLock::new(|| {
    signals()
        .map(|signal| (st2084(signal) / WHITE) as f32)
        .collect()
});

static SCREEN_LIGHT: Light = LazyLock::new(|| {
    signals()
        .map(|signal| {
            let light = if signal <= 0.040_45 {
                signal / 12.92
            } else {
                ((signal + 0.055) / 1.055).powf(2.4)
            };
            light as f32
        })
        .collect()
});

/// The signal of sRGB for light.
static SCREEN: LazyLock<Vec<u8>> = LazyLock::new(|| {
    (0..=STEPS)
        .map(|step| {
            let light = step as f64 / STEPS as f64;
            let signal = if light <= 0.003_130_8 {
                light * 12.92
            } else {
                1.055 * light.powf(1.0 / 2.4) - 0.055
            };
            (signal * 255.0).round() as u8
        })
        .collect()
});

fn signals() -> impl Iterator<Item = f64> {
    let last = 255 * PARTS;
    (0..=last).map(move |step| step as f64 / last as f64)
}

/// SMPTE ST 2084, from a signal of 0 to 1 to cd/m².
fn st2084(signal: f64) -> f64 {
    let power = signal.powf(1.0 / 78.843_75);
    let light =
        (power - 0.835_937_5).max(0.0) / (18.851_562_5 - 18.6875 * power);
    10_000.0 * light.powf(1.0 / 0.159_301_757_812_5)
}

impl MpvFrameColor {
    /// From channels of 0 to 255 to those of sRGB.
    pub(super) fn to_srgb(self, signal: [f32; 3]) -> [u8; 3] {
        match self {
            Self::Sdr => signal.map(|value| (value + 0.5) as u8),
            Self::Wide => encode(to_bt709(decode(&SCREEN_LIGHT, signal))),
            Self::Hdr10 => encode(dim(to_bt709(decode(&HDR_LIGHT, signal)))),
            Self::DolbyVision => Self::Hdr10.to_srgb(from_bt601(signal)),
        }
    }
}

/// mpv does not know the matrix of Dolby Vision here and takes it for that of
/// BT.601. It is the one of BT.2020.
fn from_bt601([red, green, blue]: [f32; 3]) -> [f32; 3] {
    let luma = 0.299 * red + 0.587 * green + 0.114 * blue;
    let (cb, cr) = ((blue - luma) / 1.772, (red - luma) / 1.402);
    [
        luma + 1.4746 * cr,
        luma - 0.164_553 * cb - 0.571_353 * cr,
        luma + 1.8814 * cb,
    ]
    .map(|value| value.clamp(0.0, 255.0))
}

fn decode(light: &Light, signal: [f32; 3]) -> [f32; 3] {
    signal.map(|value| light[(value * PARTS as f32 + 0.5) as usize])
}

/// From the primaries of BT.2020. A color that those of BT.709 cannot mix
/// loses the part that would be negative.
fn to_bt709([red, green, blue]: [f32; 3]) -> [f32; 3] {
    [
        1.660_491 * red - 0.587_641 * green - 0.072_85 * blue,
        -0.124_55 * red + 1.132_9 * green - 0.008_349 * blue,
        -0.018_151 * red - 0.100_579 * green + 1.118_73 * blue,
    ]
    .map(|light| light.max(0.0))
}

/// Dims all channels alike, so that a bright color stays what it is.
fn dim(light: [f32; 3]) -> [f32; 3] {
    let brightest = light.into_iter().fold(0.0, f32::max);
    if brightest <= KNEE {
        return light;
    }
    let over = (brightest - KNEE) / (1.0 - KNEE);
    let dimmed = KNEE + (1.0 - KNEE) * over / (1.0 + over);
    light.map(|light| light * dimmed / brightest)
}

fn encode(light: [f32; 3]) -> [u8; 3] {
    light.map(|light| {
        let step = (light * STEPS as f32 + 0.5) as usize;
        SCREEN[step.min(STEPS)]
    })
}

#[cfg(test)]
mod tests {
    use super::{MpvFrameColor::*, *};

    /// The signal of HDR10 for light in cd/m², in the primaries of BT.709.
    fn hdr10([red, green, blue]: [f64; 3]) -> [f32; 3] {
        [
            0.627_404 * red + 0.329_283 * green + 0.043_313 * blue,
            0.069_097 * red + 0.919_54 * green + 0.011_362 * blue,
            0.016_391 * red + 0.088_013 * green + 0.895_595 * blue,
        ]
        .map(|light| {
            let light = (light / 10_000.0).powf(0.159_301_757_812_5);
            let signal =
                (0.835_937_5 + 18.851_562_5 * light) / (1.0 + 18.6875 * light);
            (signal.powf(78.843_75) * 255.0) as f32
        })
    }

    #[track_caller]
    fn assert_near(shown: [u8; 3], expected: [u8; 3], within: u8) {
        let mut pairs = shown.into_iter().zip(expected);
        assert!(
            pairs.all(|(one, other)| one.abs_diff(other) <= within),
            "{shown:?} is not {expected:?}"
        );
    }

    #[test]
    fn a_copy_is_as_bright_as_the_film_until_little_is_left() {
        let grey = |light: f64| Hdr10.to_srgb(hdr10([light; 3]));
        for (light, expected) in
            [(0.0, 0), (5.0, 43), (20.0, 88), (50.0, 136), (100.0, 186)]
        {
            assert_near(grey(light), [expected; 3], 1);
        }
        // Light that SDR has no room for still makes a difference.
        let bright = [100.0, 203.0, 400.0, 1000.0].map(|light| {
            let shown = grey(light);
            assert_near(shown, [shown[0]; 3], 1);
            shown[0]
        });
        assert!(bright.is_sorted_by(|a, b| a < b), "{bright:?}");
        assert!(bright[1] < 240 && bright[3] < 255, "{bright:?}");
    }

    #[test]
    fn a_bright_color_stays_what_it_is() {
        // Cut off at 100 cd/m² these would be white, yellow and pale yellow.
        for (light, expected) in [
            ([110.0, 170.0, 280.0], [160, 193, 239]),
            ([700.0, 250.0, 40.0], [249, 158, 65]),
            ([400.0, 160.0, 90.0], [244, 162, 126]),
        ] {
            assert_near(Hdr10.to_srgb(hdr10(light)), expected, 3);
        }
    }

    #[test]
    fn dolby_vision_looks_like_the_hdr10_that_it_is() {
        // What mpv makes of the same patches, marked as one and as the other.
        for (as_hdr10, as_dolby_vision) in [
            ([148.0, 148.0, 148.0], [148.0, 148.0, 148.0]),
            ([116.0, 68.0, 44.0], [115.0, 68.0, 46.0]),
            ([101.0, 125.0, 73.0], [102.0, 132.0, 75.0]),
            ([60.0, 39.0, 126.0], [59.0, 31.0, 121.0]),
            ([110.0, 99.0, 91.0], [110.0, 101.0, 92.0]),
        ] {
            let repaired = from_bt601(as_dolby_vision);
            for (value, expected) in repaired.into_iter().zip(as_hdr10) {
                assert!((value - expected).abs() < 2.0, "{repaired:?}");
            }
            assert_eq!(
                DolbyVision.to_srgb(as_dolby_vision),
                Hdr10.to_srgb(repaired)
            );
        }
    }

    #[test]
    fn wide_colors_are_not_washed_out() {
        for grey in [0, 1, 40, 128, 254, 255] {
            assert_near(Wide.to_srgb([f32::from(grey); 3]), [grey; 3], 1);
        }
        // The green of BT.709, as BT.2020 mixes it.
        assert_near(Wide.to_srgb([155.3, 245.8, 83.7]), [0, 255, 0], 12);
    }

    #[test]
    fn every_signal_has_a_color() {
        for color in [Sdr, Wide, Hdr10, DolbyVision] {
            for at in 0..27 {
                let ends = [0.0, 127.9, 255.0];
                color.to_srgb([ends[at / 9], ends[at / 3 % 3], ends[at % 3]]);
            }
            assert_near(color.to_srgb([0.0; 3]), [0; 3], 0);
            assert_near(color.to_srgb([255.0; 3]), [255; 3], 1);
        }
    }
}
