//! Whether a player's decoders take a picture or a soundtrack.

use super::{Reason, ReasonKind, VideoTarget, ladder};
use ferrex_model::playback::{
    device::{AudioSupport, Hdr, Player, VideoSupport},
    facts::{AudioTrack, Chroma, Transfer, VideoTrack},
};

/// A picture as a decoder sees it, whether it comes from the file or from an
/// encoder.
#[derive(Debug, Clone, Copy)]
pub(super) struct Picture<'a> {
    pub codec: &'a str,
    pub profile: Option<&'a str>,
    pub width: u32,
    pub height: u32,
    pub frame_rate: Option<f64>,
    pub bit_rate: Option<u64>,
    pub bit_depth: u8,
    pub chroma: Chroma,
}

impl<'a> From<&'a VideoTrack> for Picture<'a> {
    fn from(track: &'a VideoTrack) -> Self {
        Self {
            codec: &track.codec,
            profile: track.profile.as_deref(),
            width: track.width,
            height: track.height,
            frame_rate: track.frames_per_second(),
            bit_rate: track.bit_rate,
            bit_depth: track.bit_depth,
            chroma: track.chroma,
        }
    }
}

impl From<&VideoTarget> for Picture<'static> {
    fn from(target: &VideoTarget) -> Self {
        Self {
            codec: target.codec.name(),
            profile: None,
            width: target.width,
            height: target.height,
            frame_rate: target.frame_rate.map(|rate| rate.value()),
            bit_rate: Some(target.bit_rate),
            bit_depth: target.bit_depth,
            chroma: Chroma::C420,
        }
    }
}

/// Whether what a player reports as `known` includes `name`.
pub(super) fn names(known: &str, name: &str) -> bool {
    known == name || known == "*"
}

/// What [`problem`] looks for, in its order. The later it finds something, the
/// closer the decoder comes to what a picture needs.
const LOOKS_FOR: [ReasonKind; 6] = [
    ReasonKind::Chroma,
    ReasonKind::BitDepth,
    ReasonKind::VideoProfile,
    ReasonKind::VideoSize,
    ReasonKind::FrameRate,
    ReasonKind::BitRate,
];

/// The decoders that take `picture`, and what the closest of the others lacks.
fn decoders<'p>(
    player: &'p Player,
    picture: Picture<'_>,
) -> (Vec<&'p VideoSupport>, Reason) {
    let mut lacking = Reason {
        kind: ReasonKind::VideoCodec,
        detail: Some(codec_label(picture.codec).into()),
    };
    let mut fitting = Vec::new();
    let same_codec = player
        .video
        .iter()
        .filter(|support| names(&support.codec, picture.codec));
    let found = |one: &Reason| LOOKS_FOR.iter().position(|at| *at == one.kind);
    for support in same_codec {
        match problem(support, picture) {
            None => fitting.push(support),
            Some(one) if found(&one) >= found(&lacking) => lacking = one,
            Some(_) => {}
        }
    }
    (fitting, lacking)
}

/// Whether one of the player's decoders takes `picture`.
pub(super) fn takes(player: &Player, picture: Picture<'_>) -> bool {
    !decoders(player, picture).0.is_empty()
}

/// What the best of the player's decoders makes of a track, or why none
/// shows it. `copied` is for a stream the server repackages.
pub(super) fn shown(
    player: &Player,
    track: &VideoTrack,
    copied: bool,
) -> Result<Range, Reason> {
    let (mut fitting, lacking) = decoders(player, Picture::from(track));
    if fitting.is_empty() {
        return Err(lacking);
    }
    // A stream calls every codec by the name that all players know.
    if let Some(tag) = track.tag.as_ref().filter(|_| !copied) {
        fitting.retain(|one| one.tags.is_empty() || one.tags.contains(tag));
        if fitting.is_empty() {
            let codec = codec_label(&track.codec);
            return Err(Reason {
                kind: ReasonKind::Container,
                detail: Some(format!("{codec} tagged {tag}")),
            });
        }
    }
    fitting
        .into_iter()
        .filter_map(|support| range(player, support, track, copied))
        .min()
        .ok_or_else(|| Reason {
            kind: ReasonKind::Hdr,
            detail: hdr_label(track).map(str::to_owned),
        })
}

fn too_fast(support: &VideoSupport, rate: f64) -> bool {
    support
        .frame_rate_limit
        .is_some_and(|limit| rate > f64::from(limit) + 0.01)
}

fn problem(support: &VideoSupport, picture: Picture<'_>) -> Option<Reason> {
    let because = |kind, detail: String| {
        Some(Reason {
            kind,
            detail: Some(detail),
        })
    };
    if !support.chroma.contains(&picture.chroma) {
        return because(ReasonKind::Chroma, chroma_label(picture.chroma));
    }
    if picture.bit_depth > support.bit_depth {
        return because(
            ReasonKind::BitDepth,
            format!("{}-bit {}", picture.bit_depth, codec_label(picture.codec)),
        );
    }
    if let Some(profile) = picture.profile
        && !support.profiles.is_empty()
        && !support.profiles.iter().any(|one| includes(one, profile))
    {
        return because(
            ReasonKind::VideoProfile,
            format!("{} {profile}", codec_label(picture.codec)),
        );
    }
    // A phone held upright films a picture that is higher than wide.
    let (long, short) = (
        picture.width.max(picture.height),
        picture.width.min(picture.height),
    );
    // Decoders work in blocks. Many films come with the whole 1088 lines that
    // every decoder for 1080 takes.
    let whole = |most: u32| most.checked_next_multiple_of(16).unwrap_or(most);
    if long > whole(support.max_width.max(support.max_height))
        || short > whole(support.max_width.min(support.max_height))
    {
        return because(
            ReasonKind::VideoSize,
            format!("{}×{}", picture.width, picture.height),
        );
    }
    if let Some(rate) = picture.frame_rate
        && too_fast(support, rate)
    {
        return because(ReasonKind::FrameRate, format!("{rate:.0} fps"));
    }
    if let (Some(rate), Some(most)) =
        (picture.frame_rate, support.max_frame_rate)
    {
        let area = |width, height| f64::from(width) * f64::from(height);
        let budget = area(support.max_width, support.max_height) * most;
        // Allows for 60 being written where 59.94 is meant.
        if area(picture.width, picture.height) * rate > budget * 1.01 {
            return because(ReasonKind::FrameRate, format!("{rate:.0} fps"));
        }
    }
    if let (Some(rate), Some(most)) = (picture.bit_rate, support.max_bit_rate)
        && rate > most
    {
        return because(
            ReasonKind::BitRate,
            format!("{} Mb/s", rate.div_ceil(1_000_000)),
        );
    }
    None
}

/// The largest size up to `size` at which one of the player's decoders takes
/// an encoded picture, and the highest rate it takes.
pub(super) fn largest(
    player: &Player,
    codec: &str,
    bit_depth: u8,
    size: (u32, u32),
    frame_rate: Option<f64>,
) -> Option<((u32, u32), Option<u64>)> {
    let supports = player.video.iter().filter(|support| {
        names(&support.codec, codec)
            && support.bit_depth >= bit_depth
            && !frame_rate.is_some_and(|rate| too_fast(support, rate))
            && support.chroma.contains(&Chroma::C420)
    });
    supports
        .map(|support| {
            let most = (support.max_width, support.max_height);
            let (mut width, mut height) = ladder::inside(size, most);
            if let (Some(rate), Some(at_most)) =
                (frame_rate, support.max_frame_rate)
            {
                let area =
                    |(width, height)| f64::from(width) * f64::from(height);
                let share =
                    area(most) * at_most / (area((width, height)) * rate);
                if share < 1.0 {
                    let scale = share.sqrt();
                    let shrink = |side| (f64::from(side) * scale) as u32;
                    (width, height) = ladder::inside(
                        size,
                        (shrink(width.max(height)), shrink(width.min(height))),
                    );
                }
            }
            ((width, height), support.max_bit_rate)
        })
        .max_by_key(|((width, height), _)| {
            u64::from(*width) * u64::from(*height)
        })
}

/// Whether a decoder for profile `known` takes `profile`.
fn includes(known: &str, profile: &str) -> bool {
    known == profile
        || match profile {
            "Constrained Baseline" => {
                matches!(known, "Baseline" | "Main" | "High")
            }
            "Main" | "Constrained High" | "Progressive High" => known == "High",
            _ => false,
        }
}

/// How much of a picture's brightness range reaches the viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Range {
    /// Dolby Vision, with its own guidance for every scene.
    Dynamic,
    /// Shown as HDR.
    High,
    /// SDR, or brought down to it with the right colours.
    Standard,
}

/// What a player makes of a picture's colours, or `None` when they would be
/// wrong.
fn range(
    player: &Player,
    support: &VideoSupport,
    track: &VideoTrack,
    copied: bool,
) -> Option<Range> {
    let both =
        |hdr| player.hdr.contains(&hdr) || player.tone_maps.contains(&hdr);
    if let Some(dolby) = &track.dolby_vision {
        // Profile 7 keeps part of its picture in a second layer, which no
        // stream can carry. The first becomes profile 8 there.
        let profile = match dolby.profile {
            7 if copied => 8,
            profile => profile,
        };
        let decodes = support.dolby_vision.contains(&profile);
        if decodes && player.hdr.contains(&Hdr::DolbyVision) {
            return Some(Range::Dynamic);
        }
        if dolby.compatibility == 0 {
            return (decodes && both(Hdr::DolbyVision))
                .then_some(Range::Standard);
        }
    }
    let format = match track.transfer {
        Transfer::Sdr => return Some(Range::Standard),
        Transfer::Pq => Hdr::Hdr10,
        Transfer::Hlg => Hdr::Hlg,
    };
    if player.hdr.contains(&format) {
        Some(Range::High)
    } else {
        both(format).then_some(Range::Standard)
    }
}

/// Whether a player brings `transfer` to the screen as HDR.
pub(super) fn shows_hdr(player: &Player, transfer: Transfer) -> bool {
    match transfer {
        Transfer::Sdr => false,
        Transfer::Pq => player.hdr.contains(&Hdr::Hdr10),
        Transfer::Hlg => player.hdr.contains(&Hdr::Hlg),
    }
}

/// Whether a player plays a soundtrack as it is.
pub(super) fn sound(player: &Player, track: &AudioTrack) -> Result<(), Reason> {
    let mut lacking = Reason {
        kind: ReasonKind::AudioCodec,
        detail: Some(sound_label(
            &track.codec,
            track.profile.as_deref(),
            track.channels,
        )),
    };
    let same_codec =
        |support: &&AudioSupport| names(&support.codec, &track.codec);
    for support in player.audio.iter().filter(same_codec) {
        if support.passthrough || track.channels <= support.max_channels {
            return Ok(());
        }
        lacking.kind = ReasonKind::AudioChannels;
    }
    Err(lacking)
}

pub(crate) fn codec_label(codec: &str) -> &str {
    match codec {
        "h264" => "H.264",
        "hevc" => "HEVC",
        "av1" => "AV1",
        "vp8" => "VP8",
        "vp9" => "VP9",
        "vvc" => "VVC",
        "mpeg1video" => "MPEG-1",
        "mpeg2video" => "MPEG-2",
        "mpeg4" => "MPEG-4",
        "msmpeg4v1" | "msmpeg4v2" | "msmpeg4v3" => "DivX 3",
        "vc1" => "VC-1",
        "wmv1" | "wmv2" | "wmv3" => "Windows Media Video",
        "flv1" | "vp6f" => "Flash Video",
        "h263" => "H.263",
        "theora" => "Theora",
        "prores" => "ProRes",
        "mjpeg" => "Motion JPEG",
        other => other,
    }
}

/// The name of a sound, `DTS-HD MA 5.1`. Stereo goes without saying.
pub(crate) fn sound_label(
    codec: &str,
    profile: Option<&str>,
    channels: u16,
) -> String {
    let codec = match codec {
        "aac" => "AAC",
        "ac3" => "Dolby Digital",
        "eac3" => "Dolby Digital Plus",
        "truehd" => "Dolby TrueHD",
        "dts" => match profile {
            Some(profile) if profile.starts_with("DTS") => profile,
            _ => "DTS",
        },
        "flac" => "FLAC",
        "opus" => "Opus",
        "vorbis" => "Vorbis",
        "mp3" => "MP3",
        "mp2" => "MP2",
        "alac" => "ALAC",
        "wmav1" | "wmav2" => "Windows Media Audio",
        "wmapro" => "Windows Media Audio Pro",
        other if other.starts_with("pcm_") => "PCM",
        other => other,
    };
    let channels = match channels {
        1 => " mono",
        2 => "",
        6 => " 5.1",
        7 => " 6.1",
        8 => " 7.1",
        other => return format!("{codec} {other} ch"),
    };
    format!("{codec}{channels}")
}

fn chroma_label(chroma: Chroma) -> String {
    match chroma {
        Chroma::C420 => "4:2:0",
        Chroma::C422 => "4:2:2",
        Chroma::C444 => "4:4:4",
        Chroma::Other => "other",
    }
    .into()
}

pub(crate) fn hdr_label(track: &VideoTrack) -> Option<&'static str> {
    if track.needs_dolby_vision() {
        return Some("Dolby Vision");
    }
    match track.transfer {
        Transfer::Sdr => None,
        Transfer::Pq => Some("HDR10"),
        Transfer::Hlg => Some("HLG"),
    }
}

/// What a container is called on a screen.
pub(crate) fn container_label(container: &str) -> &str {
    match container {
        "matroska" => "MKV",
        "mp4" => "MP4",
        "m2ts" => "Blu-ray stream",
        "mpegts" => "MPEG-TS",
        "avi" => "AVI",
        "asf" => "WMV",
        "flv" => "FLV",
        "mpeg" => "MPEG",
        "ogg" => "Ogg",
        other => other,
    }
}
