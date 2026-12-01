//! Real media acceptance, explicitly run in an isolated queue GPU check.
use anyhow::{Context, Result, ensure};
use ferrex_model::playback_plan::{Operation, Plan};
use ferrex_server::infra::transcoding::{
    WorkerConfig,
    probe::{self, Selection},
    session::{NewSession, Sessions},
    timeline,
};
use std::{path::Path, process::Command, time::Duration};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn run(args: &[&str]) -> Result<String> {
    let output = Command::new(args[0]).args(&args[1..]).output()?;
    ensure!(
        output.status.success(),
        "{} failed: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8_lossy(&output.stdout).into())
}
async fn materialize(
    session: &ferrex_server::infra::transcoding::session::Session,
    index: usize,
    path: &Path,
) -> Result<()> {
    let mut bytes = session.asset(&format!("init-{index:06}.mp4")).await?;
    bytes.extend(session.asset(&format!("segment-{index:06}.m4s")).await?);
    tokio::fs::write(path, bytes).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires explicit ferrex-dev check --gpu and pinned FFmpeg"]
async fn real_gpu_segments_seek_quality_and_cancellation() -> Result<()> {
    let device = std::env::var_os("FERREX_TEST_GPU")
        .context("use ferrex-dev check --gpu")?;
    let temp = tempfile::tempdir()?;
    let source = temp.path().join("source.mov");
    run(&[
        "ffmpeg",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=640x360:rate=24:duration=18",
        "-f",
        "lavfi",
        "-i",
        "aevalsrc=0.05*sin(2*PI*(440*t+1*t*t))|0.05*sin(2*PI*(550*t+2*t*t))|0.05*sin(2*PI*(660*t+3*t*t))|0.05*sin(2*PI*(70*t+0.1*t*t))|0.05*sin(2*PI*(880*t+5*t*t))|0.05*sin(2*PI*(990*t+6*t*t)):s=48000:d=18:c=5.1",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
        "-colorspace",
        "bt709",
        "-color_range",
        "tv",
        "-c:v",
        "libx264",
        "-qp",
        "0",
        "-profile:v",
        "high444",
        "-bsf:v",
        "h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=0:chroma_sample_loc_type=0",
        "-c:a",
        "pcm_s16le",
        "-sample_fmt:a",
        "s16",
        source.to_str().unwrap(),
    ])?;
    let config = WorkerConfig {
        ffmpeg: "ffmpeg".into(),
        ffprobe: "ffprobe".into(),
        device: device.into(),
        cache: temp.path().join("jobs"),
    };
    let full_range = temp.path().join("full-range.mov");
    run(&[
        "ffmpeg",
        "-v",
        "error",
        "-i",
        source.to_str().unwrap(),
        "-vf",
        "scale=iw:ih:in_range=tv:out_range=pc",
        "-pix_fmt",
        "yuv420p",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
        "-colorspace",
        "bt709",
        "-color_range",
        "pc",
        "-chroma_sample_location",
        "center",
        "-c:v",
        "libx264",
        "-qp",
        "0",
        "-profile:v",
        "high444",
        "-bsf:v",
        "h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1:video_full_range_flag=1:chroma_sample_loc_type=1",
        "-c:a",
        "copy",
        full_range.to_str().unwrap(),
    ])?;
    let sessions = Sessions::default();
    let proved = sessions.capabilities(&config).await;
    ensure!(
        proved.contains(&Operation::H264),
        "H264 runtime probe failed"
    );
    for (operation, source) in [
        (Operation::H264, &source),
        (Operation::Hevc, &source),
        (Operation::Hevc, &full_range),
    ] {
        let description =
            probe::inspect(&config.ffprobe, source, &Selection::default())
                .await?;
        ensure!(
            proved.contains(&operation),
            "required encoder unavailable: {operation:?}"
        );
        let source_audio = description
            .tracks
            .iter()
            .find(|track| track.kind == "audio")
            .context("missing fixture audio")?;
        ensure!(
            matches!(
                source_audio.channel_layout.as_deref(),
                Some("5.1" | "5.1(side)")
            ),
            "fixture did not retain its surround layout: {:?}",
            source_audio.channel_layout
        );
        ensure!(
            description.color_primaries.as_deref() == Some("bt709")
                && description.color_transfer.as_deref() == Some("bt709"),
            "fixture lost source color declarations"
        );
        let mut video = description.selected.video.clone();
        video.codec = if operation == Operation::H264 {
            "h264"
        } else {
            "hevc"
        }
        .into();
        video.bit_depth = if operation == Operation::H264 { 8 } else { 10 };
        video.profile = if operation == Operation::H264 {
            "High"
        } else {
            "Main 10"
        }
        .into();
        let media = Uuid::new_v4();
        let owner = Uuid::new_v4();
        let shutdown = CancellationToken::new();
        let session = sessions
            .create(
                &config,
                NewSession {
                    capabilities: ferrex_model::playback_plan::Capabilities {
                        version: 1,
                        containers: vec![],
                        video: vec![],
                        audio: vec!["aac".into()],
                        max_audio_channels: 8,
                        subtitles: vec![],
                        hls_fmp4: true,
                    },
                    source: source.clone(),
                    media,
                    owner,
                    plan: Plan {
                        version: 1,
                        direct: false,
                        video: operation,
                        audio: Operation::Aac,
                        output_video: video.clone(),
                        reasons: vec![],
                    },
                    description: description.clone(),
                },
                shutdown.clone(),
            )
            .await?;
        assert!(
            sessions
                .get(session.id, media, Uuid::new_v4())
                .await
                .is_err()
        );
        assert!(
            sessions
                .get(session.id, Uuid::new_v4(), owner)
                .await
                .is_err()
        );
        let manifest = timeline::playlist(&session.segments, str::to_owned);
        assert!(manifest.contains("segment-000002.m4s"));
        // Seek forward before first playback, then rewind and repeat the cached seek.
        for index in [2usize, 0, 1, 2] {
            let output = temp.path().join(format!("{operation:?}-{index}.mp4"));
            materialize(&session, index, &output).await?;
            run(&[
                "ffmpeg",
                "-v",
                "error",
                "-xerror",
                "-i",
                output.to_str().unwrap(),
                "-f",
                "null",
                "-",
            ])?;
            let inspected =
                probe::inspect(&config.ffprobe, &output, &Selection::default())
                    .await?;
            assert_eq!(inspected.selected.video.codec, video.codec);
            assert_eq!(inspected.selected.video.bit_depth, video.bit_depth);
            assert_eq!(
                inspected.selected.video.width,
                description.selected.video.width
            );
            assert_eq!(
                inspected.selected.video.height,
                description.selected.video.height
            );
            assert_eq!(inspected.selected.audio_channels, 0);
            assert_eq!(inspected.color_primaries.as_deref(), Some("bt709"));
            assert_eq!(inspected.color_transfer.as_deref(), Some("bt709"));
            assert_eq!(inspected.color_space.as_deref(), Some("bt709"));
            assert_eq!(inspected.color_range, description.color_range);
            if description
                .chroma_location
                .as_deref()
                .is_some_and(|s| s != "unspecified" && s != "unknown")
            {
                assert_eq!(
                    inspected.chroma_location,
                    description.chroma_location
                );
            }
            let info: serde_json::Value = serde_json::from_str(&run(&[
                "ffprobe",
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-count_frames",
                "-show_streams",
                "-of",
                "json",
                output.to_str().unwrap(),
            ])?)?;
            assert_eq!(info["streams"][0]["nb_read_frames"], "144");
            let reference = temp.path().join("reference.mkv");
            run(&[
                "ffmpeg",
                "-y",
                "-v",
                "error",
                "-ss",
                &(index * 6).to_string(),
                "-i",
                source.to_str().unwrap(),
                "-t",
                "6",
                "-an",
                "-c:v",
                "ffv1",
                reference.to_str().unwrap(),
            ])?;
            let metrics = Command::new("ffmpeg").args(["-v","info","-i",output.to_str().unwrap(),"-i",reference.to_str().unwrap(),"-lavfi","[0:v]settb=1/24,setpts=N,format=yuv420p[d];[1:v]settb=1/24,setpts=N,format=yuv420p[r];[d][r]ssim","-an","-f","null","-"]).output()?;
            ensure!(metrics.status.success(), "SSIM failed");
            let stderr = String::from_utf8_lossy(&metrics.stderr);
            let score: f64 = stderr
                .rsplit("All:")
                .next()
                .context("missing SSIM")?
                .split_whitespace()
                .next()
                .context("missing SSIM value")?
                .parse()?;
            ensure!(score >= 0.98, "quality floor failed: {score}");
            println!(
                "codec={operation:?} segment={index} frames=144 SSIM={score}"
            );
        }
        validate_continuous_video(&session, temp.path()).await?;
        validate_continuous_audio(&session, source, temp.path(), 35.0).await?;
        #[cfg(target_os = "linux")]
        if operation == Operation::H264 {
            cancel_active_worker(
                &sessions,
                &config,
                &session,
                source,
                temp.path(),
            )
            .await?;
        }
        sessions.cancel(session.id, media, owner).await?;
        ensure!(
            session.asset("segment-000000.m4s").await.is_err(),
            "cancelled session served bytes"
        );
        shutdown.cancel();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut remaining = tokio::fs::read_dir(&config.cache).await?;
    while let Some(entry) = remaining.next_entry().await? {
        assert_eq!(
            entry.file_name(),
            ".transcode.lock",
            "cancel left cached jobs"
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
async fn cancel_active_worker(
    sessions: &Sessions,
    config: &WorkerConfig,
    template: &ferrex_server::infra::transcoding::session::Session,
    source: &Path,
    root: &Path,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let binary = std::env::var("FERREX_TRANSCODE_FFMPEG")?;
    let pid_path = root.join("active-ffmpeg.pid");
    let wrapper = root.join("realtime-ffmpeg");
    // exec retains the worker PID; -re makes a real encode remain active long
    // enough to prove session cancellation kills and reaps it, without fake media.
    tokio::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$$\" > '{}'\nexec '{}' -re \"$@\"\n",
            pid_path.display(),
            binary
        ),
    )
    .await?;
    tokio::fs::set_permissions(
        &wrapper,
        std::fs::Permissions::from_mode(0o700),
    )
    .await?;
    let mut slow = config.clone();
    slow.ffmpeg = wrapper;
    let shutdown = CancellationToken::new();
    let active = sessions
        .create(
            &slow,
            NewSession {
                source: source.to_owned(),
                media: Uuid::new_v4(),
                owner: template.owner,
                plan: template.plan.clone(),
                description: template.description.clone(),
                capabilities: ferrex_model::playback_plan::Capabilities {
                    version: 1,
                    containers: vec![],
                    video: vec![],
                    audio: vec!["aac".into()],
                    max_audio_channels: 8,
                    subtitles: vec![],
                    hls_fmp4: true,
                },
            },
            shutdown.clone(),
        )
        .await?;
    let requesting = active.clone();
    let encoding =
        tokio::spawn(
            async move { requesting.asset("segment-000000.m4s").await },
        );
    let pid = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(text) = tokio::fs::read_to_string(&pid_path).await {
                if let Ok(pid) = text.trim().parse::<u32>() {
                    if let Ok(exe) =
                        tokio::fs::read_link(format!("/proc/{pid}/exe")).await
                    {
                        if exe.to_string_lossy().contains("ffmpeg") {
                            break pid;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    sessions
        .cancel(active.id, active.media, active.owner)
        .await?;
    let result =
        tokio::time::timeout(Duration::from_secs(3), encoding).await??;
    ensure!(result.is_err(), "cancelled active encode returned media");
    ensure!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "cancel left FFmpeg running"
    );
    shutdown.cancel();
    println!("active FFmpeg cancellation: interrupted and reaped");
    Ok(())
}

/// Compare the entire rendition, including both joins, at source sample positions.
/// No alignment search or async resampling may hide gaps, drift or encoder delay.
async fn validate_continuous_audio(
    session: &ferrex_server::infra::transcoding::session::Session,
    source: &Path,
    root: &Path,
    minimum_snr: f64,
) -> Result<()> {
    for rendition in &session.audio {
        let directory =
            root.join(format!("audio-{}-{}", session.id, rendition.index));
        tokio::fs::create_dir_all(&directory).await?;
        let prefix = format!("audio-{:06}-", rendition.index);
        // Generate future audio before the initial fragment, as a seek does.
        for index in (0..rendition.segments.len()).rev() {
            let name = format!("{prefix}segment-{index:06}.m4s");
            tokio::fs::write(
                directory.join(&name),
                session.asset(&name).await?,
            )
            .await?;
        }
        let init = format!("{prefix}init-000000.mp4");
        tokio::fs::write(directory.join(&init), session.asset(&init).await?)
            .await?;
        let playlist = directory.join("index.m3u8");
        tokio::fs::write(
            &playlist,
            session.playlist(&format!("{prefix}index.m3u8"), str::to_owned)?,
        )
        .await?;
        let info: serde_json::Value = serde_json::from_str(&run(&[
            "ffprobe",
            "-v",
            "error",
            "-allowed_extensions",
            "ALL",
            "-show_streams",
            "-of",
            "json",
            playlist.to_str().unwrap(),
        ])?)?;
        let track = session
            .description
            .tracks
            .iter()
            .find(|t| t.index == rendition.index)
            .unwrap();
        assert_eq!(info["streams"][0]["channels"], rendition.channels);
        assert_eq!(
            info["streams"][0]["channel_layout"].as_str(),
            track.channel_layout.as_deref()
        );
        assert_eq!(
            info["streams"][0]["sample_rate"],
            rendition.sample_rate.to_string()
        );
        let reference = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-i",
                source.to_str().unwrap(),
                "-map",
                &format!("0:{}", rendition.index),
                "-t",
                "18",
                "-vn",
                "-f",
                "f32le",
                "-",
            ])
            .output()?;
        // Audio-only HLS can start before zero for codec preroll. Preserve the
        // movie's fixed zero origin and discard only that declared negative time;
        // allowing FFmpeg to shift it would manufacture a false lip-sync error.
        let decoded = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-copyts",
                "-allowed_extensions",
                "ALL",
                "-i",
                playlist.to_str().unwrap(),
                "-vn",
                "-af",
                "atrim=start=0",
                "-f",
                "f32le",
                "-",
            ])
            .output()?;
        ensure!(
            reference.status.success() && decoded.status.success(),
            "continuous audio decode failed"
        );
        let frame_bytes = usize::from(rendition.channels) * 4;
        ensure!(
            decoded.stdout.len() >= reference.stdout.len()
                && decoded.stdout.len()
                    <= reference.stdout.len() + 1536 * frame_bytes,
            "audio sample count differs: decoded={} reference={}",
            decoded.stdout.len() / frame_bytes,
            reference.stdout.len() / frame_bytes
        );
        let mut signal = 0.0f64;
        let mut noise = 0.0f64;
        for (r, d) in reference
            .stdout
            .chunks_exact(4)
            .zip(decoded.stdout.chunks_exact(4))
        {
            let r = f32::from_le_bytes(r.try_into().unwrap()) as f64;
            let d = f32::from_le_bytes(d.try_into().unwrap()) as f64;
            signal += r * r;
            noise += (r - d) * (r - d);
        }
        let snr = 10.0 * (signal / noise).log10();
        ensure!(
            snr >= minimum_snr,
            "continuous audio alignment/quality failed: {snr}dB"
        );
        println!(
            "continuous audio codec={} operation={:?} channels={} rate={} samples={} SNR={snr}dB",
            track.codec,
            rendition.operation,
            rendition.channels,
            rendition.sample_rate,
            decoded.stdout.len() / frame_bytes
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires pinned FFmpeg through ferrex-dev check"]
async fn copied_audio_preserves_samples_across_fragment_boundaries()
-> Result<()> {
    for (codec, rate) in [
        ("aac", 48000),
        ("aac", 44100),
        ("ac3", 48000),
        ("eac3", 48000),
    ] {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("source.mp4");
        run(&[
            "ffmpeg",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24:duration=18",
            "-f",
            "lavfi",
            "-i",
            &format!(
                "aevalsrc=0.08*sin(2*PI*(440*t+3*t*t))|0.08*sin(2*PI*(550*t+5*t*t)):s={rate}:d=18:c=stereo"
            ),
            "-c:v",
            "libx264",
            "-g",
            "48",
            "-c:a",
            codec,
            "-b:a",
            "384k",
            source.to_str().unwrap(),
        ])?;
        let config = WorkerConfig {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            device: "/absent".into(),
            cache: temp.path().join("jobs"),
        };
        let description =
            probe::inspect(&config.ffprobe, &source, &Selection::default())
                .await?;
        let sessions = Sessions::default();
        let shutdown = CancellationToken::new();
        let session = sessions
            .create(
                &config,
                NewSession {
                    capabilities: ferrex_model::playback_plan::Capabilities {
                        version: 1,
                        containers: vec![],
                        video: vec![],
                        audio: vec![codec.into()],
                        max_audio_channels: 2,
                        subtitles: vec![],
                        hls_fmp4: true,
                    },
                    source: source.clone(),
                    media: Uuid::new_v4(),
                    owner: Uuid::new_v4(),
                    plan: Plan {
                        version: 1,
                        direct: false,
                        video: Operation::Copy,
                        audio: Operation::Copy,
                        output_video: description.selected.video.clone(),
                        reasons: vec![],
                    },
                    description,
                },
                shutdown.clone(),
            )
            .await?;
        validate_continuous_audio(&session, &source, temp.path(), 90.0).await?;
        sessions
            .cancel(session.id, session.media, session.owner)
            .await?;
        shutdown.cancel();
    }
    Ok(())
}

async fn validate_continuous_video(
    session: &ferrex_server::infra::transcoding::session::Session,
    root: &Path,
) -> Result<()> {
    let directory = root.join(format!("video-{}", session.id));
    tokio::fs::create_dir_all(&directory).await?;
    for index in 0..session.segments.len() {
        let name = format!("segment-{index:06}.m4s");
        tokio::fs::write(directory.join(&name), session.asset(&name).await?)
            .await?;
    }
    tokio::fs::write(
        directory.join("init-000000.mp4"),
        session.asset("init-000000.mp4").await?,
    )
    .await?;
    let playlist = directory.join("index.m3u8");
    tokio::fs::write(&playlist, session.playlist("video.m3u8", str::to_owned)?)
        .await?;
    let info: serde_json::Value = serde_json::from_str(&run(&[
        "ffprobe",
        "-v",
        "error",
        "-allowed_extensions",
        "ALL",
        "-show_frames",
        "-show_entries",
        "frame=best_effort_timestamp_time",
        "-of",
        "json",
        playlist.to_str().unwrap(),
    ])?)?;
    let frames = info["frames"].as_array().context("missing frames")?;
    ensure!(
        frames.len() == 432,
        "continuous video lost/duplicated frames: {}",
        frames.len()
    );
    for (index, frame) in frames.iter().enumerate() {
        let time: f64 = frame["best_effort_timestamp_time"]
            .as_str()
            .context("missing frame timestamp")?
            .parse()?;
        ensure!(
            (time - index as f64 / 24.0).abs() < 0.002,
            "video timeline gap/drift at frame {index}: {time}"
        );
    }
    println!(
        "continuous video: 432 frames, complete 18s presentation timeline"
    );
    Ok(())
}
