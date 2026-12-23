//! What an app is told about a plan.

use crate::{
    engine::names,
    plan::{
        AudioForm, Converter, Plan, Situation, VideoForm, Way, qualities,
        subtitle_ways,
    },
};
use ferrex_model::playback::{
    device::SubtitleFormat,
    facts::Transfer,
    plan::{
        AudioOutput, Method, Playback, Quality, Reason, ReasonKind,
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
    let named = names(tracks.iter().map(|(_, track)| &track.label));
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
        }
    });
    let audio = audio.collect::<Vec<_>>();
    let reduced = qualities(situation, server);
    Playback {
        session,
        player: plan.player.clone(),
        method: plan.method,
        stream: plan.stream.as_ref().map(|_| addresses.asset("main.m3u8")),
        note: note(plan, video.as_ref(), audio.first()),
        reasons: plan.reasons.clone(),
        source: Some(facts.clone()),
        video,
        audio,
        subtitles: subtitles(situation, plan, server, addresses),
        subtitle: plan.subtitle.as_ref().map(|shown| shown.choice.clone()),
        qualities: [vec![Quality::Original], reduced].concat(),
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
    let named = names(inside.map(|(_, label, _)| *label));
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

/// One line for the viewer: what they get, and why it is not the original.
fn note(
    plan: &Plan,
    video: Option<&VideoOutput>,
    sound: Option<&AudioOutput>,
) -> Option<String> {
    let what = match plan.method {
        Method::Original => return None,
        Method::Repackaged => "Original picture and sound".to_owned(),
        Method::AudioConverted => {
            let sound = sound.map(sound_label).unwrap_or_default();
            format!("Original picture, {sound} sound")
        }
        Method::VideoConverted => {
            let video = video?;
            let lines = video.height.min(video.width);
            let range = if video.hdr { " HDR" } else { "" };
            format!("Converted to {lines}p{range}")
        }
    };
    // What is wrong with the sound or the file explains no new picture.
    let explains = |reason: &&Reason| {
        let sound = matches!(
            reason.kind,
            ReasonKind::AudioCodec | ReasonKind::AudioChannels
        );
        match plan.method {
            Method::Original | Method::Repackaged => true,
            Method::AudioConverted => sound,
            Method::VideoConverted => {
                !sound && reason.kind != ReasonKind::Container
            }
        }
    };
    let why = plan.reasons.iter().find(explains);
    Some(match why.or(plan.reasons.first()).and_then(because) {
        Some(why) => format!("{what} · {why}"),
        None => what,
    })
}

fn sound_label(sound: &AudioOutput) -> String {
    let codec = match sound.codec.as_str() {
        "eac3" => "Dolby Digital Plus",
        "ac3" => "Dolby Digital",
        "aac" => "AAC",
        other => other,
    };
    let channels = match sound.channels {
        1 => "mono",
        2 => "stereo",
        6 => "5.1",
        8 => "7.1",
        _ => return codec.to_owned(),
    };
    format!("{codec} {channels}")
}

/// Why nothing plays this file here, in words for the viewer.
pub fn refusal(reasons: &[Reason]) -> String {
    let mut text = String::from("This device cannot play this video");
    let slow = |one: &&Reason| one.kind == ReasonKind::ServerSpeed;
    let why = reasons.iter().filter(|one| !slow(one));
    let why = why.filter_map(because).collect::<Vec<_>>();
    if !why.is_empty() {
        text += ": ";
        text += &why.join(", ");
    }
    if reasons.iter().any(|one| slow(&one)) {
        text += ", and the server cannot convert it in time";
    }
    text
}

fn because(reason: &Reason) -> Option<String> {
    let detail = reason.detail.as_deref();
    let not_played = |what: &str| {
        Some(format!("{} cannot be played here", detail.unwrap_or(what)))
    };
    let text = match reason.kind {
        ReasonKind::Container => return not_played("this kind of file"),
        ReasonKind::VideoCodec => return not_played("this kind of video"),
        ReasonKind::VideoProfile
        | ReasonKind::BitDepth
        | ReasonKind::Chroma => return not_played("this form of video"),
        ReasonKind::VideoSize | ReasonKind::FrameRate | ReasonKind::BitRate => {
            return Some(format!(
                "{} is too much for this device",
                detail.unwrap_or("the picture")
            ));
        }
        ReasonKind::Hdr => return not_played("this kind of HDR"),
        ReasonKind::AudioCodec => return not_played("this kind of sound"),
        ReasonKind::AudioChannels => {
            return Some(format!(
                "{} sound is too much for this device",
                detail.unwrap_or("surround")
            ));
        }
        ReasonKind::KeepsHdr => "keeps the HDR picture",
        ReasonKind::Interlaced => "without interlacing lines",
        ReasonKind::Subtitles => "with subtitles in the picture",
        ReasonKind::Connection => "slow connection",
        // The viewer knows.
        ReasonKind::Quality | ReasonKind::Unknown => return None,
        ReasonKind::Failed => "the original did not play",
        ReasonKind::ServerSpeed => "the server cannot convert more in time",
    };
    Some(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{
        AudioCodec, AudioTarget, Stream, VideoCodec, VideoTarget,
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
        assert_eq!(
            told.note.unwrap(),
            "Original picture, Dolby Digital Plus 5.1 sound · DTS-HD MA cannot be played here"
        );
        assert_eq!(told.stream.unwrap(), "?main.m3u8");
        assert!(told.video.unwrap().original);
        assert_eq!(told.audio[0].name, "en");
        assert_eq!(told.qualities[0], Quality::Original);
        assert_eq!(told.qualities[1..], Quality::REDUCED);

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
                burn: None,
            })];
        assert_eq!(
            tell(&plan).note.unwrap(),
            "Converted to 1080p HDR · AV1 cannot be played here"
        );
        let said =
            "This device cannot play this video: AV1 cannot be played here";
        assert_eq!(refusal(&plan.reasons[1..]), said);
        plan.reasons.push(reason(ReasonKind::ServerSpeed, ""));
        assert_eq!(
            refusal(&plan.reasons[1..]),
            format!("{said}, and the server cannot convert it in time")
        );
    }
}
