//! Parse frame-accurate CD index positions without splitting or decoding
//! the source a second time. FILE directives are matched by exact sibling
//! name only. They never cause any additional file access.
use super::{Candidate, clean, path::read_bounded};
use crate::api::types::catalog::{CueTrack, MusicTags};
use std::path::Path;

const LIMIT: usize = 256 * 1024;

pub(super) async fn load(
    candidate: &Candidate,
    sheet: &Path,
    tags: &mut MusicTags,
) -> Result<(), ()> {
    let Some(bytes) = read_bounded(&candidate.root, sheet, LIMIT)
        .await
        .map_err(|_| ())?
    else {
        return Ok(());
    };
    let file = candidate
        .relative
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or(())?;
    let source = std::str::from_utf8(&bytes).map_err(|_| ())?;
    let mut proposed = tags.clone();
    parse(source.trim_start_matches('\u{feff}'), file, &mut proposed)?;
    if proposed.valid_cues() {
        *tags = proposed;
        Ok(())
    } else {
        Err(())
    }
}

fn timestamp(value: &str) -> Option<u64> {
    let mut parts = value.split(':');
    let minutes = parts.next()?.parse::<u32>().ok()?;
    let seconds = parts.next()?.parse::<u64>().ok()?;
    let frames = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() || seconds >= 60 || frames >= 75 {
        return None;
    }
    Some(
        u64::from(minutes) * 60_000
            + seconds * 1000
            + (frames * 1000 + 37) / 75,
    )
}

fn field(value: &str) -> Option<String> {
    let value = value.trim();
    let text = if let Some(quoted) = value.strip_prefix('"') {
        quoted.split_once('"')?.0
    } else {
        value
    };
    clean(text, 512)
}

fn parse(source: &str, file: &str, tags: &mut MusicTags) -> Result<(), ()> {
    let (mut album, mut artist) = (None, None);
    let mut matched = None;
    let mut pending: Option<CueTrack> = None;
    let mut entries = Vec::new();
    let mut tracks = false;
    for line in source.lines().map(str::trim) {
        let Some((key, rest)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let rest = rest.trim();
        match key.to_ascii_uppercase().as_str() {
            "FILE" => {
                if pending.is_some() {
                    return Err(());
                }
                let name = if let Some(quoted) = rest.strip_prefix('"') {
                    quoted.split_once('"').ok_or(())?.0
                } else {
                    rest.rsplit_once(char::is_whitespace).ok_or(())?.0.trim()
                };
                matched = Some(name == file);
            }
            "TRACK" => {
                tracks = true;
                if matched != Some(true) {
                    continue;
                }
                if pending.is_some() {
                    return Err(());
                }
                let mut fields = rest.split_whitespace();
                let number =
                    fields.next().ok_or(())?.parse::<u16>().map_err(|_| ())?;
                if fields
                    .next()
                    .is_none_or(|value| !value.eq_ignore_ascii_case("audio"))
                {
                    continue;
                }
                pending = Some(CueTrack {
                    number,
                    title: format!("Track {number}"),
                    performer: artist.clone(),
                    start_ms: 0,
                });
            }
            "TITLE" if !tracks => album = field(rest),
            "PERFORMER" if !tracks => artist = field(rest),
            "TITLE" => {
                if let Some(t) = &mut pending {
                    t.title = field(rest).ok_or(())?;
                }
            }
            "PERFORMER" => {
                if let Some(t) = &mut pending {
                    t.performer = field(rest);
                }
            }
            "INDEX" => {
                let mut fields = rest.split_whitespace();
                if fields.next() != Some("01") || pending.is_none() {
                    continue;
                }
                let mut track = pending.take().ok_or(())?;
                track.start_ms =
                    timestamp(fields.next().ok_or(())?).ok_or(())?;
                if entries.len() == 99
                    || track.start_ms >= tags.duration_ms.unwrap_or(0)
                {
                    return Err(());
                }
                entries.push(track);
            }
            _ => {}
        }
    }
    if pending.is_some() {
        return Err(());
    }
    if !entries.is_empty() {
        tags.album = tags.album.take().or(album);
        if tags.album_artists.is_empty() {
            tags.album_artists.extend(artist);
        }
        if entries.len() == 1 {
            tags.track.get_or_insert(entries[0].number);
            if tags.artists.is_empty() {
                tags.artists.extend(entries[0].performer.clone());
            }
        }
        tags.cue_tracks = entries;
    }
    if tags.valid_cues() { Ok(()) } else { Err(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_offsets_are_relative_to_the_chosen_disc_file() {
        let text = "TITLE \"Test\"\nFILE \"Disc One.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n\
            FILE \"Disc Two.flac\" WAVE\nTRACK 02 AUDIO\nTITLE \"First index\"\nINDEX 00 00:00:00\nINDEX 01 00:00:15\n\
            TRACK 03 AUDIO\nTITLE \"Next index\"\nINDEX 01 01:02:74\n";
        let mut tags = MusicTags {
            duration_ms: Some(70_000),
            ..Default::default()
        };
        parse(text, "Disc Two.flac", &mut tags).unwrap();
        assert_eq!(tags.cue_tracks.len(), 2);
        assert_eq!(tags.cue_tracks[0].start_ms, 200);
        assert_eq!(tags.cue_tracks[1].start_ms, 62_987);
        assert!(timestamp("00:00:75").is_none());
        assert!(
            parse(
                &text.replace("01:02:74", "00:00:01"),
                "Disc Two.flac",
                &mut tags
            )
            .is_err()
        );
        let mut unrelated = MusicTags::default();
        parse(text, "Unrelated.flac", &mut unrelated).unwrap();
        assert!(unrelated.cue_tracks.is_empty() && unrelated.album.is_none());
    }
}
