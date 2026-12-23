//! Converting on the processor.

use super::{Recipe, words};
use crate::plan::{VideoCodec, VideoTarget};
use ferrex_model::playback::facts::{Transfer, VideoTrack};

/// Threads of a common server processor that a conversion keeps busy. Measured
/// on a fast one and doubled: what each part costs grows with its pixels.
pub(super) fn threads(source: &VideoTrack, target: &VideoTarget) -> f64 {
    let megapixels = |width: u32, height: u32, rate: f64| {
        f64::from(width) * f64::from(height) * rate / 1e6
    };
    let rate = source.frames_per_second().unwrap_or(25.0);
    let read = megapixels(source.width, source.height, rate);
    let written = megapixels(target.width, target.height, rate);
    let mut cost = read * 0.008;
    if source.is_hdr() && target.transfer == Transfer::Sdr {
        cost += read * 0.004 + written * 0.078;
    }
    if source.interlaced {
        cost += read * 0.012;
    }
    cost += written
        * match target.codec {
            VideoCodec::H264 => 0.026,
            VideoCodec::Hevc => 0.06,
        };
    cost * 2.0
}

pub(super) fn recipe(source: &VideoTrack, target: &VideoTarget) -> Recipe {
    let mut filters = Vec::new();
    if source.interlaced {
        filters.push("bwdif=mode=send_frame:deint=all".to_owned());
    }
    let (width, height) = (target.width, target.height);
    let tone_map = source.is_hdr() && target.transfer == Transfer::Sdr;
    if tone_map {
        // Smaller first, since the rest works on every pixel in floating
        // point.
        filters.push(format!(
            "zscale=w={width}:h={height}:f=bicubic:t=linear:npl=203,\
             format=gbrpf32le,tonemap=tonemap=mobius:desat=0,\
             zscale=p=bt709:t=bt709:m=bt709:r=limited"
        ));
    } else {
        filters.push(format!("scale=w={width}:h={height}:flags=bicubic"));
    }
    filters.push("setsar=1".into());
    let format = if target.bit_depth > 8 {
        "yuv420p10le"
    } else {
        "yuv420p"
    };
    filters.push(format!("format={format}"));
    let rate = target.bit_rate;
    let mut output = Vec::new();
    match target.codec {
        VideoCodec::H264 => {
            output.extend(words("-c:v libx264 -preset veryfast -crf 19"));
            output.extend(words("-profile:v high"));
        }
        VideoCodec::Hevc => {
            output.extend(words("-c:v libx265 -preset superfast -crf 21"));
            let mut settings = String::from("log-level=error:open-gop=0");
            if target.transfer != Transfer::Sdr {
                settings += ":hdr-opt=1:repeat-headers=0";
            }
            output.extend(["-x265-params".into(), settings]);
            output.extend(words("-tag:v hvc1"));
        }
    }
    output.extend(["-maxrate".into(), rate.to_string()]);
    output.extend(["-bufsize".into(), (rate * 2).to_string()]);
    // Keyframes come where they are asked for, and otherwise rarely. x265
    // would make one that cannot be entered soon after a change of scene.
    output.extend(words("-g 600 -forced-idr 1"));
    Recipe {
        input: Vec::new(),
        filter: filters.join(","),
        output,
    }
}
