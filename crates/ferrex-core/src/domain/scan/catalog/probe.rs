//! Local, bounded inspection runs in a child process, using a small set of
//! container demuxers. Playlists, concat scripts and network protocols are
//! excluded. Select attached pictures only for artwork.
use super::path::{Observation, open_checked};
use crate::{
    api::types::catalog::Content,
    error::{MediaError, Result},
    infra::media::process::run_bounded_command,
};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const CONTAINERS: &str = "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpeg,mpegts,asf,flv,aac,mp3,flac,ogg,wav,aiff,ape,wv";
const PROBE_LIMIT: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub struct MediaTools {
    pub ffprobe: PathBuf,
    pub ffmpeg: PathBuf,
}

impl Default for MediaTools {
    fn default() -> Self {
        Self {
            ffprobe: "ffprobe".into(),
            ffmpeg: "ffmpeg".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamFacts {
    pub content: Content,
    pub media_type: String,
    pub duration_ms: Option<i64>,
    pub audio_codec: Option<String>,
    pub video_codec: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub attached_picture: Option<u32>,
}

#[derive(Deserialize)]
struct Probe {
    streams: Vec<Stream>,
    format: Container,
}

#[derive(Deserialize)]
struct Stream {
    index: u32,
    codec_type: Option<String>,
    codec_name: Option<String>,
    #[serde(default)]
    disposition: Disposition,
}

#[derive(Default, Deserialize)]
struct Disposition {
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Deserialize)]
struct Container {
    format_name: String,
    duration: Option<String>,
    #[serde(default)]
    tags: std::collections::BTreeMap<String, String>,
}

fn unreadable() -> MediaError {
    MediaError::InvalidMedia("catalog_probe_failed".into())
}

fn media_type(container: &str, content: Content) -> Option<&'static str> {
    let video = content.video();
    Some(match container.split(',').next()? {
        "mp3" => "audio/mpeg",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "aiff" => "audio/aiff",
        "ogg" if video => "video/ogg",
        "ogg" => "audio/ogg",
        "mov" if video => "video/mp4",
        "mov" => "audio/mp4",
        "matroska" if video => "video/x-matroska",
        "matroska" => "audio/x-matroska",
        "avi" => "video/x-msvideo",
        "mpeg" => "video/mpeg",
        "mpegts" => "video/mp2t",
        "asf" if video => "video/x-ms-wmv",
        "asf" => "audio/x-ms-wma",
        "flv" => "video/x-flv",
        "ape" => "audio/ape",
        "wv" => "audio/wavpack",
        _ => return None,
    })
}

fn parse(bytes: &[u8]) -> Result<StreamFacts> {
    let Probe { streams, format } =
        serde_json::from_slice(bytes).map_err(|_| unreadable())?;
    let codec = |kind: &str| {
        streams
            .iter()
            .filter(|s| {
                s.codec_type.as_deref() == Some(kind)
                    && s.disposition.attached_pic == 0
            })
            .find_map(|s| {
                s.codec_name
                    .clone()
                    .filter(|c| !c.is_empty() && c.len() <= 64)
            })
    };
    let audio_codec = codec("audio");
    let video_codec = codec("video");
    let content = match (audio_codec.is_some(), video_codec.is_some()) {
        (true, true) => Content::AudioVideo,
        (true, false) => Content::Audio,
        (false, true) => Content::Video,
        (false, false) => return Err(unreadable()),
    };
    let duration_ms = format
        .duration
        .as_deref()
        .and_then(|n| n.parse::<f64>().ok())
        .map(|s| (s * 1000.0).round())
        .filter(|n| *n >= 1.0 && *n < i64::MAX as f64)
        .map(|ms| ms as i64);
    let tag = |name: &str| {
        format
            .tags
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .and_then(|(_, v)| super::clean(v, 1024))
    };
    Ok(StreamFacts {
        content,
        media_type: media_type(&format.format_name, content)
            .ok_or_else(unreadable)?
            .into(),
        duration_ms,
        audio_codec,
        video_codec,
        title: tag("title"),
        artist: tag("artist"),
        album: tag("album"),
        attached_picture: streams
            .iter()
            .find(|s| {
                s.disposition.attached_pic == 1
                    && matches!(s.codec_name.as_deref(), Some("mjpeg" | "png"))
            })
            .map(|s| s.index),
    })
}

impl MediaTools {
    pub(super) async fn inspect(
        &self,
        root: &Path,
        relative: &Path,
        stamp: &Observation,
    ) -> Result<StreamFacts> {
        let data = self.run(root, relative, stamp, None).await?;
        parse(&data)
    }

    pub(super) async fn picture(
        &self,
        root: &Path,
        relative: &Path,
        stamp: &Observation,
        index: u32,
    ) -> Result<Vec<u8>> {
        self.run(root, relative, stamp, Some(index)).await
    }

    async fn run(
        &self,
        root: &Path,
        relative: &Path,
        stamp: &Observation,
        picture: Option<u32>,
    ) -> Result<Vec<u8>> {
        let file = open_checked(root, relative, stamp).await?;
        #[cfg(target_os = "linux")]
        let (source, input) =
            ("/proc/self/fd/0".to_owned(), Some(file.into_std().await));
        #[cfg(not(target_os = "linux"))]
        let (source, input) = {
            drop(file);
            (
                root.join(relative)
                    .to_str()
                    .ok_or_else(unreadable)?
                    .to_owned(),
                None,
            )
        };
        let mut args: Vec<_> = [
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            CONTAINERS,
            "-probesize",
            "8388608",
            "-analyzeduration",
            "5000000",
            "-max_alloc",
            "67108864",
            "-i",
            &source,
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let (program, limit) = if let Some(index) = picture {
            args.extend(
                [
                    "-map",
                    &format!("0:{index}"),
                    "-frames:v",
                    "1",
                    "-codec",
                    "copy",
                    "-f",
                    "image2pipe",
                    "pipe:1",
                ]
                .into_iter()
                .map(String::from),
            );
            (&self.ffmpeg, super::artwork::MAX_INPUT)
        } else {
            args.extend(["-show_entries",
                "stream=index,codec_type,codec_name:stream_disposition=attached_pic:format=format_name,duration:format_tags=title,artist,album",
                "-of","json"].into_iter().map(String::from));
            (&self.ffprobe, PROBE_LIMIT)
        };
        let output = run_bounded_command(
            program,
            input,
            &args,
            Duration::from_secs(15),
            limit,
            4096,
        )
        .await
        .map_err(|_| unreadable())?;
        if !output.status.success() || output.stdout_truncated {
            return Err(unreadable());
        }
        Ok(output.stdout)
    }
}
