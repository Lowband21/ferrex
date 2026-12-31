//! The server's answers to an app that opens a film.
use super::{STATUS, id, unit_enum};
use crate::{
    playback,
    wire_contract::{Enum, Fixture, Root, Tagging},
};
use ferrex_api_types::types::playback::{
    device::SubtitleFormat,
    facts::{
        AudioTrack, Chroma, Color, DolbyVision, Label, LightLevel, Mastering,
        MediaFacts, Ratio, SubtitleForm, SubtitleTrack, Transfer, VideoTrack,
    },
    plan::{
        AudioOutput, Detail, Method, Playback, Quality, Reason, ReasonKind,
        SubtitleChoice, SubtitleDelivery, SubtitleOutput, TitleSource,
        VideoOutput,
    },
};
use uuid::Uuid;

/// The film the answers are about.
pub(crate) const MEDIA: Uuid =
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0501);

pub(super) fn root() -> Root {
    Root {
        name: "playback",
        what: "POST /api/v1/stream/{id}/playback, ApiResponse<Playback> (FilmPlayback::answered)",
        fixtures: || {
            vec![
                Fixture::success("original", original()),
                Fixture::success("converted", converted()),
                Fixture::success("elsewhere", elsewhere()),
            ]
        },
        decode: |status, retry_after, body| {
            let read = playback::read(status, retry_after, body)?;
            let session = read.session.unwrap_or_default();
            let start = format!("{:?}\n{:#?}", read.method, read.start);
            let sources = match read.sources.as_slice() {
                [] => String::new(),
                sources => format!("{sources:#?}\n"),
            };
            Ok(format!("{session} {start}\n{sources}"))
        },
        enums: || {
            vec![
                (
                    "$.data.method",
                    unit_enum!(
                        Method,
                        Original,
                        Repackaged,
                        AudioConverted,
                        VideoConverted
                    ),
                ),
                ("$.data.reasons[].kind", reasons()),
                ("$.data.subtitle", choices()),
                ("$.data.subtitles[].choice", choices()),
                ("$.data.subtitles[].delivery", deliveries()),
                (
                    "$.data.subtitles[].delivery<file>.format",
                    unit_enum!(SubtitleFormat, Ass, Srt, WebVtt, Unknown),
                ),
                (
                    "$.data.qualities[]",
                    unit_enum!(
                        Quality, Original, P2160, P1080, P720, P480, Auto
                    ),
                ),
            ]
        },
        refused: &[],
        checked: &[
            STATUS,
            ("$.data.stream", "a query on the address of the original"),
        ],
        opaque: &[(
            "$.data.source",
            "what the file holds, of which apps read the soundtracks",
        )],
        sets: &[],
        maps: &[],
    }
}

fn reasons() -> Enum {
    unit_enum!(
        ReasonKind,
        Container,
        VideoCodec,
        VideoProfile,
        VideoSize,
        FrameRate,
        BitDepth,
        Chroma,
        BitRate,
        Hdr,
        KeepsHdr,
        Interlaced,
        AudioCodec,
        AudioChannels,
        Subtitles,
        Connection,
        DataLimit,
        Quality,
        Failed,
        ServerSpeed,
        ServerBusy,
        ServerOff,
        Unknown,
    )
}

fn choices() -> Enum {
    let all = [
        SubtitleChoice::Off,
        SubtitleChoice::Track(4),
        SubtitleChoice::File("harbour.de.srt".into()),
    ];
    for v in &all {
        match v {
            SubtitleChoice::Off
            | SubtitleChoice::Track(_)
            | SubtitleChoice::File(_) => {}
        }
    }
    Enum::new("SubtitleChoice", Tagging::External, all)
}

fn deliveries() -> Enum {
    let all = [
        SubtitleDelivery::Player { name: None },
        SubtitleDelivery::File {
            address: "?subtitle=4&format=ass".into(),
            format: SubtitleFormat::Ass,
        },
        SubtitleDelivery::Server,
        SubtitleDelivery::Unknown,
    ];
    for v in &all {
        match v {
            SubtitleDelivery::Player { .. }
            | SubtitleDelivery::File { .. }
            | SubtitleDelivery::Server
            | SubtitleDelivery::Unknown => {}
        }
    }
    Enum::new("SubtitleDelivery", Tagging::Internal("from"), all)
}

fn label(language: &str, title: Option<&str>) -> Label {
    Label {
        language: Some(language.into()),
        title: title.map(str::to_owned),
        ..Label::default()
    }
}

/// English and German sound, captions as pictures and as text, and a file
/// beside the film.
fn source() -> MediaFacts {
    MediaFacts {
        container: "matroska".into(),
        duration: Some(7_265.5),
        start: 0.0,
        bit_rate: Some(62_000_000),
        video: vec![VideoTrack {
            index: 0,
            codec: "hevc".into(),
            profile: Some("Main 10".into()),
            level: Some(153),
            codec_string: Some("hvc1.2.4.L153.B0".into()),
            tag: None,
            width: 3840,
            height: 2160,
            bit_depth: 10,
            chroma: Chroma::C420,
            pixel_format: "yuv420p10le".into(),
            frame_rate: Some(Ratio(24_000, 1001)),
            bit_rate: Some(58_000_000),
            interlaced: false,
            pixel_aspect: Some(Ratio(1, 1)),
            rotation: 0,
            transfer: Transfer::Pq,
            color: Color {
                primaries: Some("bt2020".into()),
                transfer: Some("smpte2084".into()),
                matrix: Some("bt2020nc".into()),
                range: Some("tv".into()),
                chroma_location: Some("topleft".into()),
            },
            mastering: Some(Mastering {
                red: [0.708, 0.292],
                green: [0.17, 0.797],
                blue: [0.131, 0.046],
                white: [0.3127, 0.329],
                min_luminance: 0.0001,
                max_luminance: 1000.0,
            }),
            light_level: Some(LightLevel {
                max_content: 1000,
                max_frame_average: 400,
            }),
            hdr10_plus: true,
            dolby_vision: Some(DolbyVision {
                profile: 7,
                level: 6,
                compatibility: 6,
                enhancement_layer: true,
            }),
            default: true,
        }],
        audio: vec![
            AudioTrack {
                index: 1,
                codec: "truehd".into(),
                profile: Some("Dolby TrueHD + Dolby Atmos".into()),
                channels: 8,
                layout: Some("7.1".into()),
                sample_rate: 48_000,
                bit_rate: Some(4_200_000),
                atmos: true,
                matches_default: false,
                label: Label {
                    default: true,
                    ..label("eng", Some("Surround"))
                },
            },
            AudioTrack {
                index: 2,
                codec: "ac3".into(),
                profile: None,
                channels: 6,
                layout: Some("5.1(side)".into()),
                sample_rate: 48_000,
                bit_rate: Some(640_000),
                atmos: false,
                matches_default: false,
                label: Label {
                    visual_impaired: true,
                    ..label("ger", None)
                },
            },
            AudioTrack {
                index: 5,
                codec: "aac".into(),
                profile: None,
                channels: 2,
                layout: Some("stereo".into()),
                sample_rate: 48_000,
                bit_rate: Some(192_000),
                atmos: false,
                matches_default: true,
                label: label("eng", None),
            },
        ],
        subtitles: vec![
            SubtitleTrack {
                index: 3,
                codec: "hdmv_pgs_subtitle".into(),
                form: SubtitleForm::Image,
                indexed: true,
                label: label("eng", None),
            },
            SubtitleTrack {
                index: 4,
                codec: "dvd_subtitle".into(),
                form: SubtitleForm::Image,
                indexed: false,
                label: label("ger", None),
            },
        ],
        fonts: 2,
    }
}

fn subtitles(deliveries: [SubtitleDelivery; 3]) -> Vec<SubtitleOutput> {
    let tracks = [
        (
            SubtitleChoice::Track(3),
            Label {
                default: true,
                hearing_impaired: true,
                ..label("eng", Some("Captions"))
            },
        ),
        (
            SubtitleChoice::Track(4),
            Label {
                commentary: true,
                ..label("ger", None)
            },
        ),
        (
            SubtitleChoice::File("harbour.de.forced.srt".into()),
            Label {
                forced: true,
                ..label("de", None)
            },
        ),
    ];
    let tracks = tracks.into_iter().zip(deliveries);
    tracks
        .map(|((choice, label), delivery)| SubtitleOutput {
            choice,
            label,
            delivery,
        })
        .collect()
}

/// A film the device plays as it is.
pub(crate) fn original() -> Playback {
    Playback {
        session: id(0x511),
        player: "media3".into(),
        method: Method::Original,
        stream: None,
        note: None,
        details: details([
            ("Original", "4K HDR10 · HEVC · 62 Mb/s · MKV"),
            ("Player", "Media3"),
        ]),
        reasons: vec![],
        source: Some(source()),
        video: None,
        audio: vec![AudioOutput {
            track: 1,
            name: String::new(),
            codec: "truehd".into(),
            channels: 8,
            original: true,
            about: "Dolby TrueHD 7.1 Atmos".into(),
        }],
        subtitles: subtitles([
            SubtitleDelivery::Player { name: None },
            SubtitleDelivery::Server,
            SubtitleDelivery::File {
                address: "?subtitle=harbour.de.forced.srt&format=srt".into(),
                format: SubtitleFormat::Srt,
            },
        ]),
        subtitle: None,
        qualities: vec![
            Quality::Original,
            Quality::P1080,
            Quality::P720,
            Quality::P480,
        ],
        original: Some("4K HDR".into()),
        sources: vec![],
        starts_at: None,
    }
}

/// The film as a friend's server has it, which is another cut. The disk with
/// the one here does not answer.
pub(crate) fn elsewhere() -> Playback {
    Playback {
        session: id(0x513),
        note: Some("Plays from Aunt Olive".into()),
        sources: vec![
            TitleSource {
                file: MEDIA,
                name: "This server".into(),
                cut: Some("1 h 57 min".into()),
                about: "4K HDR · HEVC".into(),
                plays: false,
                trouble: Some("Does not answer".into()),
            },
            TitleSource {
                file: id(0x502),
                name: "Aunt Olive".into(),
                cut: Some("Director's cut, 2 h 11 min".into()),
                about: "4K HDR · HEVC".into(),
                plays: true,
                trouble: None,
            },
        ],
        starts_at: Some(1_800.5),
        ..original()
    }
}

fn details<const N: usize>(lines: [(&str, &str); N]) -> Vec<Detail> {
    let lines = lines.map(|(label, value)| Detail {
        label: label.into(),
        value: value.into(),
    });
    lines.into()
}

/// The same film with German subtitles that the server draws into it.
pub(crate) fn converted() -> Playback {
    let session = id(0x512);
    Playback {
        session,
        player: "media3".into(),
        method: Method::VideoConverted,
        stream: Some(format!("?transcode_session={session}&asset=main.m3u8")),
        note: Some("Converted to 4K HDR".into()),
        details: details([
            ("Original", "4K HDR10 · HEVC · 62 Mb/s · MKV"),
            ("Picture", "4K HDR · HEVC · 25 Mb/s"),
            ("Subtitles", "Drawn into the picture"),
            ("Why", "These subtitles have to be drawn into the picture"),
            ("Player", "Media3"),
        ]),
        reasons: vec![Reason {
            kind: ReasonKind::Subtitles,
            detail: Some("VobSub".into()),
        }],
        source: Some(source()),
        video: Some(VideoOutput {
            codec: "hevc".into(),
            width: 3840,
            height: 2160,
            original: false,
            hdr: true,
            frame_rate: Some(Ratio(24_000, 1001)),
            bit_rate: Some(25_000_000),
        }),
        audio: vec![AudioOutput {
            track: 1,
            name: "English".into(),
            codec: "eac3".into(),
            channels: 6,
            original: false,
            about: "Dolby Digital Plus 5.1, from Dolby TrueHD 7.1 Atmos".into(),
        }],
        subtitles: subtitles([
            SubtitleDelivery::Server,
            SubtitleDelivery::Server,
            SubtitleDelivery::Player {
                name: Some("German (forced)".into()),
            },
        ]),
        subtitle: Some(SubtitleChoice::Track(4)),
        qualities: original().qualities,
        original: original().original,
        sources: vec![],
        starts_at: None,
    }
}
