//! What inspecting a video file established about it.
//!
//! Names follow FFmpeg's (`h264`, `hdmv_pgs_subtitle`, `smpte2084`), so a value
//! can be compared with what a client reports and passed back to FFmpeg as is.
//! An absent value means the file does not say; it is never a guess.

use super::names;
use serde::{Deserialize, Serialize};

/// Everything the playback planner knows about one video file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaFacts {
    /// `matroska` (also WebM), `mp4` (also QuickTime), `m2ts` for Blu-ray
    /// streams, or FFmpeg's own name: `mpegts`, `avi`, `asf`, `flv`, `mpeg`.
    pub container: String,
    /// Length of the presentation in seconds, when the container gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// Presentation time of the first packet. Streams cut from a broadcast
    /// rarely start at zero.
    #[serde(default)]
    pub start: f64,
    /// Average bit rate of the whole file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u64>,
    /// Moving pictures only; cover art is left out.
    pub video: Vec<VideoTrack>,
    #[serde(default)]
    pub audio: Vec<AudioTrack>,
    #[serde(default)]
    pub subtitles: Vec<SubtitleTrack>,
    /// Attached fonts, which styled subtitles may need.
    #[serde(default)]
    pub fonts: u32,
}

impl MediaFacts {
    /// The picture a player shows when nobody chose one.
    pub fn main_video(&self) -> Option<&VideoTrack> {
        let largest = |tracks: &mut dyn Iterator<Item = &'_ VideoTrack>| {
            tracks
                .max_by_key(|track| {
                    (
                        u64::from(track.width) * u64::from(track.height),
                        std::cmp::Reverse(track.index),
                    )
                })
                .map(|track| track.index)
        };
        let index =
            largest(&mut self.video.iter().filter(|track| track.default))
                .or_else(|| largest(&mut self.video.iter()))?;
        self.video.iter().find(|track| track.index == index)
    }

    /// The soundtrack a player uses when nobody chose one.
    pub fn main_audio(&self) -> Option<&AudioTrack> {
        self.audio
            .iter()
            .find(|track| track.label.default)
            .or_else(|| self.audio.first())
    }
}

/// A frame rate or aspect ratio, kept exact: 24000/1001 is not 23.976.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ratio(pub u32, pub u32);

impl Ratio {
    /// `None` for FFmpeg's `0/0` and anything else without a value.
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        (numerator > 0 && denominator > 0)
            .then_some(Self(numerator, denominator))
    }

    pub fn value(self) -> f64 {
        f64::from(self.0) / f64::from(self.1)
    }
}

/// How chroma is stored. Hardware decoders rarely take anything but 4:2:0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Chroma {
    #[serde(rename = "4:2:0")]
    C420,
    #[serde(rename = "4:2:2")]
    C422,
    #[serde(rename = "4:4:4")]
    C444,
    /// Grey, RGB, palettes and formats this version does not know.
    #[serde(other, rename = "other")]
    Other,
}

/// The video signal without any Dolby Vision layer on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transfer {
    Sdr,
    /// HDR10 and everything built on it.
    Pq,
    Hlg,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoTrack {
    /// FFmpeg's stream index.
    pub index: u32,
    pub codec: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// As the codec counts: 41 is H.264 level 4.1, 153 is HEVC level 5.1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
    /// RFC 6381 name, as playlists and browsers write it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_string: Option<String>,
    /// What an MP4 file calls the codec: `hvc1` or `hev1`, both HEVC. Not
    /// every player takes both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    pub chroma: Chroma,
    pub pixel_format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<Ratio>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u64>,
    #[serde(default)]
    pub interlaced: bool,
    /// Shape of one pixel, when it is not square.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_aspect: Option<Ratio>,
    /// Clockwise turn the picture needs before it is shown: 0, 90, 180 or 270.
    #[serde(default)]
    pub rotation: u16,
    pub transfer: Transfer,
    #[serde(default)]
    pub color: Color,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mastering: Option<Mastering>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_level: Option<LightLevel>,
    /// Carries HDR10+ scene-by-scene metadata.
    #[serde(default)]
    pub hdr10_plus: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dolby_vision: Option<DolbyVision>,
    #[serde(default)]
    pub default: bool,
}

impl VideoTrack {
    pub fn frames_per_second(&self) -> Option<f64> {
        self.frame_rate.map(Ratio::value)
    }

    /// Whether a player without Dolby Vision would show wrong colours.
    pub fn needs_dolby_vision(&self) -> bool {
        self.dolby_vision
            .as_ref()
            .is_some_and(|dolby| dolby.compatibility == 0)
    }

    pub fn is_hdr(&self) -> bool {
        self.transfer != Transfer::Sdr || self.needs_dolby_vision()
    }

    /// What the picture is called in short: `4K HDR`.
    pub fn name(&self) -> String {
        let size = names::size(names::lines(self.display_size()));
        if self.is_hdr() { size + " HDR" } else { size }
    }

    /// Size on screen once pixel shape and rotation are applied.
    pub fn display_size(&self) -> (u32, u32) {
        let width = match self.pixel_aspect {
            Some(aspect) => {
                (f64::from(self.width) * aspect.value()).round() as u32
            }
            None => self.width,
        };
        if self.rotation % 180 == 90 {
            (self.height, width)
        } else {
            (width, self.height)
        }
    }
}

/// Colour description, in FFmpeg's names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Color {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primaries: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chroma_location: Option<String>,
}

/// The display a film was graded on (SMPTE ST 2086). Chromaticities are CIE
/// 1931 coordinates, luminances are in cd/m².
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mastering {
    pub red: [f64; 2],
    pub green: [f64; 2],
    pub blue: [f64; 2],
    pub white: [f64; 2],
    pub min_luminance: f64,
    pub max_luminance: f64,
}

/// Brightest pixel and brightest average frame, in cd/m² (CTA-861.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightLevel {
    pub max_content: u32,
    pub max_frame_average: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DolbyVision {
    pub profile: u8,
    pub level: u8,
    /// What the picture is without Dolby Vision: 0 nothing usable, 1 HDR10,
    /// 2 SDR, 4 HLG, 6 Blu-ray HDR10.
    pub compatibility: u8,
    /// A second video layer, as on Ultra HD Blu-ray (profile 7).
    #[serde(default)]
    pub enhancement_layer: bool,
}

/// Language, title and the flags a file sets on a track.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    /// As written in the file, `und` left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub default: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub forced: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub commentary: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hearing_impaired: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub visual_impaired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrack {
    pub index: u32,
    pub codec: String,
    /// Separates DTS from DTS-HD MA, and AAC-LC from HE-AAC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub channels: u16,
    /// FFmpeg's layout name, such as `5.1(side)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    pub sample_rate: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u64>,
    /// Dolby Atmos objects are lost when the track is converted.
    #[serde(default, skip_serializing_if = "is_false")]
    pub atmos: bool,
    /// Background inspection found the same program as the default track
    /// across several excerpts. Missing or inconclusive evidence is false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub matches_default: bool,
    #[serde(flatten)]
    pub label: Label,
}

/// Whether a subtitle track holds words or pictures of words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleForm {
    Text,
    Image,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub index: u32,
    pub codec: String,
    pub form: SubtitleForm,
    /// The file lists where every line is, so the track can be read without
    /// reading the film.
    #[serde(default, skip_serializing_if = "is_false")]
    pub indexed: bool,
    #[serde(flatten)]
    pub label: Label,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(index: u32, width: u32, height: u32) -> VideoTrack {
        VideoTrack {
            index,
            codec: "h264".into(),
            profile: Some("High".into()),
            level: Some(41),
            codec_string: None,
            tag: None,
            width,
            height,
            bit_depth: 8,
            chroma: Chroma::C420,
            pixel_format: "yuv420p".into(),
            frame_rate: Ratio::new(24000, 1001),
            bit_rate: None,
            interlaced: false,
            pixel_aspect: None,
            rotation: 0,
            transfer: Transfer::Sdr,
            color: Color::default(),
            mastering: None,
            light_level: None,
            hdr10_plus: false,
            dolby_vision: None,
            default: false,
        }
    }

    #[test]
    fn main_video_prefers_the_default_then_the_largest_then_the_first() {
        let mut facts = MediaFacts {
            container: "matroska".into(),
            duration: Some(60.0),
            start: 0.0,
            bit_rate: None,
            video: vec![video(0, 640, 360), video(1, 1920, 1080)],
            audio: vec![],
            subtitles: vec![],
            fonts: 0,
        };
        assert_eq!(facts.main_video().unwrap().index, 1);
        facts.video.push(video(2, 1920, 1080));
        assert_eq!(facts.main_video().unwrap().index, 1);
        facts.video[0].default = true;
        assert_eq!(facts.main_video().unwrap().index, 0);
    }

    #[test]
    fn shown_size_applies_pixel_shape_before_rotation() {
        let mut track = video(0, 720, 576);
        track.pixel_aspect = Ratio::new(64, 45);
        assert_eq!(track.display_size(), (1024, 576));
        track.rotation = 90;
        assert_eq!(track.display_size(), (576, 1024));
    }

    #[test]
    fn dolby_vision_without_a_fallback_picture_is_hdr() {
        let mut track = video(0, 3840, 2160);
        track.dolby_vision = Some(DolbyVision {
            profile: 5,
            level: 6,
            compatibility: 0,
            enhancement_layer: false,
        });
        assert!(track.needs_dolby_vision() && track.is_hdr());
        track.dolby_vision.as_mut().unwrap().compatibility = 1;
        assert!(!track.needs_dolby_vision());
    }

    #[test]
    fn stored_facts_from_an_older_version_still_read() {
        let facts: MediaFacts = serde_json::from_str(
            r#"{"container":"mp4","video":[{"index":0,"codec":"h264","width":1920,"height":1080,
                "bit_depth":8,"chroma":"4:1:1","pixel_format":"yuv411p","transfer":"sdr"}]}"#,
        )
        .unwrap();
        assert_eq!(facts.video[0].chroma, Chroma::Other);
        assert_eq!(facts.duration, None);
    }
}
