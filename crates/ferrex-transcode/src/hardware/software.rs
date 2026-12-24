//! Converting on the processor.

use super::{Pixels, Recipe, burn, colours, curve, recolours, words};
use crate::{
    plan::{VideoCodec, VideoTarget},
    tools::Features,
};
use ferrex_model::playback::facts::{Chroma, Transfer, VideoTrack};

pub(super) fn makes(
    features: &Features,
    source: &VideoTrack,
    target: &VideoTarget,
) -> bool {
    let encoder = match target.codec {
        VideoCodec::H264 => "libx264",
        VideoCodec::Hevc => "libx265",
    };
    let easy = !recolours(source, target) || source.transfer == Transfer::Hlg;
    let colours = if easy || features.has("tonemapx") {
        true
    } else {
        // Common builds of FFmpeg cannot read Dolby Vision's own colours.
        !source.needs_dolby_vision()
            && features.has("zscale")
            && features.has("tonemap")
    };
    features.has(encoder) && colours
}

/// Threads of a slow server processor that a conversion keeps busy. What each
/// part costs grows with its pixels, and was measured with films on faster
/// ones.
pub(super) fn threads(features: &Features, work: Pixels) -> f64 {
    // Grain and movement are most of the work of a codec.
    let plain = if work.plain { 0.22 } else { 1.0 };
    let codec = match work.codec {
        VideoCodec::H264 => 0.052,
        VideoCodec::Hevc => 0.09,
    };
    threads_to_read(work)
        + threads_to_filter(features, work)
        + work.written * codec * plain
}

/// Those of them that read the film.
pub(super) fn threads_to_read(work: Pixels) -> f64 {
    let plain = if work.plain { 0.6 } else { 1.0 };
    let codec = if work.av1 { 0.032 } else { 0.016 };
    work.read * codec * plain
}

/// Those that change its size and colours and what else is wanted.
pub(super) fn threads_to_filter(features: &Features, work: Pixels) -> f64 {
    let mut cost = 0.0;
    if work.recolours {
        let filter = if features.has("tonemapx") { 0.02 } else { 0.16 };
        cost += work.written * filter;
    }
    if work.interlaced {
        cost += work.read * 0.024;
    }
    if work.drawn {
        cost += work.written * 0.01;
    }
    cost
}

pub(super) fn recipe(
    features: &Features,
    source: &VideoTrack,
    target: &VideoTarget,
) -> Recipe {
    let mut steps = vec![filters(features, source, target)];
    steps.extend(burn::room(source, target));
    steps.push("setsar=1".into());
    steps.extend(colours::labels(source, target));
    let level = target.level();
    let mut output = Vec::new();
    match target.codec {
        VideoCodec::H264 => {
            output.extend(words("-c:v libx264 -preset veryfast -crf 19"));
            output.extend(words("-profile:v high"));
            output.extend(["-level".into(), level.to_string()]);
        }
        VideoCodec::Hevc => {
            output.extend(words("-c:v libx265 -preset superfast -crf 21"));
            // It counts a level in tenths, and FFmpeg in thirtieths.
            let mut settings = format!(
                "log-level=error:open-gop=0:level-idc={}:high-tier=0",
                level / 3
            );
            if target.transfer != Transfer::Sdr {
                settings += ":hdr-opt=1:repeat-headers=0";
            }
            output.extend(["-x265-params".into(), settings]);
            output.extend(words("-tag:v hvc1"));
        }
    }
    // These encoders aim at a quality and not at a rate. A demanding film stays
    // at the most they may use all the time.
    let most = if target.steady {
        target.bit_rate
    } else {
        target.peak_rate()
    };
    output.extend(["-maxrate".into(), most.to_string()]);
    output.extend(["-bufsize".into(), target.buffer().to_string()]);
    // Keyframes come where they are asked for, and otherwise rarely. x265
    // would make one that cannot be entered soon after a change of scene.
    output.extend(words("-g 600 -forced-idr 1"));
    Recipe {
        input: Vec::new(),
        filter: steps.join(","),
        last: None,
        output,
    }
}

/// The size and colours of the target, in the server's memory.
pub(super) fn filters(
    features: &Features,
    source: &VideoTrack,
    target: &VideoTarget,
) -> String {
    let mut steps = Vec::new();
    if source.interlaced {
        steps.push("bwdif=mode=send_frame:deint=all".to_owned());
    }
    let (width, height) = burn::film_size(source, target);
    // Smaller first, since what follows works on every pixel.
    let mut scale =
        format!("scale=w={width}:h={height}:flags=bicubic:out_range=tv");
    if has_no_matrix(source) {
        scale += ":out_color_matrix=bt709";
    }
    steps.push(scale);
    if recolours(source, target) {
        steps.push(recolour(features, source, target));
    }
    steps.push(format!("format={}", planar(target.bit_depth)));
    steps.join(",")
}

/// Changes the colours of a picture that has its final size already.
pub(super) fn recolour(
    features: &Features,
    source: &VideoTrack,
    target: &VideoTarget,
) -> String {
    let last = planar(target.bit_depth);
    if source.transfer == Transfer::Hlg {
        // Made to look right on an SDR screen, once the colours of a wider
        // range are brought into its own. Tone mapping it leaves it dark.
        return format!(
            "format=yuv420p10le,setparams=color_trc=bt2020-10,\
             colorspace=all=bt709:range=tv:format={last}"
        );
    }
    if !features.has("tonemapx") {
        return format!(
            "zscale=t=linear:npl=203,format=gbrpf32le,\
             tonemap=tonemap=mobius:desat=0,\
             zscale=p=bt709:t=bt709:m=bt709:r=limited,format={last}"
        );
    }
    // It maps to ever darker greys what is brighter than the 1000 cd/m² its
    // curve is made for, where the filters of graphics devices stay at white.
    let limit = if source.needs_dolby_vision() {
        ""
    } else {
        "limiter=max=723:planes=1,"
    };
    let curve = curve(target);
    format!("format=yuv420p10le,{limit}tonemapx={curve}:format={last}")
}

pub(super) fn planar(bit_depth: u8) -> &'static str {
    if bit_depth > 8 {
        "yuv420p10le"
    } else {
        "yuv420p"
    }
}

pub(super) fn is_full_range(source: &VideoTrack) -> bool {
    source.color.range.as_deref() == Some("pc")
        || source.pixel_format.starts_with("yuvj")
}

/// RGB and the like, which has to be given a matrix.
fn has_no_matrix(source: &VideoTrack) -> bool {
    source.chroma == Chroma::Other
        || matches!(source.color.matrix.as_deref(), Some("gbr" | "rgb"))
}
