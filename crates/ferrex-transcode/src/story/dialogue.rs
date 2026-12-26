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

fn select(
    facts: &MediaFacts,
    language: Option<&str>,
    allowed: &[String],
) -> Option<u32> {
    let preferred = language.and_then(tag);
    let permitted = allowed.iter().filter_map(|v| tag(v)).collect::<Vec<_>>();
    let choices = facts
        .subtitles
        .iter()
        .take(MAX_SELECTION_TRACKS)
        .filter_map(|track| {
            let label = &track.label;
            if track.form != SubtitleForm::Text
                || !subtitles::readable(&facts.container, &track.codec)
                || label.commentary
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
            Some((!label.forced, score, label.default, Reverse(track.index)))
        });
    choices.max().map(|(_, _, _, Reverse(index))| index)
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
/// to a default track. No eligible track, or no complete lines, yields an
/// empty list. Every returned cue belongs to one span in its entirety.
///
/// Up to 512 spans, 16,000 cues and 4 MiB of dialogue per call. The caller
/// must check access and the source revision again before using the result.
pub fn dialogue(
    source: &Source,
    facts: &MediaFacts,
    spans: &[Range<u64>],
    language: Option<&str>,
    allowed: &[String],
) -> Result<Vec<Cue>, Error> {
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
        return Ok(Vec::new());
    }
    let Some(track) = select(facts, language, allowed) else {
        return Ok(Vec::new());
    };
    if !facts.start.is_finite()
        || facts.start.abs() > MAX_SOURCE_MS as f64 / 1000.0
    {
        return Err(Error::Unsupported);
    }
    let file = File::open(&source.path).map_err(|_| Error::Changed)?;
    check(source, file.metadata())?;
    let lines =
        Inside::complete(file, &facts.container, facts.start, track, spans)
            .map_err(|error| match error.kind() {
                io::ErrorKind::FileTooLarge => Error::TooLarge,
                _ => Error::Failed,
            })?;
    check(source, fs::metadata(&source.path))?;
    let mut left = 4usize << 20;
    let mut cues = Vec::with_capacity(lines.len());
    for line in lines {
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
    Ok(cues)
}
