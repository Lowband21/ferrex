//! Opt-in transcoding primitives. No default playback route invokes this module.
pub mod capability;
pub mod color;
pub mod metadata;
pub mod probe;
pub mod renditions;
pub mod session;
pub mod timeline;
use anyhow::{Context, Result, bail, ensure};
use ferrex_model::playback_plan::{Operation, Plan};
use std::path::{Path, PathBuf};
use tokio::process::{Child, Command};

/// Explicit configuration. Absence of opt-in never creates a worker.
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub device: PathBuf,
    pub cache: PathBuf,
}
impl WorkerConfig {
    pub fn from_environment(cache: &Path) -> Option<Self> {
        if std::env::var("FERREX_EXPERIMENTAL_TRANSCODING").as_deref()
            != Ok("1")
        {
            return None;
        }
        Some(Self {
            ffprobe: std::env::var_os("FFPROBE_PATH")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("ffprobe")),
            ffmpeg: std::env::var_os("FERREX_TRANSCODE_FFMPEG")
                .or_else(|| std::env::var_os("FFMPEG_PATH"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("ffmpeg")),
            device: std::env::var_os("FERREX_TRANSCODE_DEVICE")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/dev/dri/renderD128")),
            cache: cache.into(),
        })
    }
}

/// A single controlled FFmpeg process. Dropping the handle kills the child.
/// Session management must retain this handle until completion or cancellation.
pub struct RunningWorker {
    child: Child,
    pub directory: PathBuf,
}
impl RunningWorker {
    pub async fn cancel(&mut self) -> Result<()> {
        self.child.kill().await.context("stop transcode")
    }
    pub async fn wait(&mut self) -> Result<()> {
        ensure!(
            self.child.wait().await?.success(),
            "transcoder exited unsuccessfully"
        );
        Ok(())
    }
}

impl Drop for RunningWorker {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let directory = self.directory.clone();
            runtime.spawn(async move {
                let _ = tokio::fs::remove_dir_all(directory).await;
            });
        }
    }
}

pub struct Job<'a> {
    pub source_metadata: Option<&'a probe::Description>,
    pub source: &'a Path,
    pub video_index: Option<u32>,
    pub audio_channels: u16,
    pub audio_sample_rate: u32,
    pub audio_priming_seconds: f64,
    pub audio_index: Option<u32>,
    pub plan: &'a Plan,
    pub start_seconds: f64,
    pub duration_seconds: f64,
    pub frames: Option<usize>,
}

fn arguments(
    config: &WorkerConfig,
    job: &Job<'_>,
    directory: &Path,
) -> Result<Vec<std::ffi::OsString>> {
    use std::ffi::OsString;
    ensure!(!job.plan.direct, "direct playback does not need a worker");
    ensure!(
        !job.plan.output_video.hdr,
        "HDR conversion is not certified"
    );
    ensure!(
        !job.plan.output_video.interlaced,
        "interlaced conversion is not certified"
    );
    ensure!(
        job.start_seconds.is_finite()
            && job.start_seconds >= 0.0
            && job.duration_seconds.is_finite()
            && job.duration_seconds > 0.0
            && job.duration_seconds <= 30.0,
        "invalid segment interval"
    );
    let mut args: Vec<OsString> =
        ["-nostdin", "-hide_banner", "-loglevel", "error", "-n"]
            .map(Into::into)
            .to_vec();
    if job.video_index.is_some() && job.plan.video != Operation::Copy {
        args.extend(["-vaapi_device".into(), config.device.as_os_str().into()]);
    }
    let rate = f64::from(job.audio_sample_rate);
    ensure!(
        job.audio_index.is_none()
            || (8000..=96000).contains(&job.audio_sample_rate),
        "invalid audio sample rate"
    );
    let warmup = if job.audio_index.is_some()
        && job.plan.audio == Operation::Aac
        && job.start_seconds > 0.0
    {
        (2048.0 / rate).min(job.start_seconds)
    } else {
        0.0
    };
    let lookahead = if job.audio_index.is_some() {
        2048.0 / rate
    } else {
        0.0
    };
    // Restrict demuxer protocol access to local source files.
    args.extend([
        "-protocol_whitelist".into(),
        "file".into(),
        "-ss".into(),
        format!("{:.9}", job.start_seconds - warmup).into(),
        "-i".into(),
        job.source.as_os_str().into(),
        "-t".into(),
        format!("{:.9}", job.duration_seconds + warmup + lookahead).into(),
    ]);
    if let Some(index) = job.video_index {
        args.extend(["-map".into(), format!("0:{index}").into()]);
    } else {
        args.push("-vn".into());
    }
    if let Some(index) = job.audio_index {
        args.extend(["-map".into(), format!("0:{index}").into()]);
    } else {
        args.push("-an".into());
    }
    if job.video_index.is_some() {
        // Normalize the local encode timeline before applying its global offset.
        // Separate decode normalization retains reordered B-frames without an
        // artificial video delay relative to the audio rendition.
        let mut bitstream_filters =
            vec!["setts=pts=PTS-STARTPTS:dts=DTS-STARTDTS".to_owned()];
        let codec = match job.plan.video {
            Operation::Copy => "copy",
            Operation::H264 => "h264_vaapi",
            Operation::Hevc => "hevc_vaapi",
            Operation::Aac => bail!("audio encoder selected for video"),
        };
        args.extend(["-c:v".into(), codec.into()]);
        if job.plan.video == Operation::Copy {
            // Input seeking may return an earlier keyframe. Retain the indexed
            // boundary by discarding copied packets whose PTS precedes it.
            args.extend(["-copypriorss:v".into(), "0".into()]);
        }
        if let Some(frames) = job.frames {
            ensure!(frames > 0, "empty video segment");
            args.extend(["-frames:v".into(), frames.to_string().into()]);
        }
        if job.plan.video != Operation::Copy {
            // Hardware encoders do not reliably inherit frame color properties.
            // Preserve known source declarations explicitly; never invent BT.709.
            if let Some(metadata) = job.source_metadata {
                if let Some(filter) =
                    color::bitstream_filter(metadata, job.plan.video)?
                {
                    bitstream_filters.push(filter);
                }
                for (flag, value) in [
                    ("-color_primaries", &metadata.color_primaries),
                    ("-color_trc", &metadata.color_transfer),
                    ("-colorspace", &metadata.color_space),
                    ("-color_range", &metadata.color_range),
                    ("-chroma_sample_location", &metadata.chroma_location),
                ] {
                    if let Some(value) = value
                        .as_deref()
                        .filter(|v| !matches!(*v, "unknown" | "unspecified"))
                    {
                        args.extend([flag.into(), value.into()]);
                    }
                }
            }
            let depth = job.plan.output_video.bit_depth;
            ensure!(
                depth == 8
                    || (depth == 10 && job.plan.video == Operation::Hevc),
                "unsupported encoder bit depth"
            );
            let pixel = if depth == 10 { "p010le" } else { "nv12" };
            let filter = if job
                .source_metadata
                .is_some_and(|m| m.color_range.as_deref() == Some("pc"))
            {
                format!(
                    "scale=iw:ih:in_range=pc:out_range=pc,format={pixel},hwupload"
                )
            } else {
                format!("format={pixel},hwupload")
            };
            let profile = if job.plan.video == Operation::H264 {
                "high"
            } else if depth == 10 {
                "main10"
            } else {
                "main"
            };
            args.extend([
                "-profile:v".into(),
                profile.into(),
                "-vf".into(),
                filter.into(),
                "-rc_mode".into(),
                "CQP".into(),
                "-qp".into(),
                "18".into(),
                "-g".into(),
                "48".into(),
            ]);
        }
        args.extend(["-bsf:v".into(), bitstream_filters.join(",").into()]);
        args.extend(["-fps_mode".into(), "passthrough".into()]);
    }
    if job.audio_index.is_some() {
        let audio = match job.plan.audio {
            Operation::Copy => "copy",
            Operation::Aac => "aac",
            _ => bail!("video encoder selected for audio"),
        };
        args.extend(["-c:a".into(), audio.into()]);
        // AAC needs neighboring PCM on both sides of a cut. Encode that overlap,
        // then discard it as packets. Preserve initial priming in the first init
        // edit list; subsequent fragments use that same init and global timeline.
        let lower = if job.start_seconds == 0.0 {
            -1.0
        } else {
            warmup - 0.5 / rate
        };
        let upper = warmup + job.duration_seconds - 0.5 / rate;
        args.extend(["-bsf:a".into(), format!(
            "noise=drop=lt(pts*tb\\,{lower:.12})+gte(pts*tb\\,{upper:.12}),setts=pts=PTS-round({warmup:.12}/TB):dts=DTS-round({warmup:.12}/TB)"
        ).into()]);
        if job.plan.audio == Operation::Aac {
            ensure!(
                (1..=8).contains(&job.audio_channels),
                "unsupported audio channel count"
            );
            args.extend([
                "-b:a".into(),
                format!("{}k", (u32::from(job.audio_channels) * 192).max(256))
                    .into(),
            ]);
        }
    }
    let offset = job.start_seconds
        + if job.start_seconds > 0.0 && job.audio_index.is_some() {
            job.audio_priming_seconds
        } else {
            0.0
        };
    args.extend(["-output_ts_offset".into(), format!("{offset:.9}").into()]);
    let fragment_options = if job.start_seconds > 0.0 {
        "use_editlist=0:movflags=+negative_cts_offsets+frag_discont"
    } else {
        "movflags=+negative_cts_offsets"
    };
    args.extend(
        [
            "-avoid_negative_ts",
            "disabled",
            "-sn",
            "-dn",
            "-f",
            "hls",
            "-hls_time",
            "3600",
            "-hls_segment_type",
            "fmp4",
            "-hls_segment_options",
            fragment_options,
            "-hls_playlist_type",
            "vod",
            "-hls_list_size",
            "0",
            "-hls_flags",
            "temp_file",
            "-hls_fmp4_init_filename",
            "init.mp4",
            "-hls_segment_filename",
        ]
        .map(Into::into),
    );
    args.push(directory.join("segment-%06d.m4s").into_os_string());
    args.push(directory.join("index.m3u8").into_os_string());
    Ok(args)
}

pub async fn start(
    config: &WorkerConfig,
    job: &Job<'_>,
) -> Result<RunningWorker> {
    let directory = config
        .cache
        .join(format!("worker-{}", uuid::Uuid::new_v4()));
    let args = arguments(config, job, &directory)?;
    tokio::fs::create_dir_all(&directory).await?;
    let error_log = std::fs::File::create(directory.join("worker.log"))?;
    let spawned = Command::new(&config.ffmpeg)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(error_log)
        .kill_on_drop(true)
        .spawn();
    match spawned {
        Ok(child) => Ok(RunningWorker { child, directory }),
        Err(error) => {
            let _ = tokio::fs::remove_dir_all(&directory).await;
            Err(error).context("start transcoder")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_model::playback_plan::Video;

    fn plan() -> Plan {
        Plan {
            version: 1,
            direct: false,
            video: Operation::Hevc,
            audio: Operation::Copy,
            output_video: Video {
                codec: "hevc".into(),
                profile: "Main 10".into(),
                width: 1920,
                height: 1080,
                bit_depth: 10,
                hdr: false,
                interlaced: false,
            },
            reasons: vec![],
        }
    }
    #[test]
    fn preserves_ten_bit_and_does_not_interpret_source_as_shell() {
        let p = plan();
        let config = WorkerConfig {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            device: "/dev/dri/renderD128".into(),
            cache: "/tmp/jobs".into(),
        };
        let source = Path::new("/media/file;$(touch unsafe).mkv");
        let job = Job {
            source_metadata: None,
            source,
            video_index: Some(1),
            audio_channels: 2,
            audio_sample_rate: 48000,
            audio_priming_seconds: 0.0,
            audio_index: Some(2),
            plan: &p,
            start_seconds: 6.0,
            duration_seconds: 6.0,
            frames: None,
        };
        let args = arguments(&config, &job, Path::new("/tmp/job")).unwrap();
        assert!(args.iter().any(|s| s == "format=p010le,hwupload"));
        assert!(args.iter().any(|s| s == source.as_os_str()));
        assert!(!args.iter().any(|s| s == "-ac" || s == "-r"));
    }
    #[test]
    fn refuses_unproved_hdr_and_invalid_audio_plan() {
        let mut p = plan();
        p.output_video.hdr = true;
        let config = WorkerConfig {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            device: "/dev/dri/renderD128".into(),
            cache: "/tmp/jobs".into(),
        };
        assert!(
            arguments(
                &config,
                &Job {
                    source_metadata: None,
                    source: Path::new("/source"),
                    video_index: Some(0),
                    audio_channels: 2,
                    audio_sample_rate: 48000,
                    audio_priming_seconds: 0.0,
                    audio_index: None,
                    plan: &p,
                    start_seconds: 0.0,
                    duration_seconds: 6.0,
                    frames: None,
                },
                Path::new("/tmp/job")
            )
            .is_err()
        );
        p.output_video.hdr = false;
        p.audio = Operation::Hevc;
        assert!(
            arguments(
                &config,
                &Job {
                    source_metadata: None,
                    source: Path::new("/source"),
                    video_index: Some(0),
                    audio_channels: 2,
                    audio_sample_rate: 48000,
                    audio_priming_seconds: 0.0,
                    audio_index: Some(1),
                    plan: &p,
                    start_seconds: 0.0,
                    duration_seconds: 6.0,
                    frames: None,
                },
                Path::new("/tmp/job")
            )
            .is_err()
        );
    }
}
