//! Local evidence for the background marker worker. All inputs must be
//! authorized whole-file handles on the presentation clock. Identity,
//! episode independence, access and publication are the caller's decisions.
//! Dropping a future stops the decoder. At most one bounded batch per
//! pipe can still be running off the async executor.
//!
//! A safe interior includes both guards. It is a proposal for review, never
//! permission to jump, declare the ending final or change a watch record.
mod audition;
mod decode;
mod tail;
mod theme;

#[cfg(test)]
mod tests;

pub use super::Error;
use crate::{editing::MAX_SOURCE_MS, tools::Tools};
use std::{fs::File, ops::Range};

pub use audition::{Audition, audition};
pub use theme::{MAX_FEATURE_BYTES, match_theme, transfer_theme};

/// Bind stream selection to the same checked descriptor for all stages of
/// one job. Opening this once avoids three header probes on a new episode.
pub struct Analyzer<'a> {
    tools: &'a Tools,
    file: &'a File,
    duration_ms: u64,
    input: decode::Input,
    named_credits: Vec<Range<u64>>,
}

impl std::fmt::Debug for Analyzer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Analyzer")
            .field("duration_ms", &self.duration_ms)
            .field("tracks", &self.input.tracks)
            .finish_non_exhaustive()
    }
}

impl<'a> Analyzer<'a> {
    pub async fn new(
        tools: &'a Tools,
        file: &'a File,
        duration_ms: u64,
    ) -> Result<Self, Error> {
        window(duration_ms, Role::Ending, 600_000)?;
        let input = decode::select(tools, file).await?;
        Ok(Self {
            tools,
            file,
            duration_ms,
            input,
            named_credits: Vec::new(),
        })
    }

    /// These chapter ranges can only flag possible interruptions in the
    /// existing tail window. They never extend it or certify a destination.
    pub fn with_named_credits(
        mut self,
        ranges: Vec<Range<u64>>,
    ) -> Result<Self, Error> {
        if ranges.len() > tail::MAX_PROPOSALS
            || ranges
                .iter()
                .any(|r| r.is_empty() || r.end > self.duration_ms)
        {
            return Err(Error::Invalid);
        }
        self.named_credits = ranges;
        Ok(self)
    }

    pub async fn extract(&self, role: Role) -> Result<Vec<u8>, Error> {
        theme::extract(
            self.tools,
            self.file,
            self.duration_ms,
            role,
            &self.input,
        )
        .await
    }

    pub async fn analyze_tail(&self) -> Result<Tail, Error> {
        self.ending(false).await.map(|(tail, _)| tail)
    }

    /// First pass on a new episode. A single seek and decoder supply both
    /// the credit analysis and the optional recurring ending signature.
    pub async fn analyze_ending(
        &self,
    ) -> Result<(Tail, Option<Vec<u8>>), Error> {
        self.ending(true).await
    }

    async fn ending(
        &self,
        signature: bool,
    ) -> Result<(Tail, Option<Vec<u8>>), Error> {
        tail::analyze_tail(
            self.tools,
            self.file,
            self.duration_ms,
            &self.input,
            signature,
            &self.named_credits,
        )
        .await
    }
}

/// A standalone theme extraction. Use an Analyzer when also reading the
/// opposite edge or looking for credit blocks on the same checked file.
pub async fn extract(
    tools: &Tools,
    file: &File,
    duration_ms: u64,
    role: Role,
) -> Result<Vec<u8>, Error> {
    Analyzer::new(tools, file, duration_ms)
        .await?
        .extract(role)
        .await
}

/// Standalone ending analysis for a unique cut, including silent files.
pub async fn analyze_tail(
    tools: &Tools,
    file: &File,
    duration_ms: u64,
) -> Result<Tail, Error> {
    Analyzer::new(tools, file, duration_ms)
        .await?
        .analyze_tail()
        .await
}

/// These numbers are stream indices in this source, including non-AV streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tracks {
    pub video: u32,
    pub audio: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Opening,
    Ending,
}

/// Consensus in target time. Witness indices refer to the supplied peers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub tracks: Tracks,
    pub observed: Range<u64>,
    pub safe: Option<Range<u64>>,
    pub witnesses: [usize; 2],
}

/// A local alignment with one approved exemplar, constrained by its edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub tracks: Tracks,
    pub observed: Range<u64>,
    pub safe: Option<Range<u64>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credit {
    pub observed: Range<u64>,
    pub safe: Option<Range<u64>>,
}

/// Credit blocks and possible returns to the story on the same clock.
/// Unresolved runs after a roll (including stream overhangs) forbid an
/// unattended ending decision. A scene is a review lead, not a destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tail {
    pub tracks: Tracks,
    pub credits: Vec<Credit>,
    pub scenes: Vec<Range<u64>>,
    pub uncertain: Vec<Range<u64>>,
    pub coverage: Range<u64>,
}

fn window(duration: u64, role: Role, limit: u64) -> Result<Range<u64>, Error> {
    if !(1..=MAX_SOURCE_MS).contains(&duration) {
        return Err(Error::Invalid);
    }
    let length = (duration / 3).min(limit);
    if length < 1_000 {
        return Err(Error::Unsupported);
    }
    Ok(match role {
        Role::Opening => 0..length,
        Role::Ending => duration - length..duration,
    })
}

/// Stay inside a single uninterrupted block. Use the first eligible starting
/// picture and the last one at or before the requested landing time. An extra
/// millisecond keeps clock rounding from costing any of the 800 ms margin.
fn interior(
    observed: &Range<u64>,
    times: &[u32],
    uncertainty: u64,
) -> Option<Range<u64>> {
    let guard = 801 + uncertainty;
    let first = observed.start.checked_add(guard)?;
    let target = observed.end.checked_sub(guard)?;
    let start = times.partition_point(|&at| u64::from(at) < first);
    let last = times.partition_point(|&at| u64::from(at) <= target);
    let start = u64::from(*times.get(start)?);
    let end = u64::from(*times.get(last.checked_sub(1)?)?);
    if start + 5_000 > end || start > first + 150 || end + 150 < target {
        return None;
    }
    Some(start..end)
}
