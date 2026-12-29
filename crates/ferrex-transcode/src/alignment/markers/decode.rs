//! One checked input, one demux, three concurrently drained outputs. The
//! framecrc records are produced by the same tee as the packet data. Neither
//! a nominal frame rate nor the requested seek point establishes a timestamp.

use super::{Error, Tracks};
use crate::{
    alignment::signatures::{SOUND_BYTES, SOUND_MS, Sound},
    editing::{MAX_PIXELS, MAX_SOURCE_MS},
    probe::analysis_facts,
    tools::{Tools, VIDEO_CONTAINERS},
};
use std::{
    fs::File,
    io,
    ops::Range,
    os::fd::{AsRawFd, OwnedFd},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader},
    process::{ChildStdout, Command},
    sync::Semaphore,
    time::timeout,
};

#[cfg(test)]
mod tests;

static DEMUX: Semaphore = Semaphore::const_new(1);

#[cfg(test)]
tokio::task_local! {
    pub(super) static PASSES: std::cell::Cell<usize>;
}

#[derive(Clone)]
pub(super) struct Input {
    pub tracks: Tracks,
    pub language: Option<String>,
    pub single_mix: bool,
    pub hdr: bool,
}

pub(super) async fn select(tools: &Tools, file: &File) -> Result<Input, Error> {
    let _slot = DEMUX.acquire().await.map_err(|_| Error::Busy)?;
    inspect_input(tools, file).await
}

pub(super) async fn inspect_input(
    tools: &Tools,
    file: &File,
) -> Result<Input, Error> {
    let input = file.try_clone().map_err(|_| Error::Changed)?;
    let facts = analysis_facts(tools, input).await?;
    let video = facts.main_video().ok_or(Error::Unsupported)?;
    if !(2..=4096).contains(&video.width)
        || !(2..=4096).contains(&video.height)
        || video.width.saturating_mul(video.height) > MAX_PIXELS
        || facts.start.abs() > MAX_SOURCE_MS as f64 / 1000.0
    {
        return Err(Error::Unsupported);
    }
    let audio = facts
        .audio
        .iter()
        .filter(|track| {
            let label = &track.label;
            !(label.commentary
                || label.visual_impaired
                || label.hearing_impaired
                || label.title.as_deref().is_some_and(|t| {
                    let name = t.to_lowercase();
                    ["commentary", "audio description", "descriptive audio"]
                        .iter()
                        .any(|word| name.contains(word))
                }))
                && (8_000..=384_000).contains(&track.sample_rate)
                && (1..=32).contains(&track.channels)
        })
        .min_by_key(|track| (!track.label.default, track.index));
    if audio.is_none() && !facts.audio.is_empty() {
        return Err(Error::Unsupported);
    }
    Ok(Input {
        tracks: Tracks {
            video: video.index,
            audio: audio.map(|a| a.index),
        },
        language: audio
            .and_then(|a| a.label.language.as_ref())
            .filter(|l| {
                l.len() <= 16
                    && l.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
            })
            .map(|l| l.to_ascii_lowercase()),
        single_mix: facts.audio.len() <= 1 && facts.video.len() == 1,
        hdr: video.is_hdr(),
    })
}

pub(super) struct Frames<T, A = Sound> {
    pub video: Vec<T>,
    pub times: Vec<u32>,
    pub video_end: u32,
    pub sound: Vec<A>,
    pub audio_start: u32,
}

pub(super) const MAX_FPS: usize = 100;

pub(super) fn seconds(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

/// The checked input already occupies stdin. Keep the audio pipe close-on-exec
/// in the parent, including across concurrent spawns of unrelated children.
fn audio_pipe(command: &mut Command) -> io::Result<(ChildStdout, i32)> {
    let (reader, writer) = io::pipe()?;
    let fd = writer.as_raw_fd();
    if fd <= 2 {
        return Err(io::Error::other("unavailable audio descriptor"));
    }
    // SAFETY: before exec only fcntl and reading errno are used. The closure
    // owns the descriptor until after spawn. No global fd flags are changed.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(writer.as_raw_fd(), libc::F_SETFD, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let reader = std::process::ChildStdout::from(OwnedFd::from(reader));
    Ok((ChildStdout::from_std(reader)?, fd))
}

/// CPU work only occupies a blocking thread while a complete batch is
/// available. No worker waits for its sibling to drain another FFmpeg pipe.
/// Dropping the future leaves at most one bounded batch per pipe in flight.
async fn records<const N: usize, T: Send + 'static>(
    mut input: impl AsyncRead + Unpin,
    limit: usize,
    mut parse: impl FnMut(&[u8; N]) -> T + Send + 'static,
) -> Result<Vec<T>, Error> {
    let mut result = Vec::new();
    let mut remaining = limit * N;
    let mut batch = vec![0; N * ((256 << 10) / N).max(1)];
    loop {
        let wanted = batch.len().min(remaining + 1);
        let mut filled = 0;
        while filled < wanted {
            let n = input
                .read(&mut batch[filled..wanted])
                .await
                .map_err(|_| Error::Failed)?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled > remaining {
            return Err(Error::TooLarge);
        }
        if filled % N != 0 {
            return Err(Error::Failed);
        }
        if filled == 0 {
            return Ok(result);
        }
        remaining -= filled;
        (batch, parse, result) = tokio::task::spawn_blocking(move || {
            for packet in batch[..filled].chunks_exact(N) {
                result.push(parse(packet.try_into().expect("whole record")));
            }
            (batch, parse, result)
        })
        .await
        .map_err(|_| Error::Failed)?;
    }
}

struct Clock {
    video: Vec<u32>,
    video_end: u32,
    audio_start: Option<u32>,
    samples: usize,
}

async fn clock(
    pipe: impl AsyncRead + Unpin,
    window: &Range<u64>,
    picture_bytes: usize,
    frame_limit: usize,
    audio_limit: usize,
) -> Result<Clock, Error> {
    let mut reader = BufReader::new(pipe);
    let mut line = String::new();
    let mut bases = [None; 2];
    let mut result = Clock {
        video: Vec::new(),
        video_end: 0,
        audio_start: None,
        samples: 0,
    };
    let mut lines = frame_limit + audio_limit + 32;
    loop {
        line.clear();
        let n = (&mut reader)
            .take(2048)
            .read_line(&mut line)
            .await
            .map_err(|_| Error::Failed)?;
        if n == 0 {
            return Ok(result);
        }
        if n >= 2048 || lines == 0 {
            return Err(Error::TooLarge);
        }
        lines -= 1;
        let line = line.trim();
        if let Some(tb) = line.strip_prefix("#tb ") {
            let (index, base) = tb.split_once(':').ok_or(Error::Failed)?;
            let slot = match index {
                "0" => &mut bases[0],
                "1" if audio_limit > 0 => &mut bases[1],
                _ => return Err(Error::Failed),
            };
            let (num, den) =
                base.trim().split_once('/').ok_or(Error::Failed)?;
            let number = |s: &str| {
                s.parse::<u32>()
                    .ok()
                    .filter(|&v| v != 0)
                    .map(i128::from)
                    .ok_or(Error::Failed)
            };
            if slot.replace((number(num)?, number(den)?)).is_some() {
                return Err(Error::Failed);
            }
        }
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let mut fields = line.split(',').map(str::trim);
        let index = match fields.next() {
            Some("0") => 0,
            Some("1") if audio_limit > 0 => 1,
            _ => return Err(Error::Failed),
        };
        let (num, den) = bases[index].ok_or(Error::Failed)?;
        let pts = fields
            .nth(1)
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or(Error::Failed)?;
        let duration = fields
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or(Error::Failed)?;
        let size = fields
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or(Error::Failed)?;
        let ms = (i128::from(pts) * 1000 * num + den / 2).div_euclid(den);
        let at = u32::try_from(ms).map_err(|_| Error::Unsupported)?;
        if !window.contains(&u64::from(at)) {
            return Err(Error::Unsupported);
        }
        if index == 0 {
            if result.video.len() >= frame_limit || size != picture_bytes {
                return Err(Error::TooLarge);
            }
            if result.video.last().is_some_and(|&prior| at <= prior) {
                return Err(Error::Unsupported);
            }
            result.video.push(at);
            let length = ((i128::from(duration) * 1000 * num + den / 2) / den)
                .clamp(1, 150) as u32;
            result.video_end = (at + length).min(window.end as u32);
        } else {
            if result.samples >= audio_limit || size != SOUND_BYTES {
                return Err(Error::TooLarge);
            }
            let start = *result.audio_start.get_or_insert(at);
            let expected = start + (result.samples * SOUND_MS) as u32;
            // Allow container rounding, never pad a missing portion of audio.
            if expected.abs_diff(at) > 3 {
                return Err(Error::Unsupported);
            }
            result.samples += 1;
        }
    }
}

pub(super) fn scale(w: usize, h: usize) -> String {
    format!("scale={w}:{h}:flags=area:out_range=tv,format=yuv420p")
}

pub(super) async fn read<const N: usize, T: Send + 'static>(
    tools: &Tools,
    file: &File,
    tracks: Tracks,
    window: &Range<u64>,
    layout: &str,
    parse: impl FnMut(&[u8; N]) -> T + Send + 'static,
) -> Result<Frames<T>, Error> {
    let _slot = DEMUX.acquire().await.map_err(|_| Error::Busy)?;
    let filter = format!("settb=AVTB,{layout},sidedata=mode=delete");
    run(tools, file, tracks, window, &filter, parse, Sound::read).await
}

/// Calls hold either the background slot or the short-lived operator slot.
pub(super) async fn run<
    const N: usize,
    T: Send + 'static,
    A: Send + 'static,
>(
    tools: &Tools,
    file: &File,
    tracks: Tracks,
    window: &Range<u64>,
    filter: &str,
    parse: impl FnMut(&[u8; N]) -> T + Send + 'static,
    sample: impl FnMut(&[u8; SOUND_BYTES]) -> A + Send + 'static,
) -> Result<Frames<T, A>, Error> {
    #[cfg(test)]
    let _ = PASSES.try_with(|counter| counter.set(counter.get() + 1));
    let length = (window.end - window.start) as usize;
    let frame_limit = length * MAX_FPS / 1000 + 2;
    let audio_limit = if tracks.audio.is_some() {
        length.div_ceil(SOUND_MS) + 1
    } else {
        0
    };
    let mut command = tools.ffmpeg();
    Tools::in_background(&mut command);
    let input = file.try_clone().map_err(|_| Error::Changed)?;
    command
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(["-nostdin", "-nostats", "-v", "error", "-xerror"])
        .args(["-threads", "2", "-filter_threads", "1"])
        .args(["-max_streams", &crate::probe::MAX_TRACKS.to_string()])
        .args([
            "-max_alloc",
            "67108864",
            "-max_pixels",
            &MAX_PIXELS.to_string(),
        ])
        .args(["-analyzeduration", "5000000", "-probesize", "8388608"])
        .args([
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            VIDEO_CONTAINERS,
        ])
        .args(["-copyts", "-start_at_zero", "-ss", &seconds(window.start)])
        .args(["-t", &seconds(length as u64), "-i", "file:/proc/self/fd/0"])
        .args(["-map_metadata", "-1", "-map_chapters", "-1"])
        .args(["-map", &format!("0:{}", tracks.video), "-vf", filter])
        .args(["-fps_mode", "passthrough", "-enc_time_base:v", "filter"])
        .args(["-c:v", "rawvideo", "-threads:v", "1"]);
    let (sound, tee) = if let Some(track) = tracks.audio {
        let (input, fd) =
            audio_pipe(&mut command).map_err(|_| Error::Unsupported)?;
        command
            .args(["-map", &format!("0:{track}"), "-ac", "1"])
            .args(["-af", "aresample=8000:async=0,asetnsamples=n=160:p=1"])
            .args(["-c:a", "pcm_s16le", "-threads:a", "1"]);
        (
            Some(input),
            format!(
                "[select=v:f=rawvideo]pipe:1|[select=a:f=s16le]pipe:{fd}|[f=framecrc]pipe:2"
            ),
        )
    } else {
        (None, "[f=rawvideo]pipe:1|[f=framecrc]pipe:2".into())
    };
    let mut child = command
        .args(["-f", "tee", &tee])
        .spawn()
        .map_err(|_| Error::Unsupported)?;
    drop(command); // close the parent's copy of the audio writer
    let video = child.stdout.take().ok_or(Error::Failed)?;
    let metadata = child.stderr.take().ok_or(Error::Failed)?;
    let audio = async move {
        match sound {
            Some(input) => records(input, audio_limit, sample).await,
            None => Ok(Vec::new()),
        }
    };
    let work = async {
        let (video, sound, clock, ()) = tokio::try_join!(
            records(video, frame_limit, parse),
            audio,
            clock(metadata, window, N, frame_limit, audio_limit),
            async {
                child
                    .wait()
                    .await
                    .ok()
                    .filter(|s| s.success())
                    .map(|_| ())
                    .ok_or(Error::Failed)
            }
        )?;
        if video.is_empty()
            || video.len() != clock.video.len()
            || sound.len() != clock.samples
        {
            return Err(Error::Failed);
        }
        Ok(Frames {
            video,
            times: clock.video,
            video_end: clock.video_end,
            sound,
            audio_start: clock.audio_start.unwrap_or_default(),
        })
    };
    timeout(Duration::from_secs(30 + length as u64 / 2000), work)
        .await
        .map_err(|_| Error::Timeout)?
}
