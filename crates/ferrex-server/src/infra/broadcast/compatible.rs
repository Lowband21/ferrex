//! A compatible presentation is a view of a screen's own closed parts.
//! No second provider connection, extra tuner, recording changes or writes.
//! Preserve the transport clock so sliding cursors and WebVTT still line up.
use super::{Problem, Result, disk::Part};
use axum::body::Bytes;
use ferrex_transcode::tools::Tools;
use serde::Deserialize;
use std::{path::Path, time::Duration};
use tokio::sync::{Mutex, Semaphore};

static SLOTS: Semaphore = Semaphore::const_new(2);
const MAX_OUTPUT: usize = 32 * 1024 * 1024;
const MAX_REPEAT: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Copy {
    // A decoder can immediately ask again for the same segment. Coalesce
    // retries within a single authorized presentation only.
    last: Mutex<Option<(u64, Option<Bytes>)>>,
}

impl Copy {
    pub(super) async fn part(
        &self,
        tools: &Tools,
        part: &Part,
    ) -> Result<Option<Bytes>> {
        tokio::time::timeout(Duration::from_secs(16), self.prepare(tools, part))
            .await
            .map_err(|_| Problem::Converter)?
    }
    async fn prepare(
        &self,
        tools: &Tools,
        part: &Part,
    ) -> Result<Option<Bytes>> {
        let mut last = self.last.lock().await;
        if let Some((serial, data)) = last.as_ref()
            && *serial == part.serial
        {
            return Ok(data.clone());
        }
        let _slot = SLOTS.acquire().await.map_err(|_| Problem::Converter)?;
        let tracks = probe(tools, &part.path).await?;
        let Some(change) = tracks.change() else {
            *last = Some((part.serial, None));
            return Ok(None);
        };
        let mut cmd = tools.ffmpeg();
        cmd.args([
            "-v",
            "error",
            "-nostdin",
            "-protocol_whitelist",
            "file",
            "-f",
            "mpegts",
            "-threads",
            "2",
            "-copyts",
            "-i",
        ])
        .arg(&part.path)
        .args([
            "-map",
            "0:v:0?",
            "-map",
            "0:a?",
            "-map",
            "0:s?",
            "-map_metadata:g",
            "-1",
            "-map_chapters",
            "-1",
            "-c",
            "copy",
        ]);
        if change.video {
            cmd.args(["-c:v","libx264","-threads:v","2","-preset","veryfast","-crf","21",
                "-pix_fmt","yuv420p","-vf","bwdif=mode=send_frame:deint=interlaced,scale=w='min(1920,iw)':h='min(1080,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2",
                "-fps_mode:v","passthrough"]);
        }
        for index in change.audio {
            cmd.args([
                format!("-c:a:{index}"),
                "aac".into(),
                format!("-b:a:{index}"),
                "192k".into(),
                format!("-ac:a:{index}"),
                "2".into(),
                format!("-ar:a:{index}"),
                "48000".into(),
            ]);
        }
        // Each part starts a new muxer. Reset the per-PID continuity
        // counters explicitly, retaining PTS, the serial and the playlist.
        cmd.args([
            "-avoid_negative_ts",
            "disabled",
            "-muxdelay",
            "0",
            "-mpegts_copyts",
            "1",
            "-mpegts_flags",
            "+initial_discontinuity+resend_headers",
            "-f",
            "mpegts",
            "pipe:1",
        ]);
        let out = Tools::output(cmd, MAX_OUTPUT, Duration::from_secs(12))
            .await
            .map_err(|_| Problem::Converter)?;
        if out.is_empty() || !out.len().is_multiple_of(188) {
            return Err(Problem::Signal);
        }
        let data = Bytes::from(out);
        *last = (data.len() <= MAX_REPEAT)
            .then(|| (part.serial, Some(data.clone())));
        Ok(Some(data))
    }
}

#[derive(Deserialize)]
struct Tracks {
    streams: Vec<Track>,
}
#[derive(Deserialize)]
struct Track {
    codec_type: String,
    #[serde(default)]
    codec_name: String,
    channels: Option<u16>,
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Change {
    video: bool,
    audio: Vec<usize>,
}

impl Tracks {
    fn change(&self) -> Option<Change> {
        let video = self
            .streams
            .iter()
            .find(|t| t.codec_type == "video")
            .is_some_and(|t| {
                !matches!(
                    t.codec_name.as_str(),
                    "h264" | "hevc" | "av1" | "vp9"
                )
            });
        let audio: Vec<_> = self
            .streams
            .iter()
            .filter(|t| t.codec_type == "audio")
            .enumerate()
            .filter_map(|(index, t)| {
                let max = match t.codec_name.as_str() {
                    "aac" => 2,
                    "ac3" => 6,
                    "eac3" => 8,
                    _ => 0,
                };
                (max == 0 || t.channels.is_some_and(|n| n > max))
                    .then_some(index)
            })
            .collect();
        (video || !audio.is_empty()).then_some(Change { video, audio })
    }
}

async fn probe(tools: &Tools, path: &Path) -> Result<Tracks> {
    let mut cmd = tools.ffprobe();
    cmd.args([
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-f",
        "mpegts",
        "-show_entries",
        "stream=codec_type,codec_name,channels",
        "-of",
        "json",
        "-i",
    ])
    .arg(path);
    let data = Tools::output(cmd, 128 * 1024, Duration::from_secs(3))
        .await
        .map_err(|_| Problem::Converter)?;
    let tracks: Tracks =
        serde_json::from_slice(&data).map_err(|_| Problem::Format)?;
    if tracks.streams.is_empty() || tracks.streams.len() > 64 {
        return Err(Problem::Format);
    }
    Ok(tracks)
}

#[cfg(test)]
mod tests;
