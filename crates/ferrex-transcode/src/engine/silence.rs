//! Silence for where a soundtrack has nothing.

use super::{
    command::{SOUND_RATE, Work},
    fragments::{Part, Reader, Sample},
};
use crate::tools::Tools;

/// A block of silence in the codec that `work` sends its sound in. `None` for
/// pictures, and for codecs of players that do without.
pub(super) async fn silence(tools: &Tools, work: &Work) -> Option<Sample> {
    // Blocks of HE-AAC last twice as long as the plain AAC inside them.
    let (codec, channels, bit_rate, rate, parts) = match work {
        Work::CopySound { track } => {
            let codec = track.codec.as_str();
            let profile = track.profile.as_deref().unwrap_or("LC");
            let (channels, parts) = match (codec, profile) {
                ("aac", "LC") => (track.channels, 1),
                ("aac", "HE-AAC") => (track.channels, 2),
                ("aac", "HE-AACv2") => (1, 2),
                ("ac3" | "eac3", _) => (track.channels.min(6), 1),
                _ => return None,
            };
            (codec, channels, track.bit_rate, track.sample_rate, parts)
        }
        Work::EncodeSound { target, .. } => {
            let codec = target.codec.name();
            let bit_rate = Some(u64::from(target.bit_rate));
            (codec, target.channels, bit_rate, SOUND_RATE, 1)
        }
        _ => return None,
    };
    let layouts = ["mono", "stereo", "3.0", "4.0", "5.0", "5.1"];
    let layout = layouts.get(usize::from(channels).checked_sub(1)?)?;
    let source = format!("anullsrc=r={}:cl={layout}", rate / parts);
    let mut command = tools.ffmpeg();
    command.args(["-v", "error", "-f", "lavfi", "-t", "1", "-i", &source]);
    command.args(["-c:a", codec]);
    // Some decoders of Dolby Digital expect blocks of one size.
    if codec != "aac"
        && let Some(bit_rate) = bit_rate
    {
        command.args(["-b:a", &bit_rate.to_string()]);
    }
    command.args(["-f", "mp4", "-movflags"]);
    command.args(["+empty_moov+delay_moov+default_base_moof", "pipe:1"]);
    let output = command.output().await.ok()?;
    let mut reader = Reader::new(&output.stdout[..]);
    let mut blocks = Vec::new();
    while let Some(part) = reader.next().await.ok()? {
        if let Part::Samples(samples) = part {
            blocks.extend(samples);
        }
    }
    if blocks.is_empty() {
        tracing::warn!(codec, "FFmpeg could not make silence");
        return None;
    }
    // The first and the last may be cut short.
    let mut block = blocks.swap_remove(blocks.len() / 2);
    block.duration *= parts;
    Some(block)
}
