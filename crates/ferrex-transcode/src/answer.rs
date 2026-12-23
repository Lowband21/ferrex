//! What an app is told about a plan.

use crate::plan::{Plan, Situation, VideoForm};
use ferrex_model::playback::{
    facts::Transfer,
    plan::{
        AudioOutput, Method, Playback, Quality, Reason, ReasonKind, VideoOutput,
    },
};
use uuid::Uuid;

/// The answer to `situation.request`. `reduced` are the qualities to offer
/// beside the original, and `address` turns the name of an asset into where
/// the app finds it.
pub fn answer(
    session: Uuid,
    situation: &Situation<'_>,
    plan: &Plan,
    reduced: Vec<Quality>,
    address: &dyn Fn(&str) -> String,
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
    let tracks = plan.stream.iter().flat_map(|stream| &stream.audio);
    let audio = tracks.filter_map(|form| {
        let track = facts.audio.iter().find(|one| one.index == form.track)?;
        Some(AudioOutput {
            track: form.track,
            codec: match form.encode {
                Some(target) => target.codec.name().into(),
                None => track.codec.clone(),
            },
            channels: form.encode.map_or(track.channels, |one| one.channels),
            original: form.encode.is_none(),
        })
    });
    let audio = audio.collect::<Vec<_>>();
    Playback {
        session,
        player: plan.player.clone(),
        method: plan.method,
        stream: plan.stream.as_ref().map(|_| address("main.m3u8")),
        note: note(plan, video.as_ref(), audio.first()),
        reasons: plan.reasons.clone(),
        source: Some(facts.clone()),
        video,
        audio,
        subtitles: Vec::new(),
        subtitle: plan.subtitle.as_ref().map(|shown| shown.choice.clone()),
        qualities: [vec![Quality::Original], reduced].concat(),
    }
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
    let why = reasons.iter().filter_map(because).collect::<Vec<_>>();
    if !why.is_empty() {
        text += ": ";
        text += &why.join(", ");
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
        AudioCodec, AudioForm, AudioTarget, Stream, VideoCodec, VideoTarget,
    };
    use ferrex_model::playback::{
        device::{Device, Screen},
        facts::MediaFacts,
        plan::PlaybackRequest,
    };

    #[test]
    fn the_viewer_is_told_what_changed_and_why() {
        let facts: MediaFacts = serde_json::from_str(
            r#"{"container":"matroska","duration":60.0,"bit_rate":30000000,
            "video":[{"index":0,"codec":"av1","width":3840,"height":2160,"bit_depth":10,
            "chroma":"4:2:0","pixel_format":"yuv420p10le","transfer":"pq"}],
            "audio":[{"index":1,"codec":"dts","profile":"DTS-HD MA","channels":8,"sample_rate":48000}]}"#,
        )
        .unwrap();
        let request = PlaybackRequest {
            device: Device {
                players: Vec::new(),
                screen: Screen {
                    width: 3840,
                    height: 2160,
                },
                audio_channels: 6,
            },
            audio: None,
            subtitle: None,
            position: None,
            quality: Quality::Auto,
            connection: None,
            failed: Vec::new(),
            replaces: None,
        };
        let situation = Situation {
            facts: &facts,
            keyframes: None,
            files: &[],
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
            }),
            subtitle: None,
        };
        let tell = |plan: &Plan| {
            let reduced = vec![Quality::P720];
            answer(Uuid::nil(), &situation, plan, reduced, &|name| name.into())
        };
        let told = tell(&plan);
        assert_eq!(
            told.note.unwrap(),
            "Original picture, Dolby Digital Plus 5.1 sound · DTS-HD MA cannot be played here"
        );
        assert_eq!(told.stream.unwrap(), "main.m3u8");
        assert!(told.video.unwrap().original);
        assert_eq!(told.qualities, [Quality::Original, Quality::P720]);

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
        assert_eq!(
            refusal(&plan.reasons[1..]),
            "This device cannot play this video: AV1 cannot be played here"
        );
    }
}
