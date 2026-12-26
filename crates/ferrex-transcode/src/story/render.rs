//! Only one source is open at a time. This bounds decoder memory even for a
//! dozen UHD inputs. Every temporary part is already trimmed, encoded to the
//! same picture format, and contains uncompressed audio. Feeding their sound
//! to one AAC encoder avoids a fresh encoder delay at each seam.

use super::{DEADLINE, Error, FPS, MAX_BYTES, Part, SAMPLE_RATE};
use crate::{
    editing::{MAX_ALLOCATION, MAX_PIXELS},
    hardware::{Busy, Route, Routes, colours},
    mp4,
    plan::{VideoCodec, VideoTarget, inside},
    tools::{Features, Tools, local_file},
};
use bytes::Bytes;
use ferrex_model::playback::facts::{Ratio, Transfer};
use std::{fmt::Write, path::Path};
use tokio::{fs, process::Command};

/// All intermediates together. 90 seconds at 3 Mbit/s plus stereo PCM
/// takes about 51 MiB. The finished edit has a separate, smaller bound.
const PART_BYTES: u64 = 64 << 20;
const AUDIO_BIT_RATE: u64 = 160_000;

/// Fit an already upright picture into a fixed canvas. The regular ladder
/// takes bounds in landscape order even for a portrait source.
fn fit(size: (u32, u32), bounds: (u32, u32)) -> (u32, u32) {
    let bounds = if size.1 > size.0 {
        (bounds.1, bounds.0)
    } else {
        bounds
    };
    inside(size, bounds)
}

fn target(routes: &Routes, sources: &[Part<'_>]) -> Result<VideoTarget, Error> {
    let limits = routes.limits().largest.limits().ok_or(Error::Unsupported)?;
    let mut bounds = (limits.width.min(1280), limits.height.min(720));
    let sizes = sources.iter().map(|s| s.media.video.display_size());
    if sizes.clone().all(|(w, h)| h > w) {
        bounds = (bounds.1, bounds.0);
    }
    let mut width = 0;
    let mut height = 0;
    for size in sizes {
        let (w, h) = fit(size, bounds);
        width = width.max(w);
        height = height.max(h);
    }
    Ok(VideoTarget {
        width: width.max(16),
        height: height.max(16),
        codec: VideoCodec::H264,
        transfer: Transfer::Sdr,
        frame_rate: Some(Ratio(FPS as u32, 1)),
        bit_depth: 8,
        bit_rate: (limits.bit_rate - AUDIO_BIT_RATE).min(3_000_000),
        steady: true,
        burn: None,
    })
}

fn picture(
    source: &Part<'_>,
    features: &Features,
    target: &VideoTarget,
    start: i64,
    end: i64,
) -> String {
    let size = source.media.video.display_size();
    let view = target.shrunk(fit(size, target.size()));
    let recipe = Route::Software.recipe(features, &source.media.video, &view);
    let labels = colours::complete(&source.media.video);
    // A copied GOP could include unseen frames. Even deinterlacing, frame
    // rate conversion and tone mapping run *after* trimming on source PTS.
    // Repeat a final eligible frame only to pay for frame rounding. A larger
    // shortfall is rejected by the sample table check.
    format!(
        "[0:{}]settb=AVTB,trim=start_pts={start}:end_pts={end},\
         setpts=PTS-STARTPTS,{labels}{},\
         colorspace=all=bt709:range=tv:format=yuv420p,\
         pad={}:{}:-1:-1,sidedata=mode=delete,\
         fps={FPS}:eof_action=pass,tpad=stop=3:stop_mode=clone,\
         trim=end_frame={},setpts=N/({FPS}*TB)[v]",
        source.media.video.index,
        recipe.filter,
        target.width,
        target.height,
        source.window.frames,
    )
}

fn sound(source: &Part<'_>, start: i64, end: i64) -> String {
    let samples = source.window.samples();
    let Some(audio) = source.media.audio.as_ref() else {
        return format!(
            "anullsrc=r={SAMPLE_RATE}:cl=stereo,atrim=end_sample={samples}[a]"
        );
    };
    // Matroska packet timestamps commonly round to the millisecond, while
    // each decoded packet contains many samples. Keep one millisecond on
    // each side silent so a rounded timestamp cannot admit a neighbouring
    // sample. Trim before downmixing or resampling could smear the edge.
    let rate = i64::from(audio.sample_rate);
    let zero = -(-start * rate).div_euclid(1_000_000);
    let guard = i64::from(audio.sample_rate.div_ceil(1000));
    let first = zero + guard;
    let last = (end * rate).div_euclid(1_000_000) - guard;
    format!(
        "[0:{}]asettb=1/{rate},atrim=start_pts={first}:end_pts={last},\
         asetpts=PTS-({zero}),aresample={SAMPLE_RATE}:async=1:first_pts=0,\
         aformat=sample_fmts=s16:channel_layouts=stereo,\
         apad=whole_len={samples},atrim=end_sample={samples},\
         asetpts=N/SR/TB[a]",
        audio.index,
    )
}

fn converter(tools: &Tools) -> Command {
    let mut command = tools.ffmpeg();
    Tools::in_background(&mut command);
    command.args(["-v", "error", "-nostdin", "-n", "-xerror"]);
    command.args([
        "-filter_threads",
        "1",
        "-max_alloc",
        &MAX_ALLOCATION.to_string(),
    ]);
    command
}

fn segment(
    tools: &Tools,
    features: &Features,
    source: &Part<'_>,
    target: &VideoTarget,
) -> Command {
    let mut command = converter(tools);
    let clip = source.clip;
    let from = clip.start_ms.saturating_sub(2000);
    let start = source.media.origin + (clip.start_ms * 1000) as i64;
    let end = source.media.origin + (clip.end_ms * 1000) as i64;
    let picture = picture(source, features, target, start, end);
    let sound = sound(source, start, end);
    // Resolution may change mid-film after the inspected first picture.
    command.args(["-max_pixels", &MAX_PIXELS.to_string()]);
    command.args([
        "-copyts",
        "-threads",
        "2",
        "-filter_complex_threads",
        "2",
        "-protocol_whitelist",
        "file",
        "-f",
        source.media.format,
    ]);
    if from > 0 {
        command.args(["-noaccurate_seek", "-ss", &format!("{from}ms")]);
    }
    command
        .arg("-i")
        .arg(local_file(&clip.input.path))
        .args(["-filter_complex", &format!("{picture};{sound}")])
        .args(["-map", "[v]", "-map", "[a]"])
        .args(["-map_metadata", "-1", "-map_metadata:s", "-1"])
        .args(["-map_chapters", "-1"])
        .args(["-c:v", "libx264", "-threads:v", "2", "-preset", "veryfast"])
        .args(["-crf", "19", "-g", "30", "-bf", "0", "-pix_fmt", "yuv420p"])
        .args(["-maxrate", &target.bit_rate.to_string()])
        .args(["-bufsize", &target.buffer().to_string()])
        .args([
            "-fps_mode",
            "passthrough",
            "-c:a",
            "pcm_s16le",
            "-threads:a",
            "1",
        ])
        .args([
            "-video_track_timescale",
            "90000",
            "-movie_timescale",
            "90000",
        ])
        .args(["-f", "mov"]);
    command
}

fn join(tools: &Tools, dir: &Path, captions: bool) -> Command {
    let mut command = converter(tools);
    // The list contains only generated numeric names. Neither paths nor
    // strings supplied by a viewer can become concat directives.
    command
        .args([
            "-protocol_whitelist",
            "file",
            "-f",
            "concat",
            "-safe",
            "1",
            "-auto_convert",
            "0",
            "-i",
        ])
        .arg(local_file(&dir.join("list.txt")));
    if captions {
        command
            .args(["-protocol_whitelist", "file", "-f", "srt", "-i"])
            .arg(local_file(&dir.join("text.srt")));
    }
    command
        .args(["-map", "0:v:0", "-map", "0:a:0"])
        .args(["-map_metadata", "-1", "-map_metadata:s", "-1"])
        .args(["-map_chapters", "-1"])
        .args(["-c:v", "copy", "-video_track_timescale", "90000"])
        .args(["-movie_timescale", "90000"])
        .args([
            "-c:a",
            "aac",
            "-threads:a",
            "1",
            "-b:a",
            &AUDIO_BIT_RATE.to_string(),
        ])
        .args(["-af", "asetpts=N/SR/TB"]);
    if captions {
        command.args(["-map", "1:s:0", "-c:s", "mov_text"]);
    }
    command.args(["-movflags", "+faststart", "-f", "mp4"]);
    command
}

async fn write(
    mut command: Command,
    dir: &Path,
    name: &str,
    budget: u64,
) -> Result<u64, Error> {
    if budget == 0 {
        return Err(Error::TooLarge);
    }
    // Preserve the server's working directory for relative tool paths,
    // sources and driver settings, including on Windows.
    command
        .args(["-fs", &budget.to_string()])
        .arg(local_file(&dir.join(name)));
    Tools::output(command, 4096, DEADLINE).await?;
    let size = fs::metadata(dir.join(name))
        .await
        .map_err(|_| Error::Failed)?
        .len();
    // FFmpeg may exit successfully at -fs without writing every frame.
    if size >= budget {
        return Err(Error::TooLarge);
    }
    Ok(size)
}

pub(super) async fn make(
    routes: &Routes,
    slot: &Busy,
    features: &Features,
    sources: &[Part<'_>],
    captions: &str,
) -> Result<Bytes, Error> {
    let target = target(routes, sources)?;
    if !features.has("aac")
        || !features.has("colorspace")
        || (!captions.is_empty() && !features.has("mov_text"))
        || sources.iter().any(|source| {
            !Route::Software.makes(features, &source.media.video, &target)
        })
    {
        return Err(Error::Unsupported);
    }
    let mut private = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        private.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let work = private.tempdir().map_err(|_| Error::Failed)?;
    let dir = work.path();
    let tools = routes.tools();
    let mut remaining = PART_BYTES;
    let mut list = String::new();
    let mut frames = 0;
    let mut config = None;
    for (number, source) in sources.iter().enumerate() {
        source.clip.input.check().await?;
        let name = format!("{number}.mov");
        slot.story_part(features, &source.media.video, &target);
        let command = segment(tools, features, source, &target);
        remaining -= write(command, dir, &name, remaining).await?;
        let path = dir.join(&name);
        let expected = source.window.frames;
        let record = tokio::task::spawn_blocking(move || {
            let file = std::fs::File::open(path).map_err(|_| Error::Failed)?;
            mp4::edit_config(&file, expected, FPS).map_err(|_| Error::Failed)
        })
        .await
        .map_err(|_| Error::Failed)??
        .ok_or(Error::Failed)?;
        if config.as_ref().is_some_and(|first| first != &record) {
            return Err(Error::Failed);
        }
        config = Some(record);
        frames += expected;
        let _ = writeln!(list, "file {name}");
    }
    fs::write(dir.join("list.txt"), list)
        .await
        .map_err(|_| Error::Failed)?;
    if !captions.is_empty() {
        fs::write(dir.join("text.srt"), captions)
            .await
            .map_err(|_| Error::Failed)?;
    }
    let command = join(tools, dir, !captions.is_empty());
    write(command, dir, "edit.mp4", MAX_BYTES as u64).await?;
    let bytes = fs::read(dir.join("edit.mp4"))
        .await
        .map_err(|_| Error::Failed)?;
    if mp4::edit_config(&bytes[..], frames, FPS).map_err(|_| Error::Failed)?
        != config
    {
        return Err(Error::Failed);
    }
    Ok(Bytes::from(bytes))
}
