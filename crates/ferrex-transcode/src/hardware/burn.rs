//! Drawing subtitles into a picture. The processor does that on every route.

use super::colours;
use crate::plan::{VideoTarget, inside};
use ferrex_model::playback::facts::{Transfer, VideoTrack};

/// The size of the film in `target`, which may have room around it.
pub(super) fn film_size(
    source: &VideoTrack,
    target: &VideoTarget,
) -> (u32, u32) {
    match target.burn {
        Some(_) => inside(source.display_size(), target.size()),
        None => target.size(),
    }
}

/// Puts a film of that size in the middle of its room, on black.
pub(super) fn room(
    source: &VideoTrack,
    target: &VideoTarget,
) -> Option<String> {
    let (width, height) = target.size();
    let missing = film_size(source, target) != target.size();
    missing.then(|| format!("pad={width}:{height}:-1:-1"))
}

/// A graph that draws the stream `words` over the stream `film`, once
/// `filter` has given that its size and colours. The words become `gain`
/// times as bright, and `last` gives the encoder what it takes.
pub(crate) fn graph(
    (film, filter): (&str, &str),
    (words, gain): (&str, f64),
    (source, target): (&VideoTrack, &VideoTarget),
    last: Option<&str>,
) -> String {
    let deep = target.bit_depth > 8;
    let (width, height) = target.size();
    let matrix = if target.transfer == Transfer::Sdr {
        "bt709"
    } else {
        "bt2020"
    };
    let mut steps = Vec::new();
    if (gain - 1.0).abs() > 0.02 {
        let gain = gain.min(2.0);
        steps.push(format!(
            "colorchannelmixer=rr={gain:.3}:gg={gain:.3}:bb={gain:.3}"
        ));
    }
    steps.push(format!(
        "scale={width}:{height}:flags=bilinear:\
         out_range=tv:out_color_matrix={matrix}"
    ));
    steps.push(if deep {
        "format=yuva420p10le".into()
    } else {
        "format=yuva420p".into()
    });
    // The same names as the film's, or FFmpeg would convert one of the two.
    steps.extend(colours::labels(source, target).pop());
    let steps = steps.join(",");
    let format = if deep { "yuv420p10" } else { "yuv420" };
    let last = last.map(|last| format!(",{last}")).unwrap_or_default();
    format!(
        "[{film}]{filter}[film];[{words}]{steps}[words];\
         [film][words]overlay=eof_action=pass:repeatlast=0:format={format}\
         {last}[picture]"
    )
}
