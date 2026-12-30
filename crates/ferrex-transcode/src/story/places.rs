//! On-demand, silent pictures for finding a lost place. Read the source on
//! its presentation clock and keep all intermediate data in memory. The
//! caller rechecks access and file identity before returning either result.

use super::{Error, Source};
use crate::{
    editing::{MAX_ALLOCATION, MAX_PIXELS, MAX_SOURCE_MS, Media},
    hardware::{Route, Routes, colours},
    keyframes::KeyframeIndex,
    plan::{VideoCodec, VideoTarget, inside},
    tools::{Tools, local_file},
};
use bytes::Bytes;
use ferrex_model::playback::facts::Transfer;
use std::time::{Duration, Instant};
use tokio::{sync::Semaphore, time::timeout};

#[cfg(test)]
mod tests;

const CHAPTER_LIMIT: usize = 2048;
const CHAPTER_BYTES: usize = 64 << 10;
const PROBE_TIME: Duration = Duration::from_secs(3);
const FRAME_TIME: Duration = Duration::from_secs(6);
const KEYFRAME_RETRY: Duration = Duration::from_millis(1400);
const SEEK_PADDING_MS: u64 = 300;
/// Upper bound for one JPEG, including its headers.
pub const MAX_STILL_BYTES: usize = 512 << 10;

// Header reads do not tie up a converter. A still also takes the same
// conversion slot as a Story replay, respecting the server's stream limit.
static PROBES: Semaphore = Semaphore::const_new(2);
static PICTURES: Semaphore = Semaphore::const_new(1);

fn starts(
    bytes: &[u8],
    origin: i64,
    duration_ms: u64,
) -> Result<Vec<u64>, Error> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Failed)?;
    let mut starts = Vec::new();
    for (index, field) in text.lines().enumerate() {
        if index >= CHAPTER_LIMIT {
            return Err(Error::TooLarge);
        }
        let Ok(seconds) = field.trim().parse::<f64>() else {
            continue;
        };
        if !seconds.is_finite() {
            continue;
        }
        let time = (seconds * 1_000_000.0).round() as i64;
        let Ok(time) = u64::try_from(time.saturating_sub(origin)) else {
            continue;
        };
        let start_ms = time / 1000;
        if start_ms < duration_ms {
            starts.push(start_ms);
        }
    }
    starts.sort_unstable();
    starts.dedup();
    Ok(starts)
}

/// Sorted chapter entrances in milliseconds from the start of playback.
/// Ask for timestamps alone. A chapter name or summary can spoil the film.
pub async fn chapters(
    routes: &Routes,
    source: &Source,
) -> Result<Vec<u64>, Error> {
    let _permit = PROBES.try_acquire().map_err(|_| Error::Busy)?;
    let work = async {
        let media = source.resolve(routes).await?;
        let mut probe = routes.tools().ffprobe();
        probe
            .args(["-v", "error", "-max_alloc", &MAX_ALLOCATION.to_string()])
            .args(["-protocol_whitelist", "file", "-f", media.format])
            .args(["-show_entries", "chapter=start_time", "-of", "csv=p=0"])
            .arg(local_file(&source.path));
        let output = Tools::output(probe, CHAPTER_BYTES, PROBE_TIME).await?;
        source.check().await?;
        starts(&output, media.origin, media.duration_ms)
    };
    timeout(PROBE_TIME, work)
        .await
        .map_err(|_| Error::Timeout)?
}

fn target(routes: &Routes, media: &Media) -> Result<VideoTarget, Error> {
    let limit = routes.limits().largest.limits().ok_or(Error::Unsupported)?;
    let size = media.video.display_size();
    let bounds = (limit.width.min(960), limit.height.min(540));
    // inside() takes landscape bounds, even for an upright phone video.
    let bounds = if size.1 > size.0 {
        (bounds.1, bounds.0)
    } else {
        bounds
    };
    let (width, height) = inside(size, bounds);
    // Use the same colour conversion and hardware accounting as a replay.
    // Only the software recipe's filter is used. The JPEG has no bitrate.
    Ok(VideoTarget {
        codec: VideoCodec::H264,
        width,
        height,
        transfer: Transfer::Sdr,
        bit_depth: 8,
        frame_rate: None,
        bit_rate: limit.bit_rate,
        steady: true,
        burn: None,
    })
}

/// The same keyframes playback already uses, on the file's original
/// presentation clock. No new inspection, thumbnail store or seek table.
#[derive(Debug, Default)]
pub struct PictureIndex {
    frames: KeyframeIndex,
    origin_us: i64,
}

impl PictureIndex {
    /// Combine an existing inspection with the first packet's time in
    /// seconds. Missing points or an invalid clock leave selection exact.
    pub fn new(frames: Option<KeyframeIndex>, start_seconds: f64) -> Self {
        if !start_seconds.is_finite()
            || start_seconds.abs() > MAX_SOURCE_MS as f64 / 1000.0
        {
            return Self::default();
        }
        Self {
            frames: frames.unwrap_or_default(),
            origin_us: (start_seconds * 1_000_000.0).round() as i64,
        }
    }

    /// Prefer a nearby independently decodable picture *within* the
    /// requested moment. A long GOP can put it several seconds after the
    /// entrance. Never change the entrance or borrow from the next one.
    pub fn choose(&self, start: u64, preferred: u64, end: u64) -> u64 {
        if !(start..end).contains(&preferred) || end > MAX_SOURCE_MS {
            return preferred;
        }
        let points = self.frames.points();
        // Container indices round down to milliseconds. Admit only frames
        // whose entire rounding interval fits, even at a fractional origin.
        let origin = self.origin_us.div_euclid(1000);
        // Prefer the original cue. Allow a little lead-in before it or
        // enough room after it for the next keyframe of a ten-second GOP.
        let low = start.max(preferred.saturating_sub(3_000));
        let high = end.min(preferred + 9_000 + 1);
        let first = self.origin_us + (low * 1000) as i64;
        let first_ms = (first.max(0) as u64).div_ceil(1000);
        let until_ms = (origin + high as i64 - 1).max(0) as u64;
        let from = points.partition_point(|p| p.time_ms < first_ms);
        points[from..]
            .iter()
            .take_while(|p| p.time_ms < until_ms)
            .map(|p| (p.time_ms as i64 + 1 - origin) as u64)
            // Opening black or a fade on a chapter boundary makes a poor
            // memory cue. Keep looking if the mark allows a little room.
            .filter(|&at| at >= start + 350 || preferred < start + 350)
            .min_by_key(|&at| at.abs_diff(preferred))
            .unwrap_or(preferred)
    }

    fn key_at(&self, media: &Media, position_ms: u64) -> Option<i64> {
        if self.origin_us != media.origin {
            return None;
        }
        let raw = media.origin.div_euclid(1000) + position_ms as i64 - 1;
        let raw = u64::try_from(raw).ok()?;
        (self.frames.last_before(raw) == Some(raw))
            .then_some((raw * 1000) as i64)
    }

    // The index keeps at most one point per second. Two seconds between
    // points guarantees at least a second of preroll to skip, even if
    // intervening keyframes were dropped. For a first or closely spaced
    // point, seeking ahead can cross a cut for little or no saving.
    fn padding_ms(&self, first_us: i64) -> u64 {
        let at = (first_us / 1000) as u64;
        match self.frames.last_before(at.saturating_sub(1)) {
            Some(previous) if at - previous >= 2_000 => SEEK_PADDING_MS,
            _ => 0,
        }
    }
}

/// Exact point read when there is no inspection index.
pub async fn still(
    routes: &Routes,
    source: &Source,
    position_ms: u64,
) -> Result<Bytes, Error> {
    indexed_still(routes, source, position_ms, &PictureIndex::default()).await
}

/// Read the picture on screen at this point. A seek may land at an earlier
/// keyframe. Reject pictures after the request, even if only one millisecond
/// separates the viewer's last position from a cut. Keep at most a quarter
/// second of scaled pictures, capped at 32 frames even with damaged clocks.
pub async fn indexed_still(
    routes: &Routes,
    source: &Source,
    position_ms: u64,
    index: &PictureIndex,
) -> Result<Bytes, Error> {
    read_picture(routes, source, position_ms, index)
        .await
        .map(|(_, bytes)| bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PictureRead {
    Indexed(i64),
    Keyframes(i64),
    Exact,
}

/// Both budgets run from the start of the first decode. A slow launch
/// on a valid index should not force a second, more expensive launch.
/// Keep at least half of what remains for a precise read if the index
/// is wrong. Only try keyframe-only decoding after a quick miss.
fn indexed_attempts(
    first: i64,
    left: Duration,
) -> [(PictureRead, Duration); 2] {
    let direct = left / 2;
    [
        (PictureRead::Indexed(first), direct),
        (PictureRead::Keyframes(first), direct.min(KEYFRAME_RETRY)),
    ]
}

// Keep the successful method observable in tests without relying on
// wall-clock thresholds or recording any viewer's requests.
async fn read_picture(
    routes: &Routes,
    source: &Source,
    position_ms: u64,
    index: &PictureIndex,
) -> Result<(PictureRead, Bytes), Error> {
    if position_ms >= MAX_SOURCE_MS {
        return Err(Error::Invalid);
    }
    if !routes.limits().convert {
        return Err(Error::Unsupported);
    }
    // Allow a request to catch up with an in-flight prefetch. Do not let
    // abandoned browsing queue a long series of expensive decodes.
    let _permit = timeout(Duration::from_millis(500), PICTURES.acquire())
        .await
        .map_err(|_| Error::Busy)?
        .map_err(|_| Error::Busy)?;
    let slot = routes.begin_story().ok_or(Error::Busy)?;
    let work = async {
        let started = Instant::now();
        let media = source.resolve(routes).await?;
        if position_ms >= media.duration_ms {
            return Err(Error::Invalid);
        }
        let features = routes.features().await?;
        let video = &media.video;
        if !features.has("mjpeg")
            || video.needs_dolby_vision() && !features.has("tonemapx")
        {
            return Err(Error::Unsupported);
        }
        let target = target(routes, &media)?;
        slot.story_part(&features, video, &target);
        let recipe = Route::Software.recipe(&features, video, &target);
        let labels = colours::complete(video);
        let after = media.origin + (position_ms * 1000) as i64 + 1;
        let decode = |method: PictureRead| {
            let from = position_ms.saturating_sub(250);
            let (seek, first, count, select) = match method {
                // FFmpeg may back up for reordered frames before seeking.
                // Aim just inside the group to land on its first picture,
                // instead of decoding the whole previous group. Only the
                // input seek moves. The filter still checks the original
                // timestamp, even when this seek crosses the next cut.
                PictureRead::Indexed(first) => (
                    (position_ms + index.padding_ms(first))
                        .min(media.duration_ms - 1),
                    first,
                    1,
                    "",
                ),
                PictureRead::Keyframes(first) => (position_ms, first, 1, ""),
                PictureRead::Exact => (
                    from,
                    media.origin + (from * 1000) as i64,
                    32,
                    "reverse,trim=end_frame=1,",
                ),
            };
            let filter = format!(
                "settb=AVTB,trim=start_pts={first}:end_pts={after},\
                 trim=end_frame={count},{labels}{},sidedata=mode=delete,\
                 {select}setpts=PTS-STARTPTS,\
                 colorspace=all=bt709:range=tv:format=yuv420p,\
                 scale=out_range=pc:out_color_matrix=bt601,format=yuvj420p",
                recipe.filter
            );
            let mut command = routes.tools().ffmpeg();
            command
                .args(["-v", "error", "-nostdin", "-nostats", "-xerror"])
                .args(["-copyts", "-threads", "2", "-filter_threads", "1"])
                .args(["-max_alloc", &MAX_ALLOCATION.to_string()])
                .args(["-max_pixels", &MAX_PIXELS.to_string()])
                .args(["-protocol_whitelist", "file", "-f", media.format]);
            if matches!(method, PictureRead::Keyframes(_)) {
                command.args(["-skip_frame", "nokey"]);
            }
            if seek > 0 {
                command.args(["-noaccurate_seek", "-ss", &format!("{seek}ms")]);
            }
            command
                .arg("-i")
                .arg(local_file(&source.path))
                .args(["-map", &format!("0:{}", video.index)])
                .args(["-an", "-sn", "-dn", "-map_chapters", "-1"])
                .args(["-map_metadata", "-1", "-map_metadata:s", "-1"])
                .args(["-vf", &filter, "-frames:v", "1"])
                .args(["-fps_mode", "passthrough", "-flags:v", "+bitexact"])
                .args(["-c:v", "mjpeg", "-threads:v", "1"])
                .args(["-q:v", "4", "-f", "image2pipe", "pipe:1"]);
            command
        };
        // A stale or approximate seek table is only a hint. The fast
        // path must actually produce a frame in the indexed time window.
        // Retain the same permit, deadline and file checks on a miss.
        if let Some(first) = index.key_at(&media, position_ms) {
            // Normal decoding also works at HEVC sequence boundaries
            // that keyframe-only decoding can skip. If the next keyframe
            // was unusually close, try from the original seek instead.
            let left = FRAME_TIME.saturating_sub(started.elapsed());
            let began = Instant::now();
            for (method, budget) in indexed_attempts(first, left) {
                let remaining = budget.saturating_sub(began.elapsed());
                if remaining.is_zero() {
                    break;
                }
                let quick =
                    Tools::output(decode(method), MAX_STILL_BYTES, remaining)
                        .await;
                source.check().await?;
                if let Ok(frame) = quick
                    && jpeg(&frame)
                {
                    return Ok((method, Bytes::from(frame)));
                }
            }
        }
        let frame = Tools::output(
            decode(PictureRead::Exact),
            MAX_STILL_BYTES,
            FRAME_TIME,
        )
        .await?;
        source.check().await?;
        if !jpeg(&frame) {
            return Err(Error::Failed);
        }
        Ok((PictureRead::Exact, Bytes::from(frame)))
    };
    timeout(FRAME_TIME, work)
        .await
        .map_err(|_| Error::Timeout)?
}

// FFmpeg can exit successfully without producing any picture.
fn jpeg(frame: &[u8]) -> bool {
    frame.starts_with(&[0xff, 0xd8]) && frame.ends_with(&[0xff, 0xd9])
}
