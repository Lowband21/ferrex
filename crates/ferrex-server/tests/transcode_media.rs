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
    let source = temp.path().join("source.mkv");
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
        "sine=frequency=440:sample_rate=48000:duration=18",
        "-c:v",
        "ffv1",
        "-c:a",
        "pcm_s16le",
        source.to_str().unwrap(),
    ])?;
    let config = WorkerConfig {
        ffmpeg: "ffmpeg".into(),
        ffprobe: "ffprobe".into(),
        device: device.into(),
        cache: temp.path().join("jobs"),
    };
    let description =
        probe::inspect(&config.ffprobe, &source, &Selection::default()).await?;
    let sessions = Sessions::default();
    let proved = sessions.capabilities(&config).await;
    ensure!(
        proved.contains(&Operation::H264),
        "H264 runtime probe failed"
    );
    for operation in [Operation::H264, Operation::Hevc] {
        ensure!(
            proved.contains(&operation),
            "required encoder unavailable: {operation:?}"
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
            assert_eq!(
                inspected.selected.audio_channels,
                description.selected.audio_channels
            );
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
            let metrics = Command::new("ffmpeg").args(["-v","info","-i",output.to_str().unwrap(),"-i",reference.to_str().unwrap(),"-lavfi","[0:v]setpts=PTS-STARTPTS,format=yuv420p[d];[1:v]setpts=PTS-STARTPTS,format=yuv420p[r];[d][r]ssim","-an","-f","null","-"]).output()?;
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
