//! Complete VOD timelines permit native seeking before any segments are encoded.
use super::{WorkerConfig, probe::Description};
use anyhow::{Context, Result, ensure};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

#[derive(Debug, Clone, Copy)]
pub struct Segment {
    pub start: f64,
    pub duration: f64,
    pub frames: Option<usize>,
}

pub async fn build(
    config: &WorkerConfig,
    source: &Path,
    description: &Description,
    copy: bool,
) -> Result<Vec<Segment>> {
    let duration = description.duration_seconds;
    let mut boundaries = vec![0.0];
    let mut packet_boundaries = vec![0usize];
    if copy {
        // Packet inspection does not decode the feature. Only keyframe timestamps
        // are retained, with bounded time, line count and line length.
        let mut child = Command::new(&config.ffprobe)
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-select_streams",
            ])
            .arg(description.video_index.to_string())
            .args([
                "-show_packets",
                "-show_entries",
                "packet=pts_time,flags",
                "-of",
                "csv=p=0",
            ])
            .arg(source)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let result = tokio::time::timeout(Duration::from_secs(60), async {
            let mut reader = BufReader::new(
                child.stdout.take().context("missing packet probe output")?,
            );
            let mut line = String::new();
            let mut count = 0usize;
            loop {
                line.clear();
                let n = reader.read_line(&mut line).await?;
                if n == 0 {
                    break;
                }
                count += 1;
                ensure!(
                    count <= 10_000_000 && n < 256,
                    "packet index limit exceeded"
                );
                let mut parts = line.trim().split(',');
                let time = parts.next().unwrap_or("");
                if !parts.next().unwrap_or("").contains('K') {
                    continue;
                }
                let time: f64 = time.parse()?;
                ensure!(time.is_finite(), "invalid packet timestamp");
                if time >= boundaries.last().unwrap() + 6.0 && time < duration {
                    ensure!(
                        time - boundaries.last().unwrap() <= 30.0,
                        "keyframes too far apart"
                    );
                    boundaries.push(time);
                    packet_boundaries.push(count - 1);
                }
            }
            packet_boundaries.push(count);
            ensure!(child.wait().await?.success(), "packet probe failed");
            Ok::<_, anyhow::Error>(())
        })
        .await;
        if !matches!(&result, Ok(Ok(()))) {
            let _ = child.kill().await;
        }
        result.context("packet probe timed out")??;
    } else {
        let (num, den) = description
            .frame_rate
            .split_once('/')
            .context("invalid frame rate")?;
        let fps = num.parse::<f64>()? / den.parse::<f64>()?;
        ensure!(
            fps.is_finite() && (1.0..=240.0).contains(&fps),
            "unsupported frame rate"
        );
        let step = (fps * 6.0).ceil() / fps;
        let mut next = step;
        while next < duration {
            boundaries.push(next);
            next = step * boundaries.len() as f64;
        }
    }
    boundaries.push(duration);
    let segments: Vec<_> = boundaries
        .windows(2)
        .enumerate()
        .map(|(index, pair)| Segment {
            start: pair[0],
            duration: pair[1] - pair[0],
            frames: copy.then(|| {
                packet_boundaries[index + 1] - packet_boundaries[index]
            }),
        })
        .collect();
    ensure!(
        segments
            .iter()
            .all(|s| s.duration > 0.0 && s.duration <= 30.0),
        "uncertified segment duration"
    );
    ensure!(segments.len() <= 20_000, "too many segments");
    Ok(segments)
}

pub fn playlist(segments: &[Segment], url: impl Fn(&str) -> String) -> String {
    let target = segments
        .iter()
        .map(|s| s.duration.ceil() as u32)
        .max()
        .unwrap_or(6);
    let mut text = format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n"
    );
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            text.push_str("#EXT-X-DISCONTINUITY\n");
        }
        text.push_str(&format!(
            "#EXT-X-MAP:URI=\"{}\"\n#EXTINF:{:.9},\n{}\n",
            url(&format!("init-{index:06}.mp4")),
            segment.duration,
            url(&format!("segment-{index:06}.m4s"))
        ));
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vod_exposes_future_seek_targets_with_independent_initialization() {
        let text = playlist(
            &[
                Segment {
                    start: 0.0,
                    duration: 6.006,
                    frames: None,
                },
                Segment {
                    start: 6.006,
                    duration: 1.0,
                    frames: None,
                },
            ],
            str::to_owned,
        );
        assert!(text.contains("#EXT-X-TARGETDURATION:7"));
        assert!(text.contains(
            "#EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"init-000001.mp4\""
        ));
        assert!(text.ends_with("#EXT-X-ENDLIST\n"));
    }
}
