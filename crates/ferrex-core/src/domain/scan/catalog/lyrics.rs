//! Timestamped and plain text supplied alongside a recording. Do not
//! infer timings for plain text or fetch missing lines from the network.
use crate::api::types::catalog::{
    LyricLine, LyricTrack, LyricWord, Lyrics, MAX_LYRIC_TRACKS,
    MAX_NOTES_BYTES, MediaNotes, lyric_language,
};

pub(super) const LIMIT: usize = 64 * 1024;

use std::path::{Path, PathBuf};

/// Only actual siblings admitted by the folder walk are considered.
/// Never try language codes by opening guessed files across a share.
pub(super) fn named(path: &Path) -> Option<(&str, &str)> {
    if !path.extension()?.to_str()?.eq_ignore_ascii_case("lrc") {
        return None;
    }
    let (file, tag) = path.file_stem()?.to_str()?.rsplit_once('.')?;
    (!file.is_empty() && lyric_language(tag)).then_some((file, tag))
}

pub(super) async fn languages(
    candidate: &super::Candidate,
    dependencies: &mut Vec<PathBuf>,
    notes: &mut MediaNotes,
) {
    if candidate.lyric_files.is_empty() {
        return;
    }
    for (tag, path) in &candidate.lyric_files {
        dependencies.push(path.to_owned());
        let Ok(Some(bytes)) =
            super::path::read_bounded(&candidate.root, path, LIMIT).await
        else {
            continue;
        };
        let Some(sheet) = parse(&bytes) else {
            continue;
        };
        notes.lyric_tracks.push(LyricTrack {
            language: tag.clone(),
            sheet,
        });
        if !serde_json::to_vec(&*notes)
            .is_ok_and(|raw| raw.len() <= MAX_NOTES_BYTES)
        {
            notes.lyric_tracks.pop();
        }
        notes.ensure_primary_lyrics();
        if notes.lyric_tracks.len() >= MAX_LYRIC_TRACKS {
            break;
        }
    }
}

fn decimal(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|x| x.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

fn stamp(raw: &str) -> Option<u64> {
    let (minutes, rest) = raw.split_once(':')?;
    let (seconds, fraction) = rest.split_once(['.', ':']).unwrap_or((rest, ""));
    let minutes = decimal(minutes)?;
    let seconds = decimal(seconds)?;
    if minutes > 24 * 60 || seconds >= 60 || fraction.len() > 3 {
        return None;
    }
    let ms = if fraction.is_empty() {
        0
    } else {
        decimal(fraction)? * 10u64.pow(3 - fraction.len() as u32)
    };
    Some((minutes * 60 + seconds) * 1000 + ms)
}

fn enhanced(line: &str, time: u64) -> (String, Vec<LyricWord>) {
    let mut text = String::new();
    let mut words = Vec::new();
    let mut input = line;
    let mut at = time;
    while !input.is_empty() {
        if let Some((raw, rest)) =
            input.strip_prefix('<').and_then(|s| s.split_once('>'))
            && let Some(next) = stamp(raw)
        {
            if next < at || words.len() > 256 {
                return (line.to_owned(), Vec::new());
            }
            at = next;
            input = rest;
            continue;
        }
        let next = input
            .char_indices()
            .skip(1)
            .find(|(_, c)| *c == '<')
            .map_or(input.len(), |(i, _)| i);
        let start = text.len() as u32;
        text.push_str(&input[..next]);
        if next < input.len() || text.len() != line.len() {
            words.push(LyricWord {
                at_ms: at,
                start,
                end: text.len() as u32,
            });
        }
        input = &input[next..];
    }
    (text, words)
}

pub(super) fn parse(raw: &[u8]) -> Option<Lyrics> {
    if raw.len() > LIMIT {
        return None;
    }
    let raw = std::str::from_utf8(raw)
        .ok()?
        .trim_start_matches('\u{feff}');
    let mut lines = Vec::new();
    let mut plain = Vec::new();
    let mut offset_ms = 0;
    let mut size = 0;
    for line in raw.lines() {
        if line.len() > 4096
            || line.chars().any(|c| c.is_control() && c != '\t')
        {
            return None;
        }
        let mut line = line.trim();
        let mut times = Vec::new();
        while let Some((tag, rest)) =
            line.strip_prefix('[').and_then(|s| s.split_once(']'))
        {
            if let Some(t) = stamp(tag) {
                times.push(t);
                if times.len() > 64 {
                    return None;
                }
            } else if let Some((key, value)) = tag.split_once(':') {
                if key.eq_ignore_ascii_case("offset") {
                    offset_ms = value.trim().parse::<i32>().ok()?;
                } else if !matches!(
                    key.to_ascii_lowercase().as_str(),
                    "ar" | "by"
                        | "ti"
                        | "al"
                        | "au"
                        | "re"
                        | "ve"
                        | "length"
                        | "lang"
                        | "tool"
                ) {
                    break;
                }
            } else {
                break;
            }
            line = rest.trim_start();
        }
        if times.is_empty() {
            if !line.is_empty() {
                plain.push(LyricLine {
                    at_ms: None,
                    text: line.to_owned(),
                    words: Vec::new(),
                });
            }
        } else {
            for time in times {
                let (text, words) = enhanced(line, time);
                size += text.len() + words.len() * 32 + 24;
                if size > MAX_NOTES_BYTES || lines.len() >= 2048 {
                    return None;
                }
                lines.push(LyricLine {
                    at_ms: Some(time),
                    text,
                    words,
                });
            }
        }
    }
    if lines.is_empty() {
        lines = plain;
    } else {
        lines.sort_by_key(|l| l.at_ms);
        // A second language commonly shares the line's timestamp.
        let mut merged: Vec<LyricLine> = Vec::with_capacity(lines.len());
        for line in lines {
            if let Some(last) = merged.last_mut()
                && last.at_ms == line.at_ms
            {
                if last.text.is_empty() {
                    *last = line;
                } else if !line.text.is_empty() && last.text != line.text {
                    last.text.push('\n');
                    last.text.push_str(&line.text);
                }
            } else {
                merged.push(line);
            }
        }
        lines = merged;
    }
    let lyrics = Lyrics { lines, offset_ms };
    (lyrics.valid()
        && serde_json::to_vec(&lyrics).ok()?.len() <= MAX_NOTES_BYTES - 8192)
        .then_some(lyrics)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_lyric_file_names_are_local_and_labels_are_bounded() {
        for tag in ["ja", "eng", "zh-Hant", "pt-BR", "ja-Latn"] {
            let name = format!("directory/disc.flac.{tag}.lrc");
            assert_eq!(named(Path::new(&name)), Some(("disc.flac", tag)));
        }
        for name in [
            "disc.lrc",
            "disc.03.lrc",
            "disc.a-.lrc",
            "disc.de.txt",
            "disc.abc-123456789.lrc",
        ] {
            assert!(named(Path::new(name)).is_none());
        }
        let mut notes = MediaNotes::default();
        let track = LyricTrack {
            language: "fr".into(),
            sheet: parse(b"[00:01.00]test").unwrap(),
        };
        notes.lyric_tracks.push(track.clone());
        assert!(!notes.valid_lyrics());
        notes.ensure_primary_lyrics();
        assert!(notes.valid_lyrics());
        assert_eq!(notes.lyric_language.as_deref(), Some("fr"));
        notes.lyric_tracks.push(LyricTrack {
            language: "FR".into(),
            ..track
        });
        assert!(!notes.valid_lyrics());
    }

    #[test]
    fn repeated_lines_translation_offset_and_word_boundaries() {
        let fixture = "[offset:+120]\r\n[01:04.2][00:01.12]A\n[00:03.005]<00:03.005>日 <00:03.501>月\n[00:03.005]B\n[00:07]";
        let sheet = parse(fixture.as_bytes()).unwrap();
        assert_eq!(sheet.lines.len(), 4);
        assert_eq!(sheet.line_at(999, 0), None);
        assert_eq!(sheet.line_at(1000, 0), Some(0));
        assert_eq!(sheet.seek_to(1, -15), Some(2900));
        assert_eq!(sheet.line_at(2900, -15), Some(1));
        assert_eq!(sheet.lines[1].text, "日 月\nB");
        assert_eq!(sheet.lines[1].words[1].start, 4);
        assert_eq!(sheet.lines[1].words[1].at_ms, 3501);
        assert_eq!(sheet.lines[2].text, "");
        assert_eq!(sheet.lines[3].at_ms, Some(64200));
    }

    #[test]
    fn untimed_text_has_no_seek_points_and_expansion_is_bounded() {
        let plain = parse("☀\n☂".as_bytes()).unwrap();
        assert_eq!(plain.lines.len(), 2);
        assert_eq!(plain.seek_to(0, 0), None);
        assert_eq!(plain.line_at(999, 0), None);
        assert!(parse("[00:01]".repeat(65).as_bytes()).is_none());
        assert!(parse(b"[offset:-610000]\n[00:02]A").is_none());
        assert!(parse(&[0xff]).is_none());
    }
}
