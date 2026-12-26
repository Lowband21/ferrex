//! An edit may end in the middle of a subtitle. Even its first millisecond
//! would reveal the whole sentence, so omit crossing cues altogether.

use super::{Clip, Error, FPS, Window};
use std::fmt::Write;

const CUES_PER_CLIP: usize = 256;
const TEXT_BYTES: usize = 4096;
const TRACK_BYTES: usize = 256 << 10;

fn clock(ms: u64) -> String {
    format!(
        "00:{:02}:{:02},{:03}",
        ms / 60_000,
        ms / 1000 % 60,
        ms % 1000
    )
}

pub(super) fn collect(
    clips: &[Clip],
    windows: &[Window],
) -> Result<String, Error> {
    let mut out = String::new();
    let mut count = 0;
    for (clip, window) in clips.iter().zip(windows) {
        if clip.cues.len() > CUES_PER_CLIP {
            return Err(Error::TooLarge);
        }
        let mut cues = clip.cues.iter().collect::<Vec<_>>();
        cues.sort_by_key(|cue| (cue.start_ms, cue.end_ms));
        let offset = (window.first * 1000).div_ceil(FPS);
        let limit = (window.first + window.frames) * 1000 / FPS;
        for cue in cues {
            if cue.start_ms < clip.start_ms
                || cue.end_ms > clip.end_ms
                || cue.end_ms <= cue.start_ms
            {
                continue;
            }
            if cue.text.len() > TEXT_BYTES {
                return Err(Error::TooLarge);
            }
            let from = offset + (cue.start_ms - clip.start_ms);
            // The complete source cue is authorized. If frame rounding
            // shortened the last picture, end its text with that picture.
            let until = (offset + (cue.end_ms - clip.start_ms)).min(limit);
            if until <= from {
                continue;
            }
            // Write a single literal line. In particular, a subtitle cannot
            // introduce a new timestamp or an ASS override.
            let text = cue
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace(['{', '}', '\\'], " ");
            if text.trim().is_empty() || text.chars().any(char::is_control) {
                continue;
            }
            count += 1;
            let _ = writeln!(
                out,
                "{count}\n{} --> {}\n{text}\n",
                clock(from),
                clock(until)
            );
            if out.len() > TRACK_BYTES {
                return Err(Error::TooLarge);
            }
        }
    }
    Ok(out)
}
