//! Opt-in transcoding primitives. No default playback route invokes this module.
pub mod capability;
pub mod probe;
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
    pub source: &'a Path,
    pub video_index: u32,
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
    if job.plan.video != Operation::Copy {
        args.extend(["-vaapi_device".into(), config.device.as_os_str().into()]);
    }
    // Restrict demuxer protocol access to local source files.
    args.extend([
        "-protocol_whitelist".into(),
        "file".into(),
        "-ss".into(),
        format!("{:.9}", job.start_seconds).into(),
        "-i".into(),
        job.source.as_os_str().into(),
        "-t".into(),
        format!("{:.9}", job.duration_seconds).into(),
        "-map".into(),
        format!("0:{}", job.video_index).into(),
    ]);
    if let Some(index) = job.audio_index {
        args.extend(["-map".into(), format!("0:{index}").into()]);
    } else {
        args.push("-an".into());
    }
    let codec = match job.plan.video {
        Operation::Copy => "copy",
        Operation::H264 => "h264_vaapi",
        Operation::Hevc => "hevc_vaapi",
        Operation::Aac => bail!("audio encoder selected for video"),
    };
    args.extend(["-c:v".into(), codec.into()]);
    if let Some(frames) = job.frames {
        ensure!(frames > 0, "empty video segment");
        args.extend(["-frames:v".into(), frames.to_string().into()]);
    }
    if job.plan.video != Operation::Copy {
        let depth = job.plan.output_video.bit_depth;
        ensure!(
            depth == 8 || (depth == 10 && job.plan.video == Operation::Hevc),
            "unsupported encoder bit depth"
        );
        let pixel = if depth == 10 { "p010le" } else { "nv12" };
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
            format!("format={pixel},hwupload").into(),
            "-rc_mode".into(),
            "CQP".into(),
            "-qp".into(),
            "18".into(),
            "-g".into(),
            "48".into(),
        ]);
    }
    if job.audio_index.is_some() {
        let audio = match job.plan.audio {
            Operation::Copy => "copy",
            Operation::Aac => "aac",
            _ => bail!("video encoder selected for audio"),
        };
        args.extend(["-c:a".into(), audio.into()]);
        if job.plan.audio == Operation::Aac {
            args.extend(["-b:a".into(), "384k".into()]);
        }
    }
    args.extend(
        [
            "-avoid_negative_ts",
            "make_zero",
            "-sn",
            "-dn",
            "-fps_mode",
            "passthrough",
            "-f",
            "hls",
            "-hls_time",
            "3600",
            "-hls_segment_type",
            "fmp4",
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
            source,
            video_index: 1,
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
                    source: Path::new("/source"),
                    video_index: 0,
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
                    source: Path::new("/source"),
                    video_index: 0,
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
