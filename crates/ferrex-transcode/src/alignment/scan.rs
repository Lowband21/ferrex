//! Scan two kinds of evidence, serially. The helper receives decoded bytes
//! through pipes only. Bound both the retained frame count and the amount of
//! each record before parsing it. No intermediate movie is written.

use super::{
    Error, Source,
    signatures::{
        PICTURE_BYTES, Picture, SAMPLE_RATE, SOUND_BYTES, SOUND_MS, Sound,
    },
};
use crate::{
    editing::{MAX_ALLOCATION, MAX_PIXELS, Media},
    tools::{Tools, local_file},
};
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader},
    process::{Child, Command},
};

/// Four hours at 60 pictures/s, plus a little room for variable-rate files.
const MAX_FRAMES: usize = 900_000;

pub(super) struct Frame {
    pub at: u32,
    pub picture: Picture,
}

pub(super) struct Film {
    pub frames: Vec<Frame>,
    pub sound: Vec<Sound>,
    pub duration_ms: u32,
}

fn decoder(tools: &Tools, source: &Source, media: &Media) -> Command {
    let mut command = tools.ffmpeg();
    Tools::in_background(&mut command);
    command
        .args(["-v", "error", "-xerror", "-nostdin", "-nostats", "-copyts"])
        .args(["-threads", "2", "-filter_threads", "1"])
        .args(["-max_alloc", &MAX_ALLOCATION.to_string()])
        .args(["-max_pixels", &MAX_PIXELS.to_string()])
        .args(["-protocol_whitelist", "file", "-f", media.format, "-i"])
        .arg(local_file(&source.path))
        .args(["-map_metadata", "-1", "-map_chapters", "-1"])
        .stdout(Stdio::piped());
    command
}

async fn collect<const N: usize, T>(
    input: impl AsyncRead + Unpin,
    limit: usize,
    exact: bool,
    mut parse: impl FnMut(&[u8; N]) -> T,
) -> Result<Vec<T>, Error> {
    let mut input = BufReader::with_capacity(64 << 10, input);
    let mut data = Vec::new();
    let mut record = [0; N];
    let mut filled = 0;
    loop {
        let n = input
            .read(&mut record[filled..])
            .await
            .map_err(|_| Error::Failed)?;
        if n == 0 {
            if exact && filled != 0 {
                return Err(Error::Failed);
            }
            return Ok(data);
        }
        filled += n;
        if filled == N {
            if data.len() == limit {
                return Err(Error::TooLarge);
            }
            data.push(parse(&record));
            filled = 0;
        }
    }
}

async fn completed(child: &mut Child) -> Result<(), Error> {
    if child.wait().await.is_ok_and(|s| s.success()) {
        Ok(())
    } else {
        Err(Error::Failed)
    }
}

/// FFmpeg's framecrc output gives one timestamp for each raw packet. Keep
/// the original variable frame clock instead of inferring it from an average
/// frame rate. The checksum itself plays no role in matching two encodes.
async fn times(input: impl AsyncRead + Unpin) -> Result<Vec<u32>, Error> {
    let mut input = BufReader::new(input);
    let mut times = Vec::new();
    let mut line = String::new();
    let mut base = None;
    loop {
        line.clear();
        let n = (&mut input)
            .take(2048)
            .read_line(&mut line)
            .await
            .map_err(|_| Error::Failed)?;
        if n == 0 {
            return Ok(times);
        }
        if n >= 2048 {
            return Err(Error::Failed);
        }
        let line = line.trim();
        if let Some(tb) = line.strip_prefix("#tb 0:") {
            let (num, den) = tb.trim().split_once('/').ok_or(Error::Failed)?;
            let parse = |s: &str| {
                s.parse::<u32>()
                    .ok()
                    .filter(|v| *v != 0)
                    .map(i128::from)
                    .ok_or(Error::Failed)
            };
            base = Some((parse(num)?, parse(den)?));
        }
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let (num, den) = base.ok_or(Error::Failed)?;
        let mut fields = line.split(',').map(str::trim);
        if fields.next() != Some("0") {
            return Err(Error::Failed);
        }
        let pts = fields
            .nth(1)
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or(Error::Failed)?;
        if fields.nth(1).and_then(|s| s.parse::<usize>().ok())
            != Some(PICTURE_BYTES)
        {
            return Err(Error::Failed);
        }
        let at = (i128::from(pts) * num * 1000 + den / 2).div_euclid(den);
        let at = u32::try_from(at).map_err(|_| Error::Unsupported)?;
        if times.last().is_some_and(|previous| *previous >= at) {
            return Err(Error::Unsupported);
        }
        if times.len() == MAX_FRAMES {
            return Err(Error::TooLarge);
        }
        times.push(at);
    }
}

async fn pictures(
    mut command: Command,
    media: &Media,
) -> Result<Vec<Frame>, Error> {
    let filter = format!(
        "settb=AVTB,setpts=PTS-({}),scale=32:24:flags=area:out_range=tv,\
         format=yuv420p,sidedata=mode=delete",
        media.origin
    );
    // Both pipes describe the very same packets. Use stderr for the small
    // text records and reject the run on any error message sharing it.
    let mut child = command
        .args(["-map", &format!("0:{}", media.video.index), "-vf", &filter])
        .args(["-fps_mode", "passthrough", "-enc_time_base", "filter"])
        .args(["-c:v", "rawvideo", "-threads:v", "1", "-f", "tee"])
        .arg("[f=rawvideo]pipe:1|[f=framecrc]pipe:2")
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| Error::Unsupported)?;
    let data = child.stdout.take().ok_or(Error::Failed)?;
    let clock = child.stderr.take().ok_or(Error::Failed)?;
    let (mut frames, time, ()) = tokio::try_join!(
        collect(data, MAX_FRAMES, true, |p| Frame {
            at: 0,
            picture: Picture::read(p)
        }),
        times(clock),
        completed(&mut child)
    )?;
    if frames.len() != time.len() || frames.is_empty() {
        return Err(Error::Failed);
    }
    for (frame, at) in frames.iter_mut().zip(time) {
        if u64::from(at) > media.duration_ms + 100 {
            return Err(Error::Unsupported);
        }
        frame.at = at;
    }
    Ok(frames)
}

async fn audio(
    mut command: Command,
    media: &Media,
) -> Result<Vec<Sound>, Error> {
    let Some(audio) = &media.audio else {
        return Ok(Vec::new());
    };
    let filter = format!(
        "asettb=AVTB,asetpts=PTS-({}),aresample={SAMPLE_RATE}:async=1:first_pts=0",
        media.origin
    );
    let mut child = command
        .args(["-map", &format!("0:{}", audio.index), "-af", &filter])
        .args([
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
            "-threads:a",
            "1",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .spawn()
        .map_err(|_| Error::Unsupported)?;
    let data = child.stdout.take().ok_or(Error::Failed)?;
    let limit = (media.duration_ms as usize + 2000) / SOUND_MS;
    let (samples, ()) = tokio::try_join!(
        collect::<SOUND_BYTES, _>(data, limit, false, Sound::read),
        completed(&mut child)
    )?;
    Ok(samples)
}

pub(super) async fn read(
    tools: &Tools,
    source: &Source,
    media: &Media,
) -> Result<Film, Error> {
    source.check().await?;
    let frames = pictures(decoder(tools, source, media), media).await?;
    let sound = audio(decoder(tools, source, media), media).await?;
    source.check().await?;
    Ok(Film {
        frames,
        sound,
        duration_ms: media.duration_ms as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frame_times_are_presentation_timestamps_and_must_increase() {
        let first = b"#tb 0: 1/90000\n0, 0, 9000, 4500, 1152, 0x1\n";
        let second = b"0, 4500, 16200, 3000, 1152, 0x2\n";
        let data = [first.as_slice(), second.as_slice()].concat();
        assert_eq!(times(&data[..]).await.unwrap(), [100, 180]);
        let duplicate = data.repeat(2);
        assert_eq!(times(&duplicate[..]).await, Err(Error::Unsupported));
        assert_eq!(times(&second[..]).await, Err(Error::Failed));
    }

    #[tokio::test]
    async fn incomplete_or_over_budget_picture_data_is_never_matched() {
        let read = |b: &[u8; 2]| b[0];
        assert_eq!(
            collect(&b"abc"[..], 2, true, read).await,
            Err(Error::Failed)
        );
        assert_eq!(
            collect(&b"abcd"[..], 1, true, read).await,
            Err(Error::TooLarge)
        );
    }
}
