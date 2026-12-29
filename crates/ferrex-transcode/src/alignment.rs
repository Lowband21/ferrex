//! Propose where authored intervals occur in another cut of the same film.
//!
//! This is an aid to an author reviewing *two* available files. A match never
//! authorizes playback, expands watched coverage or changes an edit. Resolve
//! and authorize both files before calling, recheck their revisions on
//! acceptance, and let the author review each proposed pair of boundaries.
//!
//! A logo, a repeated scene, a cut within the interval or too little evidence
//! can leave an interval unbound. No global offset or running-time ratio is
//! used to fill such a gap. Signatures stay in memory only for this request.

#[cfg(target_os = "linux")]
pub mod markers;
#[cfg(target_os = "linux")]
pub mod recurring;
mod scan;
mod signatures;
mod timeline;

#[cfg(test)]
mod tests;

pub use crate::editing::{Error, Source};
use crate::hardware::Routes;
use std::{sync::Arc, time::Duration};
use tokio::sync::OwnedSemaphorePermit;

/// Maximum number of intervals compared in one pass over the two files.
pub const MAX_INTERVALS: usize = 256;
const MAX_FILM_MS: u64 = 4 * 60 * 60 * 1000;
const DEADLINE: Duration = Duration::from_secs(60 * 60);

/// An interval in the original file's presentation time, [start, end).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Evidence for a proposal. All proposals require human review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Distinctive pictures and sound both support this interval.
    Matched,
    /// The pictures agree but the sound does not corroborate them.
    VisualOnly,
    /// There is no continuous correspondence across the requested interval.
    Gap,
    /// There is more than one plausible place, or too little variation.
    Ambiguous,
}

/// One result for one input interval. Both proposed endpoints are present
/// together for Matched and VisualOnly, absent for Gap and Ambiguous.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Projection {
    pub status: Status,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
}

impl Projection {
    const GAP: Self = Self::missing(Status::Gap);
    const AMBIGUOUS: Self = Self::missing(Status::Ambiguous);

    const fn missing(status: Status) -> Self {
        Self {
            status,
            start_ms: None,
            end_ms: None,
        }
    }
}

// Retain the slot alongside the memory, including while a blocking worker
// finishes one interval after its requester has cancelled.
struct Review {
    _slot: OwnedSemaphorePermit,
    timeline: timeline::Timeline,
}

/// Compare two available local cuts, in input order. Each film is limited
/// to four hours and 900,000 pictures, the total requested time to eight
/// hours. Decode at low priority with one comparison per server. Dropping
/// this future stops the current decode. Run as a cancellable authoring job.
pub async fn project(
    routes: &Routes,
    original: &Source,
    alternate: &Source,
    intervals: &[Interval],
) -> Result<Vec<Projection>, Error> {
    if intervals.is_empty() || intervals.len() > MAX_INTERVALS {
        return Err(Error::Invalid);
    }
    let mut requested = 0;
    for interval in intervals {
        if interval.start_ms >= interval.end_ms || interval.end_ms > MAX_FILM_MS
        {
            return Err(Error::Invalid);
        }
        requested += interval.end_ms - interval.start_ms;
        if requested > 2 * MAX_FILM_MS {
            return Err(Error::TooLarge);
        }
    }
    let slot = routes.begin_alignment().ok_or(Error::Busy)?;
    let work = async {
        let a = original.resolve(routes).await?;
        let b = alternate.resolve(routes).await?;
        if a.duration_ms > MAX_FILM_MS || b.duration_ms > MAX_FILM_MS {
            return Err(Error::TooLarge);
        }
        if intervals.iter().any(|i| i.end_ms > a.duration_ms) {
            return Err(Error::Invalid);
        }
        routes.features().await?;
        let tools = routes.tools();
        let before = scan::read(tools, original, &a).await?;
        let after = scan::read(tools, alternate, &b).await?;
        let review = tokio::task::spawn_blocking(move || {
            Arc::new(Review {
                _slot: slot,
                timeline: timeline::Timeline::new(before, after),
            })
        })
        .await
        .map_err(|_| Error::Failed)?;
        let mut proposals = Vec::with_capacity(intervals.len());
        for &interval in intervals {
            let review = Arc::clone(&review);
            let result = tokio::task::spawn_blocking(move || {
                review.timeline.project(interval)
            })
            .await
            .map_err(|_| Error::Failed)?;
            proposals.push(result);
        }
        original.check().await?;
        alternate.check().await?;
        Ok(proposals)
    };
    tokio::time::timeout(DEADLINE, work)
        .await
        .map_err(|_| Error::Timeout)?
}
