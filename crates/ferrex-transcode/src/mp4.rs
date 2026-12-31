//! Reading the structure of MP4 and QuickTime files without reading the media.
//!
//! One `moov` box describes every sample. Recorders put it at the end, so it
//! is found by stepping over the media.

use crate::{
    keyframes::{KeyPoint, KeyframeIndex},
    probe::MAX_TRACKS,
    read_at::{ReadAt, exact, up_to},
};
use std::io;

#[derive(Debug, thiserror::Error)]
pub enum Mp4Error {
    #[error("the file structure is damaged: {0}")]
    Damaged(&'static str),
    #[error("the file could not be read: {0}")]
    Read(#[from] io::Error),
}

type Result<T> = std::result::Result<T, Mp4Error>;

/// Four hours at 60 frames a second need about 10 MB for each track.
const MOOV_LIMIT: u64 = 256 << 20;
const MAX_SAMPLES: u64 = 20_000_000;
/// Keyframes of a film, and lines of text in all its tracks together. Three
/// hours in which every picture is a keyframe have fewer.
const MAX_POINTS: usize = 1 << 20;
const MAX_LINES: usize = 1 << 20;
/// A track holds its tables in a box in a box in a box.
const MAX_DEPTH: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp4Track {
    /// `vide`, `soun`, `sbtl`, `text`, `subt` and so on.
    pub handler: [u8; 4],
    /// The kind of the first sample entry, such as `hvc1` or `tx3g`.
    pub sample_entry: [u8; 4],
    /// The decoder configuration of a video track: `avcC`, `hvcC` or `av1C`.
    pub config: Vec<u8>,
    /// `None` when the file describes its timing in a way that is not
    /// understood here, never a guess.
    pub keyframes: Option<KeyframeIndex>,
}

/// The tracks of an MP4 file in file order.
pub(crate) fn tracks<R: ReadAt + ?Sized>(source: &R) -> Result<Vec<Mp4Track>> {
    each_track(&moov(source)?, |tables, movie_scale| {
        let (sample_entry, config) = describe(tables.description)?;
        let keyframes = (&tables.handler == b"vide")
            .then(|| keyframes(tables, movie_scale))
            .flatten();
        Ok(Mp4Track {
            handler: tables.handler,
            sample_entry,
            config,
            keyframes,
        })
    })
}

/// For a generated edit with exactly the requested pictures and sound,
/// return the AVC configuration record. Every part of a joined track must
/// decode with the first record. A successful exit alone does not guarantee
/// this, nor that the encoder did not run out of input early.
pub(crate) fn edit_config<R: ReadAt + ?Sized>(
    source: &R,
    frames: u64,
    fps: u64,
) -> Result<Option<Vec<u8>>> {
    let mut config = None;
    let tracks = each_track(&moov(source)?, |tables, movie_scale| {
        let scale = i128::from(tables.scale);
        let Some(shift) = shift(tables.edits, tables.scale, movie_scale) else {
            return Ok(None);
        };
        let mut ticks = i128::from(shift);
        for row in rows(tables.times, 8).chunks_exact(8) {
            let step = i128::from(u32_at(row, 4).unwrap_or(0));
            if &tables.handler == b"vide"
                && (shift != 0 || step * i128::from(fps) != scale)
            {
                return Ok(None);
            }
            ticks += step * i128::from(u32_at(row, 0).unwrap_or(0));
        }
        // Audio includes the AAC encoder delay. The edit list removes it.
        if scale == 0 || ticks * i128::from(fps) != scale * i128::from(frames) {
            return Ok(None);
        }
        if &tables.handler == b"vide" {
            let (entry, record) = describe(tables.description)?;
            if &entry != b"avc1" || record.is_empty() {
                return Ok(None);
            }
            config = Some(record);
        }
        Ok(Some(tables.handler))
    })?;
    if !tracks.starts_with(&[Some(*b"vide"), Some(*b"soun")]) {
        return Ok(None);
    }
    Ok(config)
}

/// One packet of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sample {
    pub start_ms: u64,
    pub end_ms: u64,
    pub offset: u64,
    pub size: u32,
}

/// What every track with text holds, by its place in the file.
pub(crate) fn text_samples<R: ReadAt + ?Sized>(
    source: &R,
    selected: Option<u32>,
) -> Result<Vec<(u32, Vec<Sample>)>> {
    let mut found = Vec::new();
    let mut index = 0;
    let mut left = MAX_LINES;
    each_track(&moov(source)?, |tables, movie_scale| {
        let (kind, _) = describe(tables.description)?;
        if selected.is_none_or(|track| track == index)
            && TEXT_ENTRIES.contains(&&kind)
        {
            let complete = selected.is_some();
            let samples = samples(tables, movie_scale, complete, left);
            let samples = samples.unwrap_or_default();
            left -= samples.len();
            found.push((index, samples));
        }
        index += 1;
        Ok(())
    })?;
    Ok(found)
}

/// Text as MP4 files have it, and as QuickTime had it before.
pub(crate) const TEXT_ENTRIES: [&[u8; 4]; 2] = [b"tx3g", b"text"];

fn each_track<T>(
    moov: &[u8],
    mut read: impl FnMut(&Tables<'_>, u32) -> Result<T>,
) -> Result<Vec<T>> {
    let mut movie_scale = 0;
    let mut tracks = Vec::new();
    for child in boxes(moov) {
        match child? {
            (b"mvhd", body) => movie_scale = time_scale(body)?,
            (b"trak", _) if tracks.len() >= MAX_TRACKS => {
                return Err(Mp4Error::Damaged("too many tracks"));
            }
            (b"trak", body) => tracks.push(body),
            _ => {}
        }
    }
    let tracks = tracks.into_iter().map(|track| {
        let mut tables = Tables::default();
        collect(track, &mut tables, MAX_DEPTH)?;
        read(&tables, movie_scale)
    });
    tracks.collect()
}

fn moov<R: ReadAt + ?Sized>(source: &R) -> Result<Vec<u8>> {
    let mut position = 0;
    // Fragmented files repeat two boxes for each fragment; give up on those
    // long before this.
    for _ in 0..4096 {
        let header = up_to(source, position, 16)?;
        if header.len() < 8 {
            break;
        }
        let (kind, size, length) = box_header(&header)
            .ok_or(Mp4Error::Damaged("a box header is not valid"))?;
        if &kind == b"moov" {
            let size = size.filter(|size| *size <= MOOV_LIMIT);
            let size = size.ok_or(Mp4Error::Damaged("moov is too long"))?;
            return Ok(exact(
                source,
                position + length as u64,
                size as usize - length,
            )?);
        }
        let Some(next) = size.and_then(|size| position.checked_add(size))
        else {
            break;
        };
        position = next;
    }
    Err(Mp4Error::Damaged("no moov box"))
}

/// Kind, whole size and header length. A size of zero runs to the end of the
/// file and is returned as `None`.
fn box_header(bytes: &[u8]) -> Option<([u8; 4], Option<u64>, usize)> {
    let size = u64::from(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?));
    let kind = bytes.get(4..8)?.try_into().ok()?;
    let (size, header) = match size {
        0 => (None, 8),
        1 => {
            let size = bytes.get(8..16)?.try_into().ok()?;
            (Some(u64::from_be_bytes(size)), 16)
        }
        size => (Some(size), 8),
    };
    size.is_none_or(|size| size >= header as u64)
        .then_some((kind, size, header))
}

/// The boxes directly inside `bytes`.
pub(crate) fn boxes(
    bytes: &[u8],
) -> impl Iterator<Item = Result<(&[u8; 4], &[u8])>> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        // QuickTime ends some lists with four zero bytes.
        if rest.len() < 8 {
            return None;
        }
        let found = box_header(rest).and_then(|(_, size, header)| {
            let end = match size {
                Some(size) => usize::try_from(size).ok()?,
                None => rest.len(),
            };
            Some((
                rest[4..8].try_into().ok()?,
                rest.get(header..end)?,
                rest.get(end..)?,
            ))
        });
        Some(match found {
            Some((kind, body, after)) => {
                rest = after;
                Ok((kind, body))
            }
            None => {
                rest = &[];
                Err(Mp4Error::Damaged("a box overruns its parent"))
            }
        })
    })
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

fn time_scale(header: &[u8]) -> Result<u32> {
    // Version 1 stores 64-bit times before the time scale.
    let at = if header.first() == Some(&1) { 20 } else { 12 };
    u32_at(header, at)
        .filter(|scale| *scale > 0)
        .ok_or(Mp4Error::Damaged("no time scale"))
}

#[derive(Default)]
struct Tables<'a> {
    scale: u32,
    handler: [u8; 4],
    description: &'a [u8],
    times: &'a [u8],
    offsets: Option<&'a [u8]>,
    sync: Option<&'a [u8]>,
    chunk_runs: &'a [u8],
    chunks: &'a [u8],
    wide_chunks: bool,
    sizes: &'a [u8],
    edits: Option<&'a [u8]>,
}

/// `depth` says how many boxes can still lie in each other. Nothing else ends
/// a file that is made of them.
fn collect<'a>(
    bytes: &'a [u8],
    tables: &mut Tables<'a>,
    depth: usize,
) -> Result<()> {
    let Some(deeper) = depth.checked_sub(1) else {
        return Err(Mp4Error::Damaged("the boxes of a track lie too deep"));
    };
    for child in boxes(bytes) {
        let (kind, body) = child?;
        match kind {
            b"mdia" | b"minf" | b"stbl" | b"edts" => {
                collect(body, tables, deeper)?;
            }
            b"mdhd" => tables.scale = time_scale(body)?,
            // QuickTime has a second handler inside `minf` for the data.
            b"hdlr" if tables.handler == [0; 4] => {
                tables.handler = body
                    .get(8..12)
                    .and_then(|kind| kind.try_into().ok())
                    .unwrap_or_default();
            }
            b"stsd" => tables.description = body,
            b"stts" => tables.times = body,
            b"ctts" => tables.offsets = Some(body),
            b"stss" => tables.sync = Some(body),
            b"stsc" => tables.chunk_runs = body,
            b"stco" => tables.chunks = body,
            b"stsz" => tables.sizes = body,
            b"co64" => (tables.chunks, tables.wide_chunks) = (body, true),
            b"elst" => tables.edits = Some(body),
            _ => {}
        }
    }
    Ok(())
}

fn describe(description: &[u8]) -> Result<([u8; 4], Vec<u8>)> {
    let Some(Ok((kind, entry))) = description
        .get(8..)
        .and_then(|entries| boxes(entries).next())
    else {
        return Ok(Default::default());
    };
    // The fixed part of a picture's sample entry is 78 bytes long.
    let config = entry
        .get(78..)
        .into_iter()
        .flat_map(boxes)
        .map_while(Result::ok)
        .find(|(kind, _)| matches!(*kind, b"avcC" | b"hvcC" | b"av1C"))
        .map(|(_, body)| body.to_vec())
        .unwrap_or_default();
    Ok((*kind, config))
}

/// The rows of a table, which starts with their number.
fn rows(table: &[u8], width: usize) -> &[u8] {
    let rows = table.get(8..).unwrap_or_default();
    let count = u32_at(table, 4).unwrap_or(0) as usize;
    &rows[..rows.len().min(count.saturating_mul(width))]
}

/// Runs of equal values, as sample tables store them.
struct Runs<'a> {
    rows: &'a [u8],
    next: usize,
    left: u32,
    value: u32,
}

impl<'a> Runs<'a> {
    fn new(table: &'a [u8]) -> Self {
        Self {
            rows: rows(table, 8),
            next: 0,
            left: 0,
            value: 0,
        }
    }

    fn step(&mut self) -> Option<u32> {
        while self.left == 0 {
            self.left = u32_at(self.rows, self.next)?;
            self.value = u32_at(self.rows, self.next + 4)?;
            self.next += 8;
        }
        self.left -= 1;
        Some(self.value)
    }
}

/// How far composition times are moved to become presentation times. `None`
/// for files edited out of several pieces.
fn shift(edits: Option<&[u8]>, scale: u32, movie_scale: u32) -> Option<i64> {
    timing(edits, scale, movie_scale, false).map(|one| one.shift)
}

/// Restrict extracted words to a single continuously presented portion of
/// an MP4 track. In particular, media trimmed off by an edit list is not
/// dialogue that a viewer could have seen.
struct Timing {
    shift: i64,
    shown: std::ops::Range<i128>,
}

fn timing(
    edits: Option<&[u8]>,
    scale: u32,
    movie_scale: u32,
    complete: bool,
) -> Option<Timing> {
    let Some(edits) = edits else {
        return Some(Timing {
            shift: 0,
            shown: 0..i128::MAX,
        });
    };
    let wide = edits.first() == Some(&1);
    let count = u32_at(edits, 4)?;
    if complete && (count > 2 || edits[0] > 1 || movie_scale == 0) {
        return None;
    }
    let (mut delay, mut start) = (0, None);
    let mut shown = 0..0;
    for n in 0..count.min(64) as usize {
        let (length, time) = if wide {
            let at = 8 + n * 20;
            (u64_at(edits, at)?, u64_at(edits, at + 8)? as i64)
        } else {
            let at = 8 + n * 12;
            (
                u64::from(u32_at(edits, at)?),
                i64::from(u32_at(edits, at + 4)? as i32),
            )
        };
        if complete {
            let width = if wide { 20 } else { 12 };
            let speed = u32_at(edits, 8 + (n + 1) * width - 4)?;
            if speed != 1 << 16 {
                return None;
            }
        }
        let ticks = u128::from(length) * u128::from(scale);
        let divisor = u128::from(movie_scale.max(1));
        match (time, start) {
            (-1, None) => {
                if complete && (n != 0 || !ticks.is_multiple_of(divisor)) {
                    return None;
                }
                delay = i64::try_from(ticks / divisor).ok()?;
            }
            (0.., None) => {
                start = Some(time);
                let first = i128::from(delay);
                shown = first..first + i128::try_from(ticks / divisor).ok()?;
            }
            _ => return None,
        }
    }
    Some(Timing {
        shift: delay - start.unwrap_or(0),
        shown,
    })
}

fn keyframes(tables: &Tables<'_>, movie_scale: u32) -> Option<KeyframeIndex> {
    if tables.scale == 0 {
        return None;
    }
    let scale = i128::from(tables.scale);
    let shift = shift(tables.edits, tables.scale, movie_scale)?;
    let mut times = Runs::new(tables.times);
    let mut offsets = tables.offsets.map(Runs::new);
    let mut sync = tables.sync.map(|table| {
        rows(table, 4)
            .chunks_exact(4)
            .map(|entry| u32::from_be_bytes(entry.try_into().unwrap()))
            .peekable()
    });
    let mut places = Places::new(tables);
    let mut points = Vec::new();
    let mut decode = 0u64;
    for sample in 1..=MAX_SAMPLES {
        let Some(duration) = times.step() else { break };
        // Signed in version 1, and written that way by many in version 0.
        let offset = match &mut offsets {
            Some(runs) => i64::from(runs.step()? as i32),
            None => 0,
        };
        let place = places.step()?;
        let key = match &mut sync {
            Some(list) => list.next_if_eq(&(sample as u32)).is_some(),
            None => true,
        };
        if key {
            let time = decode as i128 + i128::from(offset + shift);
            if points.len() >= MAX_POINTS {
                return None;
            }
            // Keyframes before the first shown frame only prepare for it.
            if time >= 0 {
                points.push(KeyPoint {
                    time_ms: u64::try_from(time * 1000 / scale).ok()?,
                    offset_kib: place / 1024,
                });
            }
        }
        decode = decode.checked_add(u64::from(duration))?;
    }
    KeyframeIndex::new(points)
}

fn samples(
    tables: &Tables<'_>,
    movie_scale: u32,
    complete: bool,
    most: usize,
) -> Option<Vec<Sample>> {
    if complete && tables.offsets.is_some() {
        return None;
    }
    let scale = i128::from(tables.scale);
    let Timing { shift, shown } =
        timing(tables.edits, tables.scale, movie_scale, complete)?;
    let ms = |time: i128| u64::try_from(time * 1000 / scale).unwrap_or(0);
    // Selected dialogue needs an upper bound on the end, including the
    // fractional last millisecond. A clipped negative start is unusable.
    let limit = if complete { most.min(128_000) } else { most };
    // Either one size for all of them, or a list that follows their number.
    let size = |n: usize| match u32_at(tables.sizes, 4)? {
        0 => u32_at(tables.sizes, 12 + n * 4),
        all => Some(all),
    };
    let mut times = Runs::new(tables.times);
    let mut places = Places::new(tables);
    let mut samples = Vec::new();
    let mut time = i128::from(shift);
    // The chunk of the last one, and how much of it has been passed.
    let (mut chunk, mut passed) = (0, 0);
    while let Some(duration) = times.step().filter(|_| scale > 0) {
        let place = places.step()?;
        if places.chunk != chunk {
            (chunk, passed) = (places.chunk, 0);
        }
        if samples.len() >= limit {
            return None;
        }
        let end = time + i128::from(duration);
        let size = size(samples.len())?;
        samples.push(Sample {
            start_ms: ms(time),
            end_ms: if !complete {
                ms(end)
            } else if duration == 0 || time < shown.start || end > shown.end {
                0
            } else {
                ((end * 1000 + scale - 1) / scale).try_into().ok()?
            },
            offset: place.checked_add(passed)?,
            size,
        });
        passed += u64::from(size);
        time = end;
    }
    Some(samples)
}

/// The chunk each sample is in, in sample order.
struct Places<'a> {
    runs: &'a [u8],
    chunks: &'a [u8],
    wide: bool,
    run: usize,
    chunk: u32,
    left: u32,
    position: u64,
}

impl<'a> Places<'a> {
    fn new(tables: &Tables<'a>) -> Self {
        Self {
            runs: rows(tables.chunk_runs, 12),
            chunks: rows(tables.chunks, if tables.wide_chunks { 8 } else { 4 }),
            wide: tables.wide_chunks,
            run: 0,
            chunk: 0,
            left: 0,
            position: 0,
        }
    }

    fn step(&mut self) -> Option<u64> {
        while self.left == 0 {
            self.chunk += 1;
            while u32_at(self.runs, (self.run + 1) * 12)
                .is_some_and(|first| first <= self.chunk)
            {
                self.run += 1;
            }
            self.left = u32_at(self.runs, self.run * 12 + 4)?;
            let index = self.chunk as usize - 1;
            self.position = if self.wide {
                u64_at(self.chunks, index * 8)?
            } else {
                u64::from(u32_at(self.chunks, index * 4)?)
            };
        }
        self.left -= 1;
        Some(self.position)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn box_bytes(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut bytes = (body.len() as u32 + 8).to_be_bytes().to_vec();
        bytes.extend(kind);
        bytes.extend(body);
        bytes
    }

    #[test]
    fn boxes_in_boxes_come_to_an_end() {
        // Eight bytes each are enough to lead down as far as anybody likes.
        let boxes = (1..=200_000_u32).rev().map(|left| left * 8);
        let nested: Vec<u8> = boxes
            .flat_map(|size| [size.to_be_bytes(), *b"mdia"].concat())
            .collect();
        let found = collect(&nested, &mut Tables::default(), MAX_DEPTH);
        assert!(matches!(found, Err(Mp4Error::Damaged(_))));
    }

    fn table(kind: &[u8; 4], entries: &[u32], width: usize) -> Vec<u8> {
        let mut body = vec![0; 4];
        body.extend(((entries.len() / width) as u32).to_be_bytes());
        body.extend(entries.iter().flat_map(|entry| entry.to_be_bytes()));
        box_bytes(kind, &body)
    }

    fn header(scale: u32) -> Vec<u8> {
        [vec![0; 12], scale.to_be_bytes().to_vec(), vec![0; 84]].concat()
    }

    /// Ten frames at 25 per second: keyframes at the first and sixth, two
    /// frames of reordering hidden by an edit, two chunks.
    fn film(edits: &[u32]) -> Vec<u8> {
        let mut entry = vec![0; 78];
        entry.extend(box_bytes(b"avcC", &[1, 77, 64, 31]));
        let mut description = vec![0, 0, 0, 0, 0, 0, 0, 1];
        description.extend(box_bytes(b"avc1", &entry));
        let samples = [
            box_bytes(b"stsd", &description),
            table(b"stts", &[10, 10_000], 2),
            table(b"ctts", &[10, 20_000], 2),
            table(b"stss", &[1, 6], 1),
            table(b"stsc", &[1, 4, 1, 2, 6, 1], 3),
            table(b"stco", &[2048, 1 << 20], 1),
        ]
        .concat();
        let mut handler = vec![0; 8];
        handler.extend(b"vide");
        let media = [
            box_bytes(b"mdhd", &header(250_000)),
            box_bytes(b"hdlr", &handler),
            box_bytes(b"minf", &box_bytes(b"stbl", &samples)),
        ]
        .concat();
        let track = [
            box_bytes(b"edts", &table(b"elst", edits, 3)),
            box_bytes(b"mdia", &media),
        ]
        .concat();
        let movie = [
            box_bytes(b"mvhd", &header(1000)),
            box_bytes(b"trak", &track),
        ]
        .concat();
        [
            box_bytes(b"ftyp", b"isom"),
            box_bytes(b"mdat", &[0; 3000]),
            box_bytes(b"moov", &movie),
        ]
        .concat()
    }

    fn times(file: &[u8]) -> Option<Vec<(u64, u64)>> {
        let track = tracks(file).unwrap().remove(0);
        assert_eq!(&track.sample_entry, b"avc1");
        assert_eq!(track.config, [1, 77, 64, 31]);
        track.keyframes.map(|index| {
            index
                .points()
                .iter()
                .map(|point| (point.time_ms, point.offset_kib))
                .collect()
        })
    }

    #[test]
    fn dialogue_drops_trimmed_media_and_rounds_timing_outward() {
        let edit =
            table(b"elst", &[1000, u32::MAX, 1 << 16, 300, 2002, 1 << 16], 3);
        let positions = table(b"stco", &[1024], 1);
        let chunks = table(b"stsc", &[1, 6, 1], 3);
        let times = table(b"stts", &[6, 1001], 2);
        let mut tables = Tables {
            scale: 10_000,
            sizes: &[0, 0, 0, 0, 0, 0, 0, 10, 0, 0, 0, 6],
            times: &times[8..],
            chunks: &positions[8..],
            chunk_runs: &chunks[8..],
            edits: Some(&edit[8..]),
            ..Tables::default()
        };
        let words = samples(&tables, 1000, true, MAX_LINES).unwrap();
        assert_eq!(words.len(), 6);
        assert_eq!(
            words.iter().map(|s| s.end_ms).collect::<Vec<_>>(),
            [0, 0, 1101, 1201, 0, 0]
        );
        assert_eq!(words[2].start_ms, 1000);
        assert_eq!(words[2].offset, 1044);
        // No inexact guesses when the text track itself changes speed.
        let fast = table(b"elst", &[300, 0, 2 << 16], 3);
        tables.edits = Some(&fast[8..]);
        assert!(samples(&tables, 1000, true, MAX_LINES).is_none());
    }

    #[test]
    fn keyframe_times_follow_edits_and_reordering() {
        // Closer together than the index keeps, so only the first survives.
        assert_eq!(times(&film(&[400, 20_000, 0x1_0000])).unwrap(), [(0, 2)]);
        // A delayed start moves everything.
        assert_eq!(
            times(&film(&[1500, u32::MAX, 0x1_0000, 400, 20_000, 0x1_0000]))
                .unwrap(),
            [(1500, 2)]
        );
        // A keyframe before the first shown frame is not an entry point.
        assert_eq!(
            times(&film(&[200, 60_000, 0x1_0000])).unwrap(),
            [(40, 1024)]
        );
        // Several pieces edited together are left to a slower method.
        assert_eq!(
            times(&film(&[100, 20_000, 0x1_0000, 100, 90_000, 0x1_0000])),
            None
        );
    }

    #[test]
    fn damaged_files_are_refused_without_trusting_their_lengths() {
        let film = film(&[400, 20_000, 0x1_0000]);
        for cut in 0..film.len() {
            let _ = tracks(&film[..cut]);
        }
        for at in 0..film.len() {
            let mut broken = film.clone();
            broken[at] ^= 0xff;
            let _ = tracks(&broken[..]);
        }
        let mut huge = box_bytes(b"ftyp", b"isom");
        huge.extend([0xff, 0xff, 0xff, 0xff]);
        huge.extend(b"moov");
        assert!(tracks(&huge[..]).is_err());
    }
}
