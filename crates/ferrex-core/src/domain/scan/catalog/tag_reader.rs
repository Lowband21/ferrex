//! Retain multi-valued credits, provider identifiers and timed text that
//! ffprobe can flatten or omit. Only the probe establishes playable streams.
//! Read from the same verified descriptor. Unknown or malformed tags fall
//! back to the probe. No attached image or media payload is decoded here.
mod id3;
mod mp4;
mod pictures;
pub(super) use pictures::extract;

use super::{lyrics, music::field_key};
use crate::api::types::catalog::Lyrics;
use std::{collections::BTreeMap, io::SeekFrom};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt},
};

const TAG_LIMIT: usize = 1024 * 1024;
const MAX_FIELDS: usize = 2048;

#[derive(Default)]
pub(super) struct Embedded {
    pub fields: BTreeMap<String, String>,
    pub release: ReleaseEvidence,
    pub timed: Option<Lyrics>,
    pub simple_audio_edit: bool,
    pub(super) covers: pictures::Covers,
}

/// The public album summary and metadata edits are not evidence of a
/// unique tag. Compare values before the tag maps collapse duplicates.
#[derive(Default)]
pub(super) struct ReleaseEvidence {
    id: Option<uuid::Uuid>,
    invalid: bool,
}

impl ReleaseEvidence {
    pub fn observe(&mut self, key: &str, value: &str) {
        if !matches!(
            field_key(key).as_str(),
            "musicbrainzalbumid" | "musicbrainzreleaseid"
        ) {
            return;
        }
        // The ordinary metadata importer accepts punctuation variants.
        // Only conventional release tag names qualify for external use.
        self.invalid |= !matches!(
            key.to_ascii_lowercase().as_str(),
            "musicbrainz_albumid"
                | "musicbrainz_releaseid"
                | "musicbrainz_album_id"
                | "musicbrainz_release_id"
                | "musicbrainz album id"
                | "musicbrainz release id"
                | "musicbrainzalbumid"
                | "musicbrainzreleaseid"
        );
        let raw = value.trim_matches('\0').trim();
        let Ok(id) = uuid::Uuid::parse_str(raw) else {
            self.invalid = true;
            return;
        };
        self.invalid |= id.is_nil()
            || !raw.eq_ignore_ascii_case(&id.to_string())
            || self.id.is_some_and(|prior| prior != id);
        self.id = Some(id);
    }

    pub fn observed(&self) -> bool {
        self.id.is_some() || self.invalid
    }

    pub fn confirms(&self, id: uuid::Uuid) -> bool {
        !self.invalid && self.id == Some(id)
    }
}

impl Embedded {
    fn add(&mut self, key: &str, value: &str) {
        if !key.is_ascii() || key.len() > 128 {
            return;
        }
        self.release.observe(key, value);
        let key = field_key(key);
        let multi = matches!(
            key.as_str(),
            "artists"
                | "artist"
                | "albumartists"
                | "albumartist"
                | "musicbrainzartistid"
                | "musicbrainzalbumartistid"
                | "composer"
                | "performer"
                | "conductor"
                | "genre"
        );
        let lyric = matches!(
            key.as_str(),
            "lyrics" | "syncedlyrics" | "unsyncedlyrics"
        );
        if !(multi
            || lyric
            || matches!(
                key.as_str(),
                "title"
                    | "album"
                    | "work"
                    | "movement"
                    | "date"
                    | "year"
                    | "originaldate"
                    | "originalyear"
                    | "disc"
                    | "discnumber"
                    | "track"
                    | "tracknumber"
                    | "disctotal"
                    | "totaldiscs"
                    | "tracktotal"
                    | "totaltracks"
                    | "compilation"
                    | "musicbrainztrackid"
                    | "musicbrainzrecordingid"
                    | "musicbrainzalbumid"
                    | "musicbrainzreleaseid"
                    | "musicbrainzreleasegroupid"
                    | "musicbrainzreleasetrackid"
                    | "label"
                    | "publisher"
                    | "catalognumber"
                    | "releasecountry"
                    | "albumversion"
                    | "edition"
                    | "replaygaintrackgain"
                    | "replaygainalbumgain"
                    | "replaygaintrackpeak"
                    | "replaygainalbumpeak"
            ))
        {
            return;
        }
        let value = value.trim_matches('\0').trim();
        if value.is_empty()
            || value.len()
                > if lyric {
                    lyrics::LIMIT
                } else if multi {
                    16_384
                } else {
                    1024
                }
        {
            return;
        }
        if multi && let Some(current) = self.fields.get_mut(&key) {
            if current.len() + value.len() < 16_384 {
                current.push('\0');
                current.push_str(value);
            }
        } else if multi || lyric || !value.chars().any(char::is_control) {
            self.fields.entry(key).or_insert_with(|| value.to_owned());
        }
    }
}

/// Cap both the bytes read and the number of independent seeks, including
/// malformed lengths, chains of padding and sparse files with large artwork.
struct Source<'a> {
    file: &'a mut File,
    len: u64,
    budget: usize,
    reads: u16,
    prefix: Vec<u8>,
    limit: usize,
}

impl Source<'_> {
    fn reading_pictures(&self) -> bool {
        self.limit > TAG_LIMIT
    }

    async fn block(&mut self, start: u64, size: usize) -> Option<Vec<u8>> {
        if size > self.limit || start.checked_add(size as u64)? > self.len {
            return None;
        }
        self.reads = self.reads.checked_sub(1)?;
        if let Ok(first) = usize::try_from(start)
            && let Some(bytes) =
                self.prefix.get(first..first.checked_add(size)?)
        {
            return Some(bytes.to_vec());
        }
        self.budget = self.budget.checked_sub(size)?;
        self.file.seek(SeekFrom::Start(start)).await.ok()?;
        let mut bytes = vec![0; size];
        self.file.read_exact(&mut bytes).await.ok()?;
        Some(bytes)
    }
}

pub(super) async fn read(file: &mut File, len: u64) -> Embedded {
    parse(file, len, TAG_LIMIT).await
}

async fn parse(file: &mut File, len: u64, limit: usize) -> Embedded {
    let mut source = Source {
        limit,
        file,
        len,
        budget: 2 * limit,
        reads: if limit > TAG_LIMIT { 640 } else { 192 },
        prefix: Vec::new(),
    };
    let Some(prefix) = source.block(0, len.min(16 * 1024) as usize).await
    else {
        return Embedded::default();
    };
    source.prefix = prefix;
    let Some(header) = source.block(0, 12).await else {
        return Embedded::default();
    };
    match &header[..4] {
        b"fLaC" => flac(&mut source).await,
        b"OggS" => ogg(&mut source).await,
        b"wvpk" | b"MAC " => ape(&mut source).await,
        _ if header.starts_with(b"ID3") => {
            id3::read(&mut source, &header).await
        }
        _ if &header[4..8] == b"ftyp" => {
            let mut tags = mp4::read(&mut source).await.unwrap_or_default();
            tags.simple_audio_edit =
                mp4::priming_edit(&mut source).await.is_some();
            Some(tags)
        }
        _ if header[0] == 0xff => ape(&mut source).await,
        _ => None,
    }
    .unwrap_or_default()
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (value, rest) = input.split_at_checked(n)?;
    *input = rest;
    Some(value)
}

fn little(input: &mut &[u8]) -> Option<usize> {
    Some(u32::from_le_bytes(take(input, 4)?.try_into().ok()?) as usize)
}

#[cfg(test)]
fn comments(bytes: &[u8]) -> Option<Embedded> {
    read_comments(bytes, false)
}

fn read_comments(mut bytes: &[u8], pictures: bool) -> Option<Embedded> {
    let mut tags = Embedded::default();
    let vendor = little(&mut bytes)?;
    take(&mut bytes, vendor)?;
    let count = little(&mut bytes)?;
    if count > MAX_FIELDS {
        return None;
    }
    for _ in 0..count {
        let len = little(&mut bytes)?;
        let raw = take(&mut bytes, len)?;
        if pictures {
            tags.covers.comment(raw);
        } else if len <= lyrics::LIMIT + 129
            && let Ok(comment) = std::str::from_utf8(raw)
            && let Some((name, value)) = comment.split_once('=')
        {
            tags.add(name, value);
        }
    }
    Some(tags)
}

async fn flac(source: &mut Source<'_>) -> Option<Embedded> {
    let mut at = 4;
    let mut tags = Embedded::default();
    loop {
        let h = source.block(at, 4).await?;
        let size = u32::from_be_bytes([0, h[1], h[2], h[3]]);
        match h[0] & 0x7f {
            4 if !source.reading_pictures() => {
                return read_comments(
                    &source.block(at + 4, size as usize).await?,
                    false,
                );
            }
            6 if source.reading_pictures() => {
                if let Some(block) = source.block(at + 4, size as usize).await {
                    tags.covers.flac(&block);
                }
            }
            _ => {}
        }
        if h[0] & 0x80 != 0 {
            return Some(tags);
        }
        at += 4 + u64::from(size);
    }
}

async fn ogg(source: &mut Source<'_>) -> Option<Embedded> {
    let mut at = 0;
    let mut serial = None;
    let mut packet = Vec::new();
    let mut opus = None;
    for page in 0..(if source.reading_pictures() {
        192_u32
    } else {
        32
    }) {
        let h = source.block(at, 27).await?;
        if &h[..5] != b"OggS\0" || h[18..22] != page.to_le_bytes() {
            return None;
        }
        let id = u32::from_le_bytes(h[14..18].try_into().ok()?);
        if *serial.get_or_insert(id) != id
            || (h[5] & 1 != 0) == packet.is_empty()
        {
            return None;
        }
        let lacing = source.block(at + 27, h[26] as usize).await?;
        at += 27 + lacing.len() as u64;
        let size: usize = lacing.iter().map(|&v| v as usize).sum();
        let body = source.block(at, size).await?;
        at += size as u64;
        let mut bytes = body.as_slice();
        for len in lacing {
            packet.extend_from_slice(take(&mut bytes, len as usize)?);
            if packet.len() > source.limit {
                return None;
            }
            if len == 255 {
                continue;
            }
            match opus {
                None if packet.starts_with(b"OpusHead") => opus = Some(true),
                None if packet.starts_with(b"\x01vorbis") => opus = Some(false),
                None => return None,
                Some(true) => {
                    return read_comments(
                        packet.strip_prefix(b"OpusTags")?,
                        source.reading_pictures(),
                    );
                }
                Some(false) => {
                    return read_comments(
                        packet.strip_prefix(b"\x03vorbis")?,
                        source.reading_pictures(),
                    );
                }
            }
            packet.clear();
        }
    }
    None
}

async fn ape(source: &mut Source<'_>) -> Option<Embedded> {
    let mut end = source.len;
    let mut footer = source.block(end.checked_sub(32)?, 32).await?;
    if !footer.starts_with(b"APETAGEX") && end >= 160 {
        let tail = source.block(end - 160, 35).await?;
        if &tail[32..] != b"TAG" {
            return None;
        }
        end -= 128;
        footer = tail[..32].to_vec();
    }
    if !footer.starts_with(b"APETAGEX") {
        return None;
    }
    let mut f = &footer[8..];
    if little(&mut f)? != 2000 {
        return None;
    }
    let len = little(&mut f)?;
    let count = little(&mut f)?;
    if count > MAX_FIELDS {
        return None;
    }
    let block = source
        .block(end.checked_sub(len as u64)?, len.checked_sub(32)?)
        .await?;
    let mut input = block.as_slice();
    let mut fields = Embedded::default();
    for _ in 0..count {
        let size = little(&mut input)?;
        let flags = little(&mut input)?;
        let n = input.iter().take(129).position(|&b| b == 0)?;
        let key = std::str::from_utf8(take(&mut input, n)?).ok()?;
        take(&mut input, 1)?;
        let value = take(&mut input, size)?;
        if source.reading_pictures()
            && flags & 6 == 2
            && key.eq_ignore_ascii_case("Cover Art (Front)")
            && let Some(n) = value.iter().take(1024).position(|&b| b == 0)
        {
            fields.covers.add(3, &value[n + 1..]);
        } else if flags & 6 == 0
            && let Ok(text) = std::str::from_utf8(value)
        {
            fields.add(key, text);
        }
    }
    Some(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn inspect(bytes: &[u8]) -> Embedded {
        let mut file = tokio::fs::File::from_std(tempfile::tempfile().unwrap());
        tokio::io::AsyncWriteExt::write_all(&mut file, bytes)
            .await
            .unwrap();
        read(&mut file, bytes.len() as u64).await
    }

    #[test]
    fn archive_requires_one_exact_tagged_release() {
        let id = uuid::Uuid::new_v4();
        let value = id.to_string();
        let mut tags = Embedded::default();
        for name in [
            "MUSICBRAINZ_RELEASEGROUPID",
            "MUSICBRAINZ_TRACKID",
            "MusicBrainz Release Track Id",
            "MusicBrainz Artist Id",
        ] {
            tags.add(name, &value);
        }
        assert!(!tags.release.confirms(id));
        tags.add("MusicBrainz Album Id", &value);
        tags.add("MUSICBRAINZ_RELEASEID", &value.to_uppercase());
        assert!(tags.release.confirms(id));
        tags.add("MusicBrainz Album Id", &uuid::Uuid::new_v4().to_string());
        assert!(!tags.release.confirms(id));
        for bad in [
            id.simple().to_string(),
            uuid::Uuid::nil().to_string(),
            format!("{value};{value}"),
            "invalid".into(),
        ] {
            let mut tags = Embedded::default();
            tags.add("MUSICBRAINZ_ALBUMID", &value);
            tags.add("MUSICBRAINZ_RELEASEID", &bad);
            assert!(!tags.release.confirms(id));
        }
    }

    // Binary Vorbis comments for one thousand positions. Each pair of
    // releases intentionally reuses the same album and recording identifiers.
    #[test]
    fn catalog_release_credits_matrix() {
        use super::super::{
            Candidate, LibraryFamily, music, path::Observation,
        };
        use uuid::Uuid;
        let mut releases = std::collections::BTreeMap::new();
        for issue in 0..100u16 {
            for disc in [1u16, 2] {
                for position in 1..=5u16 {
                    let artist = format!("Person {position}");
                    let album = issue / 2;
                    let recording = Uuid::from_u128(u128::from(
                        1_000 + album * 10 + (disc - 1) * 5 + position,
                    ));
                    let mut values = vec![
                        format!("ALBUM=Collection {album}"),
                        format!("DISCNUMBER={disc}/2"),
                        format!("TRACKNUMBER={position:02}/5"),
                        format!("ARTIST={artist}"),
                        "ARTIST=Strings / Winds".into(),
                        "GENRE=Classical".into(),
                        "genre=Chamber".into(),
                        "COMPOSER=Composer".into(),
                        format!("WORK=Cycle {album}"),
                        format!("MOVEMENT={position}"),
                        format!("MUSICBRAINZ_TRACKID={recording}"),
                        "REPLAYGAIN_TRACK_GAIN=-2.5 dB".into(),
                        "ALBUMARTIST=The Collective".into(),
                    ];
                    if issue < 50 {
                        values.push(format!(
                            "MUSICBRAINZ_ALBUMID={}",
                            Uuid::from_u128(100 + u128::from(issue))
                        ));
                    } else {
                        values.push("COMPILATION=1".into());
                        values.push(format!("EDITION=Edition {}", issue % 2));
                    }
                    let mut raw = vec![0; 4];
                    raw.extend((values.len() as u32).to_le_bytes());
                    for field in values {
                        raw.extend((field.len() as u32).to_le_bytes());
                        raw.extend(field.as_bytes());
                    }
                    let (tags, _) = music::tags(comments(&raw).unwrap().fields);
                    assert_eq!(
                        tags.artists,
                        [artist, "Strings / Winds".into()]
                    );
                    assert_eq!(tags.genres, ["Classical", "Chamber"]);
                    assert_eq!(tags.composers, ["Composer"]);
                    assert_eq!(tags.track_gain_mdb, Some(-2500));
                    assert_eq!(tags.recording_id, Some(recording));
                    assert_eq!(
                        (tags.disc, tags.track, tags.total_tracks),
                        (Some(disc), Some(position), Some(5))
                    );
                    let candidate = Candidate {
                        root: "/local".into(),
                        relative: format!(
                            "Collection {album}/CD {disc}/{position:02}.flac"
                        )
                        .into(),
                        family: LibraryFamily::Music,
                        observed: Observation {
                            byte_len: 0,
                            modified_ns: 0,
                            file_key: None,
                        },
                        unique_stem: true,
                        single_owner: false,
                        cue_sheet: None,
                        images: Default::default(),
                        lyric_files: Vec::new(),
                    };
                    let key = music::album_key(&candidate, &tags).unwrap();
                    let (original, count) =
                        releases.entry(key).or_insert((issue, 0));
                    assert_eq!(issue, *original);
                    *count += 1;
                }
            }
        }
        assert_eq!(releases.len(), 100);
        assert!(releases.values().all(|(_, count)| *count == 10));
    }

    fn comments_fixture() -> Vec<u8> {
        let mut comments = vec![0; 4];
        comments.extend(3_u32.to_le_bytes());
        for value in ["ARTIST=A/B", "Artist=C & D", "genre=Jazz"] {
            comments.extend((value.len() as u32).to_le_bytes());
            comments.extend(value.as_bytes());
        }
        comments
    }

    #[tokio::test]
    async fn repeated_comments_survive_flac_and_ogg_with_no_punctuation_guessing()
     {
        let block = comments_fixture();
        let mut flac = b"fLaC\0\0\0\x04xxxx\x84\0\0".to_vec();
        flac.push(block.len() as u8);
        flac.extend(&block);
        let mut ogg = b"OggS".to_vec();
        ogg.resize(26, 0);
        ogg.extend([2, 8, 8 + block.len() as u8]);
        ogg.extend(b"OpusHeadOpusTags");
        ogg.extend(&block);
        for source in [flac, ogg] {
            let (music, _) =
                super::super::music::tags(inspect(&source).await.fields);
            assert_eq!(music.artists, ["A/B", "C & D"]);
            assert_eq!(music.genres, ["Jazz"]);
            assert!(
                inspect(&source[..source.len() - 1]).await.fields.is_empty()
            );
        }
        assert!(comments(&[0, 0, 0, 0, 255, 255, 255, 255]).is_none());
    }

    #[tokio::test]
    async fn ape_reads_text_and_ignores_binary() {
        let mut bytes = b"wvpk".to_vec();
        for flags in [0_u32, 2] {
            bytes.extend(4_u32.to_le_bytes());
            bytes.extend(flags.to_le_bytes());
            bytes.extend(b"Artist\0Name");
        }
        let len = bytes.len() - 4 + 32;
        bytes.extend(b"APETAGEX");
        for field in [2000_u32, len as u32, 2, 0, 0, 0] {
            bytes.extend(field.to_le_bytes());
        }
        assert_eq!(inspect(&bytes).await.fields["artist"], "Name");
    }

    #[tokio::test]
    async fn freeform_mp4_fields_are_scoped_to_the_itunes_namespace() {
        fn atom(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut v = (body.len() as u32 + 8).to_be_bytes().to_vec();
            v.extend(tag);
            v.extend(body);
            v
        }
        fn fixture(owner: &[u8]) -> Vec<u8> {
            let mut free = atom(b"mean", owner);
            free.extend(atom(b"name", b"\0\0\0\0MusicBrainz Track Id"));
            free.extend(atom(
                b"data",
                b"\0\0\0\x01\0\0\0\0a0000000-0000-4000-8000-000000000001",
            ));
            let mut meta = vec![0; 4];
            meta.extend(atom(b"ilst", &atom(b"----", &free)));
            let mut out = atom(b"ftyp", b"M4A ");
            out.extend(atom(b"mdat", &vec![0; 20_000]));
            out.extend(atom(b"moov", &atom(b"udta", &atom(b"meta", &meta))));
            out
        }
        let good = inspect(&fixture(b"\0\0\0\0com.apple.iTunes")).await;
        assert!(good.fields.contains_key("musicbrainztrackid"));
        assert!(
            inspect(&fixture(b"\0\0\0\0unrelated"))
                .await
                .fields
                .is_empty()
        );
    }
}
