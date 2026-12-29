//! A reusable edge window. Compare one episode with a bounded number of
//! already extracted peers. A repeated song can explain an observation even
//! when new pictures or dialogue veto a jump on this cut.
use super::{
    Error, Placement, Role, Theme, Tracks,
    decode::{self, Frames, MAX_FPS},
    interior, window,
};
use crate::{
    alignment::{
        recurring::{aligned, close},
        signatures::{PICTURE_BYTES, Picture, SOUND_MS, Sound},
    },
    tools::Tools,
};
use flate2::{
    Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder,
};
use std::{fs::File, io::Write, ops::Range};
use tokio::sync::Semaphore;

#[cfg(test)]
mod tests;

pub(super) const WINDOW: u64 = 240_000;
const MAGIC: &[u8] = b"FEW1";
const FRAME_SIZE: usize = 55; // u32 PTS and 51 descriptor bytes
const SAMPLE_SIZE: usize = 7;
const MAX_CHECKS: usize = 8;
const MAX_RAW: usize = 1_500_000;
/// Hard bound per compressed window, including its recipe and stream set.
pub const MAX_FEATURE_BYTES: usize = 2 << 20;
static COMPARISONS: Semaphore = Semaphore::const_new(1);

struct Features {
    role: Role,
    duration: u64,
    tracks: Tracks,
    language: Option<String>,
    reliable: bool,
    data: Frames<Picture>,
}

impl Features {
    fn pack(&self) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::with_capacity(
            64 + self.data.times.len() * FRAME_SIZE
                + self.data.sound.len() * SAMPLE_SIZE,
        );
        bytes.extend_from_slice(MAGIC);
        bytes.push(match self.role {
            Role::Opening => 0,
            Role::Ending => 1,
        });
        bytes.push(u8::from(self.reliable));
        for value in [
            self.duration as u32,
            self.tracks.video,
            self.tracks.audio.ok_or(Error::Unsupported)?,
            self.data.audio_start,
            self.data.times.len() as u32,
            self.data.sound.len() as u32,
        ] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let language = self.language.as_deref().unwrap_or("");
        bytes.push(language.len() as u8);
        bytes.extend_from_slice(language.as_bytes());
        for (at, picture) in self.data.times.iter().zip(&self.data.video) {
            bytes.extend_from_slice(&at.to_le_bytes());
            picture.pack(&mut bytes);
        }
        for sample in &self.data.sound {
            sample.pack(&mut bytes);
        }
        if bytes.len() > MAX_RAW {
            return Err(Error::TooLarge);
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&bytes).map_err(|_| Error::Failed)?;
        encoder.finish().map_err(|_| Error::Failed)
    }

    /// The cache is disposable. Check compression integrity, version, lengths
    /// and timing before any comparison or allocation based on stored counts.
    fn unpack(input: &[u8]) -> Option<Self> {
        if input.len() > MAX_FEATURE_BYTES {
            return None;
        }
        let mut bytes = Vec::with_capacity(MAX_RAW + 1);
        let mut decoder = Decompress::new(true);
        let status = decoder
            .decompress_vec(input, &mut bytes, FlushDecompress::Finish)
            .ok()?;
        if status != Status::StreamEnd
            || decoder.total_in() != input.len() as u64
            || bytes.len() > MAX_RAW
        {
            return None;
        }
        let header = bytes.strip_prefix(MAGIC)?;
        let role = match header.first()? {
            0 => Role::Opening,
            1 => Role::Ending,
            _ => return None,
        };
        let reliable = match header.get(1)? {
            0 => false,
            1 => true,
            _ => return None,
        };
        let number = |bytes: &[u8]| {
            Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
        };
        let field = |i: usize| number(header.get(2 + i * 4..)?);
        let duration = u64::from(field(0)?);
        let tracks = Tracks {
            video: field(1)?,
            audio: Some(field(2)?),
        };
        let audio_start = field(3)?;
        let frames = field(4)? as usize;
        let ticks = field(5)? as usize;
        let extent = window(duration, role, WINDOW).ok()?;
        let length = (extent.end - extent.start) as usize;
        let lang_len = usize::from(*header.get(26)?);
        if lang_len > 16
            || tracks.audio == Some(tracks.video)
            || frames == 0
            || frames > length * MAX_FPS / 1000 + 2
            || ticks == 0
            || ticks > length.div_ceil(SOUND_MS) + 1
            || !extent.contains(&u64::from(audio_start))
            || u64::from(audio_start) + ((ticks - 1) * SOUND_MS) as u64
                > extent.end + 3
        {
            return None;
        }
        let language =
            std::str::from_utf8(header.get(27..27 + lang_len)?).ok()?;
        let language = (!language.is_empty()).then(|| language.to_owned());
        let data = header.get(27 + lang_len..)?;
        if data.len() != frames * FRAME_SIZE + ticks * SAMPLE_SIZE {
            return None;
        }
        let (pictures, samples) = data.split_at(frames * FRAME_SIZE);
        let mut times = Vec::with_capacity(frames);
        let mut video = Vec::with_capacity(frames);
        for frame in pictures.chunks_exact(FRAME_SIZE) {
            let at = number(frame)?;
            if !extent.contains(&u64::from(at))
                || times.last().is_some_and(|&prior| prior >= at)
            {
                return None;
            }
            times.push(at);
            video.push(Picture::unpack(&frame[4..])?);
        }
        let sound = samples
            .chunks_exact(SAMPLE_SIZE)
            .map(Sound::unpack)
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            role,
            duration,
            tracks,
            language,
            reliable,
            // Cached theme windows never claim complete terminal coverage.
            data: Frames {
                times,
                video,
                sound,
                audio_start,
                video_end: 0,
            },
        })
    }

    fn absolute(&self, relative: Range<u64>) -> Option<Range<u64>> {
        let origin = u64::from(self.data.audio_start);
        let span = origin + relative.start..origin + relative.end;
        let edge = window(self.duration, self.role, WINDOW).ok()?;
        let finish = origin + (self.data.sound.len() * SOUND_MS) as u64;
        // An artificial window or truncated stream cannot supply an endpoint.
        if span.start < edge.start
            || span.end > edge.end
            || (span.start <= origin + 1_000 && origin > 150)
            || (span.end + 1_000 >= finish && finish + 150 < self.duration)
            || (edge.start > 0 && span.start <= edge.start + 1_000)
            || (edge.end < self.duration && span.end + 1_000 >= edge.end)
        {
            return None;
        }
        Some(span)
    }
}

/// Decode once per edge and source version. The caller binds the returned
/// opaque bytes to that observation and discards them when it changes.
pub(super) async fn extract(
    tools: &Tools,
    file: &File,
    duration_ms: u64,
    role: Role,
    input: &decode::Input,
) -> Result<Vec<u8>, Error> {
    let extent = window(duration_ms, role, WINDOW)?;
    if extent.end - extent.start < 40_000 {
        return Err(Error::Unsupported);
    }
    if input.tracks.audio.is_none() {
        return Err(Error::Unsupported);
    }
    let data = decode::read::<PICTURE_BYTES, _>(
        tools,
        file,
        input.tracks,
        &extent,
        &decode::scale(32, 24),
        Picture::read,
    )
    .await?;
    if data.sound.is_empty() {
        return Err(Error::Unsupported);
    }
    let input = input.clone();
    tokio::task::spawn_blocking(move || encode(duration_ms, role, &input, data))
        .await
        .map_err(|_| Error::Failed)?
}

pub(super) fn encode(
    duration_ms: u64,
    role: Role,
    input: &decode::Input,
    data: Frames<Picture>,
) -> Result<Vec<u8>, Error> {
    Features {
        role,
        duration: duration_ms,
        tracks: input.tracks,
        language: input.language.clone(),
        reliable: input.single_mix && !input.hdr,
        data,
    }
    .pack()
}

struct Pair {
    target: Range<u64>,
    reference: Range<u64>,
}

fn locate(a: &Features, b: &Features) -> Option<Pair> {
    if a.role != b.role {
        return None;
    }
    let (x, y) = aligned(&a.data.sound, &b.data.sound)?;
    Some(Pair {
        target: a.absolute(x)?,
        reference: b.absolute(y)?,
    })
}

fn frames(times: &[u32], span: &Range<u64>) -> Range<usize> {
    let at = |ms| times.partition_point(|&t| u64::from(t) < ms);
    at(span.start)..at(span.end)
}

fn pictures_match(
    a: &Frames<Picture>,
    b: &Frames<Picture>,
    left: &Range<u64>,
    right: &Range<u64>,
) -> bool {
    let source = frames(&a.times, left);
    let dest = frames(&b.times, right);
    if source.is_empty() || dest.is_empty() {
        return false;
    }
    let mut prior = left.start;
    let mut j = dest.start;
    let mut textured = 0;
    let mut changes = 0;
    let mut last_change = left.start;
    let mut anchor = source.start;
    for i in source.clone() {
        let at = u64::from(a.times[i]);
        if at - prior > 150 {
            return false;
        }
        prior = at;
        let expected = right.start + (at - left.start);
        while j + 1 < dest.end && u64::from(b.times[j + 1]) <= expected {
            j += 1;
        }
        let image = &a.video[i];
        let matched = (j..(j + 2).min(dest.end)).any(|k| {
            u64::from(b.times[k]).abs_diff(expected) <= 75
                && image.same_content(&b.video[k])
        });
        if !matched {
            return false;
        }
        textured += usize::from(image.textured());
        if at >= last_change + 500 {
            changes += usize::from(image.distance(&a.video[anchor]) > 15);
            last_change = at;
            anchor = i;
        }
    }
    // Repeated silence, static cards, fades and slates have no motion vote.
    left.end - prior <= 150
        && textured * 5 >= source.len()
        && changes >= ((left.end - left.start) / 8_000) as usize
}

fn sound_matches(
    a: &Frames<Picture>,
    b: &Frames<Picture>,
    left: &Range<u64>,
    right: &Range<u64>,
) -> bool {
    let tick = SOUND_MS as u64;
    // Include both partially covered ticks. A frame-aligned landing can
    // sit anywhere in the middle of an audio record.
    let first = ((left.start - u64::from(a.audio_start)) / tick) as usize;
    let start = ((right.start - u64::from(b.audio_start)) / tick) as usize;
    let last = (left.end - u64::from(a.audio_start)).div_ceil(tick) as usize;
    let length = last - first;
    if first + length > a.sound.len() || start + length > b.sound.len() {
        return false;
    }
    // Even a brief new audible event during an otherwise identical section
    // blocks transfer. The coarse run finder tolerates such interruptions.
    (0..length).all(|i| {
        let sample = a.sound[first + i];
        let j = start + i;
        b.sound[j.saturating_sub(1)..(j + 2).min(b.sound.len())]
            .iter()
            .any(|other| {
                sample.audible() == other.audible()
                    && sample.distance(other) <= 64
            })
    })
}

fn verify(a: &Features, b: &Features, pair: &Pair, span: &Range<u64>) -> bool {
    if !a.reliable
        || !b.reliable
        || a.language != b.language
        || span.start < pair.target.start
        || span.end > pair.target.end
    {
        return false;
    }
    let map = |at| pair.reference.start + (at - pair.target.start);
    let other = map(span.start)..map(span.end);
    pictures_match(&a.data, &b.data, span, &other)
        && pictures_match(&b.data, &a.data, &other, span)
        && sound_matches(&a.data, &b.data, span, &other)
        && sound_matches(&b.data, &a.data, &other, span)
}

struct Witness {
    index: usize,
    sample: Features,
    pair: Pair,
    verified: bool,
}

fn consensus(
    target: &Features,
    peers: Vec<Vec<u8>>,
) -> Result<Option<Theme>, Error> {
    let mut support = Vec::new();
    let mut corrupt = false;
    // Reserve one check to close the triangle between the founders.
    let mut checks = 0;
    for (index, bytes) in peers.into_iter().enumerate() {
        if checks >= MAX_CHECKS - 1 {
            break;
        }
        let Some(sample) = Features::unpack(&bytes) else {
            corrupt = true;
            continue;
        };
        if target.role != sample.role {
            continue;
        }
        checks += 1;
        if let Some(pair) = locate(target, &sample) {
            support.push(Witness {
                index,
                sample,
                pair,
                verified: false,
            });
        }
    }
    // Keep a changed montage useful for Review without allowing it to
    // displace two independent, locally verified witnesses.
    if support.len() > 2 {
        for witness in &mut support {
            witness.verified =
                interior(&witness.pair.target, &target.data.times, 20)
                    .is_some_and(|span| {
                        verify(target, &witness.sample, &witness.pair, &span)
                    });
        }
        support.sort_by_key(|w| (!w.verified, w.index));
    }
    let mut chosen: Option<(&Witness, &Witness)> = None;
    for (i, x) in support.iter().enumerate() {
        for y in &support[i + 1..] {
            if !close(&x.pair.target, &y.pair.target) {
                continue;
            }
            if let Some((first, _)) = chosen {
                if !close(&first.pair.target, &x.pair.target)
                    || !close(&first.pair.target, &y.pair.target)
                {
                    return Ok(None);
                }
            } else {
                chosen = Some((x, y));
            }
        }
    }
    let Some((x, y)) = chosen else {
        return if corrupt {
            Err(Error::Invalid)
        } else {
            Ok(None)
        };
    };
    let Some(founders) = locate(&x.sample, &y.sample) else {
        return Ok(None);
    };
    if !close(&founders.target, &x.pair.reference)
        || !close(&founders.reference, &y.pair.reference)
    {
        return Ok(None);
    }
    let (left, right) = (&x.pair.target, &y.pair.target);
    let observed = left.start.max(right.start)..left.end.min(right.end);
    let uncertainty = left
        .start
        .abs_diff(right.start)
        .max(left.end.abs_diff(right.end))
        + 20;
    let safe =
        interior(&observed, &target.data.times, uncertainty).filter(|span| {
            let map = |at| x.pair.reference.start + (at - x.pair.target.start);
            let reference = map(span.start)..map(span.end);
            verify(target, &x.sample, &x.pair, span)
                && verify(target, &y.sample, &y.pair, span)
                && verify(&x.sample, &y.sample, &founders, &reference)
        });
    Ok(Some(Theme {
        tracks: target.tracks,
        observed,
        safe,
        witnesses: [x.index, y.index],
    }))
}

/// Peers must be distinct canonical episodes in the same authorized cohort,
/// nearest first. No media reads. A bad peer does not invalidate a good pair.
pub async fn match_theme(
    target: Vec<u8>,
    peers: Vec<Vec<u8>>,
) -> Result<Option<Theme>, Error> {
    if peers.len() > MAX_CHECKS || target.len() > MAX_FEATURE_BYTES {
        return Err(Error::TooLarge);
    }
    let slot = COMPARISONS.acquire().await.map_err(|_| Error::Busy)?;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let target = Features::unpack(&target).ok_or(Error::Invalid)?;
        consensus(&target, peers)
    })
    .await
    .map_err(|_| Error::Failed)?
}

/// A reviewed interval is in reference time. Project only its common
/// material and reverify the complete local interior in both directions.
pub async fn transfer_theme(
    target: Vec<u8>,
    reference: Vec<u8>,
    reviewed: Range<u64>,
) -> Result<Option<Placement>, Error> {
    let slot = COMPARISONS.acquire().await.map_err(|_| Error::Busy)?;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let target = Features::unpack(&target).ok_or(Error::Invalid)?;
        let reference = Features::unpack(&reference).ok_or(Error::Invalid)?;
        if reviewed.start >= reviewed.end || reviewed.end > reference.duration {
            return Err(Error::Invalid);
        }
        let Some(pair) = locate(&target, &reference) else {
            return Ok(None);
        };
        if reviewed.start.saturating_add(1_500) < pair.reference.start
            || reviewed.end > pair.reference.end + 1_500
        {
            return Ok(None);
        }
        let map = |pos: u64| {
            pair.target.start + pos.saturating_sub(pair.reference.start)
        };
        let observed =
            map(reviewed.start)..map(reviewed.end).min(pair.target.end);
        if observed.start + 5_000 >= observed.end {
            return Ok(None);
        }
        let safe = interior(&observed, &target.data.times, 20)
            .filter(|span| verify(&target, &reference, &pair, span));
        Ok(Some(Placement {
            tracks: target.tracks,
            observed,
            safe,
        }))
    })
    .await
    .map_err(|_| Error::Failed)?
}
