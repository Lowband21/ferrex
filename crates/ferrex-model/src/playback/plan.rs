//! The server's answer to a device that wants to play a file.

use super::{
    defaults::Kept,
    device::{Device, SubtitleFormat},
    facts::{Label, MediaFacts, Ratio},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Asks how to play one file. Sent before playback, and again when the first
/// answer did not work or the viewer chose something else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackRequest {
    pub device: Device,
    /// Soundtrack by its index in the file. If absent, what `kept` and the
    /// account's language lead to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<u32>,
    /// The same for subtitles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<SubtitleChoice>,
    #[serde(default)]
    pub kept: Kept,
    /// Where playback will start, in seconds. That part is made first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
    #[serde(default)]
    pub quality: Quality,
    /// Bits per second the connection carried when it proved too slow. Absent
    /// while nothing is wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<u64>,
    /// The most bits per second the viewer allows on this connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    /// What this device already tried for this file, in vain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<Attempt>,
    /// The session this answer replaces. The server ends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<Uuid>,
    /// That one still plays, and can go on if there is nothing better.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub still_playing: bool,
    /// The file that the viewer picks among the sources of the title. The
    /// server remembers it for them. Absent when they picked nothing now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<Uuid>,
    /// Others watch along, or a channel says where the film is. Then only the
    /// cut of this file will do, whatever the viewer picked for themselves.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub together: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleChoice {
    Off,
    /// A track inside the file, by index.
    Track(u32),
    /// A file beside the video, by the name the server gave it.
    File(String),
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize,
)]
pub enum Quality {
    /// The original, however slow the connection and whatever the device says
    /// about it, unless it has failed there.
    #[serde(rename = "original")]
    Original,
    #[serde(rename = "2160p")]
    P2160,
    #[serde(rename = "1080p")]
    P1080,
    #[serde(rename = "720p")]
    P720,
    #[serde(rename = "480p")]
    P480,
    /// The original, and less only while the connection needs it. Also what
    /// a quality means to a server or app that does not know it.
    #[default]
    #[serde(rename = "auto", other)]
    Auto,
}

impl Quality {
    /// Reduced qualities, the best first.
    pub const REDUCED: [Self; 4] =
        [Self::P2160, Self::P1080, Self::P720, Self::P480];

    /// Largest picture and total bits per second of a reduced quality.
    pub fn limits(self) -> Option<Limits> {
        let (width, height, bit_rate) = match self {
            Self::Auto | Self::Original => return None,
            Self::P2160 => (3840, 2160, 25_000_000),
            Self::P1080 => (1920, 1080, 10_000_000),
            Self::P720 => (1280, 720, 4_000_000),
            Self::P480 => (854, 480, 1_500_000),
        };
        Some(Limits {
            width,
            height,
            bit_rate,
        })
    }
}

/// The least that is made of a film, in bits a second for picture and sound.
/// Nobody wants to watch what a slower connection could carry.
pub const LEAST_BIT_RATE: u64 = 400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub width: u32,
    pub height: u32,
    pub bit_rate: u64,
}

/// Something that did not play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub player: String,
    pub method: Method,
    /// The part that failed, when the player could tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<Part>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Video,
    Audio,
    #[serde(other)]
    Unknown,
}

/// How a film reaches the player, from least to most work for the server.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// The original file.
    Original,
    /// The original picture and sound in a form the player accepts.
    Repackaged,
    /// The original picture with converted sound.
    AudioConverted,
    VideoConverted,
}

/// Why the original could not be used as it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Reason {
    pub kind: ReasonKind,
    /// The value at fault, ready to show: `AV1`, `DTS-HD MA`, `3840×2160`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonKind {
    /// The player cannot open this kind of file.
    Container,
    VideoCodec,
    VideoProfile,
    VideoSize,
    FrameRate,
    BitDepth,
    Chroma,
    /// More bits per second than the decoder takes.
    BitRate,
    /// This player cannot show the colours of this HDR format.
    Hdr,
    /// Another of the device's players opens the original, but in SDR.
    KeepsHdr,
    Interlaced,
    AudioCodec,
    AudioChannels,
    /// The chosen subtitles have to be drawn into the picture.
    Subtitles,
    /// The connection is too slow for more.
    Connection,
    /// The viewer allows no more on this connection. The detail is what the
    /// original takes: `25 Mb/s`.
    DataLimit,
    /// The viewer asked for less.
    Quality,
    /// The device tried the original and could not play it.
    Failed,
    /// The server cannot convert this at full size fast enough.
    ServerSpeed,
    /// It could, but does so for others now.
    ServerBusy,
    /// The server converts nothing: it is set so, or has no FFmpeg.
    ServerOff,
    /// From a newer server.
    #[serde(other)]
    Unknown,
}

/// A playback that can start. `F` is what is read of the file's facts: an app
/// that reads less of them also understands a server that knows more kinds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Playback<F = MediaFacts> {
    /// Names this playback in later requests.
    pub session: Uuid,
    /// The player to use, by the app's own name.
    pub player: String,
    pub method: Method,
    /// Where the converted stream is, relative to the original's address.
    /// Absent for the original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    /// A few words for the viewer: `Converted to 1080p`. Absent for the
    /// original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The rest, for a viewer who asks. What is said about a soundtrack is in
    /// `audio`, because players change those by themselves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<Detail>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<Reason>,
    /// Absent when the server could not read the file. The original is then
    /// worth a try.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<F>,
    /// Absent for the original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<VideoOutput>,
    /// Soundtracks in the stream, the one that plays first. For the original
    /// only the one to play; all of them are in `source`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audio: Vec<AudioOutput>,
    /// Every subtitle track that can be shown, inside or beside the file.
    #[serde(default)]
    pub subtitles: Vec<SubtitleOutput>,
    /// The one that is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<SubtitleChoice>,
    /// What the viewer can choose, the original first. An `Auto` here is one
    /// this app does not know.
    pub qualities: Vec<Quality>,
    /// The original beside the other qualities: `4K HDR`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
    /// Everything that can play the title, if that is more than this file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<TitleSource>,
    /// Where the cut that plays goes on, in seconds, if that is not where the
    /// app wants to start: a place in one cut means nothing in another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_at: Option<f64>,
}

/// A file that can play the title, on this server or with somebody who shares
/// it. All of its words are for the viewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TitleSource {
    /// Its file, for [`PlaybackRequest::pick`].
    pub file: Uuid,
    /// Who has it: `This server`, or the name of a source.
    pub name: String,
    /// `Director's cut, 1 h 56 min`. Only where the title has several cuts,
    /// each with its own places to go on from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    /// `4K HDR · HEVC · 62 Mb/s`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// It is the one that plays.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plays: bool,
    /// Why it cannot play now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}

/// One line about what plays: `Picture`, and `1080p HDR · HEVC · 10 Mb/s`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Detail {
    pub label: String,
    pub value: String,
}

/// The picture a converted stream carries at its best.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoOutput {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    /// Untouched, not encoded again.
    pub original: bool,
    pub hdr: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<Ratio>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioOutput {
    /// The track's index in the file.
    pub track: u32,
    /// The name the player finds it by in the stream.
    #[serde(default)]
    pub name: String,
    pub codec: String,
    pub channels: u16,
    pub original: bool,
    /// For a viewer who asks: `Dolby Digital Plus 5.1, from DTS-HD MA 7.1`.
    #[serde(default)]
    pub about: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleOutput {
    pub choice: SubtitleChoice,
    #[serde(flatten)]
    pub label: Label,
    pub delivery: SubtitleDelivery,
}

/// How a subtitle track gets on the screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "from")]
pub enum SubtitleDelivery {
    /// The player finds it in what it is already playing: in a stream by its
    /// name, and in the original by the track's index.
    Player {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// The app loads it from an address relative to the original's.
    File {
        address: String,
        format: SubtitleFormat,
    },
    /// The server has to make something else of the film first, so choosing
    /// it takes a new request.
    Server,
    /// From a newer server.
    #[serde(other)]
    Unknown,
}
