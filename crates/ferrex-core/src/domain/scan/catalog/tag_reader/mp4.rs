//! iTunes list metadata. Seek past mdat and covers, including 64-bit boxes.
//! Unknown layouts and numeric atoms keep the demuxer's interpretation.
use super::{Embedded, Source, lyrics};

#[derive(Clone, Copy)]
struct Atom {
    key: [u8; 4],
    start: u64,
    end: u64,
}

async fn next(source: &mut Source<'_>, at: u64, limit: u64) -> Option<Atom> {
    if limit.checked_sub(at)? < 8 {
        return None;
    }
    let h = source.block(at, 8).await?;
    let key = h[4..8].try_into().ok()?;
    let (start, end) = match u32::from_be_bytes(h[..4].try_into().ok()?) {
        0 => (at + 8, limit),
        1 => {
            if limit - at < 16 {
                return None;
            }
            let n = u64::from_be_bytes(
                source.block(at + 8, 8).await?.try_into().ok()?,
            );
            (at + 16, at.checked_add(n)?)
        }
        len => (at + 8, at.checked_add(u64::from(len))?),
    };
    (end >= start && end <= limit).then_some(Atom { key, start, end })
}

async fn find(
    source: &mut Source<'_>,
    parent: Atom,
    key: &[u8; 4],
) -> Option<Atom> {
    let mut at = parent.start;
    while let Some(atom) = next(source, at, parent.end).await {
        if atom.key == *key {
            return Some(atom);
        }
        at = atom.end;
    }
    None
}

async fn field(
    source: &mut Source<'_>,
    parent: Atom,
    tags: &mut Embedded,
) -> Option<()> {
    let known = match &parent.key {
        b"\xa9nam" => "title",
        b"\xa9ART" => "artist",
        b"aART" => "albumartist",
        b"\xa9alb" => "album",
        b"\xa9wrt" => "composer",
        b"\xa9gen" => "genre",
        b"\xa9day" => "date",
        b"\xa9lyr" => "lyrics",
        b"\xa9wrk" => "work",
        b"\xa9mvn" => "movement",
        b"covr" if source.reading_pictures() => {
            let mut at = parent.start;
            while let Some(child) = next(source, at, parent.end).await {
                at = child.end;
                if &child.key == b"data"
                    && child.end - child.start > 8
                    && let Some(data) = source
                        .block(
                            child.start + 8,
                            (child.end - child.start - 8) as usize,
                        )
                        .await
                {
                    tags.covers.add(3, &data);
                }
            }
            return Some(());
        }
        b"----" => "",
        _ => return None,
    };
    let mut at = parent.start;
    let mut name = known.to_owned();
    let mut itunes = !known.is_empty();
    let mut values = Vec::new();
    while let Some(child) = next(source, at, parent.end).await {
        at = child.end;
        let size = child.end - child.start;
        if size > (lyrics::LIMIT + 8) as u64 {
            continue;
        }
        let body = source.block(child.start, size as usize).await?;
        match &child.key {
            b"name" if known.is_empty() && size <= 132 => {
                name = std::str::from_utf8(body.get(4..)?).ok()?.to_owned();
            }
            b"mean" if known.is_empty() => {
                itunes = body.get(4..)? == b"com.apple.iTunes";
            }
            b"data" if body.starts_with(&[0, 0, 0, 1]) && values.len() < 32 => {
                values
                    .push(std::str::from_utf8(body.get(8..)?).ok()?.to_owned());
            }
            _ => {}
        }
    }
    if itunes && !name.is_empty() {
        for value in values {
            tags.add(&name, &value);
        }
    }
    Some(())
}

pub(super) async fn read(source: &mut Source<'_>) -> Option<Embedded> {
    let root = Atom {
        key: [0; 4],
        start: 0,
        end: source.len,
    };
    let movie = find(source, root, b"moov").await?;
    let user = find(source, movie, b"udta").await.unwrap_or(movie);
    let mut meta = find(source, user, b"meta").await?;
    meta.start = meta.start.checked_add(4)?;
    let list = find(source, meta, b"ilst").await?;
    let mut at = list.start;
    let mut tags = Embedded::default();
    while let Some(child) = next(source, at, list.end).await {
        field(source, child, &mut tags).await;
        at = child.end;
    }
    Some(tags)
}

/// A plain priming edit can use the native AAC clock in mpv. Never
/// reinterpret a multi-track, fragmented, slowed or spliced programme.
/// Use the existing bounded tag reader, including its remaining seek
/// budget. If metadata is missing or malformed, leave edits to the demuxer.
pub(super) async fn priming_edit(source: &mut Source<'_>) -> Option<()> {
    let root = Atom {
        key: [0; 4],
        start: 0,
        end: source.len,
    };
    let movie = find(source, root, b"moov").await?;
    let mut track = None;
    let mut pos = movie.start;
    while pos < movie.end {
        let child = next(source, pos, movie.end).await?;
        if child.key == *b"mvex" {
            return None;
        }
        if child.key == *b"trak" && track.replace(child).is_some() {
            return None;
        }
        pos = child.end;
    }
    let track = track?;
    let media = find(source, track, b"mdia").await?;
    let handler = find(source, media, b"hdlr").await?;
    if handler.end - handler.start < 12
        || source.block(handler.start + 8, 4).await? != b"soun"
    {
        return None;
    }
    let edits = find(source, track, b"edts").await?;
    let list = next(source, edits.start, edits.end).await?;
    if list.key != *b"elst" || list.end != edits.end {
        return None;
    }
    let bytes = list.end - list.start;
    if !matches!(bytes, 20 | 28) {
        return None;
    }
    let body = source.block(list.start, bytes as usize).await?;
    simple_edit(&body)
}

fn simple_edit(body: &[u8]) -> Option<()> {
    if body.get(1..8)? != [0, 0, 0, 0, 0, 0, 1]
        || !body.ends_with(&[0, 1, 0, 0])
    {
        return None;
    }
    let (length, offset) = match (body[0], body.len()) {
        (0, 20) => (
            u64::from(u32::from_be_bytes(body[8..12].try_into().ok()?)),
            i64::from(i32::from_be_bytes(body[12..16].try_into().ok()?)),
        ),
        (1, 28) => (
            u64::from_be_bytes(body[8..16].try_into().ok()?),
            i64::from_be_bytes(body[16..24].try_into().ok()?),
        ),
        _ => return None,
    };
    (length > 0 && (0..=8192).contains(&offset)).then_some(())
}

#[cfg(test)]
#[test]
fn catalog_aac_edit_list_only_accepts_one_forward_priming_edit() {
    for version in [0_u8, 1] {
        let mut data = vec![version, 0, 0, 0, 0, 0, 0, 1];
        if version == 0 {
            data.extend_from_slice(&11913_u32.to_be_bytes());
            data.extend_from_slice(&1024_i32.to_be_bytes());
        } else {
            data.extend_from_slice(&11913_u64.to_be_bytes());
            data.extend_from_slice(&1024_i64.to_be_bytes());
        }
        data.extend_from_slice(&[0, 1, 0, 0]);
        assert_eq!(simple_edit(&data), Some(()));
        for i in 0..data.len() {
            assert!(simple_edit(&data[..i]).is_none());
        }
        for (i, value) in [
            (7, 2),
            (0, 2),
            (data.len() - 3, 2),
            (data.len() - 1, 1),
            (if version == 0 { 12 } else { 16 }, 255),
        ] {
            let mut wrong = data.clone();
            wrong[i] = value;
            assert!(simple_edit(&wrong).is_none());
        }
    }
}
