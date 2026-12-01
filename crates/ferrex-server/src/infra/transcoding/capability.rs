//! Probe real VA-API initialization and output before offering an encoder.
use super::WorkerConfig;
use ferrex_model::playback_plan::Operation;
use std::{process::Stdio, time::Duration};
use tokio::process::Command;

pub async fn probe(config: &WorkerConfig) -> Vec<Operation> {
    let directory =
        config.cache.join(format!("probe-{}", uuid::Uuid::new_v4()));
    if tokio::fs::create_dir_all(&directory).await.is_err() {
        return vec![];
    }
    let mut supported = Vec::new();
    for (codec, operation, depths) in [
        ("h264", Operation::H264, &[8][..]),
        ("hevc", Operation::Hevc, &[8, 10][..]),
    ] {
        let mut valid = true;
        for depth in depths {
            let output = directory.join(format!("{codec}-{depth}.mp4"));
            let format = if *depth == 10 { "p010le" } else { "nv12" };
            let profile = if codec == "h264" {
                "high"
            } else if *depth == 10 {
                "main10"
            } else {
                "main"
            };
            let launched = Command::new(&config.ffmpeg)
                .args(["-nostdin", "-v", "error", "-vaapi_device"])
                .arg(&config.device)
                .args([
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=320x180:rate=24:duration=0.25",
                    "-vf",
                    &format!("format={format},hwupload"),
                    "-c:v",
                    &format!("{codec}_vaapi"),
                    "-profile:v",
                    profile,
                    "-rc_mode",
                    "CQP",
                    "-qp",
                    "18",
                ])
                .arg(&output)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn();
            let Ok(mut child) = launched else {
                valid = false;
                break;
            };
            let result =
                tokio::time::timeout(Duration::from_secs(15), child.wait())
                    .await;
            if !matches!(result,Ok(Ok(status)) if status.success()) {
                let _ = child.kill().await;
                valid = false;
                break;
            }
            let decoded = Command::new(&config.ffmpeg)
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-xerror",
                    "-protocol_whitelist",
                    "file",
                    "-i",
                ])
                .arg(&output)
                .args(["-f", "null", "-"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn();
            let Ok(mut decoder) = decoded else {
                valid = false;
                break;
            };
            if !matches!(tokio::time::timeout(Duration::from_secs(15), decoder.wait()).await, Ok(Ok(status)) if status.success())
            {
                let _ = decoder.kill().await;
                valid = false;
                break;
            }
            match super::probe::inspect(
                &config.ffprobe,
                &output,
                &Default::default(),
            )
            .await
            {
                Ok(d)
                    if d.selected.video.codec == codec
                        && d.selected.video.bit_depth == *depth => {}
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if valid {
            supported.push(operation);
        }
    }
    let _ = tokio::fs::remove_dir_all(directory).await;
    supported
}
