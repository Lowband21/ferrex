//! What the colours of a picture are called.

use super::recolours;
use crate::plan::VideoTarget;
use ferrex_model::playback::facts::{Transfer, VideoTrack};

/// Primaries, transfer and matrix, in FFmpeg's names.
type Names = [&'static str; 3];

const OPTIONS: Names = ["color_primaries", "color_trc", "colorspace"];
const BT709: Names = ["bt709"; 3];
const HDR10: Names = ["bt2020", "smpte2084", "bt2020nc"];
const HLG: Names = ["bt2020", "arib-std-b67", "bt2020nc"];
/// Broadcast in Europe has 576 lines, elsewhere 480.
const PAL: Names = ["bt470bg", "bt709", "bt470bg"];
const NTSC: Names = ["smpte170m", "bt709", "smpte170m"];

/// What players assume when a file does not say.
fn usual(track: &VideoTrack) -> Names {
    match track.transfer {
        Transfer::Pq => HDR10,
        Transfer::Hlg => HLG,
        Transfer::Sdr if track.width > 1024 || track.height > 576 => BT709,
        Transfer::Sdr if matches!(track.height, 288 | 576) => PAL,
        Transfer::Sdr => NTSC,
    }
}

/// Names the colours that a file does not. Filters refuse to convert from
/// unknown ones, or take a guess of their own.
pub(crate) fn complete(source: &VideoTrack) -> String {
    if source.needs_dolby_vision() {
        // Its real colours are described with every picture.
        return String::new();
    }
    let color = &source.color;
    let said = [&color.primaries, &color.transfer, &color.matrix];
    let missing = OPTIONS
        .iter()
        .zip(usual(source))
        .zip(said)
        .filter(|(_, said)| said.is_none())
        .map(|((option, name), _)| format!("{option}={name}"))
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return String::new();
    }
    format!("setparams={},", missing.join(":"))
}

/// Tells the encoder, and through it every screen, what the colours are.
///
/// Without that a screen guesses from the size, which may have changed. What
/// described HDR has to go once a picture is SDR.
pub(super) fn labels(source: &VideoTrack, target: &VideoTarget) -> Vec<String> {
    let mut labels = Vec::new();
    let names = match target.transfer {
        Transfer::Sdr if recolours(source, target) => {
            labels.push("sidedata=mode=delete".to_owned());
            BT709
        }
        _ if recolours(source, target) => HDR10,
        _ => {
            let color = &source.color;
            let said = [&color.primaries, &color.transfer, &color.matrix];
            let mut names = usual(source);
            for ((name, said), known) in names.iter_mut().zip(said).zip(KNOWN) {
                let said =
                    known.iter().find(|one| Some(**one) == said.as_deref());
                *name = said.copied().unwrap_or(*name);
            }
            names
        }
    };
    let names = OPTIONS.iter().zip(names);
    let names = names.map(|(option, name)| format!(":{option}={name}"));
    labels.push(format!("setparams=range=tv{}", names.collect::<String>()));
    labels
}

/// What a file may say that can be passed on.
const KNOWN: [&[&str]; 3] = [
    &[
        "bt709",
        "bt470m",
        "bt470bg",
        "smpte170m",
        "smpte240m",
        "bt2020",
        "smpte432",
    ],
    &[
        "bt709",
        "bt470m",
        "bt470bg",
        "smpte170m",
        "smpte240m",
        "iec61966-2-1",
        "bt2020-10",
        "bt2020-12",
        "smpte2084",
        "arib-std-b67",
    ],
    &[
        "bt709",
        "fcc",
        "bt470bg",
        "smpte170m",
        "smpte240m",
        "bt2020nc",
    ],
];
