//! Short replays assembled from intervals the viewer has played.
//!
//! The caller authorizes every file, resolves the exact cut, intersects played
//! intervals with it, and selects one timed-text track per file. Pass files in
//! story order through the current one, with disjoint spans in time order.
//! The current file may be absent when starting a new episode.
//!
//! All times are half-open source intervals in milliseconds. Dialogue is
//! optional. Explicit search matches Unicode words across punctuation and
//! caption breaks. Chinese, Japanese, Korean, Thai, Lao, Khmer and Burmese
//! scripts also allow character sequences inside a word. Automatic links
//! use English dialogue stop words, repeated words or pairs in other
//! space-delimited languages, and four-character runs in those scripts.
//! Automatic pairs can match a few English inflections. There is no
//! translation or language detection.

use crate::api::types::story::{StoryMiss, StoryThreads};
use ferrex_transcode::story as render;
use std::{collections::BTreeSet, fmt};
use uuid::Uuid;

pub mod edit;
#[cfg(test)]
mod evaluation;
mod navigation;
pub use navigation::{exchange, places};
mod pause;
mod selection;
#[cfg(test)]
mod tests;
mod text;
mod topics;
pub use pause::{Pause, Quote, pause, recent, recommended_thread};
pub use topics::threads;

/// Maximum number of distinct files with playback evidence.
pub const MAX_FILES: usize = 64;
/// Maximum number of played intervals over all files.
pub const MAX_SPANS: usize = 256;
/// Maximum number of timed lines over all intervals.
pub const MAX_CUES: usize = 16_000;
/// Longer individual lines are left out of the evidence.
pub const MAX_CUE_BYTES: usize = 4096;
/// Maximum total UTF-8 dialogue admitted to one planning request.
pub const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
/// Maximum UTF-8 length of an explicit thread query.
pub const MAX_QUERY_BYTES: usize = 512;
/// Maximum number of cuts in each page.
pub const MAX_CLIPS: usize = render::MAX_CLIPS;
/// Maximum total running time of each page.
pub const MAX_REEL_MS: u64 = render::MAX_DURATION_MS;

const MOMENT_MS: u64 = 12_000;

/// One redacted line on the same clock as its enclosing span.
#[derive(Clone, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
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

/// One uninterrupted stretch of confirmed playback of an exact file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub file: Uuid,
    pub start_ms: u64,
    pub end_ms: u64,
    pub cues: Vec<Cue>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode<'a> {
    /// Recall the first and most recent earlier setup for a line just heard.
    Callback,
    /// Review related moments and the last dialogue before the interruption.
    Recap,
    /// Follow a phrase. A blank query uses the current dialogue. An offset
    /// counts assembled clips in the same immutable input, before paging.
    Thread { query: &'a str, offset: usize },
}

impl fmt::Debug for Mode<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Callback => f.write_str("Callback"),
            Self::Recap => f.write_str("Recap"),
            Self::Thread { offset, .. } => f
                .debug_struct("Thread")
                .field("offset", offset)
                .finish_non_exhaustive(),
        }
    }
}

/// A selection confers no access. Check the file revision and playback
/// permission again before opening it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clip {
    pub file: Uuid,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reel {
    pub clips: Vec<Clip>,
    pub next_offset: Option<usize>,
}

/// Returns an empty reel if the input exceeds its bounds, a file is ambiguous,
/// or there is no usable evidence. The result contains no dialogue or query.
pub fn plan(
    spans: &[Span],
    current: Uuid,
    position_ms: u64,
    mode: Mode<'_>,
) -> Reel {
    select(spans, current, position_ms, mode).unwrap_or_default()
}

/// A group never receives a diagnosis of another participant's history.
pub fn select(
    spans: &[Span],
    current: Uuid,
    position_ms: u64,
    mode: Mode<'_>,
) -> Result<Reel, StoryMiss> {
    let seen = played(spans, current, position_ms).ok_or(StoryMiss::NoMatch)?;
    select_played(&seen, current, position_ms, mode)
}

/// Only the person who requested the callback may see these options.
/// Like the menu of recent threads, they require a fresh evidence check.
#[derive(Debug, PartialEq, Eq)]
pub struct Unmatched {
    pub reason: StoryMiss,
    pub suggestions: Option<StoryThreads>,
}

/// Reuse the same clipped input for selection and any fallback. In
/// particular a different subtitle track must not supply the choices.
pub fn personal_preview(
    spans: &[Span],
    current: Uuid,
    position_ms: u64,
    mode: Mode<'_>,
) -> Result<Reel, Unmatched> {
    let seen = played(spans, current, position_ms).ok_or(Unmatched {
        reason: StoryMiss::NoMatch,
        suggestions: None,
    })?;
    if mode == Mode::Recap {
        return page(selection::personal_recap(&seen), 0).ok_or(Unmatched {
            reason: StoryMiss::NoCoverage,
            suggestions: None,
        });
    }
    select_played(&seen, current, position_ms, mode).map_err(|reason| {
        let suggestions =
            if mode == Mode::Callback && reason == StoryMiss::NoMatch {
                topics::alternatives(&seen, current, position_ms)
            } else {
                None
            };
        Unmatched {
            reason,
            suggestions,
        }
    })
}

fn select_played(
    seen: &[Played],
    current: Uuid,
    position_ms: u64,
    mode: Mode<'_>,
) -> Result<Reel, StoryMiss> {
    if seen.is_empty() {
        return Err(StoryMiss::NoCoverage);
    }
    let (clips, offset) = match mode {
        Mode::Callback => (selection::callback(seen, current, position_ms), 0),
        Mode::Recap => (selection::recap(seen), 0),
        Mode::Thread { query, offset } => {
            if query.len() > MAX_QUERY_BYTES {
                return Err(StoryMiss::NoMatch);
            }
            (selection::thread(seen, current, position_ms, query), offset)
        }
    };
    page(clips, offset).ok_or_else(|| {
        if offset != 0 || mode == Mode::Recap {
            return StoryMiss::NoMatch;
        }
        let automatic =
            !matches!(mode,Mode::Thread{query,..} if !query.trim().is_empty());
        miss(seen, current, position_ms, automatic)
    })
}

fn playable(clip: &Clip) -> bool {
    clip.end_ms.saturating_sub(clip.start_ms) >= render::MIN_CLIP_MS
}

fn page(clips: Vec<Clip>, offset: usize) -> Option<Reel> {
    let mut reel = Reel::default();
    let mut left = MAX_REEL_MS;
    for clip in clips.into_iter().filter(playable).skip(offset) {
        let length = clip.end_ms - clip.start_ms;
        if reel.clips.len() == MAX_CLIPS || length > left {
            reel.next_offset = Some(offset + reel.clips.len());
            break;
        }
        left -= length;
        reel.clips.push(clip);
    }
    (!reel.clips.is_empty()).then_some(reel)
}

fn miss(
    seen: &[Played],
    current: Uuid,
    position_ms: u64,
    automatic: bool,
) -> StoryMiss {
    if !seen
        .iter()
        .flat_map(|part| &part.lines)
        .any(|line| !automatic || line.dialogue)
    {
        return StoryMiss::NoDialogue;
    }
    if automatic
        && !seen.last().is_some_and(|part| {
            part.clip.file == current
                && selection::recent(&part.lines, position_ms).next().is_some()
        })
    {
        return StoryMiss::NoRecentLine;
    }
    StoryMiss::NoMatch
}

struct Played {
    clip: Clip,
    lines: Vec<Line>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Line {
    start_ms: u64,
    end_ms: u64,
    text: String,
    capitalized: u64,
    addressed: u64,
    dialogue: bool,
    question: bool,
    ends_sentence: bool,
}

impl Line {
    fn from_cue(cue: &Cue) -> Option<Self> {
        let (normalized, capitalized, addressed) =
            text::dialogue_words(&cue.text);
        (!normalized.is_empty()).then(|| Self {
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            text: normalized,
            capitalized,
            addressed,
            dialogue: text::dialogue(&cue.text),
            question: cue.text.contains(['?', '¿', '？', '؟']),
            // A caption split can interrupt a phrase. A full stop
            // before the break suggests two independent turns.
            ends_sentence: cue
                .text
                .trim_end_matches(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '”' | '»' | '’')
                })
                .ends_with(['.', '!', '?', '。', '！', '？', '؟']),
        })
    }
}

// Never score, expand, count words in, or use the boundaries of a line that
// crosses a gap or the current playhead. A later rewatch may have exposed it.
fn played(
    spans: &[Span],
    current: Uuid,
    position_ms: u64,
) -> Option<Vec<Played>> {
    prepare(spans, current, position_ms, true)
}

fn prepare(
    spans: &[Span],
    current: Uuid,
    position_ms: u64,
    with_lines: bool,
) -> Option<Vec<Played>> {
    if current.is_nil() {
        return None;
    }
    let mut files = BTreeSet::new();
    let mut seen: Vec<Played> = Vec::new();
    let mut cues_left = MAX_CUES;
    let mut bytes_left = MAX_TEXT_BYTES;
    let mut at_current = false;
    for span in spans {
        let file = span.file;
        if at_current && file != current {
            break;
        }
        at_current = file == current;
        let start_ms = span.start_ms;
        let end_ms = if at_current {
            span.end_ms.min(position_ms)
        } else {
            span.end_ms
        };
        if end_ms.saturating_sub(start_ms) < render::MIN_CLIP_MS {
            continue;
        }
        if seen.len() == MAX_SPANS {
            return None;
        }
        if let Some(last) = seen.last().filter(|last| last.clip.file == file) {
            if start_ms < last.clip.end_ms {
                return None;
            }
        } else if file.is_nil()
            || !files.insert(file)
            || files.len() > MAX_FILES
        {
            return None;
        }
        let mut lines = Vec::new();
        for cue in &span.cues {
            if cue.start_ms < start_ms
                || cue.end_ms > end_ms
                || cue.start_ms >= cue.end_ms
                || cue.text.len() > MAX_CUE_BYTES
            {
                continue;
            }
            cues_left = cues_left.checked_sub(1)?;
            bytes_left = bytes_left.checked_sub(cue.text.len())?;
            if with_lines && let Some(line) = Line::from_cue(cue) {
                lines.push(line);
            }
        }
        lines.sort_unstable();
        lines.dedup();
        seen.push(Played {
            clip: Clip {
                file,
                start_ms,
                end_ms,
            },
            lines,
        });
    }
    Some(seen)
}
