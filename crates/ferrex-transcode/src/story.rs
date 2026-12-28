//! Short, read-only edits of local films. The caller authorizes every interval
//! and retains ownership of the resulting bytes. There is no original-file
//! fallback, player binding, watch writer or reusable playback ticket here.
//!
//! The ordinary HLS cutter can enter a film at a nearby keyframe. An edit has
//! stronger boundaries: even a player ignoring every seek and stop must only
//! see what was in the plan. Decode privately, trim before conversion, and
//! hand over one complete, independently seekable MP4.

mod captions;
mod dialogue;
pub mod places;
mod render;

#[cfg(test)]
mod tests;

pub use crate::editing::{Error, Source};
use crate::{
    editing::{MAX_SOURCE_MS, Media},
    hardware::Routes,
    inspect::Stamp,
};
use bytes::Bytes;
pub use dialogue::{Dialogue, dialogue, read_dialogue};
use ferrex_model::playback::facts::MediaFacts;
use std::{fmt, path::PathBuf, time::Duration};

/// Number of intervals, including repeat visits to the same source.
pub const MAX_CLIPS: usize = 12;
/// Combined duration of all intervals before frame rounding.
pub const MAX_DURATION_MS: u64 = 90_000;
/// Maximum space a caller must budget for one finished MP4.
pub const MAX_BYTES: usize = 48 << 20;
/// Reject intervals too short to provide several display frames.
pub const MIN_CLIP_MS: u64 = 100;

const DEADLINE: Duration = Duration::from_secs(120);
const FPS: u64 = 30;
const SAMPLE_RATE: u64 = 48_000;

/// One subtitle in source time. Only complete cues inside a clip are used.
#[derive(Clone)]
pub struct Cue {
    /// Inclusive, relative to the start of the source.
    pub start_ms: u64,
    /// Exclusive, relative to the start of the source.
    pub end_ms: u64,
    /// Plain subtitle text without positioning or styling.
    pub text: String,
}

impl fmt::Debug for Cue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cue")
            .field("start_ms", &self.start_ms)
            .field("end_ms", &self.end_ms)
            .finish_non_exhaustive()
    }
}

/// A half-open interval on one particular version of a file. Both endpoints
/// count from the start of the film, independent of its container clock.
#[derive(Clone)]
pub struct Clip {
    input: Source,
    start_ms: u64,
    end_ms: u64,
    cues: Vec<Cue>,
}

impl fmt::Debug for Clip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clip")
            .field("start_ms", &self.start_ms)
            .field("end_ms", &self.end_ms)
            .field("cues", &self.cues.len())
            .finish_non_exhaustive()
    }
}

impl Clip {
    /// Include frames beginning at or after `start_ms` and before `end_ms`.
    pub fn new(
        path: PathBuf,
        stamp: Stamp,
        start_ms: u64,
        end_ms: u64,
    ) -> Self {
        Self {
            input: Source::new(path, stamp),
            start_ms,
            end_ms,
            cues: Vec::new(),
        }
    }

    /// Reuse an inspection of this exact version from the server.
    pub fn with_facts(mut self, facts: MediaFacts) -> Self {
        self.input = self.input.with_facts(facts);
        self
    }

    /// Use this stream from the source file. A missing choice fails closed.
    pub fn with_audio(mut self, index: u32) -> Self {
        self.input = self.input.with_audio(index);
        self
    }

    /// Prefer this audio language on this file, independently of captions.
    /// Use its main track when unavailable. An explicit stream index wins.
    pub fn with_audio_language(mut self, language: impl Into<String>) -> Self {
        self.input = self.input.with_audio_language(language);
        self
    }

    /// Add text from the same source. Any cues crossing a cut are omitted.
    pub fn with_captions(mut self, cues: Vec<Cue>) -> Self {
        self.cues = cues;
        self
    }
}

/// Resolve all positions against one output clock. Rounding the running
/// total, rather than every clip length, costs at most half an output frame.
#[derive(Clone, Copy, Debug)]
struct Window {
    first: u64,
    frames: u64,
}

impl Window {
    fn samples(self) -> u64 {
        self.frames * SAMPLE_RATE / FPS
    }
}

fn frame_boundary(elapsed_ms: u64) -> u64 {
    (elapsed_ms * FPS + 500) / 1000
}

/// The earliest whole millisecond inside a rendered scene, given the
/// total duration of the clips before it. Use for seeks between scenes.
/// Keep source intervals, final duration and edit checkpoints unrounded.
pub fn scene_start_ms(elapsed_ms: u64) -> Option<u64> {
    (elapsed_ms <= MAX_DURATION_MS)
        .then(|| (frame_boundary(elapsed_ms) * 1000).div_ceil(FPS))
}

fn windows(clips: &[Clip]) -> Result<Vec<Window>, Error> {
    if clips.is_empty() || clips.len() > MAX_CLIPS {
        return Err(Error::Invalid);
    }
    let mut elapsed = 0;
    let mut first = 0;
    let mut windows = Vec::with_capacity(clips.len());
    for clip in clips {
        let length = clip.end_ms.saturating_sub(clip.start_ms);
        if length < MIN_CLIP_MS || clip.end_ms > MAX_SOURCE_MS {
            return Err(Error::Invalid);
        }
        elapsed += length;
        if elapsed > MAX_DURATION_MS {
            return Err(Error::Invalid);
        }
        let end = frame_boundary(elapsed);
        windows.push(Window {
            first,
            frames: end - first,
        });
        first = end;
    }
    Ok(windows)
}

struct Part<'a> {
    clip: &'a Clip,
    window: Window,
    media: Media,
}

/// Make one short, indexed H.264/AAC MP4. Dropping this future releases the
/// conversion slot, stops the child and discards work in progress. The caller
/// must recheck access before sending the result, including on range retries.
pub async fn compile(routes: &Routes, clips: &[Clip]) -> Result<Bytes, Error> {
    let windows = windows(clips)?;
    let cues = captions::collect(clips, &windows)?;
    if !routes.limits().convert {
        return Err(Error::Unsupported);
    }
    let slot = routes.begin_story().ok_or(Error::Busy)?;
    let work = async {
        let features = routes.features().await?;
        let mut sources = Vec::with_capacity(clips.len());
        for (clip, window) in clips.iter().zip(windows) {
            let media = clip.input.resolve(routes).await?;
            if clip.end_ms > media.duration_ms {
                return Err(Error::Invalid);
            }
            sources.push(Part {
                clip,
                window,
                media,
            });
        }
        let bytes =
            render::make(routes, &slot, &features, &sources, &cues).await?;
        for clip in clips {
            clip.input.check().await?;
        }
        Ok(bytes)
    };
    tokio::time::timeout(DEADLINE, work)
        .await
        .map_err(|_| Error::Timeout)?
}
