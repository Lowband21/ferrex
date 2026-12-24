//! Picture sizes and bit rates.

use super::VideoCodec;
use ferrex_model::playback::{
    device::Screen,
    facts::{Ratio, Transfer, VideoTrack},
    plan::{LEAST_BIT_RATE, Limits, Quality},
};

/// The largest size inside `width`×`height` with the picture's own shape,
/// never larger than the picture. Encoders need even numbers.
pub(crate) fn inside(
    (width, height): (u32, u32),
    (most_width, most_height): (u32, u32),
) -> (u32, u32) {
    // An upright picture is limited the other way round.
    let (most_width, most_height) = if height > width {
        (most_height, most_width)
    } else {
        (most_width, most_height)
    };
    let scale = [
        1.0,
        f64::from(most_width) / f64::from(width.max(1)),
        f64::from(most_height) / f64::from(height.max(1)),
    ]
    .into_iter()
    .fold(1.0, f64::min);
    // The small addition keeps 3840 × ⅓ from becoming 1279.999…
    let even =
        |size: u32| ((f64::from(size) * scale / 2.0 + 1e-6) as u32).max(1) * 2;
    (even(width), even(height))
}

/// The size worth encoding for a screen: more pixels than it has would only
/// cost time. Small screens still get 720 lines, since a phone may be casting
/// or zoomed.
pub(super) fn for_screen(picture: (u32, u32), screen: Screen) -> (u32, u32) {
    let (long, short) = (
        screen.width.max(screen.height),
        screen.width.min(screen.height),
    );
    inside(picture, (long.max(1280), short.max(720)))
}

/// The pictures a second worth encoding. Few screens show more than 60, so a
/// film with more keeps every second one, or every third, and so on.
pub(super) fn frame_rate(film: Ratio) -> Ratio {
    // Some files state a little more than the 60 they mean.
    let share = (film.value() / 61.0).ceil() as u32;
    Ratio(film.0, film.1.saturating_mul(share))
}

/// Bits per second at which an encoded picture is hard to tell from the
/// original.
pub(super) fn full_rate(
    track: &VideoTrack,
    file_rate: Option<u64>,
    codec: VideoCodec,
    (width, height): (u32, u32),
    transfer: Transfer,
) -> u64 {
    let pixels = f64::from(width) * f64::from(height);
    // Encoders spend fewer bits on each pixel of a larger picture, and a
    // doubled frame rate needs about half as much again.
    let frames = track.frame_rate.map(|rate| frame_rate(rate).value());
    let frames = frames.unwrap_or(25.0).max(10.0);
    let hd = 1920.0 * 1080.0;
    let mut rate =
        13_000_000.0 * (pixels / hd).powf(0.75) * (frames / 24.0).powf(0.6);
    if codec == VideoCodec::Hevc {
        rate *= 0.7;
    }
    if transfer != Transfer::Sdr {
        rate *= 1.2;
    }
    // A source this small has no more detail to keep. The older its codec,
    // the fewer bits a modern one needs for the same picture.
    let source = track.bit_rate.or(file_rate).map(|bits| {
        let cost = |efficiency: f64| efficiency * 1.4;
        let relative = match (track.codec.as_str(), codec) {
            ("av1" | "vvc", VideoCodec::H264) => cost(2.2),
            ("av1" | "vvc", VideoCodec::Hevc) => cost(1.4),
            ("hevc" | "vp9", VideoCodec::H264) => cost(1.6),
            ("hevc" | "vp9", VideoCodec::Hevc) | ("h264", VideoCodec::H264) => {
                cost(1.0)
            }
            ("h264", VideoCodec::Hevc) => cost(0.7),
            (_, VideoCodec::H264) => cost(0.8),
            (_, VideoCodec::Hevc) => cost(0.6),
        };
        let shown = track.display_size();
        let smaller =
            pixels / (f64::from(shown.0) * f64::from(shown.1)).max(1.0);
        bits as f64 * relative * smaller.clamp(0.05, 1.0).powf(0.75)
    });
    let most = match codec {
        VideoCodec::H264 => 60_000_000.0,
        // Fits a level that every 4K screen decodes.
        VideoCodec::Hevc => 32_000_000.0,
    };
    rate.min(source.unwrap_or(f64::MAX))
        .clamp(1_000_000.0, most) as u64
}

/// Steps between which a stream moves while a connection is slow. The rates
/// include sound.
const STEPS: [Limits; 8] = {
    const fn step(width: u32, height: u32, bit_rate: u64) -> Limits {
        Limits {
            width,
            height,
            bit_rate,
        }
    }
    [
        step(3840, 2160, 25_000_000),
        step(1920, 1080, 10_000_000),
        step(1920, 1080, 6_000_000),
        step(1280, 720, 4_000_000),
        step(1280, 720, 2_500_000),
        step(854, 480, 1_500_000),
        step(854, 480, 800_000),
        step(640, 360, LEAST_BIT_RATE),
    ]
};

/// What stereo sound gets when picture and sound together are limited.
pub(super) fn stereo(total: Option<u64>) -> u32 {
    match total {
        Some(..1_000_000) => 64_000,
        Some(..3_000_000) => 128_000,
        _ => 256_000,
    }
}

/// What is left for the picture.
pub(super) fn picture(total: u64) -> u64 {
    // More than two channels, once there is room for them.
    let sound = if total < 3_000_000 {
        stereo(Some(total)).into()
    } else {
        384_000
    };
    // Packing takes a little as well.
    (total - sound) / 100 * 97
}

/// The steps below a picture of this size and rate, the best first.
pub(super) fn steps(
    size: (u32, u32),
    bit_rate: Option<u64>,
) -> impl Iterator<Item = Limits> {
    STEPS
        .into_iter()
        .filter(move |step| is_less(*step, size, bit_rate))
}

/// The qualities that are less than a picture of this size and rate.
pub(super) fn choices(size: (u32, u32), bit_rate: Option<u64>) -> Vec<Quality> {
    let less = |quality: &Quality| {
        quality
            .limits()
            .is_some_and(|limits| is_less(limits, size, bit_rate))
    };
    Quality::REDUCED.into_iter().filter(less).collect()
}

/// Whether a quality is worth offering for a picture: it must fit into it and
/// need clearly fewer bits.
fn is_less(limits: Limits, size: (u32, u32), bit_rate: Option<u64>) -> bool {
    let (long, short) = (size.0.max(size.1), size.0.min(size.1));
    (limits.width <= long || limits.height <= short)
        && bit_rate.is_none_or(|rate| limits.bit_rate < rate / 10 * 9)
}
