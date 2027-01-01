//! What an app can play on the device it runs on.
//!
//! An app reports this before it starts a film. It describes abilities, never
//! a wish: how a film then reaches the device is the server's answer. Codec
//! and container names are those in [`super::facts`], and `*` stands for all
//! of them in what a [`Player`] takes. An ability that an older server does
//! not know reads as `Unknown` and is of no use to it.

use super::facts::Chroma;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    /// The players inside the app, the one it would rather use first.
    pub players: Vec<Player>,
    pub screen: Screen,
    /// Sound channels the listener can tell apart: 2 for a stereo output.
    pub audio_channels: u16,
}

/// In pixels, wider than high.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Player {
    /// The app's own name for it, which the answer repeats.
    pub name: String,
    /// Original files it opens, by container.
    #[serde(default)]
    pub containers: Vec<String>,
    /// Several entries for one codec are alternatives, such as a hardware
    /// decoder and a slower one in software.
    #[serde(default)]
    pub video: Vec<VideoSupport>,
    #[serde(default)]
    pub audio: Vec<AudioSupport>,
    /// Subtitle codecs it draws from inside an original file.
    #[serde(default)]
    pub subtitles: Vec<String>,
    /// Subtitle files it draws beside any picture, the preferred form first.
    #[serde(default)]
    pub subtitle_files: Vec<SubtitleFormat>,
    /// What it brings to this screen as HDR.
    #[serde(default)]
    pub hdr: Vec<Hdr>,
    /// What it shows in SDR with the right colours.
    #[serde(default)]
    pub tone_maps: Vec<Hdr>,
    /// Whether interlaced video is shown without comb lines.
    #[serde(default)]
    pub deinterlaces: bool,
    /// Absent when it plays original files only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<StreamSupport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hdr {
    Hdr10,
    Hdr10Plus,
    Hlg,
    DolbyVision,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoSupport {
    pub codec: String,
    /// Profiles by FFmpeg's names. Empty when only `bit_depth` and `chroma`
    /// limit it.
    #[serde(default)]
    pub profiles: Vec<String>,
    /// What an original MP4 file may call the codec for this to take it, such
    /// as `hvc1`. Empty when any name will do.
    #[serde(default)]
    pub tags: Vec<String>,
    pub max_width: u32,
    pub max_height: u32,
    /// Pictures per second at the largest size; smaller pictures may come
    /// proportionally faster.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_frame_rate: Option<f64>,
    /// Fixed ceiling even for a smaller picture, when the decoder has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate_limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bit_rate: Option<u64>,
    #[serde(default = "eight")]
    pub bit_depth: u8,
    #[serde(default = "only_420")]
    pub chroma: Vec<Chroma>,
    /// Dolby Vision profiles it decodes as such.
    #[serde(default)]
    pub dolby_vision: Vec<u8>,
}

fn eight() -> u8 {
    8
}

fn only_420() -> Vec<Chroma> {
    vec![Chroma::C420]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioSupport {
    pub codec: String,
    pub max_channels: u16,
    /// Goes to a receiver as it is, so nothing in it is lost.
    #[serde(default)]
    pub passthrough: bool,
}

/// How a player takes the server's streams: HLS with fragmented MP4.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamSupport {
    /// Codecs it accepts in such a stream, out of those it decodes.
    pub video: Vec<String>,
    pub audio: Vec<String>,
    /// Offers several soundtracks from one stream. Without it a stream holds
    /// the chosen one only.
    #[serde(default)]
    pub audio_tracks: bool,
    /// Shows WebVTT tracks from inside the stream.
    #[serde(default)]
    pub subtitles: bool,
    /// Moves between qualities on its own.
    #[serde(default)]
    pub adaptive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleFormat {
    /// Advanced SubStation Alpha, with the file's own fonts.
    Ass,
    Srt,
    #[serde(rename = "webvtt")]
    WebVtt,
    #[serde(other)]
    Unknown,
}
