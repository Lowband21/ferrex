use super::{Cue, Error, MAX_SOURCE_MS, MediaFacts, Source, Stamp};
use crate::{
    language,
    subtitles::{self, Inside},
};
use ferrex_model::playback::facts::SubtitleForm;
use ferrex_presentation::track_selection::{
    AudioTrackRole, MAX_SELECTION_TRACKS, normalize_language_tag,
    resolve_audio_track_role,
};
use std::{
    cmp::Reverse,
    fs::{self, File},
    io,
    ops::Range,
};

/// Why an authorized request could or could not use embedded text. No
/// language, title, track number or other metadata leaves the reader.
#[derive(Debug)]
pub enum Dialogue {
    /// The file has no embedded subtitle stream.
    NoTrack,
    /// The private reader cannot decode any of the embedded tracks.
    Unsupported,
    /// Only commentary or languages excluded by policy are readable.
    Restricted,
    /// One eligible track, possibly without any complete lines in the spans.
    Lines(Vec<Cue>),
}

fn tag(value: &str) -> Option<String> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("und")
        || value.eq_ignore_ascii_case("unknown")
    {
        return Some("und".to_owned());
    }
    if value.len() > 63 {
        return None;
    }
    normalize_language_tag(&language::tag(value)?)
}

// A signs-only track is often marked default (and not marked forced).
// Use this after language preference, never to discard a track.
fn partial(title: Option<&str>) -> bool {
    let Some(title) = title.filter(|s| s.len() <= 4096) else {
        return false;
    };
    let title = title.to_ascii_lowercase();
    let mut words = title.split(|c: char| !c.is_alphanumeric());
    !words
        .clone()
        .any(|w| matches!(w, "full" | "dialogue" | "dialog" | "sdh"))
        && words.any(|w| matches!(w, "forced" | "signs" | "songs" | "lyrics"))
}

fn select(
    facts: &MediaFacts,
    language: Option<&str>,
    allowed: &[String],
    require_language: bool,
) -> Result<Vec<u32>, Dialogue> {
    if facts.subtitles.is_empty() {
        return Err(Dialogue::NoTrack);
    }
    let preferred = language.and_then(tag);
    let permitted = allowed.iter().filter_map(|v| tag(v)).collect::<Vec<_>>();
    let mut missing = Dialogue::Unsupported;
    let mut choices = facts
        .subtitles
        .iter()
        .take(MAX_SELECTION_TRACKS)
        .filter_map(|track| {
            let label = &track.label;
            if track.form != SubtitleForm::Text
                || !subtitles::readable(&facts.container, &track.codec)
            {
                return None;
            }
            missing = Dialogue::Restricted;
            if label.commentary
                || resolve_audio_track_role(
                    AudioTrackRole::Unknown,
                    label.title.as_deref(),
                ) == AudioTrackRole::Commentary
            {
                return None;
            }
            let actual = tag(label.language.as_deref().unwrap_or("und"));
            if !allowed.is_empty()
                && !actual.as_ref().is_some_and(|v| permitted.contains(v))
            {
                return None;
            }
            let score = match (preferred.as_deref(), actual.as_deref()) {
                (Some(want), Some(have)) if want == have => 2,
                (Some(want), Some(have))
                    if language::short(want) == language::short(have) =>
                {
                    1
                }
                _ => 0,
            };
            if require_language && language.is_some() && score == 0 {
                return None;
            }
            let rank = (
                !label.forced,
                score,
                !partial(label.title.as_deref()),
                label.default,
                Reverse(track.index),
            );
            Some((rank, actual, track.index))
        })
        .collect::<Vec<_>>();
    choices.sort_unstable_by_key(|(rank, _, _)| Reverse(*rank));
    // Establish the viewer's language using the ordinary default and forced
    // flags first. A signs-only default must not promote a different language
    // just because its full track appears earlier in the file.
    let Some((_, first, _)) = choices.iter().max_by_key(
        |((full, score, _, default, index), _, _)| {
            (*full, *score, *default, *index)
        },
    ) else {
        return Err(missing);
    };
    // Try one alternative if the preferred track has no complete line.
    // A quiet moment must not switch the viewer to a different language.
    let base = first.as_deref().and_then(language::short);
    Ok(choices
        .iter()
        .filter(|(_, tag, _)| tag.as_deref().and_then(language::short) == base)
        .map(|(_, _, index)| *index)
        .take(2)
        .collect())
}

fn check(
    source: &Source,
    metadata: io::Result<fs::Metadata>,
) -> Result<(), Error> {
    let actual = metadata
        .ok()
        .and_then(|metadata| Stamp::from_metadata(&metadata).ok());
    (actual == Some(source.stamp))
        .then_some(())
        .ok_or(Error::Changed)
}

/// Read one embedded text track for an already authorized set of played
/// intervals. Run this synchronous operation on a blocking worker. No
/// sidecars, player, persistent transcript or external process are involved.
///
/// The language allow-list is binding (empty means unrestricted, `und` is
/// untagged). Prefer full dialogue in the requested language, falling back
/// to a default track. Try one same-language alternative when the first
/// track has no complete lines. No eligible track, or no complete lines,
/// yields an empty list. Every cue belongs to one span in its entirety.
///
/// Up to 512 spans, 16,000 cues and 4 MiB of dialogue per call. The caller
/// must check access and the source revision again before using the result.
/// On a long file with only a picture index, the scan can retain the most
/// recent complete cues when older blocks exceed the disk budget.
pub fn dialogue(
    source: &Source,
    facts: &MediaFacts,
    spans: &[Range<u64>],
    language: Option<&str>,
    allowed: &[String],
) -> Result<Vec<Cue>, Error> {
    match read_dialogue(source, facts, spans, language, allowed, false, || {
        false
    })? {
        Dialogue::Lines(cues) => Ok(cues),
        _ => Ok(Vec::new()),
    }
}

/// As [`dialogue()`], with a reason for missing text and cooperative
/// cancellation between disk reads. A cancelled request returns
/// [`Error::Timeout`] and never a partial result. For a one-shot
/// captioned exchange, require the requested language when present.
pub fn read_dialogue(
    source: &Source,
    facts: &MediaFacts,
    spans: &[Range<u64>],
    language: Option<&str>,
    allowed: &[String],
    require_language: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Dialogue, Error> {
    if spans.len() > 512 || allowed.len() > MAX_SELECTION_TRACKS {
        return Err(Error::TooLarge);
    }
    if spans
        .iter()
        .any(|s| s.start >= s.end || s.end > MAX_SOURCE_MS)
    {
        return Err(Error::Invalid);
    }
    if spans.is_empty() {
        return Ok(Dialogue::Lines(Vec::new()));
    }
    let tracks = match select(facts, language, allowed, require_language) {
        Ok(tracks) => tracks,
        Err(missing) => return Ok(missing),
    };
    if !facts.start.is_finite()
        || facts.start.abs() > MAX_SOURCE_MS as f64 / 1000.0
    {
        return Err(Error::Unsupported);
    }
    if cancelled() {
        return Err(Error::Timeout);
    }
    let file = File::open(&source.path).map_err(|_| Error::Changed)?;
    check(source, file.metadata())?;
    let lines = Inside::complete(
        file,
        &facts.container,
        facts.start,
        &tracks,
        spans,
        &cancelled,
    )
    .map_err(|error| match error.kind() {
        io::ErrorKind::FileTooLarge => Error::TooLarge,
        io::ErrorKind::TimedOut => Error::Timeout,
        io::ErrorKind::Unsupported => Error::Unsupported,
        _ => Error::Failed,
    })?;
    check(source, fs::metadata(&source.path))?;
    let mut left = 4usize << 20;
    let mut cues = Vec::with_capacity(lines.len());
    for line in lines {
        if cancelled() {
            return Err(Error::Timeout);
        }
        // Inside emits balanced WebVTT markup. Remove just the styles it
        // generates, then decode its escapes once to preserve literal text.
        let mut text = line.text;
        for style in ["<i>", "</i>", "<b>", "</b>", "<u>", "</u>"] {
            text = text.replace(style, "");
        }
        let text = text
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        if text.len() > 4096 {
            return Err(Error::TooLarge);
        }
        left = left.checked_sub(text.len()).ok_or(Error::TooLarge)?;
        cues.push(Cue {
            start_ms: line.start_ms,
            end_ms: line.end_ms,
            text,
        });
    }
    Ok(Dialogue::Lines(cues))
}
