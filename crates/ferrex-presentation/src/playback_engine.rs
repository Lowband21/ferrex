//! Which native engine plays a library file, from the facts a device has.
//!
//! The primary engine is the platform player (AVPlayer on iOS); the local
//! engine is the bundled decoder (VLCKit on iOS) that reads the original
//! source bytes. The rule follows `ferrex_model::playback_plan::with_local_fallback`
//! on the facts library sync carries: keep a primary-compatible source on the
//! primary engine, send everything else to the local engine, and never turn a
//! local source into a server conversion. Once the server's plan endpoint is
//! enabled and the client sends its local capabilities, the plan's `engine`
//! answer supersedes this rule.
//!
//! Codec names are the library's: the scanner stores FFmpeg *decoder* names
//! (`dca` for DTS, `mp3float`, `pcm_s16le`, `libdav1d`), and only the first
//! audio stream's. They are normalized to codec families first.

use serde::{Deserialize, Serialize};

use crate::CopyText;

/// The source container, from the library file name's extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SourceContainer {
    /// ISO base media: `mp4`, `m4v`, `mov`, `3gp`, `3g2`.
    Mp4Family,
    /// `mkv`, `mk3d`, `webm`.
    Matroska,
    /// `avi`.
    Avi,
    /// MPEG transport stream: `ts`.
    MpegTs,
    /// Anything else, or no extension.
    Unknown,
}

impl SourceContainer {
    /// The container for a file name extension, in any case, with or without
    /// its leading dot.
    pub fn from_extension(extension: &str) -> Self {
        let lowered = extension
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        match lowered.as_str() {
            "mp4" | "m4v" | "mov" | "3gp" | "3g2" => Self::Mp4Family,
            "mkv" | "mk3d" | "webm" => Self::Matroska,
            "avi" => Self::Avi,
            "ts" => Self::MpegTs,
            _ => Self::Unknown,
        }
    }

    /// The local engine demuxes this container from the source bytes.
    pub fn local_decodable(self) -> bool {
        !matches!(self, Self::Unknown)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Mp4Family => "MP4",
            Self::Matroska => "Matroska",
            Self::Avi => "AVI",
            Self::MpegTs => "MPEG-TS",
            Self::Unknown => "an unsupported container",
        }
    }
}

/// What the device knows about one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct EngineFacts {
    /// The library file name's extension (`mkv`, `MP4`, `.mov`).
    pub file_extension: Option<String>,
    /// The library's video decoder name; `None` when metadata is missing.
    pub video_codec: Option<String>,
    /// The library's decoder name of the first audio stream.
    pub audio_codec: Option<String>,
    /// The video's transfer characteristics, as FFmpeg names them (PQ is
    /// `smpte2084`, HLG is ARIB STD-B67).
    pub color_transfer: Option<String>,
    /// The local engine is linked and allowed on this host.
    pub local_engine: bool,
    /// The primary engine failed before its first frame for this request.
    pub primary_refused: bool,
}

/// The engine that plays the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum EngineChoice {
    /// The platform player.
    Primary,
    /// The bundled local decoder, over the original source bytes.
    Local,
    /// Neither engine can play it on this device.
    Unplayable {
        /// What to show.
        copy: CopyText,
    },
}

/// Why that engine, for diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum EngineReason {
    /// An MP4-family file whose known codecs the primary engine plays.
    PrimaryCompatible,
    /// An MP4-family file without codec metadata: the primary engine tries,
    /// and a failure before its first frame falls back to the local engine.
    PrimaryUnverified,
    /// The container needs the local engine.
    ContainerNeedsLocal,
    /// The container is MP4, but a codec needs the local engine.
    CodecNeedsLocal,
    /// The primary engine already failed before its first frame.
    PrimaryRefused,
    /// The host has no engine for this container or codec.
    NoEngine,
}

/// The engine choice and its reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct EngineDecision {
    /// The engine.
    pub engine: EngineChoice,
    /// Why.
    pub reason: EngineReason,
    /// The container the extension named.
    pub container: SourceContainer,
    /// The source signals HDR (PQ or HLG). It never changes the engine: the
    /// local engine has no HDR output, so HDR in Matroska plays as SDR.
    pub hdr: bool,
}

/// Copy owned by this area (D5).
pub mod copy {
    /// No engine on this device plays the file.
    pub const UNPLAYABLE: &str = "playback_engine.unplayable";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Video {
    H264,
    Hevc,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Audio {
    Aac,
    Ac3,
    Eac3,
    Alac,
    Mp3,
    Flac,
    Pcm,
    Dts,
    TrueHd,
    Other,
}

fn video_family(name: &str) -> Video {
    match name.trim().to_ascii_lowercase().as_str() {
        "h264" | "avc" | "avc1" => Video::H264,
        "hevc" | "h265" | "hvc1" | "hev1" => Video::Hevc,
        _ => Video::Other,
    }
}

fn audio_family(name: &str) -> Audio {
    let lowered = name.trim().to_ascii_lowercase();
    match lowered.as_str() {
        "aac" | "aac_fixed" | "aac_latm" => Audio::Aac,
        "ac3" | "ac3_fixed" => Audio::Ac3,
        "eac3" => Audio::Eac3,
        "alac" => Audio::Alac,
        "mp3" | "mp3float" => Audio::Mp3,
        "flac" => Audio::Flac,
        "dca" | "dts" => Audio::Dts,
        "truehd" | "mlp" => Audio::TrueHd,
        other if other.starts_with("pcm_") => Audio::Pcm,
        _ => Audio::Other,
    }
}

/// Video codecs the primary engine plays from an MP4-family file.
fn primary_video(video: Video) -> bool {
    matches!(video, Video::H264 | Video::Hevc)
}

/// Audio codecs the primary engine plays from an MP4-family file. DTS and
/// TrueHD have no platform decoder; anything unknown goes local.
fn primary_audio(audio: Audio) -> bool {
    matches!(
        audio,
        Audio::Aac
            | Audio::Ac3
            | Audio::Eac3
            | Audio::Alac
            | Audio::Mp3
            | Audio::Flac
            | Audio::Pcm
    )
}

fn signals_hdr(transfer: Option<&str>) -> bool {
    matches!(
        transfer.map(|t| t.trim().to_ascii_uppercase()).as_deref(),
        Some("SMPTE2084" | "ARIB-STD-B67")
    )
}

fn known(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

fn unplayable(container: SourceContainer, facts: &EngineFacts) -> CopyText {
    let mut parts = vec![container.label().to_owned()];
    if let Some(video) = known(&facts.video_codec) {
        parts.push(video.to_owned());
    }
    if let Some(audio) = known(&facts.audio_codec) {
        parts.push(audio.to_owned());
    }
    CopyText::new(
        copy::UNPLAYABLE,
        format!("This device can't play this file ({}).", parts.join(", ")),
    )
}

/// Which engine plays a file with these facts.
///
/// 1. After a primary failure before the first frame: the local engine when it
///    can demux the container, else nothing.
/// 2. An MP4-family file whose video is H.264/HEVC (or unknown) and whose first
///    audio is AAC, AC-3, E-AC-3, ALAC, MP3, FLAC or PCM (or unknown): the
///    primary engine. HDR10, HLG and 10-bit HEVC stay primary, which has HDR
///    output.
/// 3. Otherwise the local engine: Matroska, AVI and MPEG-TS of any codec, and
///    MP4 with DTS, TrueHD or another codec.
/// 4. Without a local engine, or for an unknown container: nothing, with copy.
pub fn choose_playback_engine(facts: &EngineFacts) -> EngineDecision {
    let container = facts
        .file_extension
        .as_deref()
        .map_or(SourceContainer::Unknown, SourceContainer::from_extension);
    let hdr = signals_hdr(facts.color_transfer.as_deref());
    let decide = |engine: EngineChoice, reason: EngineReason| EngineDecision {
        engine,
        reason,
        container,
        hdr,
    };
    let local = facts.local_engine && container.local_decodable();
    if facts.primary_refused {
        return if local {
            decide(EngineChoice::Local, EngineReason::PrimaryRefused)
        } else {
            decide(
                EngineChoice::Unplayable {
                    copy: unplayable(container, facts),
                },
                EngineReason::NoEngine,
            )
        };
    }
    let video = known(&facts.video_codec).map(video_family);
    let audio = known(&facts.audio_codec).map(audio_family);
    if container == SourceContainer::Mp4Family {
        let video_ok = video.is_none_or(primary_video);
        let audio_ok = audio.is_none_or(primary_audio);
        if video_ok && audio_ok {
            let reason = if video.is_none() && audio.is_none() {
                EngineReason::PrimaryUnverified
            } else {
                EngineReason::PrimaryCompatible
            };
            return decide(EngineChoice::Primary, reason);
        }
        if local {
            return decide(EngineChoice::Local, EngineReason::CodecNeedsLocal);
        }
    } else if local {
        return decide(EngineChoice::Local, EngineReason::ContainerNeedsLocal);
    }
    decide(
        EngineChoice::Unplayable {
            copy: unplayable(container, facts),
        },
        EngineReason::NoEngine,
    )
}
