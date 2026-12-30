//! A versioned local file and its clock, shared by editing and alignment.
//! Paths, tool diagnostics and source text stay on the server.

use crate::{
    hardware::Routes,
    inspect::{Effort, InspectError, Stamp, inspect},
    plan::{default_audio, preferred_audio},
    tools::ToolError,
};
use ferrex_model::playback::facts::{AudioTrack, MediaFacts, VideoTrack};
use std::{fmt, path::PathBuf};

pub(crate) const MAX_SOURCE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
pub(crate) const MAX_PIXELS: u32 = 4096 * 2160;
/// Per allocation inside FFmpeg, including parser and decoder buffers.
pub(crate) const MAX_ALLOCATION: usize = 256 << 20;

/// A failed edit, safe to report without disclosing source paths or text.
#[derive(Debug, Clone, Copy, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    /// No intervals, bad timing, too many intervals or excessive duration.
    #[error("the edit has invalid or out-of-bounds intervals")]
    Invalid,
    /// A path no longer names the requested version.
    #[error("a source changed or disappeared")]
    Changed,
    /// An unsupported stream, format or converter configuration.
    #[error("the source or converter cannot make this edit")]
    Unsupported,
    /// The conversion budget is occupied.
    #[error("the converter is busy")]
    Busy,
    /// The job exceeded the time allowed for an edit.
    #[error("the edit took too long")]
    Timeout,
    /// A subtitle track, intermediate or finished edit exceeded its budget.
    #[error("the edit exceeded its size limit")]
    TooLarge,
    /// A conversion or verification step failed.
    #[error("the edit could not be made")]
    Failed,
}

impl From<ToolError> for Error {
    fn from(error: ToolError) -> Self {
        // Never carry a path, command or diagnostic from a private film out
        // through the playback API.
        match error {
            ToolError::TimedOut => Self::Timeout,
            ToolError::TooMuchOutput => Self::TooLarge,
            ToolError::TooOld { .. } | ToolError::Start(_) => Self::Unsupported,
            ToolError::Failed(_) => Self::Failed,
        }
    }
}

/// A local file whose version the caller has already authorized.
#[derive(Clone)]
pub struct Source {
    pub(crate) path: PathBuf,
    pub(crate) stamp: Stamp,
    facts: Option<MediaFacts>,
    audio: Option<u32>,
    language: Option<String>,
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Source").finish_non_exhaustive()
    }
}

pub(crate) struct Media {
    /// First packet on the container clock, in microseconds.
    pub origin: i64,
    pub duration_ms: u64,
    pub video: VideoTrack,
    pub audio: Option<AudioTrack>,
    pub format: &'static str,
}

impl Source {
    /// Use a file only while its size and modification time agree.
    pub fn new(path: PathBuf, stamp: Stamp) -> Self {
        Self {
            path,
            stamp,
            facts: None,
            audio: None,
            language: None,
        }
    }

    /// Reuse an inspection of this exact version from the server.
    pub fn with_facts(mut self, facts: MediaFacts) -> Self {
        self.facts = Some(facts);
        self
    }

    /// Use this stream from the source file. A missing choice fails closed.
    pub fn with_audio(mut self, index: u32) -> Self {
        self.audio = Some(index);
        self
    }

    /// Prefer this language if present. A specific stream always wins.
    pub fn with_audio_language(mut self, language: impl Into<String>) -> Self {
        self.language = Some(language.into());
        self
    }

    pub(crate) async fn check(&self) -> Result<(), Error> {
        match Stamp::of(&self.path).await {
            Ok(stamp) if stamp == self.stamp => Ok(()),
            _ => Err(Error::Changed),
        }
    }

    pub(crate) async fn resolve(
        &self,
        routes: &Routes,
    ) -> Result<Media, Error> {
        self.check().await?;
        let inspected;
        let facts = match &self.facts {
            Some(facts) => facts,
            None => {
                inspected = inspect(routes.tools(), &self.path, Effort::Quick)
                    .await
                    .map_err(|error| match error {
                        InspectError::Changed
                        | InspectError::Unavailable(_) => Error::Changed,
                        InspectError::NotVideo => Error::Unsupported,
                        InspectError::Tool(error) => Error::from(error),
                    })?;
                if inspected.stamp != self.stamp {
                    return Err(Error::Changed);
                }
                &inspected.facts
            }
        };
        let format = match facts.container.as_str() {
            "mp4" => "mov",
            "matroska" | "webm" => "matroska",
            "mpegts" | "m2ts" => "mpegts",
            "mpeg" => "mpeg",
            "avi" => "avi",
            _ => return Err(Error::Unsupported),
        };
        let video = facts.main_video().ok_or(Error::Unsupported)?;
        let audio = match self.audio {
            None => self
                .language
                .as_deref()
                .and_then(|language| preferred_audio(facts, language))
                .or_else(|| default_audio(facts)),
            Some(index) => Some(
                facts
                    .audio
                    .iter()
                    .find(|a| a.index == index)
                    .ok_or(Error::Unsupported)?,
            ),
        };
        let duration = facts.duration.ok_or(Error::Unsupported)?;
        if !duration.is_finite()
            || duration <= 0.0
            || duration > MAX_SOURCE_MS as f64 / 1000.0
            || !facts.start.is_finite()
            || facts.start.abs() > MAX_SOURCE_MS as f64 / 1000.0
            || !(2..=4096).contains(&video.width)
            || !(2..=4096).contains(&video.height)
            || video.width * video.height > MAX_PIXELS
            || audio.is_some_and(|a| {
                !(8000..=384000).contains(&a.sample_rate)
                    || !(1..=32).contains(&a.channels)
            })
        {
            return Err(Error::Unsupported);
        }
        Ok(Media {
            duration_ms: (duration * 1000.0).ceil() as u64,
            origin: (facts.start * 1_000_000.0).round() as i64,
            video: video.clone(),
            audio: audio.cloned(),
            format,
        })
    }
}
