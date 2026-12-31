//! ID3v2.3 and v2.4. Read through the tag with bounded frame seeks so a
//! large APIC does not hide the textual frames that follow it.
use super::{Embedded, Source, lyrics, take};
use crate::api::types::catalog::{
    LyricLine, LyricWord, Lyrics, MAX_NOTES_BYTES,
};

fn number(bytes: &[u8], sync: bool) -> Option<u32> {
    if bytes.len() != 4 {
        return None;
    }
    if !sync {
        return Some(u32::from_be_bytes(bytes.try_into().ok()?));
    }
    bytes
        .iter()
        .try_fold(0_u32, |n, &b| (b < 128).then_some((n << 7) | u32::from(b)))
}

pub(super) async fn read(
    source: &mut Source<'_>,
    header: &[u8],
) -> Option<Embedded> {
    let version = header[3];
    if !matches!(version, 3 | 4) || header[5] & 0x80 != 0 {
        return None;
    }
    let end = 10 + u64::from(number(&header[6..10], true)?);
    if end > source.len {
        return None;
    }
    let mut at = 10;
    if header[5] & 0x40 != 0 {
        let len = number(&source.block(at, 4).await?, version == 4)?;
        at += u64::from(len) + if version == 3 { 4 } else { 0 };
    }
    let mut tags = Embedded::default();
    while at + 10 <= end {
        let Some(h) = source.block(at, 10).await else {
            break;
        };
        let id = &h[..4];
        if !id
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            break;
        }
        let Some(len) = number(&h[4..8], version == 4) else {
            break;
        };
        at += 10;
        if at + u64::from(len) > end {
            break;
        }
        let text =
            id.starts_with(b"T") || matches!(id, b"USLT" | b"SYLT" | b"UFID");
        if source.reading_pictures()
            && id == b"APIC"
            && h[9] == 0
            && let Some(data) = source.block(at, len as usize).await
        {
            picture(&mut tags, &data);
        } else if text
            && h[9] == 0
            && (1..=131_072).contains(&len)
            && let Some(data) = source.block(at, len as usize).await
        {
            frame(&mut tags, id, &data);
        }
        at += u64::from(len);
    }
    Some(tags)
}

fn decode(enc: u8, bytes: &[u8]) -> Option<String> {
    match enc {
        0 => Some(bytes.iter().copied().map(char::from).collect()),
        3 => std::str::from_utf8(bytes).ok().map(str::to_owned),
        1 | 2 => {
            let le = enc == 1 && bytes.starts_with(&[0xff, 0xfe]);
            if enc == 1 && !le && !bytes.starts_with(&[0xfe, 0xff]) {
                return None;
            }
            let raw = if enc == 1 { bytes.get(2..)? } else { bytes };
            if !raw.len().is_multiple_of(2) {
                return None;
            }
            let chars = raw.chunks_exact(2).map(|p| {
                if le {
                    u16::from_le_bytes([p[0], p[1]])
                } else {
                    u16::from_be_bytes([p[0], p[1]])
                }
            });
            char::decode_utf16(chars)
                .collect::<Result<String, _>>()
                .ok()
        }
        _ => None,
    }
}

fn terminated<'a>(input: &mut &'a [u8], enc: u8) -> Option<&'a [u8]> {
    let width = if matches!(enc, 1 | 2) { 2 } else { 1 };
    let n = input
        .chunks_exact(width)
        .position(|chunk| chunk.iter().all(|&b| b == 0))?;
    let text = take(input, n * width)?;
    take(input, width)?;
    Some(text)
}

fn picture(tags: &mut Embedded, data: &[u8]) -> Option<()> {
    let (&enc, mut bytes) = data.split_first()?;
    let mime = terminated(&mut bytes, 0)?;
    if mime == b"-->" {
        return None;
    }
    let kind = take(&mut bytes, 1)?[0];
    terminated(&mut bytes, enc)?;
    tags.covers.add(u32::from(kind), bytes);
    Some(())
}

fn frame(tags: &mut Embedded, id: &[u8], raw: &[u8]) -> Option<()> {
    if id == b"UFID" {
        let identifier = raw.strip_prefix(b"http://musicbrainz.org\0")?;
        let value =
            uuid::Uuid::parse_str(std::str::from_utf8(identifier).ok()?)
                .ok()?;
        if !value.is_nil() {
            tags.add("musicbrainztrackid", &value.to_string());
        }
        return Some(());
    }
    let (&enc, data) = raw.split_first()?;
    if id == b"SYLT" && tags.timed.is_none() {
        tags.timed = timed(enc, data);
        return Some(());
    }
    let key = match id {
        b"TIT2" => "title",
        b"TPE1" => "artist",
        b"TPE2" => "albumartist",
        b"TALB" => "album",
        b"TPOS" => "disc",
        b"TRCK" => "track",
        b"TDRC" | b"TYER" => "date",
        b"TDOR" | b"TORY" => "originaldate",
        b"TCOM" => "composer",
        b"TPE3" => "conductor",
        b"TPUB" => "publisher",
        b"TCON" => "genre",
        b"TCMP" => "compilation",
        b"TXXX" => {
            let text = decode(enc, data)?;
            let (name, value) = text.split_once('\0')?;
            tags.add(name, &value.replace('\u{feff}', ""));
            return Some(());
        }
        b"USLT" => {
            let mut rest = data.get(3..)?;
            terminated(&mut rest, enc)?;
            tags.add("lyrics", &decode(enc, rest)?);
            return Some(());
        }
        _ => return None,
    };
    let value = decode(enc, data)?.replace('\u{feff}', "");
    // Keep ffprobe's genre translation for a numeric ID3v1 genre.
    if key != "genre" || value.chars().any(char::is_alphabetic) {
        tags.add(key, &value);
    }
    Some(())
}

fn timed(enc: u8, data: &[u8]) -> Option<Lyrics> {
    // Absolute milliseconds and lyric text only. A frame index cannot be
    // treated as a time, particularly with variable bitrate recordings.
    if data.len() > lyrics::LIMIT || data.get(3..5)? != [2, 1] {
        return None;
    }
    let mut body = &data[5..];
    terminated(&mut body, enc)?;
    let mut lines: Vec<LyricLine> = Vec::new();
    let mut next_line = true;
    let mut last = 0;
    while !body.is_empty() {
        let text = terminated(&mut body, enc)?;
        let at = u64::from(number(take(&mut body, 4)?, false)?);
        if at < last || at > 86_400_000 {
            return None;
        }
        last = at;
        if text.is_empty() {
            next_line = true;
            continue;
        }
        let value = decode(enc, text)?;
        for (i, word) in value.split(['\r', '\n']).enumerate() {
            if i > 0 {
                next_line = true;
            }
            if word.is_empty() {
                continue;
            }
            if word.chars().any(char::is_control) {
                return None;
            }
            if next_line
                || lines.last().is_some_and(|l| {
                    l.words.len() >= 64 || l.text.len() + word.len() > 512
                })
            {
                if lines.len() >= 2048 {
                    return None;
                }
                lines.push(LyricLine {
                    at_ms: Some(at),
                    text: String::new(),
                    words: vec![],
                });
                next_line = false;
            }
            let line = lines.last_mut()?;
            let start = line.text.len() as u32;
            line.text.push_str(word);
            line.words.push(LyricWord {
                start,
                end: line.text.len() as u32,
                at_ms: at,
            });
        }
    }
    let sheet = Lyrics {
        offset_ms: 0,
        lines,
    };
    (sheet.valid()
        && serde_json::to_vec(&sheet).ok()?.len() <= MAX_NOTES_BYTES - 8192)
        .then_some(sheet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_ufid_and_utf16_credit_boundaries() {
        let mut tags = Embedded::default();
        frame(
            &mut tags,
            b"UFID",
            b"http://musicbrainz.org\0e7000000-0000-4000-8000-000000000001",
        )
        .unwrap();
        frame(&mut tags, b"TPE1", b"\x01\xff\xfeA\0\0\0B\0").unwrap();
        frame(
            &mut tags,
            b"TXXX",
            b"\x03MusicBrainz Album Id\0e8000000-0000-4000-8000-000000000001",
        )
        .unwrap();
        let (v, _) = super::super::super::music::tags(tags.fields);
        assert_eq!(v.artists, ["A", "B"]);
        assert_ne!(v.recording_id.unwrap(), v.release_id.unwrap());
        assert_eq!(number(&[0, 0, 1, 1], true), Some(129));
        assert_eq!(number(&[0, 0, 0, 128], true), None);
    }

    #[test]
    fn syllables_are_byte_ranges_and_lines_have_an_independent_clock() {
        let bytes =
            b"eng\x02\x01\0A \0\0\0\0\x14\xc3\xa9\0\0\0\0\x28\nB\0\0\0\0\x50";
        let sheet = timed(3, bytes).unwrap();
        assert_eq!(sheet.line_at(79, 0), Some(0));
        assert_eq!(sheet.lines[0].words[1].start, 2);
        assert_eq!(sheet.lines[0].words[1].end, 4);
        assert_eq!(sheet.line_at(80, 0), Some(1));
        assert!(timed(3, &bytes[..bytes.len() - 1]).is_none());
        let mut frames = bytes.to_vec();
        frames[3] = 1;
        assert!(timed(3, &frames).is_none());
    }
}
