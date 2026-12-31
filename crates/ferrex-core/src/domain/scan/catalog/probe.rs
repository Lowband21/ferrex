//! Local, bounded inspection runs in a child process, using a small set of
//! container demuxers. Playlists, concat scripts and network protocols are
//! excluded. Select attached pictures only for artwork.
use super::{
    Candidate, Selection,
    artwork::normalize,
    path::{Observation, open_checked},
};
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
    // None also describes inventories made before native image extraction.
    // Only persist a successful choice or a confirmed absence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) embedded_cover: Option<bool>,
    // Absent in older inventories. Never infer permission to look up an
    // album from a merged release alias or a Review correction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) exact_release: Option<bool>,
    // A missing clock can also mean the edit list is not usable. Remember
    // that distinction so a coarse MP4 is not inspected on every scan.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    aac_checked: bool,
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
    time_base: Option<String>,
    // A container without a timestamp may report a placeholder instead
    // of omitting the value. A missing clock must never hide the track.
    duration_ts: Option<serde_json::Value>,
    start_pts: Option<serde_json::Value>,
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
    let mut evidence = local.release;
    for (key, value) in format
        .tags
        .iter()
        .chain(streams.iter().flat_map(|s| &s.tags))
    {
        evidence.observe(key, value);
    }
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
    // Container duration is rounded for browsing. For AAC we also need
    // the audio stream's edit-list duration on its native sample clock.
    // Never infer a trim from packet count, average bitrate or file size.
    let aac_checked = content == Content::Audio
        && music.codec.as_deref() == Some("aac")
        && media_type(&format.format_name, content) == Some("audio/mp4");
    if aac_checked
        && local.simple_audio_edit
        && let (Some(track), Some(rate)) = (audio, music.sample_rate)
        && rate > 0
        && track.time_base.as_ref() == Some(&format!("1/{rate}"))
        && track
            .start_pts
            .as_ref()
            .is_some_and(|v| v.as_i64() == Some(0))
        && let Some(frames) = track
            .duration_ts
            .as_ref()
            .and_then(|v| v.as_u64())
            .filter(|v| *v > 0)
    {
        music.aac_frames = Some(frames);
    }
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
        embedded_cover: None,
        exact_release: music
            .release_id
            .map(|id| evidence.confirms(id))
            .or_else(|| evidence.observed().then_some(false)),
        aac_checked,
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
            .filter(|s| {
                s.disposition.attached_pic == 1
                    && matches!(
                        s.codec_name.as_deref(),
                        Some("mjpeg" | "png" | "webp")
                    )
            })
            .filter(|s| {
                !s.tags.values().any(|v| {
                    let label = v.to_ascii_lowercase();
                    label.contains("cover (back)")
                        || label.contains("file icon")
                })
            })
            .min_by_key(|s| {
                !s.tags
                    .values()
                    .any(|v| v.to_ascii_lowercase().contains("front"))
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
        let mut facts =
            self.probe_streams(root, relative, stamp, music).await?;
        if music && facts.content == Content::Audio {
            facts.notes.audio_digest =
                recording::identify(self, root, relative, stamp, &facts).await;
        }
        Ok(facts)
    }
    async fn probe_streams(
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
        let mut data = self.run(root, relative, file, None, false).await?;
        if music && data.is_none() {
            // A legacy Ogg COVERART value can exceed the entire JSON
            // budget. Keep the cap and request only ordinary fields.
            let file = open_checked(root, relative, stamp).await?;
            data = self.run(root, relative, file, None, true).await?;
        }
        parse(&data.ok_or_else(unreadable)?, embedded)
    }

    /// Upgrade old tagged entries on the first opted-in walk. Keep the
    /// existing recording identity and all metadata, even on probe failure.
    pub(crate) async fn confirm_release(
        &self,
        known: &mut StreamFacts,
        candidate: &Candidate,
    ) {
        if known.notes.exact_release.is_none()
            && let Some(id) = known.notes.music.release_id
            && let Ok(current) = self
                .probe_streams(
                    &candidate.root,
                    &candidate.relative,
                    &candidate.observed,
                    true,
                )
                .await
        {
            known.notes.exact_release = Some(
                current.notes.exact_release == Some(true)
                    && current.notes.music.release_id == Some(id),
            );
        }
    }

    /// Bring a previously verified, unchanged AAC file up to date using
    /// only the bounded container probe. A filesystem change or notification
    /// goes through the regular audio verification path instead.
    pub(super) async fn complete_clock(
        &self,
        known: &mut StreamFacts,
        root: &Path,
        relative: &Path,
        stamp: &Observation,
    ) {
        if known.notes.aac_checked
            || known.content != Content::Audio
            || known.audio_codec.as_deref() != Some("aac")
            || known.media_type != "audio/mp4"
        {
            return;
        }
        if let Ok(current) =
            self.probe_streams(root, relative, stamp, true).await
            && current.notes.aac_checked
            && current.notes.music.sample_rate == known.notes.music.sample_rate
            && current.duration_ms == known.duration_ms
        {
            known.notes.music.aac_frames = current.notes.music.aac_frames;
            known.notes.aac_checked = true;
        }
    }

    pub(super) async fn music_picture(
        &self,
        candidate: &Candidate,
        facts: &mut StreamFacts,
    ) -> Selection {
        if let Some(embedded) = facts.notes.embedded_cover {
            return if embedded {
                Selection::Retained
            } else {
                Selection::Absent
            };
        }
        let (root, relative, stamp) =
            (&candidate.root, &candidate.relative, &candidate.observed);
        let Ok(mut file) = open_checked(root, relative, stamp).await else {
            return Selection::Invalid;
        };
        let pictures =
            super::tag_reader::extract(&mut file, stamp.byte_len as u64).await;
        let mut failed = !pictures.is_empty();
        for (index, bytes) in pictures.into_iter().enumerate() {
            let image =
                normalize(bytes, format!("embedded:tag:{index}"), true).await;
            if matches!(image, Selection::Selected(_)) {
                facts.notes.embedded_cover = Some(true);
                return image;
            }
        }
        // Keep the demuxer for attachments and tag variants the native
        // reader cannot parse. Never use a normal video stream as a still.
        if let Some(index) = facts.attached_picture {
            failed = true;
            if let Ok(bytes) = self.picture(root, relative, stamp, index).await
            {
                let image =
                    normalize(bytes, format!("embedded:{index}"), true).await;
                if matches!(image, Selection::Selected(_)) {
                    facts.notes.embedded_cover = Some(true);
                    return image;
                }
            }
        }
        if failed {
            Selection::Invalid
        } else {
            facts.notes.embedded_cover = Some(false);
            Selection::Absent
        }
    }

    pub(super) async fn picture(
        &self,
        root: &Path,
        relative: &Path,
        stamp: &Observation,
        index: u32,
    ) -> Result<Vec<u8>> {
        let file = open_checked(root, relative, stamp).await?;
        self.run(root, relative, file, Some(index), false)
            .await?
            .ok_or_else(unreadable)
    }

    async fn run(
        &self,
        root: &Path,
        relative: &Path,
        file: tokio::fs::File,
        picture: Option<u32>,
        limited_tags: bool,
    ) -> Result<Option<Vec<u8>>> {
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
            let fields = if limited_tags {
                "=title,artist,artists,album,album_artist,albumartist,track,tracknumber,disc,discnumber,genre,composer,date,year,compilation,lyrics"
            } else {
                ""
            };
            let entries = format!(
                concat!(
                    "stream=index,codec_type,codec_name,sample_rate,time_base,duration_ts,start_pts,channels,bits_per_sample,bits_per_raw_sample,bit_rate:",
                    "stream_disposition=attached_pic:stream_tags{0}:format=format_name,duration,bit_rate:format_tags{0}:",
                    "chapter=start_time,end_time:chapter_tags=title"
                ),
                fields
            );
            args.extend(
                ["-show_entries", &entries, "-of", "json"]
                    .into_iter()
                    .map(String::from),
            );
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
        if !output.status.success() {
            return Err(unreadable());
        }
        Ok((!output.stdout_truncated).then_some(output.stdout))
    }
}

#[cfg(test)]
mod sample_clock {
    use super::*;
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires FFmpeg and FFprobe"]
    async fn catalog_aac_refresh_keeps_the_existing_verification_and_tags() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let name = Path::new("clock.m4a");
        assert!(
            std::process::Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=r=48000:cl=stereo:d=1",
                    "-af",
                    "atrim=end_sample=11913",
                    "-c:a",
                    "aac",
                    "-movie_timescale",
                    "48000",
                    "-movflags",
                    "+faststart",
                    "-f",
                    "ipod",
                ])
                .arg(root.join(name))
                .status()
                .unwrap()
                .success()
        );
        let tools = MediaTools::default();
        let stamp = super::super::path::observe(&root, name).await.unwrap();
        let mut current =
            tools.inspect(&root, name, &stamp, true).await.unwrap();
        assert_eq!(current.notes.music.aac_frames, Some(11913));
        assert!(current.notes.audio_digest.is_some());
        current.notes.music.artists = vec!["Saved credit".into()];
        let mut stored = serde_json::to_value(&current.notes).unwrap();
        stored.as_object_mut().unwrap().remove("aac_checked");
        stored["music"]
            .as_object_mut()
            .unwrap()
            .remove("aac_frames");
        let mut earlier = current.clone();
        earlier.notes = serde_json::from_value(stored).unwrap();
        assert!(!earlier.notes.aac_checked);
        assert!(earlier.notes.music.aac_frames.is_none());
        let reader = MediaTools {
            ffmpeg: root.join("no-second-verification"),
            ..tools
        };
        reader
            .complete_clock(&mut earlier, &root, name, &stamp)
            .await;
        assert_eq!(earlier, current);
    }

    #[test]
    fn catalog_aac_only_accepts_a_native_zero_based_clock() {
        let mut data = serde_json::json!({
           "streams":[{"index":0, "codec_type":"audio","codec_name":"aac","sample_rate":"48000",
                "time_base":"1/48000","start_pts":0,"duration_ts":11913}],
           "format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":"0.248188"}
        });
        let ordinary =
            parse(&serde_json::to_vec(&data).unwrap(), Default::default())
                .unwrap();
        assert_eq!(ordinary.notes.music.aac_frames, None);
        let read = |data: &serde_json::Value| {
            parse(
                &serde_json::to_vec(data).unwrap(),
                super::super::tag_reader::Embedded {
                    simple_audio_edit: true,
                    ..Default::default()
                },
            )
            .unwrap()
            .notes
            .music
        };
        let track = read(&data);
        assert_eq!(track.duration_ms, Some(248));
        assert_eq!(track.aac_frames, Some(11913));
        data["streams"][0]["time_base"] = "1/1000".into();
        assert_eq!(read(&data).aac_frames, None);
        data["streams"][0]["time_base"] = "1/48000".into();
        data["streams"][0]["start_pts"] = 1024.into();
        assert_eq!(read(&data).aac_frames, None);
        data["streams"][0]["start_pts"] = 0.into();
        data["streams"][0]["duration_ts"] = "N/A".into();
        assert_eq!(read(&data).aac_frames, None);
        data["streams"][0]["duration_ts"] = 11913.into();
        data["format"]["format_name"] = "aac".into();
        assert_eq!(read(&data).aac_frames, None);
    }
}
