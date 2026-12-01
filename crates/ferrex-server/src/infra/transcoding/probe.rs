//! Bounded on-demand source inspection for experimental playback planning.
use anyhow::{Context, Result, bail, ensure};
use ferrex_model::playback_plan::{Source, Video};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, process::Stdio, sync::OnceLock, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, sync::Semaphore};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub index: u32,
    pub kind: String,
    pub codec: String,
    pub profile: Option<String>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub channels: Option<u16>,
    pub sample_rate: Option<u32>,
    pub channel_layout: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    pub length: u64,
    pub modified: std::time::SystemTime,
    #[cfg(unix)]
    pub identity: (u64, u64),
}
impl Fingerprint {
    pub async fn read(path: &Path) -> Result<Self> {
        let metadata = tokio::fs::metadata(path).await?;
        ensure!(metadata.is_file(), "source must be a regular file");
        Ok(Self {
            length: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (metadata.dev(), metadata.ino())
            },
        })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Description {
    #[serde(skip)]
    pub fingerprint: Option<Fingerprint>,
    pub version: u32,
    pub duration_seconds: f64,
    pub tracks: Vec<Track>,
    pub video_index: u32,
    pub audio_index: Option<u32>,
    pub subtitle_index: Option<u32>,
    pub frame_rate: String,
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_space: Option<String>,
    pub color_range: Option<String>,
    pub chroma_location: Option<String>,
    pub selected: Source,
}
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Selection {
    pub video: Option<u32>,
    pub audio: Option<u32>,
    pub subtitle: Option<u32>,
    #[serde(default)]
    pub audio_disabled: bool,
    #[serde(default)]
    pub subtitle_disabled: bool,
}
fn string(v: &Value, name: &str) -> Option<String> {
    v.get(name)?.as_str().map(str::to_owned)
}
fn number(v: &Value, name: &str) -> Result<u32> {
    v.get(name)
        .and_then(Value::as_u64)
        .and_then(|n| n.try_into().ok())
        .with_context(|| format!("missing or invalid {name}"))
}
fn select<'a>(
    streams: &'a [Value],
    kind: &str,
    index: Option<u32>,
) -> Result<Option<&'a Value>> {
    let candidates = || {
        streams.iter().filter(|s| {
            s["codec_type"] == kind && s["disposition"]["attached_pic"] != 1
        })
    };
    if let Some(index) = index {
        return candidates()
            .find(|s| s["index"] == index)
            .map(Some)
            .context("requested track is absent or has the wrong type");
    }
    Ok(candidates()
        .find(|s| s["disposition"]["default"] == 1)
        .or_else(|| candidates().next()))
}
pub fn parse(value: Value, selection: &Selection) -> Result<Description> {
    let streams = value["streams"].as_array().context("no streams")?;
    ensure!(streams.len() <= 256, "too many streams");
    let video =
        select(streams, "video", selection.video)?.context("no video track")?;
    ensure!(
        !(selection.audio_disabled && selection.audio.is_some()),
        "conflicting audio selection"
    );
    let audio = if selection.audio_disabled {
        None
    } else {
        select(streams, "audio", selection.audio)?
    };
    ensure!(
        !(selection.subtitle_disabled && selection.subtitle.is_some()),
        "conflicting subtitle selection"
    );
    let subtitle = if selection.subtitle.is_some() {
        select(streams, "subtitle", selection.subtitle)?
    } else if selection.subtitle_disabled {
        None
    } else {
        streams
            .iter()
            .find(|s| {
                s["codec_type"] == "subtitle" && s["disposition"]["forced"] == 1
            })
            .or_else(|| {
                streams.iter().find(|s| {
                    s["codec_type"] == "subtitle"
                        && s["disposition"]["default"] == 1
                })
            })
    };
    let pixel = string(video, "pix_fmt").context("missing pixel format")?;
    // Unknown formats are refused instead of being silently reduced to eight bits.
    let depth = match pixel.as_str() {
        "yuv420p" | "yuvj420p" | "nv12" => 8,
        "yuv420p10le" | "p010le" => 10,
        _ => bail!("pixel format is not certified: {pixel}"),
    };
    ensure!(
        !video["side_data_list"].as_array().is_some_and(|items| items
            .iter()
            .any(|s| s["rotation"]
                .as_i64()
                .is_some_and(|rotation| rotation % 360 != 0))),
        "rotated sources are not certified"
    );
    ensure!(
        matches!(
            video["sample_aspect_ratio"].as_str(),
            None | Some("1:1" | "0:1" | "N/A")
        ),
        "non-square pixels are not certified"
    );
    let transfer = string(video, "color_transfer");
    let hdr = matches!(transfer.as_deref(), Some("smpte2084" | "arib-std-b67"))
        || video["side_data_list"].as_array().is_some_and(|items| {
            items.iter().any(|s| {
                s["side_data_type"].as_str().is_some_and(|s| {
                    s.contains("DOVI") || s.contains("Mastering display")
                })
            })
        });
    let duration: f64 = value["format"]["duration"]
        .as_str()
        .context("missing duration")?
        .parse()?;
    ensure!(
        duration.is_finite() && duration > 0.0 && duration <= 86400.0,
        "invalid duration"
    );
    let format = value["format"]["format_name"]
        .as_str()
        .context("missing container")?;
    let container = if format.contains("matroska") {
        "mkv"
    } else if format.contains("mp4") {
        "mp4"
    } else {
        format
    };
    let tracks = streams
        .iter()
        .map(|s| {
            Ok(Track {
                index: number(s, "index")?,
                kind: string(s, "codec_type").context("track type")?,
                codec: string(s, "codec_name").context("track codec")?,
                profile: string(s, "profile"),
                language: string(&s["tags"], "language"),
                title: string(&s["tags"], "title"),
                default: s["disposition"]["default"] == 1,
                forced: s["disposition"]["forced"] == 1,
                channels: s["channels"]
                    .as_u64()
                    .and_then(|n| n.try_into().ok()),
                sample_rate: s["sample_rate"]
                    .as_str()
                    .and_then(|s| s.parse().ok()),
                channel_layout: string(s, "channel_layout"),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let selected = Source {
        container: container.into(),
        video: Video {
            codec: string(video, "codec_name").context("video codec")?,
            profile: string(video, "profile")
                .unwrap_or_else(|| "unknown".into()),
            width: number(video, "width")?,
            height: number(video, "height")?,
            bit_depth: depth,
            hdr,
            interlaced: !matches!(
                video["field_order"].as_str(),
                None | Some("progressive" | "unknown")
            ),
        },
        audio_codec: audio.and_then(|s| string(s, "codec_name")),
        audio_channels: audio
            .map(|s| {
                number(s, "channels")
                    .and_then(|n| n.try_into().context("audio channel count"))
            })
            .transpose()?
            .unwrap_or(0),
        subtitle_codec: subtitle.and_then(|s| string(s, "codec_name")),
    };
    Ok(Description {
        fingerprint: None,
        version: 1,
        duration_seconds: duration,
        tracks,
        video_index: number(video, "index")?,
        audio_index: audio.map(|s| number(s, "index")).transpose()?,
        subtitle_index: subtitle.map(|s| number(s, "index")).transpose()?,
        frame_rate: string(video, "avg_frame_rate")
            .context("missing frame rate")?,
        color_primaries: string(video, "color_primaries"),
        color_transfer: transfer,
        color_space: string(video, "color_space"),
        color_range: string(video, "color_range"),
        chroma_location: string(video, "chroma_location"),
        selected,
    })
}

pub async fn inspect(
    binary: &Path,
    path: &Path,
    selection: &Selection,
) -> Result<Description> {
    static SLOTS: OnceLock<Semaphore> = OnceLock::new();
    let _permit = SLOTS
        .get_or_init(|| Semaphore::new(2))
        .try_acquire()
        .context("source probes are busy")?;
    let fingerprint = Fingerprint::read(path).await?;
    let mut child = Command::new(binary)
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-show_streams",
            "-show_format",
            "-of",
            "json",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .context("missing probe stdout")?
        .take(1024 * 1024 + 1);
    let mut bytes = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(20), async {
        stdout.read_to_end(&mut bytes).await?;
        ensure!(bytes.len() <= 1024 * 1024, "probe output limit exceeded");
        ensure!(child.wait().await?.success(), "source probe failed");
        let mut description =
            parse(serde_json::from_slice(&bytes)?, selection)?;
        ensure!(
            Fingerprint::read(path).await? == fingerprint,
            "source changed during inspection"
        );
        description.fingerprint = Some(fingerprint);
        Ok(description)
    })
    .await;
    // Reap even if reading failed or timed out.
    if outcome.as_ref().is_err() || outcome.as_ref().is_ok_and(|r| r.is_err()) {
        let _ = child.kill().await;
    }
    outcome.context("source probe timed out")?
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Value {
        serde_json::json!({"format":{"duration":"60.5","format_name":"matroska,webm"},"streams":[
        {"index":0,"codec_type":"video","codec_name":"hevc","profile":"Main 10","pix_fmt":"yuv420p10le","width":1920,"height":1080,"avg_frame_rate":"24000/1001","color_transfer":"smpte2084"},
        {"index":1,"codec_type":"audio","codec_name":"aac","channels":2},
        {"index":2,"codec_type":"audio","codec_name":"flac","channels":6,"disposition":{"default":1}},
        {"index":3,"codec_type":"subtitle","codec_name":"ass"}]})
    }
    #[test]
    fn selected_track_metadata_and_hdr_are_preserved() {
        let d = parse(fixture(), &Selection::default()).unwrap();
        assert_eq!(d.audio_index, Some(2));
        assert_eq!(d.selected.audio_channels, 6);
        assert!(d.selected.video.hdr);
        assert_eq!(d.selected.video.bit_depth, 10);
        let d = parse(
            fixture(),
            &Selection {
                audio: Some(1),
                subtitle: Some(3),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(d.selected.audio_codec.as_deref(), Some("aac"));
        assert_eq!(d.selected.subtitle_codec.as_deref(), Some("ass"));
    }
    #[test]
    fn forced_subtitles_require_preservation_or_explicit_disable() {
        let mut source = fixture();
        source["streams"][3]["disposition"] = serde_json::json!({"forced":1});
        assert_eq!(
            parse(source.clone(), &Selection::default())
                .unwrap()
                .subtitle_index,
            Some(3)
        );
        assert_eq!(
            parse(
                source,
                &Selection {
                    subtitle_disabled: true,
                    ..Default::default()
                }
            )
            .unwrap()
            .subtitle_index,
            None
        );
    }
    #[test]
    fn wrong_track_kind_and_unknown_pixels_fail_closed() {
        assert!(
            parse(
                fixture(),
                &Selection {
                    audio: Some(0),
                    ..Default::default()
                }
            )
            .is_err()
        );
        let mut v = fixture();
        v["streams"][0]["pix_fmt"] = "yuv444p12le".into();
        assert!(parse(v, &Selection::default()).is_err());
    }
}
