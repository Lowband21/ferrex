//! Versioned, conservative playback negotiation. No hardware is assumed usable.
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Video {
    pub codec: String,
    pub profile: String,
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    pub hdr: bool,
    pub interlaced: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct VideoSupport {
    pub codec: String,
    pub profiles: Vec<String>,
    pub max_width: u32,
    pub max_height: u32,
    pub max_bit_depth: u8,
    pub hdr: bool,
}
impl VideoSupport {
    fn accepts(&self, video: &Video) -> bool {
        self.codec == video.codec
            && self.profiles.contains(&video.profile)
            && video.width <= self.max_width
            && video.height <= self.max_height
            && video.bit_depth <= self.max_bit_depth
            && (!video.hdr || self.hdr)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Source {
    pub container: String,
    pub video: Video,
    pub audio_codec: Option<String>,
    pub audio_channels: u16,
    pub subtitle_codec: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Capabilities {
    pub version: u32,
    pub containers: Vec<String>,
    pub video: Vec<VideoSupport>,
    pub audio: Vec<String>,
    pub max_audio_channels: u16,
    pub subtitles: Vec<String>,
    pub hls_fmp4: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Operation {
    Copy,
    H264,
    Hevc,
    Aac,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Plan {
    pub version: u32,
    pub direct: bool,
    pub video: Operation,
    pub audio: Operation,
    pub output_video: Video,
    pub reasons: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Refusal {
    Disabled,
    UnknownCapabilities,
    InvalidMetadata,
    SubtitleConversion,
    HdrConversion,
    Deinterlacing,
    NoVideoEncoder,
    NoAudioFormat,
    UnsupportedRemux,
}

/// `encoders` must contain only codecs proven usable by this worker, not merely compiled in.
pub fn negotiate(
    source: &Source,
    client: &Capabilities,
    enabled: bool,
    encoders: &[Operation],
) -> Result<Plan, Refusal> {
    if !enabled {
        return Err(Refusal::Disabled);
    }
    if client.version != 1 {
        return Err(Refusal::UnknownCapabilities);
    }
    let video = &source.video;
    if video.width == 0
        || video.height == 0
        || video.bit_depth == 0
        || video.profile.is_empty()
        || video.codec.is_empty()
        || source
            .audio_codec
            .as_ref()
            .is_some_and(|codec| codec.is_empty())
        || (source.audio_codec.is_some() != (source.audio_channels > 0))
    {
        return Err(Refusal::InvalidMetadata);
    }
    if source
        .subtitle_codec
        .as_ref()
        .is_some_and(|s| !client.subtitles.contains(s))
    {
        return Err(Refusal::SubtitleConversion);
    }
    let video_copy = client.video.iter().any(|c| c.accepts(video));
    let audio_copy = source.audio_codec.as_ref().is_none_or(|a| {
        client.audio.contains(a)
            && source.audio_channels <= client.max_audio_channels
    });
    if video_copy && audio_copy && client.containers.contains(&source.container)
    {
        return Ok(Plan {
            version: 1,
            direct: true,
            video: Operation::Copy,
            audio: Operation::Copy,
            output_video: video.clone(),
            reasons: vec![],
        });
    }
    if !client.hls_fmp4 {
        return Err(Refusal::UnsupportedRemux);
    }
    // Phase 2 refuses HDR changes and subtitle remux until preservation is certified.
    if video.hdr {
        return Err(Refusal::HdrConversion);
    }
    if source.subtitle_codec.is_some() {
        return Err(Refusal::SubtitleConversion);
    }
    // The segmented worker has no certified interlaced copy path either.
    // Refuse at negotiation, rather than returning a plan that fails on seek.
    if video.interlaced {
        return Err(Refusal::Deinterlacing);
    }
    let mut reasons = Vec::new();
    let mut output_metadata = video.clone();
    let output_video =
        if video_copy && matches!(video.codec.as_str(), "h264" | "hevc") {
            Operation::Copy
        } else {
            // Do not silently drop source bit depth or resize for client compatibility.
            let selected = [
                (Operation::Hevc, "hevc", "Main 10", 10),
                (Operation::Hevc, "hevc", "Main", 8),
                (Operation::H264, "h264", "High", 8),
            ]
            .into_iter()
            .find(|(op, codec, profile, depth)| {
                encoders.contains(op)
                    && *depth >= video.bit_depth
                    && client.video.iter().any(|c| {
                        c.accepts(&Video {
                            codec: (*codec).into(),
                            profile: (*profile).into(),
                            bit_depth: *depth,
                            ..video.clone()
                        })
                    })
            });
            reasons.push("video format requires conversion".into());
            let (operation, codec, profile, depth) =
                selected.ok_or(Refusal::NoVideoEncoder)?;
            output_metadata.codec = codec.into();
            output_metadata.profile = profile.into();
            output_metadata.bit_depth = depth;
            operation
        };
    let output_audio = if audio_copy
        && source
            .audio_codec
            .as_ref()
            .is_none_or(|s| matches!(s.as_str(), "aac" | "ac3" | "eac3"))
    {
        Operation::Copy
    } else {
        if !client.audio.contains(&"aac".into())
            || source.audio_channels > client.max_audio_channels
        {
            return Err(Refusal::NoAudioFormat);
        }
        reasons.push("audio format requires conversion".into());
        Operation::Aac
    };
    if !client.containers.contains(&source.container) {
        reasons.push("container requires remux".into());
    }
    Ok(Plan {
        version: 1,
        direct: false,
        video: output_video,
        audio: output_audio,
        output_video: output_metadata,
        reasons,
    })
}

/// The optional local decoder receives the original source, including selected
/// tracks and HDR metadata. It is never a disguised server conversion path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum PlaybackEngine {
    Primary,
    LocalFallback,
}

pub fn with_local_fallback(
    source: &Source,
    preferred: Result<Plan, Refusal>,
    local: Option<&Capabilities>,
    enabled: bool,
) -> Result<(PlaybackEngine, Plan), Refusal> {
    // Keep AVPlayer-compatible direct/remux/audio-only plans. Prefer local
    // decoding over lossy server video conversion or dropped source features.
    if preferred
        .as_ref()
        .is_ok_and(|plan| plan.video == Operation::Copy)
    {
        return preferred.map(|plan| (PlaybackEngine::Primary, plan));
    }
    if let Some(local) = local {
        if let Ok(plan) = negotiate(source, local, enabled, &[]) {
            if plan.direct {
                return Ok((PlaybackEngine::LocalFallback, plan));
            }
        }
    }
    preferred.map(|plan| (PlaybackEngine::Primary, plan))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inputs() -> (Source, Capabilities) {
        (
            Source {
                container: "mkv".into(),
                video: Video {
                    codec: "h264".into(),
                    profile: "High".into(),
                    width: 1920,
                    height: 1080,
                    bit_depth: 8,
                    hdr: false,
                    interlaced: false,
                },
                audio_codec: Some("aac".into()),
                audio_channels: 2,
                subtitle_codec: None,
            },
            Capabilities {
                version: 1,
                containers: vec!["mkv".into()],
                video: vec![VideoSupport {
                    codec: "h264".into(),
                    profiles: vec!["High".into()],
                    max_width: 1920,
                    max_height: 1080,
                    max_bit_depth: 8,
                    hdr: false,
                }],
                audio: vec!["aac".into()],
                max_audio_channels: 2,
                subtitles: vec![],
                hls_fmp4: true,
            },
        )
    }
    #[test]
    fn local_fallback_preserves_hdr_and_selected_styled_subtitles() {
        let (mut source, mut primary) = inputs();
        source.video.hdr = true;
        source.subtitle_codec = Some("ass".into());
        primary.containers.clear();
        let mut local = primary.clone();
        local.containers = vec!["mkv".into()];
        local.video[0].hdr = true;
        local.subtitles = vec!["ass".into()];
        let (engine, plan) = with_local_fallback(
            &source,
            negotiate(&source, &primary, true, &[]),
            Some(&local),
            true,
        )
        .unwrap();
        assert_eq!(engine, PlaybackEngine::LocalFallback);
        assert!(plan.direct);
        assert_eq!(plan.output_video, source.video);
        assert_eq!(plan.video, Operation::Copy);
        assert_eq!(
            with_local_fallback(
                &source,
                negotiate(&source, &primary, false, &[]),
                Some(&local),
                false
            ),
            Err(Refusal::Disabled)
        );
        local.subtitles.clear();
        assert_eq!(
            with_local_fallback(
                &source,
                negotiate(&source, &primary, true, &[]),
                Some(&local),
                true
            ),
            Err(Refusal::SubtitleConversion)
        );
    }
    #[test]
    fn local_decoder_does_not_replace_a_compatible_primary_remux() {
        let (source, local) = inputs();
        let mut primary = local.clone();
        primary.containers.clear();
        let (engine, plan) = with_local_fallback(
            &source,
            negotiate(&source, &primary, true, &[]),
            Some(&local),
            true,
        )
        .unwrap();
        assert_eq!(engine, PlaybackEngine::Primary);
        assert!(!plan.direct);
        assert_eq!(
            (plan.video, plan.audio),
            (Operation::Copy, Operation::Copy)
        );
    }
    #[test]
    fn opt_in_is_required_even_for_compatible_media() {
        let (s, c) = inputs();
        assert_eq!(negotiate(&s, &c, false, &[]), Err(Refusal::Disabled));
        assert!(negotiate(&s, &c, true, &[]).unwrap().direct);
    }
    #[test]
    fn audio_conversion_keeps_video() {
        let (mut s, c) = inputs();
        s.audio_codec = Some("opus".into());
        let p = negotiate(&s, &c, true, &[]).unwrap();
        assert_eq!((p.video, p.audio), (Operation::Copy, Operation::Aac));
    }
    #[test]
    fn cannot_silently_reduce_depth_resolution_or_hdr() {
        let (mut s, c) = inputs();
        s.video.bit_depth = 10;
        assert_eq!(
            negotiate(&s, &c, true, &[Operation::H264]),
            Err(Refusal::NoVideoEncoder)
        );
        s.video.bit_depth = 8;
        s.video.width = 3840;
        assert_eq!(
            negotiate(&s, &c, true, &[Operation::H264]),
            Err(Refusal::NoVideoEncoder)
        );
        s.video.hdr = true;
        assert_eq!(
            negotiate(&s, &c, true, &[Operation::H264]),
            Err(Refusal::HdrConversion)
        );
    }
    #[test]
    fn unsupported_subtitles_do_not_disappear() {
        let (mut s, c) = inputs();
        s.subtitle_codec = Some("hdmv_pgs_subtitle".into());
        assert_eq!(
            negotiate(&s, &c, true, &[]),
            Err(Refusal::SubtitleConversion)
        );
    }
    #[test]
    fn interlaced_direct_play_is_retained_but_segmented_copy_is_refused() {
        let (mut source, mut client) = inputs();
        source.video.interlaced = true;
        assert!(negotiate(&source, &client, true, &[]).unwrap().direct);
        client.containers.clear();
        assert_eq!(
            negotiate(&source, &client, true, &[]),
            Err(Refusal::Deinterlacing)
        );
    }
    #[test]
    fn missing_audio_metadata_cannot_claim_direct_compatibility() {
        let (mut source, client) = inputs();
        source.audio_channels = 0;
        assert_eq!(
            negotiate(&source, &client, true, &[]),
            Err(Refusal::InvalidMetadata)
        );
        source.audio_codec = None;
        assert!(negotiate(&source, &client, true, &[]).unwrap().direct);
    }
}
