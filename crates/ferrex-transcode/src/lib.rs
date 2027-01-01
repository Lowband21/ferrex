//! What a video file contains, and the server's fallback for devices that
//! cannot play it as it is.
//!
//! Direct play of the original file never passes through this crate. It is
//! used when a device, a screen or a connection cannot take the original, and
//! it then makes the smallest change that works.
//!
//! Library files are only ever opened for reading.

#![allow(missing_docs)]

pub mod alignment;
pub mod answer;
pub mod codec_string;
mod editing;
pub mod engine;
pub mod hardware;
pub mod input;
pub mod inspect;
pub mod keyframes;
pub mod language;
pub mod matroska;
pub mod mp4;
pub mod plan;
mod probe;
mod read_at;
pub mod story;
pub mod subtitles;
pub mod tools;

// Each engine test starts multithreaded FFmpeg processes. Bound their
// combined load and give hardware trials and stills with real playback
// deadlines a turn without competing encodes.
// Stills also share a single picture slot with a 500 ms admission limit.
#[cfg(test)]
static TRANSCODING: tokio::sync::RwLock<()> =
    tokio::sync::RwLock::const_with_max_readers((), 4);
