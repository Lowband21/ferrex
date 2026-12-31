//! What an app is told about a plan.

use crate::{
    engine::names as unique,
    plan::{
        AudioForm, Converter, Plan, ShownBy, Situation, VideoForm, Way,
        codec_label, container_label, hdr_label, qualities, sound_label,
        subtitle_ways,
    },
};
use ferrex_model::playback::{
    device::SubtitleFormat,
    facts::{AudioTrack, MediaFacts, Transfer, VideoTrack},
    names,
    plan::{
        AudioOutput, Detail, Method, Playback, Quality, Reason, ReasonKind,
        SubtitleChoice, SubtitleDelivery, SubtitleOutput, VideoOutput,
    },
};
use uuid::Uuid;

/// Where an app finds what a server made for it, relative to the address of
/// the original.
pub trait Addresses {
    /// A part of the stream, by its name.
    fn asset(&self, name: &str) -> String;
    /// Subtitles to load beside the picture.
    fn subtitles(
        &self,
        choice: &SubtitleChoice,
        format: SubtitleFormat,
    ) -> String;
}

/// The answer to `situation.request`.
pub fn answer(
    session: Uuid,
    situation: &Situation<'_>,
    plan: &Plan,
    server: &dyn Converter,
    addresses: &dyn Addresses,
) -> Playback {
    let facts = situation.facts;
    let source = facts.main_video();
    let video = plan.stream.as_ref().and_then(|stream| {
        let source = source?;
        Some(match stream.video.get(stream.first)? {
            VideoForm::Copy => {
                let (width, height) = source.display_size();
                VideoOutput {
                    codec: source.codec.clone(),
                    width,
                    height,
                    original: true,
                    hdr: source.is_hdr(),
                    frame_rate: source.frame_rate,
                    bit_rate: source.bit_rate,
                }
            }
            VideoForm::Encode(target) => VideoOutput {
                codec: target.codec.name().into(),
                width: target.width,
                height: target.height,
                original: false,
                hdr: target.transfer != Transfer::Sdr,
                frame_rate: target.frame_rate,
                bit_rate: Some(target.bit_rate),
            },
        })
    });
    let original = plan.audio.map(|track| AudioForm {
        track,
        encode: None,
    });
    let original = original.filter(|_| plan.stream.is_none());
    let tracks = plan.stream.iter().flat_map(|stream| &stream.audio);
    let tracks = tracks.chain(&original).filter_map(|form| {
        let track = facts.audio.iter().find(|one| one.index == form.track);
        Some((form, track?))
    });
    let tracks = tracks.collect::<Vec<_>>();
    let named = unique(tracks.iter().map(|(_, track)| &track.label));
    let audio = tracks.into_iter().zip(named).map(|((form, track), name)| {
        AudioOutput {
            track: form.track,
            name: if original.is_none() {
                name
            } else {
                String::new()
            },
            codec: match form.encode {
                Some(target) => target.codec.name().into(),
                None => track.codec.clone(),
            },
            channels: form.encode.map_or(track.channels, |one| one.channels),
            original: form.encode.is_none(),
            about: about_sound(form, track),
        }
    });
    let audio = audio.collect::<Vec<_>>();
    let reduced = qualities(situation, server);
    Playback {
        session,
        player: plan.player.clone(),
        method: plan.method,
        stream: plan.stream.as_ref().map(|_| addresses.asset("main.m3u8")),
        note: note(plan, video.as_ref()),
        details: details(facts, plan, video.as_ref()),
        reasons: plan.reasons.clone(),
        source: Some(facts.clone()),
        video,
        audio,
        subtitles: subtitles(situation, plan, server, addresses),
        subtitle: plan.subtitle.as_ref().map(|shown| shown.choice.clone()),
        qualities: [vec![Quality::Original], reduced].concat(),
        original: source.map(VideoTrack::name),
        // Whoever knows the other files adds them.
        sources: Vec::new(),
        starts_at: None,
    }
}

fn subtitles(
    situation: &Situation<'_>,
    plan: &Plan,
    server: &dyn Converter,
    addresses: &dyn Addresses,
) -> Vec<SubtitleOutput> {
    let ways = subtitle_ways(situation, plan, server);
    let inside = ways.iter().filter(|(.., way)| *way == Way::Player);
    let named = unique(inside.map(|(_, label, _)| *label));
    let mut named = named.into_iter();
    let outputs = ways.iter().map(|(choice, label, way)| SubtitleOutput {
        choice: choice.clone(),
        label: (*label).clone(),
        delivery: match way {
            Way::Player => {
                let name = named.next();
                let name = name.filter(|_| plan.stream.is_some());
                SubtitleDelivery::Player { name }
            }
            Way::File(format) => SubtitleDelivery::File {
                address: addresses.subtitles(choice, *format),
                format: *format,
            },
            Way::Server => SubtitleDelivery::Server,
        },
    });
    outputs.collect()
}

/// What the viewer gets in place of the original, or why they get no less.
fn note(plan: &Plan, video: Option<&VideoOutput>) -> Option<String> {
    let mut faults = plan.reasons.iter().filter_map(fault);
    if plan.method != Method::VideoConverted
        && let Some(fault) = faults.next()
    {
        return Some(capital(fault));
    }
    Some(match plan.method {
        // Nothing tells a viewer that a picture with other colors is wrong.
        Method::Original => {
            let colors = |one: &&Reason| one.kind == ReasonKind::Hdr;
            let colors = plan.reasons.iter().find(colors)?;
            return doubt(colors, Listener::Viewer);
        }
        Method::Repackaged => "Original picture and sound".into(),
        Method::AudioConverted => "Sound converted".into(),
        Method::VideoConverted => {
            let video = video?;
            let size = names::size(names::lines((video.width, video.height)));
            let range = if video.hdr { " HDR" } else { "" };
            format!("Converted to {size}{range}")
        }
    })
}

/// What plays, what it was made from, and why. The sound is left out, which
/// can change while the film plays.
fn details(
    facts: &MediaFacts,
    plan: &Plan,
    video: Option<&VideoOutput>,
) -> Vec<Detail> {
    let source = facts.main_video();
    let original = source.map(|source| {
        let range = match &source.dolby_vision {
            Some(_) => Some("Dolby Vision"),
            None if source.hdr10_plus => Some("HDR10+"),
            None => hdr_label(source),
        };
        let rate = facts.bit_rate.map(names::rate);
        let container = container_label(&facts.container).to_owned();
        let size = source.display_size();
        picture(size, range, &source.codec, [rate, Some(container)])
    });
    let made = video.map(|made| {
        if made.original {
            return "As in the file".to_owned();
        }
        let range = match (made.hdr, source.is_some_and(VideoTrack::is_hdr)) {
            (true, _) => Some("HDR"),
            (false, true) => Some("SDR"),
            (false, false) => None,
        };
        let size = (made.width, made.height);
        picture(size, range, &made.codec, [made.bit_rate.map(names::rate)])
    });
    let subtitles = plan.subtitle.as_ref();
    let subtitles = subtitles.and_then(|shown| match shown.by {
        ShownBy::Player | ShownBy::File => None,
        ShownBy::Picture => Some("Drawn into the picture".to_owned()),
        ShownBy::Nobody => Some("Cannot be shown here".to_owned()),
    });
    let doubts = plan.reasons.iter();
    let doubts = doubts.filter(|_| plan.method == Method::Original);
    let doubts = doubts.filter_map(|one| doubt(one, Listener::Viewer));
    let doubts = doubts.collect::<Vec<_>>();
    let why = plan.reasons.iter().filter(|_| doubts.is_empty());
    let why = why.filter_map(|one| because(one, Listener::Viewer));
    let why = why.map(|why| capital(&why)).collect::<Vec<_>>();
    let player = match plan.player.as_str() {
        "avplayer" => "AVPlayer",
        "vlc" => "VLC",
        "media3" => "Media3",
        other => other,
    };
    let lines = [
        ("Original", original),
        ("Picture", made),
        ("Subtitles", subtitles),
        ("Why", (!why.is_empty()).then(|| why.join("\n"))),
        ("Note", (!doubts.is_empty()).then(|| doubts.join("\n"))),
        ("Player", Some(player.to_owned())),
    ];
    let lines = lines.into_iter().filter_map(|(label, value)| {
        Some(Detail {
            label: label.into(),
            value: value?,
        })
    });
    lines.collect()
}

/// A file in a few words, to choose between several: `4K HDR · HEVC · 62
/// Mb/s`. `lines` are those that [`names::lines`] counts.
pub fn glance(
    lines: Option<u32>,
    hdr: bool,
    codec: Option<&str>,
    bit_rate: Option<u64>,
) -> String {
    let size = lines.map(names::size);
    let size = match (size, hdr) {
        (Some(size), true) => Some(format!("{size} HDR")),
        (None, true) => Some("HDR".into()),
        (size, false) => size,
    };
    let codec = codec.map(|codec| codec_label(codec).to_owned());
    let parts = [size, codec, bit_rate.map(names::rate)];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// `4K Dolby Vision · HEVC · 62 Mb/s`.
fn picture(
    size: (u32, u32),
    range: Option<&str>,
    codec: &str,
    more: impl IntoIterator<Item = Option<String>>,
) -> String {
    let mut size = names::size(names::lines(size));
    if let Some(range) = range {
        size = format!("{size} {range}");
    }
    let parts = [size, codec_label(codec).to_owned()].into_iter();
    let parts = parts.chain(more.into_iter().flatten());
    parts.collect::<Vec<_>>().join(" · ")
}

/// `Dolby Digital Plus 5.1, from Dolby TrueHD 7.1`.
fn about_sound(form: &AudioForm, track: &AudioTrack) -> String {
    let profile = track.profile.as_deref();
    let source = sound_label(&track.codec, profile, track.channels);
    let source = if track.atmos {
        source + " Atmos"
    } else {
        source
    };
    match form.encode {
        Some(target) => {
            let codec = target.codec.name();
            let made = sound_label(codec, None, target.channels);
            format!("{made}, from {source}")
        }
        None => source,
    }
}

/// What plays, in words for whoever looks after the server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// `Original`, `1080p HDR`, `Sound converted`.
    pub plays: String,
    /// Whether the picture is converted.
    pub converted: bool,
    /// `TrueHD cannot be played there`.
    pub why: Option<String>,
    pub bit_rate: Option<u64>,
}

/// Says what plays by this plan. Without one it is the original. `picture` is
/// the one its player gets, by its place in the plan.
pub fn summary(
    plan: Option<&Plan>,
    facts: Option<&MediaFacts>,
    picture: usize,
) -> Summary {
    let rate = facts.and_then(|facts| facts.bit_rate);
    let why = plan.and_then(|plan| {
        let why = plan.reasons.iter().filter_map(|one| {
            let doubt = match plan.method {
                Method::Original => doubt(one, Listener::Owner),
                _ => None,
            };
            doubt.or_else(|| because(one, Listener::Owner))
        });
        let why = why.collect::<Vec<_>>().join(", ");
        (!why.is_empty()).then(|| capital(&why))
    });
    let Some((plan, stream)) =
        plan.and_then(|plan| Some((plan, plan.stream.as_ref()?)))
    else {
        return Summary {
            plays: "Original".into(),
            why,
            bit_rate: rate,
            ..Summary::default()
        };
    };
    let (plays, picture) = match stream.video.get(picture) {
        Some(VideoForm::Encode(target)) => {
            let size = (target.width, target.height);
            let size = names::size(names::lines(size));
            let hdr = target.transfer != Transfer::Sdr;
            let range = if hdr { " HDR" } else { "" };
            (Some(format!("{size}{range}")), Some(target.bit_rate))
        }
        _ => {
            let video = facts.and_then(MediaFacts::main_video);
            (None, video.and_then(|video| video.bit_rate).or(rate))
        }
    };
    let sound = stream.audio.first().and_then(|form| match form.encode {
        Some(target) => Some(target.bit_rate.into()),
        None => {
            let mut tracks = facts?.audio.iter();
            tracks.find(|one| one.index == form.track)?.bit_rate
        }
    });
    Summary {
        converted: plays.is_some(),
        plays: plays.unwrap_or_else(|| match plan.method {
            Method::AudioConverted => "Sound converted".into(),
            _ => "Repackaged".into(),
        }),
        why,
        bit_rate: picture.map(|rate| rate + sound.unwrap_or(0)),
    }
}

/// What keeps the server from making something of the film.
fn fault(reason: &Reason) -> Option<&'static str> {
    Some(match reason.kind {
        ReasonKind::ServerSpeed => "the server cannot convert it in time",
        ReasonKind::ServerBusy => "the server is busy with other films",
        ReasonKind::ServerOff => "the server does not convert films",
        _ => return None,
    })
}

/// Why nothing plays this file here, in words for the viewer.
pub fn refusal(reasons: &[Reason]) -> String {
    let limit = |one: &&Reason| one.kind == ReasonKind::DataLimit;
    let about_the_file = |one: &&Reason| fault(one).is_none() && !limit(one);
    let why = reasons.iter().filter(about_the_file);
    let why = why.filter_map(|one| because(one, Listener::Viewer));
    let why = why.collect::<Vec<_>>();
    let server = reasons.iter().find_map(fault);
    if let (Some(cost), []) = (reasons.iter().find(limit), &why[..]) {
        let rate = cost.detail.as_deref().unwrap_or("too much");
        let server = server.unwrap_or("the server cannot make it smaller");
        return format!(
            "This video takes {rate}. That is more than your data limit, and \
             {server}"
        );
    }
    if reasons.iter().any(|one| one.kind == ReasonKind::ServerBusy) {
        return "This device needs the server to convert this video, and the \
                server is busy with other films. Try again later."
            .into();
    }
    let mut text = String::from("This device cannot play this video");
    if !why.is_empty() {
        text += ": ";
        text += &why.join(", ");
    }
    if let Some(server) = server {
        text += ", and ";
        text += server;
    }
    text
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listener {
    Viewer,
    /// Whoever looks after the server, somewhere else.
    Owner,
}

fn because(reason: &Reason, to: Listener) -> Option<String> {
    let (here, device, now, limit) = match to {
        Listener::Viewer => {
            ("here", "this device", " right now", "your data limit")
        }
        Listener::Owner => {
            ("there", "the device", "", "the viewer's data limit")
        }
    };
    let detail = reason.detail.as_deref();
    let not_played = |what: &str| {
        Some(format!(
            "{} cannot be played {here}",
            detail.unwrap_or(what)
        ))
    };
    let text = match reason.kind {
        ReasonKind::Container => return not_played("this kind of file"),
        ReasonKind::VideoCodec => return not_played("this kind of video"),
        ReasonKind::VideoProfile
        | ReasonKind::BitDepth
        | ReasonKind::Chroma => return not_played("this form of video"),
        ReasonKind::VideoSize | ReasonKind::FrameRate | ReasonKind::BitRate => {
            return Some(format!(
                "{} is too much for {device}",
                detail.unwrap_or("the picture")
            ));
        }
        // A setting of the TV or a better cable may be all that it needs.
        ReasonKind::Hdr => {
            let kind = detail.unwrap_or("HDR of this kind");
            return Some(format!(
                "{device} or its screen takes no {kind}{now}"
            ));
        }
        ReasonKind::AudioCodec => return not_played("this kind of sound"),
        ReasonKind::AudioChannels => {
            return Some(format!(
                "{} sound is too much for {device}",
                detail.unwrap_or("surround")
            ));
        }
        ReasonKind::KeepsHdr => "this keeps the HDR picture",
        ReasonKind::Interlaced => "the original is interlaced",
        ReasonKind::Subtitles => "subtitles have to be drawn into the picture",
        ReasonKind::Connection => match detail {
            Some(rate) => {
                return Some(format!("the connection carries only {rate}"));
            }
            None => "the connection is too slow for the original",
        },
        ReasonKind::DataLimit => {
            return Some(format!(
                "the original takes {}, more than {limit}",
                detail.unwrap_or("too much")
            ));
        }
        ReasonKind::Quality if to == Listener::Owner => "chosen by the viewer",
        // The viewer knows.
        ReasonKind::Quality | ReasonKind::Unknown => return None,
        ReasonKind::Failed => "the original did not play",
        ReasonKind::ServerSpeed => {
            "the server is too slow for a larger picture"
        }
        ReasonKind::ServerBusy => "the server is busy with other films",
        ReasonKind::ServerOff => "the server does not convert films",
    };
    Some(text.to_owned())
}

/// What may be wrong with an original that plays although the player says that
/// it cannot.
fn doubt(reason: &Reason, to: Listener) -> Option<String> {
    let (here, device) = match to {
        Listener::Viewer => ("here", "this device"),
        Listener::Owner => ("there", "the device"),
    };
    let trouble = match reason.kind {
        ReasonKind::Hdr => format!("may have the wrong colors {here}"),
        ReasonKind::Container
        | ReasonKind::VideoCodec
        | ReasonKind::VideoProfile
        | ReasonKind::BitDepth
        | ReasonKind::Chroma
        | ReasonKind::AudioCodec => format!("may not play well {here}"),
        ReasonKind::VideoSize
        | ReasonKind::FrameRate
        | ReasonKind::BitRate
        | ReasonKind::AudioChannels => format!("may be too much for {device}"),
        _ => return None,
    };
    let what = reason.detail.as_deref().unwrap_or("This file");
    Some(format!("{what} {trouble}"))
}

/// The same as a line of its own.
fn capital(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(char::to_uppercase);
    first.into_iter().flatten().chain(letters).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{
        AudioCodec, AudioTarget, Shown, Stream, VideoCodec, VideoTarget,
    };
    use ferrex_model::playback::{
        defaults::PlaybackDefaults,
        facts::{MediaFacts, VideoTrack},
        plan::PlaybackRequest,
    };
    use serde_json::json;

    struct Server;

    impl Converter for Server {
        fn convert(
            &self,
            _source: &VideoTrack,
            wanted: &VideoTarget,
        ) -> Option<VideoTarget> {
            Some(wanted.clone())
        }
    }

    struct Here;

    impl Addresses for Here {
        fn asset(&self, name: &str) -> String {
            format!("?{name}")
        }

        fn subtitles(
            &self,
            choice: &SubtitleChoice,
            format: SubtitleFormat,
        ) -> String {
            format!("{choice:?} as {format:?}")
        }
    }

    /// An AV1 film with DTS and three subtitle tracks, two of them alike.
    fn film() -> MediaFacts {
        serde_json::from_value(json!({
            "container": "matroska", "duration": 60.0, "bit_rate": 30_000_000,
            "video": [{"index": 0, "codec": "av1", "width": 3840, "height": 2160,
                "bit_depth": 10, "chroma": "4:2:0", "pixel_format": "yuv420p10le",
                "transfer": "pq"}],
            "audio": [{"index": 1, "codec": "dts", "profile": "DTS-HD MA",
                "channels": 8, "sample_rate": 48000, "language": "eng"}],
            "subtitles": [
                {"index": 2, "codec": "subrip", "form": "text", "language": "eng"},
                {"index": 3, "codec": "hdmv_pgs_subtitle", "form": "image"},
                {"index": 4, "codec": "ass", "form": "text", "language": "eng"},
            ],
        }))
        .unwrap()
    }

    fn television(stream: bool) -> PlaybackRequest {
        serde_json::from_value(json!({"device": {
            "screen": {"width": 3840, "height": 2160},
            "audio_channels": 6,
            "players": [{
                "name": "tv",
                "containers": ["matroska"],
                "video": [{"codec": "hevc", "max_width": 3840, "max_height": 2160,
                    "bit_depth": 10}],
                "audio": [{"codec": "eac3", "max_channels": 6},
                    {"codec": "aac", "max_channels": 2}],
                "subtitles": ["ass"],
                "subtitle_files": ["srt"],
                "stream": {"video": ["hevc"], "audio": ["eac3", "aac"],
                    "subtitles": stream},
            }],
        }}))
        .unwrap()
    }

    #[test]
    fn a_file_fits_into_a_few_words() {
        let all = glance(Some(2160), true, Some("hevc"), Some(62_000_000));
        assert_eq!(all, "4K HDR · HEVC · 62 Mb/s");
        assert_eq!(glance(Some(1080), false, None, None), "1080p");
        assert_eq!(glance(None, false, None, None), "");
    }

    #[test]
    fn subtitles_say_where_they_are() {
        let facts = film();
        let told = |stream: bool, original: bool| {
            let request = television(stream);
            let situation = Situation {
                facts: &facts,
                keyframes: None,
                files: &[],
                defaults: &PlaybackDefaults::default(),
                request: &request,
            };
            let mut plan = crate::plan::plan(&situation, &Server).unwrap();
            if original {
                plan.stream = None;
            }
            let told = answer(Uuid::nil(), &situation, &plan, &Server, &Here);
            assert_eq!(told.subtitle, None);
            let told = told.subtitles.into_iter();
            told.map(|one| (one.choice, one.delivery))
                .collect::<Vec<_>>()
        };
        let inside = |index: u32, name: Option<&str>| {
            let name = name.map(str::to_owned);
            (
                SubtitleChoice::Track(index),
                SubtitleDelivery::Player { name },
            )
        };
        let file = |index: u32| {
            let format = SubtitleFormat::Srt;
            let address = format!("Track({index}) as Srt");
            (
                SubtitleChoice::Track(index),
                SubtitleDelivery::File { address, format },
            )
        };
        // Nothing here can draw the pictures of track 3.
        assert_eq!(
            told(true, false),
            [inside(2, Some("en")), inside(4, Some("en 2"))]
        );
        assert_eq!(told(false, false), [file(2), file(4)]);
        assert_eq!(told(true, true), [file(2), inside(4, None)]);
    }

    #[test]
    fn the_viewer_is_told_what_changed_and_why() {
        let facts = film();
        let request = television(true);
        let situation = Situation {
            facts: &facts,
            keyframes: None,
            files: &[],
            defaults: &PlaybackDefaults::default(),
            request: &request,
        };
        let reason = |kind, detail: &str| Reason {
            kind,
            detail: Some(detail.into()),
        };
        let mut plan = Plan {
            player: "tv".into(),
            method: Method::AudioConverted,
            reasons: vec![
                reason(ReasonKind::Container, "MKV"),
                reason(ReasonKind::AudioCodec, "DTS-HD MA"),
            ],
            stream: Some(Stream {
                video: vec![VideoForm::Copy],
                first: 0,
                audio: vec![AudioForm {
                    track: 1,
                    encode: Some(AudioTarget {
                        codec: AudioCodec::Eac3,
                        channels: 6,
                        bit_rate: 768_000,
                    }),
                }],
                subtitles: Vec::new(),
                subtitle: None,
                one_variant: false,
            }),
            audio: Some(1),
            subtitle: None,
        };
        let tell =
            |plan: &Plan| answer(Uuid::nil(), &situation, plan, &Server, &Here);
        let told = tell(&plan);
        assert_eq!(told.note.unwrap(), "Sound converted");
        let lines = |told: Vec<Detail>| {
            let lines = told.into_iter().map(|one| (one.label, one.value));
            lines.collect::<Vec<_>>()
        };
        let line =
            |label: &str, value: &str| (label.to_owned(), value.to_owned());
        let original = line("Original", "4K HDR10 · AV1 · 30 Mb/s · MKV");
        assert_eq!(
            lines(told.details),
            [
                original.clone(),
                line("Picture", "As in the file"),
                line(
                    "Why",
                    "MKV cannot be played here\nDTS-HD MA cannot be played here"
                ),
                line("Player", "tv"),
            ]
        );
        assert_eq!(told.original.as_deref(), Some("4K HDR"));
        assert_eq!(
            told.audio[0].about,
            "Dolby Digital Plus 5.1, from DTS-HD MA 7.1"
        );
        assert_eq!(told.stream.unwrap(), "?main.m3u8");
        assert!(told.video.unwrap().original);
        assert_eq!(told.audio[0].name, "en");
        assert_eq!(told.qualities[0], Quality::Original);
        assert_eq!(told.qualities[1..], Quality::REDUCED);
        let short = |plan: Option<&Plan>| {
            let told = summary(plan, Some(&facts), 0);
            (told.plays, told.why, told.bit_rate)
        };
        assert_eq!(
            short(Some(&plan)),
            (
                "Sound converted".into(),
                Some(
                    "MKV cannot be played there, \
                     DTS-HD MA cannot be played there"
                        .into()
                ),
                Some(30_768_000)
            )
        );
        assert_eq!(short(None), ("Original".into(), None, Some(30_000_000)));

        // The viewer wants the original all the same.
        let quality = Reason {
            kind: ReasonKind::Quality,
            detail: None,
        };
        let insists = Plan {
            method: Method::Original,
            reasons: vec![
                quality,
                reason(ReasonKind::Hdr, "Dolby Vision"),
                reason(ReasonKind::AudioCodec, "DTS-HD MA"),
            ],
            stream: None,
            ..plan.clone()
        };
        let told = tell(&insists);
        let colors = "Dolby Vision may have the wrong colors here";
        assert_eq!(told.note.unwrap(), colors);
        let doubts = format!("{colors}\nDTS-HD MA may not play well here");
        assert_eq!(
            lines(told.details),
            [
                original.clone(),
                line("Note", &doubts),
                line("Player", "tv")
            ]
        );
        assert_eq!(
            short(Some(&insists)).1.unwrap(),
            "Chosen by the viewer, Dolby Vision may have the wrong colors \
             there, DTS-HD MA may not play well there"
        );

        plan.method = Method::VideoConverted;
        plan.reasons[1] = reason(ReasonKind::VideoCodec, "AV1");
        plan.stream.as_mut().unwrap().video =
            vec![VideoForm::Encode(VideoTarget {
                codec: VideoCodec::Hevc,
                width: 1920,
                height: 1080,
                transfer: Transfer::Pq,
                bit_depth: 10,
                frame_rate: None,
                bit_rate: 9_000_000,
                steady: false,
                burn: None,
            })];
        plan.subtitle = Some(Shown {
            choice: SubtitleChoice::Track(3),
            by: ShownBy::Picture,
        });
        let told = tell(&plan);
        let (plays, _, rate) = short(Some(&plan));
        assert_eq!((plays.as_str(), rate), ("1080p HDR", Some(9_768_000)));
        assert_eq!(told.note.unwrap(), "Converted to 1080p HDR");
        let limits = "MKV cannot be played here\nAV1 cannot be played here";
        assert_eq!(
            lines(told.details),
            [
                original,
                line("Picture", "1080p HDR · HEVC · 9 Mb/s"),
                line("Subtitles", "Drawn into the picture"),
                line("Why", limits),
                line("Player", "tv"),
            ]
        );
        let said =
            "This device cannot play this video: AV1 cannot be played here";
        assert_eq!(refusal(&plan.reasons[1..]), said);
        let slow = format!("{said}, and the server cannot convert it in time");
        plan.reasons.push(reason(ReasonKind::ServerSpeed, ""));
        assert_eq!(refusal(&plan.reasons[1..]), slow);
        plan.reasons.push(reason(ReasonKind::DataLimit, "30 Mb/s"));
        assert_eq!(refusal(&plan.reasons[1..]), slow);
        assert_eq!(
            refusal(&plan.reasons[3..]),
            "This video takes 30 Mb/s. That is more than your data limit, \
             and the server cannot make it smaller"
        );
        plan.reasons.push(reason(ReasonKind::ServerBusy, ""));
        assert_eq!(
            refusal(&plan.reasons[3..]),
            "This video takes 30 Mb/s. That is more than your data limit, \
             and the server is busy with other films"
        );
        assert_eq!(
            refusal(&plan.reasons[1..]),
            "This device needs the server to convert this video, and the \
             server is busy with other films. Try again later."
        );
    }
}
