//! Local, bounded inspection runs in a child process, using a small set of
//! container demuxers. Playlists, concat scripts and network protocols are
//! excluded. Select attached pictures only for artwork.
use super::path::{Observation, open_checked};
use crate::{
    api::types::catalog::{Content, Lyrics, Marker, MusicTags},
    error::{MediaError, Result},
    infra::media::process::run_bounded_command,
};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub const CONTAINERS: &str = "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpeg,mpegts,asf,flv,aac,mp3,flac,ogg,wav,aiff,ape,wv";
mod recording;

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
    pub notes: ProbeNotes,
}

#[derive(
    Debug, Clone, PartialEq, Eq, Default, serde::Serialize, Deserialize,
)]
#[serde(default)]
pub struct ProbeNotes {
    /// Local evidence only, omitted from every public metadata response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) audio_digest: Option<String>,
    pub music: MusicTags,
    pub lyrics: Option<Lyrics>,
    pub markers: Vec<Marker>,
    pub languages: Vec<String>,
    pub subtitles: Vec<String>,
}

#[derive(Deserialize)]
struct Chapter {
    start_time: String,
    end_time: String,
    #[serde(default)]
    tags: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    chapters: Vec<Chapter>,
    streams: Vec<Stream>,
    format: Container,
}

#[derive(Deserialize)]
struct Stream {
    index: u32,
    codec_type: Option<String>,
    codec_name: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u16>,
    bits_per_sample: Option<u16>,
    bits_per_raw_sample: Option<String>,
    bit_rate: Option<String>,
    #[serde(default)]
    tags: std::collections::BTreeMap<String, String>,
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
    bit_rate: Option<String>,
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

fn parse(
    bytes: &[u8],
    local: super::tag_reader::Embedded,
) -> Result<StreamFacts> {
    let Probe {
        streams,
        format,
        chapters,
    } = serde_json::from_slice(bytes).map_err(|_| unreadable())?;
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
    let audio = streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"));
    let mut tags = format.tags;
    // Ogg and some Matroska files carry credits on the audio stream.
    if let Some(stream) = audio {
        for (key, value) in &stream.tags {
            if !tags.keys().any(|k| k.eq_ignore_ascii_case(key)) {
                tags.insert(key.clone(), value.clone());
            }
        }
    }
    let mut tags: std::collections::BTreeMap<_, _> = tags
        .into_iter()
        .map(|(name, value)| (super::music::field_key(&name), value))
        .collect();
    tags.extend(local.fields);
    let (mut music, text) = super::music::tags(tags.clone());
    let lyrics = local.timed.or(text);
    music.codec = audio_codec.clone();
    music.duration_ms = duration_ms.map(|v| v as u64);
    music.video = content.video();
    music.channels = audio.and_then(|s| s.channels);
    music.sample_rate = audio
        .and_then(|s| s.sample_rate.as_deref())
        .and_then(|s| s.parse().ok());
    music.bits_per_sample = audio.and_then(|s| {
        s.bits_per_raw_sample
            .as_deref()
            .and_then(|n| n.parse::<u16>().ok())
            .filter(|n| *n > 0)
            .or(s.bits_per_sample.filter(|n| *n > 0))
    });
    music.bitrate = audio
        .and_then(|s| s.bit_rate.as_deref())
        .or(format.bit_rate.as_deref().filter(|_| !content.video()))
        .and_then(|n| n.parse().ok());
    let languages = |kind: &str| {
        let mut names = Vec::new();
        for track in streams
            .iter()
            .filter(|s| s.codec_type.as_deref() == Some(kind))
            .take(32)
        {
            let Some(language) =
                track.tags.get("language").and_then(|l| super::clean(l, 32))
            else {
                continue;
            };
            if !names.contains(&language) {
                names.push(language);
            }
        }
        names
    };
    let markers = chapters
        .iter()
        .take(512)
        .filter_map(|c| {
            super::anime::chapter(
                c.tags.get("title")?,
                &c.start_time,
                &c.end_time,
                duration_ms,
            )
        })
        .take(64)
        .collect();
    let notes = ProbeNotes {
        audio_digest: None,
        music,
        lyrics,
        markers,
        languages: languages("audio"),
        subtitles: languages("subtitle"),
    };
    let tag = |name: &str| {
        tags.iter()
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
        notes,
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
        music: bool,
    ) -> Result<StreamFacts> {
        let mut file = open_checked(root, relative, stamp).await?;
        let embedded = if music {
            use tokio::io::AsyncSeekExt;
            let local =
                super::tag_reader::read(&mut file, stamp.byte_len as u64).await;
            file.rewind().await?;
            local
        } else {
            Default::default()
        };
        let data = self.run(root, relative, file, None).await?;
        let mut facts = parse(&data, embedded)?;
        if music && facts.content == Content::Audio {
            facts.notes.audio_digest =
                recording::identify(self, root, relative, stamp, &facts).await;
        }
        Ok(facts)
    }

    pub(super) async fn picture(
        &self,
        root: &Path,
        relative: &Path,
        stamp: &Observation,
        index: u32,
    ) -> Result<Vec<u8>> {
        let file = open_checked(root, relative, stamp).await?;
        self.run(root, relative, file, Some(index)).await
    }

    async fn run(
        &self,
        root: &Path,
        relative: &Path,
        file: tokio::fs::File,
        picture: Option<u32>,
    ) -> Result<Vec<u8>> {
        #[cfg(target_os = "linux")]
        let _ = (root, relative);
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
                concat!(
                    "stream=index,codec_type,codec_name,sample_rate,channels,bits_per_sample,bits_per_raw_sample,bit_rate:",
                    "stream_disposition=attached_pic:stream_tags:format=format_name,duration,bit_rate:format_tags:",
                    "chapter=start_time,end_time:chapter_tags=title"
                ),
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
