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
    if copy {
        return Ok(packet_timeline(
            config,
            source,
            description.video_index,
            description.duration_seconds,
            true,
        )
        .await?
        .0);
    }
    let (num, den) = description
        .frame_rate
        .split_once('/')
        .context("invalid frame rate")?;
    let fps = num.parse::<f64>()? / den.parse::<f64>()?;
    ensure!(
        fps.is_finite() && (1.0..=240.0).contains(&fps),
        "unsupported frame rate"
    );
    grid(description.duration_seconds, (fps * 6.0).ceil() / fps)
}

pub fn grid(duration: f64, step: f64) -> Result<Vec<Segment>> {
    ensure!(
        duration.is_finite()
            && duration > 0.0
            && step.is_finite()
            && step >= 6.0,
        "invalid timeline"
    );
    let count = (duration / step).ceil() as usize;
    ensure!(count <= 20_000, "too many segments");
    let mut segments: Vec<_> = (0..count)
        .map(|i| {
            let start = i as f64 * step;
            Segment {
                start,
                duration: (duration - start).min(step),
                frames: None,
            }
        })
        .collect();
    // Container duration can include a codec's final audio padding after video
    // ends. Do not advertise a tiny separate video segment that has no frames.
    // Merging retains the entire interval (including genuine final video frames).
    if segments.len() > 1 && segments.last().unwrap().duration < 1.0 {
        let tail = segments.pop().unwrap();
        segments.last_mut().unwrap().duration += tail.duration;
    }
    Ok(segments)
}

/// Index actual packet boundaries for stream copy. Audio packet sizes and encoder
/// delay vary by codec/container; never assume a fixed AAC-sized frame for them.
pub async fn packet_timeline(
    config: &WorkerConfig,
    source: &Path,
    stream: u32,
    duration: f64,
    keyframes: bool,
) -> Result<(Vec<Segment>, f64)> {
    let mut child = Command::new(&config.ffprobe)
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-select_streams",
        ])
        .arg(stream.to_string())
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
        let mut boundaries = vec![(0.0, 0usize)];
        let mut first = None;
        let mut line = String::new();
        let mut count = 0usize;
        loop {
            line.clear();
            let n = reader.read_line(&mut line).await?;
            if n == 0 {
                break;
            }
            ensure!(
                count <= 10_000_000 && n < 256,
                "packet index limit exceeded"
            );
            let mut parts = line.trim().split(',');
            let time = parts.next().unwrap_or("");
            let Some(flags) = parts.next() else {
                continue;
            };
            if !flags.bytes().all(|b| b == b'_' || b.is_ascii_uppercase()) {
                continue;
            }
            let time: f64 = time.parse()?;
            ensure!(time.is_finite(), "invalid packet timestamp");
            first.get_or_insert(time);
            if (!keyframes || flags.contains('K'))
                && time >= boundaries.last().unwrap().0 + 6.0
                && time < duration
            {
                ensure!(
                    time - boundaries.last().unwrap().0 <= 30.0,
                    "packet boundaries too far apart"
                );
                boundaries.push((time, count));
            }
            count += 1;
        }
        ensure!(child.wait().await?.success(), "packet probe failed");
        let first = first.context("empty stream")?;
        ensure!(
            (-1.0..=0.001).contains(&first),
            "nonzero stream origin is not certified"
        );
        boundaries.push((duration, count));
        let segments: Vec<_> = boundaries
            .windows(2)
            .map(|w| Segment {
                start: w[0].0,
                duration: w[1].0 - w[0].0,
                frames: keyframes.then_some(w[1].1 - w[0].1),
            })
            .collect();
        ensure!(
            segments.len() <= 20_000
                && segments
                    .iter()
                    .all(|s| s.duration > 0.0 && s.duration <= 30.0),
            "uncertified segment duration"
        );
        Ok((segments, (-first).max(0.0)))
    })
    .await;
    if !matches!(&result, Ok(Ok(_))) {
        let _ = child.kill().await;
    }
    result.context("packet probe timed out")?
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
    // A stable initialization section preserves decoder state across boundaries.
    // Later fragments carry global tfdt timestamps and the same codec configuration.
    text.push_str(&format!("#EXT-X-MAP:URI=\"{}\"\n", url("init-000000.mp4")));
    for (index, segment) in segments.iter().enumerate() {
        text.push_str(&format!(
            "#EXTINF:{:.9},\n{}\n",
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
    fn short_container_tail_never_becomes_an_empty_seek_target() {
        for duration in [18.021333, 18.5] {
            let segments = grid(duration, 6.0).unwrap();
            assert_eq!(segments.len(), 3);
            assert_eq!(segments.last().unwrap().start, 12.0);
            assert!(
                (segments.iter().map(|s| s.duration).sum::<f64>() - duration)
                    .abs()
                    < 1e-9
            );
            assert!(
                (segments.last().unwrap().duration - (duration - 12.0)).abs()
                    < 1e-9
            );
        }
        assert_eq!(grid(19.0, 6.0).unwrap().len(), 4);
        assert_eq!(grid(0.5, 6.0).unwrap()[0].duration, 0.5);
    }
    #[test]
    fn vod_exposes_future_seek_targets_on_one_continuous_timeline() {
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
        assert!(!text.contains("#EXT-X-DISCONTINUITY"));
        assert_eq!(text.matches("#EXT-X-MAP").count(), 1);
        assert!(text.contains("segment-000001.m4s"));
        assert!(text.ends_with("#EXT-X-ENDLIST\n"));
    }
}
