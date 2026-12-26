//! Personal pause hints. No media access, indexing or rendering is involved.
use super::{
    Clip, Line, MAX_CUE_BYTES, MOMENT_MS, Played, Reel, Span, StoryMiss,
    StoryThreads, Uuid, fmt, miss, page, played, prepare, selection, topics,
};

const MIN_RECENT_MS: u64 = 1_000;
const REPORT_LAG_MS: u64 = 1_500;
const MAX_CHARS: usize = 120;
const MAX_BYTES: usize = 384;

/// One or more adjacent, complete cues from a confirmed interval. Keep
/// the original spelling and punctuation out of diagnostics.
#[derive(Clone, PartialEq, Eq)]
pub struct Quote {
    pub file: Uuid,
    pub start_ms: u64,
    pub text: String,
}

impl fmt::Debug for Quote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Quote").finish_non_exhaustive()
    }
}

/// An absent miss reason means a manual request has a candidate. A
/// subsequent request must resolve and check its own evidence again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pause {
    pub line: Option<Quote>,
    pub earlier: Option<Quote>,
    pub callback: Option<StoryMiss>,
    pub recap: Option<StoryMiss>,
    pub thread: Option<StoryMiss>,
    pub can_search: bool,
    pub suggestions: Option<StoryThreads>,
    pub threads: StoryThreads,
    pub recent_ms: u64,
}

impl Pause {
    fn unavailable(reason: StoryMiss) -> Self {
        Self {
            line: None,
            earlier: None,
            callback: Some(reason),
            recap: Some(reason),
            thread: Some(reason),
            can_search: false,
            suggestions: None,
            threads: StoryThreads { phrases: vec![] },
            recent_ms: 0,
        }
    }
}

/// Read a single bounded snapshot of the caller's eligible, redacted spans.
pub fn pause(spans: &[Span], current: Uuid, position_ms: u64) -> Pause {
    let Some(seen) = played(spans, current, position_ms) else {
        return Pause::unavailable(StoryMiss::NoMatch);
    };
    let Some(last) = seen.last() else {
        return Pause::unavailable(StoryMiss::NoCoverage);
    };
    let recent_ms = tail(spans, &seen, current, position_ms)
        .map_or(0, |clip| clip.end_ms - clip.start_ms);
    let line = if last.clip.file == current {
        selection::recent(&last.lines, position_ms).next().and_then(
            |(_, line)| quote(spans, last, std::slice::from_ref(line)),
        )
    } else {
        None
    };
    let (matches, can_follow) =
        selection::on_pause(&seen, current, position_ms);
    let callback = page(matches.clips, 0);
    let earlier = matches.source.and_then(|(part, lines)| {
        callback.as_ref()?.clips.iter().find(|clip| {
            part.clip.file == clip.file
                && lines.iter().all(|line| {
                    line.start_ms >= clip.start_ms && line.end_ms <= clip.end_ms
                })
        })?;
        quote(spans, part, lines)
    });
    let reason = || miss(&seen, current, position_ms, true);
    let callback = callback.is_none().then(reason);
    let thread = (!can_follow).then(|| callback.unwrap_or_else(reason));
    let suggestions = if callback == Some(StoryMiss::NoMatch) {
        topics::alternatives(&seen, current, position_ms)
    } else {
        None
    };
    Pause {
        line,
        earlier,
        callback,
        recap: (!selection::can_recap(&seen)).then_some(StoryMiss::NoCoverage),
        thread,
        can_search: seen.iter().any(|part| !part.lines.is_empty()),
        suggestions,
        threads: StoryThreads {
            phrases: topics::browse(&seen),
        },
        recent_ms,
    }
}

/// Explicit replay needs only coverage. Avoid normalizing or retaining
/// dialogue and still apply the same rejection rules as the pause hint.
pub fn recent(
    spans: &[Span],
    current: Uuid,
    position_ms: u64,
) -> Result<Reel, StoryMiss> {
    let seen = prepare(spans, current, position_ms, false)
        .ok_or(StoryMiss::NoMatch)?;
    let clip = tail(spans, &seen, current, position_ms)
        .ok_or(StoryMiss::NoCoverage)?;
    Ok(Reel {
        clips: vec![clip],
        next_offset: None,
    })
}

// A playback report can trail the playhead slightly. Stop at the report,
// even for a single missing millisecond. Never extend through a seek.
fn tail(
    raw: &[Span],
    seen: &[Played],
    current: Uuid,
    position_ms: u64,
) -> Option<Clip> {
    let mut spans = seen.iter().rev();
    let mut clip = spans.next()?.clip;
    if clip.file != current || position_ms - clip.end_ms > REPORT_LAG_MS {
        return None;
    }
    // A new interval after a seek can still be shorter than the renderer
    // minimum and therefore absent from 'seen'. It rules out report lag.
    if position_ms > clip.end_ms
        && raw
            .iter()
            .skip_while(|s| s.file != current)
            .take_while(|s| s.file == current)
            .any(|s| {
                s.start_ms > clip.end_ms
                    && s.start_ms < position_ms.min(s.end_ms)
            })
    {
        return None;
    }
    let earliest = clip.end_ms.saturating_sub(MOMENT_MS);
    for previous in spans {
        if clip.start_ms <= earliest
            || previous.clip.file != current
            || previous.clip.end_ms != clip.start_ms
        {
            break;
        }
        clip.start_ms = previous.clip.start_ms;
    }
    clip.start_ms = clip.start_ms.max(earliest);
    (clip.end_ms - clip.start_ms >= MIN_RECENT_MS).then_some(clip)
}

// Only recover the source spelling for the selected lines. Never keep
// another copy of every caption. Time alone is ambiguous for simultaneous
// dialogue, captions for sounds and duplicate cues on the same track.
fn quote(spans: &[Span], part: &Played, lines: &[Line]) -> Option<Quote> {
    let clip = part.clip;
    let span = spans.iter().find(|span| {
        span.file == clip.file
            && span.start_ms == clip.start_ms
            && span.end_ms >= clip.end_ms
    })?;
    let mut text = String::new();
    for line in lines {
        let cue = span
            .cues
            .iter()
            .filter(|cue| {
                cue.start_ms == line.start_ms
                    && cue.end_ms == line.end_ms
                    && cue.text.len() <= MAX_CUE_BYTES
                    && Line::from_cue(cue).as_ref() == Some(line)
            })
            .min_by(|left, right| left.text.cmp(&right.text))?;
        for word in cue.text.split(separator).filter(|word| !word.is_empty()) {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
        }
    }
    if text.len() > MAX_BYTES || text.chars().nth(MAX_CHARS).is_some() {
        let end = text
            .char_indices()
            .nth(MAX_CHARS - 1)
            .map_or(text.len(), |(i, _)| i)
            .min(text.floor_char_boundary(MAX_BYTES - '…'.len_utf8()));
        text.truncate(end);
        text.truncate(text.trim_end().len());
        text.push('…');
    }
    Some(Quote {
        file: clip.file,
        start_ms: lines.first()?.start_ms,
        text,
    })
}

fn separator(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{206f}' | '\u{feff}'
        )
}
