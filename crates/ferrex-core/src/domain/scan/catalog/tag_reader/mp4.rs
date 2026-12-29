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
