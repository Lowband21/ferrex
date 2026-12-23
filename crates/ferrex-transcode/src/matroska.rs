//! Reading the structure of Matroska and WebM files without reading the media.
//!
//! The headers sit at the start and point to the index ("cues"), so both take
//! a handful of small reads. Every length comes from the file and is checked
//! before it is believed.

use crate::{
    keyframes::{KeyPoint, KeyframeIndex},
    read_at::{ReadAt, exact, up_to},
};
use std::io;

#[derive(Debug, thiserror::Error)]
pub enum MatroskaError {
    #[error("not a Matroska file")]
    NotMatroska,
    #[error("the file structure is damaged: {0}")]
    Damaged(&'static str),
    #[error("the file could not be read: {0}")]
    Read(#[from] io::Error),
}

type Result<T> = std::result::Result<T, MatroskaError>;

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const INFO: u32 = 0x1549_A966;
const TRACKS: u32 = 0x1654_AE6B;
const CUES: u32 = 0x1C53_BB6B;
const ATTACHMENTS: u32 = 0x1941_A469;
const CLUSTER: u32 = 0x1F43_B675;

/// Attached fonts live in their own element, so the track list stays small.
const HEADER_LIMIT: u64 = 16 << 20;
const INDEX_LIMIT: u64 = 64 << 20;
const MAX_ENTRIES: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
    Metadata,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub number: u64,
    pub kind: TrackKind,
    /// Such as `V_MPEGH/ISO/HEVC` or `S_TEXT/UTF8`.
    pub codec: String,
    /// The decoder configuration, or the header of a styled subtitle track.
    pub private: Vec<u8>,
    pub compression: Compression,
}

/// How the packets of one track are stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compression {
    None,
    Zlib,
    /// Bytes every packet starts with, left out of the file.
    HeaderStripping(Vec<u8>),
    /// Encrypted, or compressed in a way FFmpeg does not read either.
    Unsupported,
}

/// One line of the file's index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexEntry {
    pub track: u64,
    /// Nanoseconds from the start of the segment.
    pub time_ns: u64,
    /// Where the cluster holding the packet starts, from the start of the file.
    pub cluster: u64,
    /// Where the packet starts inside that cluster's contents.
    pub relative: Option<u64>,
    pub duration_ns: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matroska {
    pub timestamp_scale: u64,
    pub tracks: Vec<Track>,
    segment: u64,
    cues: Option<u64>,
    attachments: Option<u64>,
}

impl Matroska {
    pub(crate) fn open<R: ReadAt + ?Sized>(source: &R) -> Result<Self> {
        let header = element(source, 0)?.ok_or(MatroskaError::NotMatroska)?;
        if header.id != EBML {
            return Err(MatroskaError::NotMatroska);
        }
        let segment = element(source, header.end()?)?
            .filter(|element| element.id == SEGMENT)
            .ok_or(MatroskaError::NotMatroska)?
            .body;

        let mut found = Found::default();
        let mut position = segment;
        // Far more top-level elements than any writer puts before the media.
        for _ in 0..256 {
            let Some(element) = element(source, position)? else {
                break;
            };
            if element.id == CLUSTER {
                break;
            }
            found.note(element.id, position);
            if element.id == SEEK_HEAD {
                for (id, target) in seek_head(&element.read(source)?)? {
                    if let Some(position) = segment.checked_add(target) {
                        found.note(id, position);
                    }
                }
            }
            let Ok(end) = element.end() else { break };
            position = end;
        }

        let tracks = found
            .tracks
            .ok_or(MatroskaError::Damaged("no track list"))?;
        let tracks = tracks_from(&expect(source, tracks, TRACKS)?)?;
        let timestamp_scale = match found.info {
            Some(position) => children(&expect(source, position, INFO)?)
                .find_map(|child| match child {
                    Ok((0x2AD7B1, value)) => Some(number(value)),
                    _ => None,
                })
                .filter(|scale| *scale > 0),
            None => None,
        }
        .unwrap_or(1_000_000);
        Ok(Self {
            timestamp_scale,
            tracks,
            segment,
            cues: found.cues,
            attachments: found.attachments,
        })
    }

    /// The track FFmpeg calls stream `index`. It numbers tracks in file
    /// order and leaves out kinds it does not know.
    pub fn stream(&self, index: u32) -> Option<&Track> {
        self.tracks
            .iter()
            .filter(|track| {
                track.kind != TrackKind::Other && !track.codec.is_empty()
            })
            .nth(index as usize)
    }

    pub fn has_attachments(&self) -> bool {
        self.attachments.is_some()
    }

    /// Every indexed packet, in file order. Empty when there is no index.
    pub(crate) fn index<R: ReadAt + ?Sized>(
        &self,
        source: &R,
    ) -> Result<Vec<IndexEntry>> {
        let Some(position) = self.cues else {
            return Ok(Vec::new());
        };
        let cues = expect(source, position, CUES)?;
        let mut entries = Vec::new();
        for point in children(&cues) {
            let (0xBB, point) = point? else { continue };
            let mut time = 0;
            for field in children(point) {
                match field? {
                    (0xB3, value) => time = number(value),
                    (0xB7, value) => entries.push(self.entry(time, value)?),
                    _ => {}
                }
            }
            if entries.len() > MAX_ENTRIES {
                return Err(MatroskaError::Damaged("the index is too long"));
            }
        }
        Ok(entries)
    }

    fn entry(&self, time: u64, bytes: &[u8]) -> Result<IndexEntry> {
        let scale = self.timestamp_scale;
        let mut entry = IndexEntry {
            track: 0,
            time_ns: time.saturating_mul(scale),
            cluster: 0,
            relative: None,
            duration_ns: None,
        };
        for field in children(bytes) {
            match field? {
                (0xF7, value) => entry.track = number(value),
                (0xF1, value) => {
                    entry.cluster = self.segment.saturating_add(number(value));
                }
                (0xF0, value) => entry.relative = Some(number(value)),
                (0xB2, value) => {
                    entry.duration_ns =
                        Some(number(value).saturating_mul(scale));
                }
                _ => {}
            }
        }
        Ok(entry)
    }
}

/// The keyframes of one video track, from an index already read.
pub(crate) fn keyframes(
    entries: &[IndexEntry],
    track: u64,
) -> Option<KeyframeIndex> {
    KeyframeIndex::new(
        entries
            .iter()
            .filter(|entry| entry.track == track)
            .map(|entry| KeyPoint {
                time_ms: entry.time_ns / 1_000_000,
                offset_kib: entry.cluster / 1024,
            })
            .collect(),
    )
}

#[derive(Default)]
struct Found {
    info: Option<u64>,
    tracks: Option<u64>,
    cues: Option<u64>,
    attachments: Option<u64>,
}

impl Found {
    fn note(&mut self, id: u32, position: u64) {
        let slot = match id {
            INFO => &mut self.info,
            TRACKS => &mut self.tracks,
            CUES => &mut self.cues,
            ATTACHMENTS => &mut self.attachments,
            _ => return,
        };
        slot.get_or_insert(position);
    }
}

/// An element's header: its contents run from `body` for `size` bytes, or to
/// the end of its parent when the writer did not know the size.
#[derive(Debug, Clone, Copy)]
struct Element {
    id: u32,
    size: Option<u64>,
    body: u64,
}

impl Element {
    fn end(self) -> Result<u64> {
        self.size
            .and_then(|size| self.body.checked_add(size))
            .ok_or(MatroskaError::Damaged("an element has no length"))
    }

    fn read<R: ReadAt + ?Sized>(self, source: &R) -> Result<Vec<u8>> {
        let limit = if self.id == CUES {
            INDEX_LIMIT
        } else {
            HEADER_LIMIT
        };
        let size = self
            .size
            .filter(|size| *size <= limit)
            .ok_or(MatroskaError::Damaged("an element is too long"))?;
        Ok(exact(source, self.body, size as usize)?)
    }
}

/// The element at `position`, or `None` at the end of the file.
fn element<R: ReadAt + ?Sized>(
    source: &R,
    position: u64,
) -> Result<Option<Element>> {
    let bytes = up_to(source, position, 12)?;
    if bytes.is_empty() {
        return Ok(None);
    }
    let (id, size, header) = element_header(&bytes)
        .ok_or(MatroskaError::Damaged("an element header is not valid"))?;
    Ok(Some(Element {
        id,
        size,
        body: position + header as u64,
    }))
}

fn expect<R: ReadAt + ?Sized>(
    source: &R,
    position: u64,
    id: u32,
) -> Result<Vec<u8>> {
    element(source, position)?
        .filter(|element| element.id == id)
        .ok_or(MatroskaError::Damaged("an index position is wrong"))?
        .read(source)
}

fn element_header(bytes: &[u8]) -> Option<(u32, Option<u64>, usize)> {
    let first = *bytes.first()?;
    let id_length = first.leading_zeros() as usize + 1;
    if id_length > 4 {
        return None;
    }
    let id = bytes
        .get(..id_length)?
        .iter()
        .fold(0, |id, byte| id << 8 | u32::from(*byte));
    let first = *bytes.get(id_length)?;
    let size_length = first.leading_zeros() as usize + 1;
    if size_length > 8 {
        return None;
    }
    let digits = bytes.get(id_length..id_length + size_length)?;
    let mask = (1u64 << (7 * size_length)) - 1;
    let size = digits
        .iter()
        .fold(0u64, |size, byte| size << 8 | u64::from(*byte))
        & mask;
    Some((id, (size != mask).then_some(size), id_length + size_length))
}

/// The elements directly inside `bytes`.
fn children(bytes: &[u8]) -> impl Iterator<Item = Result<(u32, &[u8])>> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let child = element_header(rest).and_then(|(id, size, header)| {
            let end = header.checked_add(usize::try_from(size?).ok()?)?;
            Some((id, rest.get(header..end)?, rest.get(end..)?))
        });
        Some(match child {
            Some((id, body, after)) => {
                rest = after;
                Ok((id, body))
            }
            None => {
                rest = &[];
                Err(MatroskaError::Damaged("an element overruns its parent"))
            }
        })
    })
}

fn number(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .take(8)
        .fold(0, |value, byte| value << 8 | u64::from(*byte))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim_end_matches('\0')
        .to_owned()
}

fn seek_head(bytes: &[u8]) -> Result<Vec<(u32, u64)>> {
    let mut targets = Vec::new();
    for seek in children(bytes) {
        let (0x4DBB, seek) = seek? else { continue };
        let (mut id, mut position) = (0, None);
        for field in children(seek) {
            match field? {
                (0x53AB, value) => id = number(value) as u32,
                (0x53AC, value) => position = Some(number(value)),
                _ => {}
            }
        }
        targets.extend(position.map(|position| (id, position)));
    }
    Ok(targets)
}

fn tracks_from(bytes: &[u8]) -> Result<Vec<Track>> {
    let mut tracks = Vec::new();
    for entry in children(bytes) {
        let (0xAE, entry) = entry? else { continue };
        let mut track = Track {
            number: 0,
            kind: TrackKind::Other,
            codec: String::new(),
            private: Vec::new(),
            compression: Compression::None,
        };
        for field in children(entry) {
            match field? {
                (0xD7, value) => track.number = number(value),
                (0x83, value) => {
                    track.kind = match number(value) {
                        1 => TrackKind::Video,
                        2 => TrackKind::Audio,
                        17 => TrackKind::Subtitle,
                        33 => TrackKind::Metadata,
                        _ => TrackKind::Other,
                    }
                }
                (0x86, value) => track.codec = text(value),
                (0x63A2, value) => track.private = value.to_vec(),
                (0x6D80, value) => track.compression = compression(value)?,
                _ => {}
            }
        }
        tracks.push(track);
    }
    Ok(tracks)
}

/// The one encoding files use in practice. A second one, or one that also
/// covers the decoder configuration, is not something to guess about.
fn compression(bytes: &[u8]) -> Result<Compression> {
    let mut found = None;
    for encoding in children(bytes) {
        let (0x6240, encoding) = encoding? else {
            continue;
        };
        if found.is_some() {
            return Ok(Compression::Unsupported);
        }
        let mut scope = 1;
        let mut settings = Vec::new();
        let mut algorithm = 0;
        for field in children(encoding) {
            match field? {
                (0x5032, value) => scope = number(value),
                (0x5033, value) if number(value) != 0 => {
                    return Ok(Compression::Unsupported);
                }
                (0x5034, value) => {
                    for setting in children(value) {
                        match setting? {
                            (0x4254, value) => algorithm = number(value),
                            (0x4255, value) => settings = value.to_vec(),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        found = Some(match (algorithm, scope) {
            (0, 1) => Compression::Zlib,
            (3, 1) => Compression::HeaderStripping(settings),
            _ => Compression::Unsupported,
        });
    }
    Ok(found.unwrap_or(Compression::None))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// One element, its size written in eight bytes as most muxers do.
    pub(crate) fn element_bytes(id: u32, body: &[u8]) -> Vec<u8> {
        let id = id.to_be_bytes();
        let start = id.iter().position(|byte| *byte != 0).unwrap();
        let mut bytes = id[start..].to_vec();
        bytes.push(1);
        bytes.extend(&(body.len() as u64).to_be_bytes()[1..]);
        bytes.extend(body);
        bytes
    }

    fn uint(id: u32, value: u64) -> Vec<u8> {
        element_bytes(id, &value.to_be_bytes())
    }

    fn track(number: u64, kind: u64, codec: &str, extra: &[u8]) -> Vec<u8> {
        element_bytes(
            0xAE,
            &[
                uint(0xD7, number),
                uint(0x83, kind),
                element_bytes(0x86, codec.as_bytes()),
                extra.to_vec(),
            ]
            .concat(),
        )
    }

    fn cue(time: u64, places: &[Vec<u8>]) -> Vec<u8> {
        element_bytes(0xBB, &[uint(0xB3, time), places.concat()].concat())
    }

    fn place(track: u64, cluster: u64, extra: &[u8]) -> Vec<u8> {
        element_bytes(
            0xB7,
            &[uint(0xF7, track), uint(0xF1, cluster), extra.to_vec()].concat(),
        )
    }

    /// A film with its index at the end, as muxers write it.
    pub(crate) fn film() -> Vec<u8> {
        let compressed = element_bytes(
            0x6D80,
            &element_bytes(
                0x6240,
                &element_bytes(
                    0x5034,
                    &[uint(0x4254, 3), element_bytes(0x4255, b"\x01\x02")]
                        .concat(),
                ),
            ),
        );
        let info = element_bytes(INFO, &uint(0x2AD7B1, 1_000_000));
        let tracks = element_bytes(
            TRACKS,
            &[
                track(
                    7,
                    1,
                    "V_MPEG4/ISO/AVC",
                    &element_bytes(0x63A2, &[1, 100, 0, 40]),
                ),
                track(2, 2, "A_AC3", &[]),
                track(9, 32, "B_VOBBTN", &[]),
                track(3, 17, "S_TEXT/UTF8", &compressed),
            ]
            .concat(),
        );
        let clusters = element_bytes(CLUSTER, &[0; 4096]);
        let head_length = element_bytes(
            SEEK_HEAD,
            &element_bytes(
                0x4DBB,
                &[element_bytes(0x53AB, &[0; 4]), uint(0x53AC, 0)].concat(),
            ),
        )
        .len();
        let cues_at =
            (head_length + info.len() + tracks.len() + clusters.len()) as u64;
        let head = element_bytes(
            SEEK_HEAD,
            &element_bytes(
                0x4DBB,
                &[
                    element_bytes(0x53AB, &CUES.to_be_bytes()),
                    uint(0x53AC, cues_at),
                ]
                .concat(),
            ),
        );
        assert_eq!(head.len(), head_length);
        let cues = element_bytes(
            CUES,
            &[
                cue(0, &[place(7, 1000, &[])]),
                cue(
                    2500,
                    &[place(
                        3,
                        1000,
                        &[uint(0xF0, 77), uint(0xB2, 1800)].concat(),
                    )],
                ),
                cue(5005, &[place(7, 9000, &[])]),
            ]
            .concat(),
        );
        let segment = [head, info, tracks, clusters, cues].concat();
        [element_bytes(EBML, &[]), element_bytes(SEGMENT, &segment)].concat()
    }

    #[test]
    fn reads_tracks_and_the_index_through_the_seek_table() {
        let film = film();
        let file = Matroska::open(&film[..]).unwrap();
        assert_eq!(file.tracks.len(), 4);
        let video = file.stream(0).unwrap();
        assert_eq!(video.kind, TrackKind::Video);
        assert_eq!(
            (video.number, &video.private[..]),
            (7, &[1, 100, 0, 40][..])
        );
        // A kind FFmpeg skips lies between the sound and the subtitles.
        let subtitles = file.stream(2).unwrap();
        assert_eq!(subtitles.kind, TrackKind::Subtitle);
        assert_eq!(
            subtitles.compression,
            Compression::HeaderStripping(vec![1, 2])
        );
        assert!(file.stream(3).is_none());

        let entries = file.index(&film[..]).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[1].relative, Some(77));
        assert_eq!(entries[1].duration_ns, Some(1_800_000_000));
        let points = keyframes(&entries, 7).unwrap();
        assert_eq!(
            points
                .points()
                .iter()
                .map(|p| p.time_ms)
                .collect::<Vec<_>>(),
            [0, 5005]
        );
        assert_eq!(keyframes(&entries, 2), None);
    }

    #[test]
    fn damaged_files_are_refused_without_trusting_their_lengths() {
        let film = film();
        for cut in 0..film.len() {
            // Never panics, never reads past the end.
            if let Ok(file) = Matroska::open(&film[..cut]) {
                let _ = file.index(&film[..cut]);
            }
        }
        assert!(matches!(
            Matroska::open(&b"RIFF....AVI LIST"[..]),
            Err(MatroskaError::NotMatroska | MatroskaError::Damaged(_))
        ));
        let mut huge = element_bytes(EBML, &[]);
        huge.extend(SEGMENT.to_be_bytes());
        huge.extend([0xff]);
        huge.extend(TRACKS.to_be_bytes());
        huge.extend([0x01, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
        assert!(matches!(
            Matroska::open(&huge[..]),
            Err(MatroskaError::Damaged(_))
        ));
    }
}
