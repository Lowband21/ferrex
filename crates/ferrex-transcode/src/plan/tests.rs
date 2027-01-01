use super::*;
use crate::keyframes::KeyPoint;
use ferrex_model::playback::{
    defaults::{Kept, SubtitleMode},
    device::Screen,
    facts::Label,
    plan::{Attempt, Part},
};
use serde_json::{Value, json};

mod webos;

enum Server {
    /// Makes whatever is wanted.
    Fast,
    /// Cannot draw subtitles into a picture.
    Plain,
    /// Keeps up with this many lines.
    Slow(u32),
    /// The same while others watch, and with anything when nobody does.
    Busy(u32),
    /// Keeps up with a different number of lines in HDR, HEVC and H.264.
    Uneven([u32; 3]),
    /// Only repackages.
    Idle,
    /// Does not even do that.
    Off,
    /// May make nothing larger than HD.
    Limited,
}

impl Converter for Server {
    fn works(&self) -> bool {
        !matches!(self, Self::Off)
    }

    fn largest(&self) -> (u32, u32) {
        match self {
            Self::Limited => (1920, 1080),
            _ => (u32::MAX, u32::MAX),
        }
    }

    fn draws(&self) -> bool {
        matches!(self, Self::Fast | Self::Slow(_))
    }

    fn convert(
        &self,
        _source: &VideoTrack,
        wanted: &VideoTarget,
    ) -> Option<VideoTarget> {
        let within = |lines: &u32| {
            let most = (lines * 16 / 9, *lines);
            Some(wanted.shrunk(inside(wanted.size(), most)))
        };
        match self {
            Self::Fast | Self::Limited => Some(wanted.clone()),
            Self::Plain => wanted.burn.is_none().then(|| wanted.clone()),
            Self::Idle | Self::Off | Self::Busy(0) => None,
            Self::Slow(lines) | Self::Busy(lines) => within(lines),
            Self::Uneven([hdr, hevc, h264]) => match wanted.codec {
                _ if wanted.transfer != Transfer::Sdr => within(hdr),
                VideoCodec::Hevc => within(hevc),
                VideoCodec::H264 => within(h264),
            },
        }
    }

    fn convert_alone(
        &self,
        source: &VideoTrack,
        wanted: &VideoTarget,
    ) -> Option<VideoTarget> {
        match self {
            Self::Busy(_) => Some(wanted.clone()),
            _ => self.convert(source, wanted),
        }
    }
}

fn device(value: Value) -> Device {
    serde_json::from_value(value).unwrap()
}

/// Apple's player beside VLC.
fn iphone() -> Device {
    let any = |codec: &str, width: u32, height: u32| {
        json!({"codec": codec, "max_width": width, "max_height": height,
            "bit_depth": 10, "chroma": ["4:2:0", "4:2:2", "4:4:4"]})
    };
    device(json!({
        "screen": {"width": 2532, "height": 1170},
        "audio_channels": 6,
        "players": [{
            "name": "apple",
            "containers": ["mp4"],
            "video": [
                {"codec": "h264", "profiles": ["High"], "max_width": 4096, "max_height": 2304,
                    "max_frame_rate": 60.0},
                {"codec": "hevc", "tags": ["hvc1", "dvh1"], "max_width": 4096, "max_height": 2304,
                    "max_frame_rate": 60.0, "bit_depth": 10, "dolby_vision": [5, 8]},
            ],
            "audio": [
                {"codec": "aac", "max_channels": 8}, {"codec": "ac3", "max_channels": 6},
                {"codec": "eac3", "max_channels": 8}, {"codec": "mp3", "max_channels": 2},
            ],
            "subtitles": ["mov_text"],
            "hdr": ["hdr10", "hlg", "dolby_vision"],
            "stream": {"video": ["h264", "hevc"], "audio": ["aac", "ac3", "eac3"],
                "audio_tracks": true, "subtitles": true, "adaptive": true},
        }, {
            "name": "vlc",
            "containers": ["matroska", "mp4", "avi", "mpegts", "m2ts", "asf"],
            "video": [
                any("h264", 4096, 2304), any("hevc", 4096, 2304), any("av1", 1920, 1080),
                any("mpeg4", 1920, 1080), any("vc1", 1920, 1080), any("mpeg2video", 1920, 1080),
            ],
            "audio": [
                {"codec": "aac", "max_channels": 8}, {"codec": "ac3", "max_channels": 6},
                {"codec": "eac3", "max_channels": 8}, {"codec": "mp3", "max_channels": 2},
                {"codec": "dts", "max_channels": 8}, {"codec": "truehd", "max_channels": 8},
            ],
            "subtitles": ["subrip", "ass", "hdmv_pgs_subtitle", "dvd_subtitle", "mov_text"],
            "subtitle_files": ["ass", "srt"],
            "tone_maps": ["hdr10", "hlg"],
            "deinterlaces": true,
        }],
    }))
}

/// An older television: 1080p H.264 and stereo.
fn basic() -> Device {
    device(json!({
        "screen": {"width": 1920, "height": 1080},
        "audio_channels": 2,
        "players": [{
            "name": "media3",
            "containers": ["matroska", "mp4"],
            "video": [{"codec": "h264", "profiles": ["High"], "max_width": 1920, "max_height": 1080,
                "max_frame_rate": 30.0, "max_bit_rate": 40_000_000}],
            "audio": [{"codec": "aac", "max_channels": 2}, {"codec": "mp3", "max_channels": 2}],
            "subtitles": ["subrip"],
            "subtitle_files": ["srt"],
            "stream": {"video": ["h264"], "audio": ["aac"], "audio_tracks": true, "adaptive": true},
        }],
    }))
}

/// Everything decodes; nothing is sent as HDR.
fn desktop() -> Device {
    device(json!({
        "screen": {"width": 2560, "height": 1440},
        "audio_channels": 2,
        "players": [{
            "name": "mpv",
            "containers": ["*"],
            "video": [{"codec": "*", "max_width": 8192, "max_height": 4320, "bit_depth": 12,
                "chroma": ["4:2:0", "4:2:2", "4:4:4", "other"], "dolby_vision": [5, 7, 8]}],
            "audio": [{"codec": "*", "max_channels": 8}],
            "subtitles": ["*"],
            "subtitle_files": ["ass", "srt"],
            "tone_maps": ["hdr10", "hdr10_plus", "hlg", "dolby_vision"],
            "deinterlaces": true,
            "stream": {"video": ["h264", "hevc"], "audio": ["aac", "ac3", "eac3"]},
        }],
    }))
}

/// A 1080p H.264 film with stereo AAC in MKV, changed by `edit`.
fn film(edit: impl FnOnce(&mut MediaFacts)) -> MediaFacts {
    let mut facts = serde_json::from_value(json!({
        "container": "matroska", "duration": 6000.0, "bit_rate": 8_000_000,
        "video": [{"index": 0, "codec": "h264", "profile": "High", "width": 1920, "height": 1080,
            "bit_depth": 8, "chroma": "4:2:0", "pixel_format": "yuv420p",
            "frame_rate": [24000, 1001], "transfer": "sdr"}],
        "audio": [{"index": 1, "codec": "aac", "channels": 2, "sample_rate": 48000,
            "bit_rate": 192_000, "language": "eng"}],
    }))
    .unwrap();
    edit(&mut facts);
    facts
}

fn uhd(facts: &mut MediaFacts) {
    let video = &mut facts.video[0];
    video.codec = "hevc".into();
    video.profile = Some("Main 10".into());
    (video.width, video.height) = (3840, 2160);
    video.bit_depth = 10;
    video.transfer = Transfer::Pq;
    facts.bit_rate = Some(60_000_000);
}

fn dts(facts: &mut MediaFacts) {
    let audio = &mut facts.audio[0];
    audio.codec = "dts".into();
    audio.profile = Some("DTS-HD MA".into());
    audio.channels = 8;
    audio.bit_rate = Some(4_000_000);
}

fn subtitle(facts: &mut MediaFacts, codec: &str, form: SubtitleForm) {
    facts
        .subtitles
        .push(ferrex_model::playback::facts::SubtitleTrack {
            index: 2,
            codec: codec.into(),
            form,
            indexed: true,
            label: Label {
                language: Some("ger".into()),
                default: true,
                ..Label::default()
            },
        });
}

fn asks(device: Device) -> PlaybackRequest {
    PlaybackRequest {
        device,
        audio: None,
        subtitle: None,
        kept: Kept::default(),
        position: None,
        quality: Quality::Auto,
        connection: None,
        limit: None,
        failed: vec![],
        replaces: None,
        still_playing: false,
        pick: None,
        together: false,
    }
}

/// Someone who needs subtitles for the English of [`film`].
fn german() -> PlaybackDefaults {
    speaks("de")
}

fn speaks(language: &str) -> PlaybackDefaults {
    PlaybackDefaults {
        language: Some(language.into()),
        ..PlaybackDefaults::default()
    }
}

fn keyframes() -> KeyframeIndex {
    let points = (0..1500)
        .map(|n| KeyPoint {
            time_ms: n * 4000,
            offset_kib: n * 1000,
        })
        .collect();
    KeyframeIndex::new(points).unwrap()
}

fn answer(facts: &MediaFacts, request: &PlaybackRequest) -> Plan {
    answer_from(&Server::Fast, facts, request).unwrap()
}

fn answer_from(
    server: &Server,
    facts: &MediaFacts,
    request: &PlaybackRequest,
) -> Result<Plan, Unplayable> {
    decide(plan, server, facts, request)
}

type Decision = fn(&Situation<'_>, &dyn Converter) -> Result<Plan, Unplayable>;

fn decide(
    decision: Decision,
    server: &Server,
    facts: &MediaFacts,
    request: &PlaybackRequest,
) -> Result<Plan, Unplayable> {
    let keyframes = keyframes();
    let situation = Situation {
        facts,
        keyframes: Some(&keyframes),
        files: &[],
        defaults: &german(),
        request,
    };
    decision(&situation, server)
}

fn kinds(plan: &Plan) -> Vec<ReasonKind> {
    plan.reasons.iter().map(|reason| reason.kind).collect()
}

fn encoded(plan: &Plan) -> &VideoTarget {
    let stream = plan.stream.as_ref().unwrap();
    match &stream.video[stream.first] {
        VideoForm::Encode(target) => target,
        VideoForm::Copy => panic!("copied"),
    }
}

#[test]
fn whatever_a_device_plays_without_loss_stays_original() {
    let plain = film(|_| {});
    let mp4 = film(|facts| facts.container = "mp4".into());
    let blocks = film(|facts| facts.video[0].height = 1088);
    let hdr = film(|facts| {
        uhd(facts);
        dts(facts);
    });
    let old = film(|facts| {
        facts.container = "avi".into();
        facts.video[0].codec = "mpeg4".into();
    });
    let odd = film(|facts| {
        facts.container = "rm".into();
        facts.video[0].codec = "rv40".into();
        facts.audio[0].codec = "cook".into();
        subtitle(facts, "xsub", SubtitleForm::Image);
    });
    let cases = [
        (&plain, iphone(), "vlc"),
        (&mp4, iphone(), "apple"),
        (&old, iphone(), "vlc"),
        (&plain, basic(), "media3"),
        (&blocks, basic(), "media3"),
        (&plain, desktop(), "mpv"),
        (&hdr, desktop(), "mpv"),
        (&old, desktop(), "mpv"),
        (&odd, desktop(), "mpv"),
    ];
    for (facts, device, player) in cases {
        let plan = answer(facts, &asks(device));
        assert_eq!(
            (plan.method, plan.player.as_str()),
            (Method::Original, player)
        );
        assert_eq!(
            (plan.reasons, plan.stream),
            (vec![], None),
            "{}",
            facts.container
        );
    }
}

#[test]
fn hdr_moves_to_the_player_that_can_show_it() {
    let facts = film(|facts| {
        uhd(facts);
        dts(facts);
    });
    let plan = answer(&facts, &asks(iphone()));
    assert_eq!(
        (plan.player.as_str(), plan.method),
        ("apple", Method::AudioConverted)
    );
    assert_eq!(
        kinds(&plan),
        [
            ReasonKind::KeepsHdr,
            ReasonKind::Container,
            ReasonKind::AudioCodec
        ]
    );
    assert_eq!(plan.reasons[2].detail.as_deref(), Some("DTS-HD MA 7.1"));
    let stream = plan.stream.unwrap();
    assert_eq!(stream.video, [VideoForm::Copy]);
    assert_eq!(
        stream.audio[0].encode,
        Some(AudioTarget {
            codec: AudioCodec::Eac3,
            channels: 6,
            bit_rate: 768_000
        })
    );
}

/// Apple's player plays the sound of these and shows nothing.
#[test]
fn an_mp4_with_a_name_that_the_player_does_not_know_goes_another_way() {
    let plan = |tag: &str, hdr: bool| {
        let facts = film(|facts| {
            uhd(facts);
            facts.container = "mp4".into();
            facts.video[0].tag = Some(tag.into());
            if !hdr {
                facts.video[0].transfer = Transfer::Sdr;
            }
        });
        let plan = answer(&facts, &asks(iphone()));
        (plan.player.clone(), plan.method, kinds(&plan))
    };
    let kept = |player: &str| (player.into(), Method::Original, Vec::new());
    assert_eq!(plan("hvc1", true), kept("apple"));
    assert_eq!(plan("hev1", false), kept("vlc"));
    let (player, method, reasons) = plan("hev1", true);
    assert_eq!((player.as_str(), method), ("apple", Method::Repackaged));
    assert_eq!(reasons, [ReasonKind::KeepsHdr, ReasonKind::Container]);
}

#[test]
fn dolby_vision_is_kept_or_replaced_by_what_the_screen_shows() {
    let dolby = |profile, compatibility| {
        film(|facts| {
            uhd(facts);
            facts.video[0].dolby_vision =
                Some(ferrex_model::playback::facts::DolbyVision {
                    profile,
                    level: 6,
                    compatibility,
                    enhancement_layer: profile == 7,
                });
        })
    };
    for (profile, compatibility) in [(5, 0), (8, 1), (7, 6)] {
        let plan = answer(&dolby(profile, compatibility), &asks(iphone()));
        assert_eq!(
            (plan.player.as_str(), plan.method),
            ("apple", Method::Repackaged)
        );
    }

    // An HDR television without Dolby Vision plays the HDR10 underneath, but
    // profile 5 has none.
    let mut television = basic();
    let player = &mut television.players[0];
    player.hdr = vec![ferrex_model::playback::device::Hdr::Hdr10];
    player.video.push(
        serde_json::from_value(
            json!({"codec": "hevc", "max_width": 3840, "max_height": 2160,
            "bit_depth": 10}),
        )
        .unwrap(),
    );
    player.stream.as_mut().unwrap().video.push("hevc".into());
    let request = asks(television);
    assert_eq!(answer(&dolby(8, 1), &request).method, Method::Original);
    let plan = answer(&dolby(5, 0), &request);
    assert_eq!(plan.method, Method::VideoConverted);
    assert_eq!(kinds(&plan), [ReasonKind::Hdr]);
    let target = encoded(&plan);
    assert_eq!(
        (target.codec, target.transfer, target.bit_depth),
        (VideoCodec::Hevc, Transfer::Pq, 10)
    );

    // Some devices list Dolby Vision as a decoder of its own.
    let mut separate = iphone();
    let video = &mut separate.players[0].video;
    let mut plain = video[1].clone();
    plain.dolby_vision.clear();
    video.insert(1, plain);
    let plan = answer(&dolby(5, 0), &asks(separate));
    assert_eq!(plan.method, Method::Repackaged);
}

#[test]
fn dolby_vision_in_two_layers_becomes_one_in_a_stream() {
    use super::fit::{Range, shown};
    let mut facts = film(uhd);
    let track = &mut facts.video[0];
    let mut player = iphone().players.remove(0);
    let mut dolby = |profile, compatibility| {
        track.dolby_vision = Some(ferrex_model::playback::facts::DolbyVision {
            profile,
            level: 6,
            compatibility,
            enhancement_layer: profile == 7,
        });
        track.clone()
    };
    let disc = dolby(7, 6);
    assert_eq!(shown(&player, &disc, true).unwrap(), Range::Dynamic);
    // The file itself still has both, which this player does not take.
    let itself = VideoTrack {
        tag: Some("hvc1".into()),
        ..disc.clone()
    };
    assert_eq!(shown(&player, &itself, false).unwrap(), Range::High);

    // Profile 10 is Dolby Vision over AV1.
    let mut video = player.video[1].clone();
    video.codec = "av1".into();
    video.tags.clear();
    video.dolby_vision = vec![10];
    player.video.push(video);
    for (compatibility, without) in [(0, None), (1, Some(Range::High))] {
        let mut track = dolby(10, compatibility);
        track.codec = "av1".into();
        track.profile = None;
        assert_eq!(shown(&player, &track, true).unwrap(), Range::Dynamic);
        let mut other = player.clone();
        other.video.last_mut().unwrap().dolby_vision.clear();
        assert_eq!(shown(&other, &track, true).ok(), without);
    }
    // One that only takes the disc's own form gets no profile 8.
    player.video[1].dolby_vision = vec![7];
    assert_eq!(shown(&player, &disc, true).unwrap(), Range::High);
}

#[test]
fn whoever_wants_the_original_gets_it_until_it_has_failed() {
    let facts = film(|facts| {
        uhd(facts);
        dts(facts);
        facts.video[0].dolby_vision =
            Some(ferrex_model::playback::facts::DolbyVision {
                profile: 5,
                level: 6,
                compatibility: 0,
                enhancement_layer: false,
            });
    });
    let wants = |device| {
        let mut request = asks(device);
        request.quality = Quality::Original;
        request
    };
    let failed = |plan: Plan| Attempt {
        player: plan.player,
        method: plan.method,
        part: None,
    };
    let plan = answer(&facts, &asks(basic()));
    assert_eq!(plan.method, Method::VideoConverted);
    let mut request = wants(basic());
    let plan = answer(&facts, &request);
    assert_eq!((plan.method, &plan.stream), (Method::Original, &None));
    use ReasonKind::{AudioCodec, Failed, Hdr, Quality as Chosen, VideoCodec};
    assert_eq!(kinds(&plan), [Chosen, VideoCodec, AudioCodec]);
    request.failed.push(failed(plan));
    let plan = answer(&facts, &request);
    assert_eq!(plan.method, Method::VideoConverted);
    assert_eq!(kinds(&plan), [Failed, VideoCodec, AudioCodec]);

    // A copy that is sure to play has the same picture.
    let plan = answer(&facts, &wants(iphone()));
    assert_eq!(
        (plan.player.as_str(), plan.method),
        ("apple", Method::AudioConverted)
    );
    // Without one, it goes to the player that knows most of the file.
    let mut request = wants(iphone());
    request.device.players[0].hdr.clear();
    let plan = answer(&facts, &request);
    assert_eq!(
        (plan.player.as_str(), plan.method),
        ("vlc", Method::Original)
    );
    assert_eq!(kinds(&plan), [Chosen, Hdr]);
    // The other one could not even open it.
    request.failed.push(failed(plan));
    assert_eq!(answer(&facts, &request).method, Method::VideoConverted);
}

#[test]
fn a_basic_television_gets_a_picture_that_fits_it() {
    let facts = film(|facts| {
        uhd(facts);
        dts(facts);
    });
    let plan = answer(&facts, &asks(basic()));
    assert_eq!(plan.method, Method::VideoConverted);
    let target = encoded(&plan);
    assert_eq!(
        (target.codec, target.width, target.height, target.transfer),
        (VideoCodec::H264, 1920, 1080, Transfer::Sdr)
    );
    let audio = plan.stream.as_ref().unwrap().audio[0].encode.unwrap();
    assert_eq!((audio.codec, audio.channels), (AudioCodec::Aac, 2));

    // Wide films keep their shape, and small ones their size.
    let wide = film(|facts| {
        uhd(facts);
        facts.video[0].height = 1600;
    });
    let plan = answer(&wide, &asks(basic()));
    assert_eq!((encoded(&plan).width, encoded(&plan).height), (1920, 800));
    let dvd = film(|facts| {
        let video = &mut facts.video[0];
        video.codec = "mpeg2video".into();
        (video.width, video.height) = (720, 576);
        video.pixel_aspect = Ratio::new(64, 45);
        facts.bit_rate = Some(6_000_000);
    });
    let plan = answer(&dvd, &asks(basic()));
    assert_eq!((encoded(&plan).width, encoded(&plan).height), (1024, 576));
}

#[test]
fn a_picture_too_large_or_fast_for_a_decoder_is_shrunk_to_fit() {
    // 1080p at 60 frames is twice what this television decodes.
    let sport = film(|facts| facts.video[0].frame_rate = Ratio::new(60, 1));
    let plan = answer(&sport, &asks(basic()));
    assert_eq!(kinds(&plan), [ReasonKind::FrameRate]);
    let target = encoded(&plan);
    assert_eq!((target.width, target.height), (1356, 762));
    // It gets no smaller for the slow motion of a phone. Three of four
    // pictures are left out instead.
    let slow = film(|facts| facts.video[0].frame_rate = Ratio::new(240, 1));
    let target = encoded(&answer(&slow, &asks(basic()))).clone();
    assert_eq!(
        (target.frame_rate, target.height),
        (Ratio::new(240, 4), 762)
    );

    // Its H.264 decoder stops at 1080p, but HEVC fills the screen.
    let mut television = basic();
    television.screen = Screen {
        width: 3840,
        height: 2160,
    };
    let film = film(|facts| {
        uhd(facts);
        facts.video[0].codec = "av1".into();
    });
    let target = encoded(&answer(&film, &asks(television.clone()))).clone();
    assert_eq!((target.codec, target.height), (VideoCodec::H264, 1080));
    let player = &mut television.players[0];
    player.video.push(
        serde_json::from_value(
            json!({"codec": "hevc", "max_width": 3840, "max_height": 2160}),
        )
        .unwrap(),
    );
    player.stream.as_mut().unwrap().video.push("hevc".into());
    let target = encoded(&answer(&film, &asks(television))).clone();
    assert_eq!((target.codec, target.height), (VideoCodec::Hevc, 2160));
}

#[test]
fn the_reason_is_what_the_closest_decoder_lacks() {
    let mut phone = basic();
    let small = json!({"codec": "hevc", "max_width": 1920, "max_height": 1080,
        "bit_depth": 10});
    let old = json!({"codec": "hevc", "max_width": 3840, "max_height": 2160});
    for decoder in [small, old] {
        let decoder = serde_json::from_value(decoder).unwrap();
        phone.players[0].video.push(decoder);
    }
    let kinds = kinds(&answer(&film(uhd), &asks(phone)));
    assert!(kinds.contains(&ReasonKind::VideoSize), "{kinds:?}");
    assert!(!kinds.contains(&ReasonKind::BitDepth), "{kinds:?}");
}

#[test]
fn needed_subtitles_are_shown_by_the_cheapest_means() {
    let image = film(|facts| {
        uhd(facts);
        subtitle(facts, "hdmv_pgs_subtitle", SubtitleForm::Image);
    });
    // Drawn into the picture, since only VLC could show both and only in SDR.
    let plan = answer(&image, &asks(iphone()));
    assert_eq!(plan.subtitle.as_ref().unwrap().by, ShownBy::Picture);
    assert_eq!(encoded(&plan).burn, Some(SubtitleChoice::Track(2)));
    assert!(kinds(&plan).contains(&ReasonKind::Subtitles));
    // Without them the picture needs no change.
    let mut request = asks(iphone());
    request.subtitle = Some(SubtitleChoice::Off);
    assert_eq!(answer(&image, &request).method, Method::Repackaged);
    // Asking for the original wins over the wish to keep HDR.
    let mut request = asks(iphone());
    request.quality = Quality::Original;
    let plan = answer(&image, &request);
    assert_eq!(
        (plan.player.as_str(), plan.method),
        ("vlc", Method::Original)
    );

    // Text travels beside the picture.
    let text = film(|facts| {
        uhd(facts);
        subtitle(facts, "ass", SubtitleForm::Text);
    });
    let plan = answer(&text, &asks(iphone()));
    assert_eq!(plan.method, Method::Repackaged);
    assert_eq!(plan.subtitle.unwrap().by, ShownBy::Player);

    let mut request = asks(basic());
    let mut pgs =
        film(|facts| subtitle(facts, "hdmv_pgs_subtitle", SubtitleForm::Image));
    for (edit, auto, original) in [
        (
            (|_| {}) as fn(&mut MediaFacts),
            Method::Original,
            Method::Original,
        ),
        (dts, Method::AudioConverted, Method::AudioConverted),
        (uhd, Method::VideoConverted, Method::Original),
    ] {
        edit(&mut pgs);
        for (quality, method) in
            [(Quality::Auto, auto), (Quality::Original, original)]
        {
            request.quality = quality;
            // Whoever asks for the original does not want to miss them.
            let plan = answer(&pgs, &request);
            assert_eq!(plan.subtitle.unwrap().by, ShownBy::Picture);
            // A server that cannot draw them still plays the film.
            let plan = answer_from(&Server::Plain, &pgs, &request).unwrap();
            assert_eq!(plan.method, method);
            assert_eq!(plan.subtitle.unwrap().by, ShownBy::Nobody);
        }
    }
}

#[test]
fn a_picture_has_room_for_the_subtitles_drawn_into_it() {
    let (disc, broadcast) = ("hdmv_pgs_subtitle", "dvb_subtitle");
    for (codec, quality, size, without, with) in [
        (disc, Quality::Auto, (1920, 800), (1920, 800), (1920, 1080)),
        (disc, Quality::P720, (1920, 800), (1280, 532), (1280, 720)),
        (
            "dvd_subtitle",
            Quality::Auto,
            (640, 272),
            (640, 272),
            (640, 360),
        ),
        (
            broadcast,
            Quality::Auto,
            (1920, 800),
            (1920, 800),
            (1920, 800),
        ),
    ] {
        let film = film(|facts| {
            let video = &mut facts.video[0];
            (video.width, video.height) = size;
            subtitle(facts, codec, SubtitleForm::Image);
        });
        let mut request = asks(basic());
        request.quality = quality;
        request.failed = vec![Attempt {
            player: "media3".into(),
            method: Method::Original,
            part: Some(Part::Video),
        }];
        let plan = answer(&film, &request);
        assert_eq!(encoded(&plan).size(), with, "{codec} {quality:?}");
        request.subtitle = Some(SubtitleChoice::Off);
        let plan = answer(&film, &request);
        assert_eq!(encoded(&plan).size(), without, "{codec} {quality:?}");
    }
}

fn beside(name: &str, codec: &str, language: &str, forced: bool) -> Beside {
    Beside {
        name: name.into(),
        path: name.into(),
        stream: 0,
        codec: codec.into(),
        form: SubtitleForm::Text,
        label: Label {
            language: Some(language.into()),
            forced,
            ..Label::default()
        },
    }
}

/// The soundtrack and subtitles that play.
fn playing(
    facts: &MediaFacts,
    files: &[Beside],
    defaults: &PlaybackDefaults,
    request: &PlaybackRequest,
) -> (Option<u32>, Option<SubtitleChoice>) {
    let keyframes = keyframes();
    let situation = Situation {
        facts,
        keyframes: Some(&keyframes),
        files,
        defaults,
        request,
    };
    let plan = plan(&situation, &Server::Fast).unwrap();
    (plan.audio, plan.subtitle.map(|one| one.choice))
}

#[test]
fn sound_and_subtitles_follow_the_viewers_languages() {
    // English and French sound, and German subtitles, that are on by default.
    let facts = film(|facts| {
        let mut french = facts.audio[0].clone();
        french.index = 2;
        french.label.language = Some("fre".into());
        facts.audio.push(french);
        subtitle(facts, "subrip", SubtitleForm::Text);
        facts.subtitles[0].index = 3;
    });
    let request = asks(basic());
    let (one, two) = (Some(1), Some(2));
    let german_text = Some(SubtitleChoice::Track(3));
    let usual =
        |language: &str| playing(&facts, &[], &speaks(language), &request);
    assert_eq!(usual("en-US"), (one, None));
    assert_eq!(usual("fr"), (two, None));
    assert_eq!(usual("de"), (one, german_text.clone()));
    // A choice for an earlier film goes before the account's.
    let mut kept = request.clone();
    kept.kept = Kept {
        audio_language: Some("fr".into()),
        subtitle_language: Some("de".into()),
        subtitle_mode: None,
        ..Kept::default()
    };
    let english = speaks("en");
    assert_eq!(playing(&facts, &[], &english, &kept), (two, german_text));
    kept.kept.subtitle_mode = Some(SubtitleMode::Off);
    assert_eq!(playing(&facts, &[], &english, &kept), (two, None));
    // One for this film goes before everything.
    kept.audio = one;
    assert_eq!(playing(&facts, &[], &english, &kept), (one, None));
}

#[test]
fn tracks_that_need_no_conversion_are_preferred() {
    // The best sound is DTS, and the same in Dolby Digital follows.
    let facts = film(|facts| {
        let mut simple = facts.audio[0].clone();
        dts(facts);
        facts.audio[0].label.default = true;
        simple.index = 2;
        simple.matches_default = true;
        simple.label.default = false;
        facts.audio.push(simple);
        subtitle(facts, "hdmv_pgs_subtitle", SubtitleForm::Image);
        facts.subtitles[0].index = 3;
    });
    let request = asks(basic());
    let found = playing(&facts, &[], &speaks("en"), &request);
    assert_eq!(found, (Some(2), None));
    // The words are there without another picture, too.
    let file = beside("film.de.srt", "subrip", "ger", false);
    let choice = SubtitleChoice::File(file.name.clone());
    let found = playing(&facts, &[file], &german(), &request);
    assert_eq!(found, (Some(2), Some(choice)));
    let found = playing(&facts, &[], &german(), &request);
    assert_eq!(found, (Some(2), Some(SubtitleChoice::Track(3))));
}

#[test]
fn a_catalog_request_for_main_sound_skips_special_defaults() {
    let mut facts = film(|facts| {
        let mut described = facts.audio[0].clone();
        described.index = 2;
        described.label.title = Some("Audio Description".into());
        described.label.default = true;
        facts.audio.insert(0, described);
    });
    assert_eq!(default_audio(&facts).unwrap().index, 1);
    facts.audio[0].label.commentary = true;
    assert_eq!(default_audio(&facts).unwrap().index, 1);
    facts.audio.pop();
    assert_eq!(default_audio(&facts).unwrap().index, 2);
}

#[test]
fn a_stereo_output_keeps_the_program_until_a_mix_is_confirmed() {
    let mut facts = film(|facts| {
        let mut stereo = facts.audio[0].clone();
        stereo.index = 2;
        facts.audio[0].channels = 6;
        facts.audio[0].label.default = true;
        facts.audio.push(stereo);
    });
    let english = speaks("en");
    let keyframes = keyframes();
    let pick = |facts: &MediaFacts, request: &PlaybackRequest| {
        plan(
            &Situation {
                facts,
                keyframes: Some(&keyframes),
                files: &[],
                defaults: &english,
                request,
            },
            &Server::Fast,
        )
        .unwrap()
    };
    let mut direct = asks(desktop());
    let mut limited = asks(basic());
    let selected = pick(&facts, &direct);
    assert_eq!(
        (selected.method, selected.audio),
        (Method::Original, Some(1))
    );
    let converted = pick(&facts, &limited);
    assert_eq!(
        (converted.method, converted.audio),
        (Method::AudioConverted, Some(1))
    );
    let offered = converted.stream.unwrap().audio;
    assert_eq!(offered[0].track, 1);
    assert_eq!(offered[0].encode.unwrap().channels, 2);
    assert_eq!(offered[1].track, 2);
    facts.audio[1].matches_default = true;
    for request in [&direct, &limited] {
        let selected = pick(&facts, request);
        assert_eq!(
            (selected.method, selected.audio),
            (Method::Original, Some(2))
        );
    }
    direct.device.audio_channels = 6;
    assert_eq!(pick(&facts, &direct).audio, Some(1));
    // Even if inspection evidence is stale, neither flags nor explicit track
    // labels may be overruled by a correlation.
    facts.audio[1].label.title = Some("Descriptive Audio".into());
    assert_eq!(pick(&facts, &limited).audio, Some(1));
    limited.kept.prefer_audio_description = true;
    assert_eq!(pick(&facts, &limited).audio, Some(2));
    facts.audio[1].label.commentary = true;
    assert_eq!(pick(&facts, &limited).audio, Some(1));
    limited.audio = Some(2);
    assert_eq!(pick(&facts, &limited).audio, Some(2));
}

#[test]
fn every_subtitle_track_says_how_it_can_be_shown() {
    let facts = film(|facts| {
        for (index, codec, form) in [
            (2, "subrip", SubtitleForm::Text),
            (3, "ass", SubtitleForm::Text),
            (4, "hdmv_pgs_subtitle", SubtitleForm::Image),
            // The server cannot read the words of these.
            (5, "eia_608", SubtitleForm::Text),
        ] {
            subtitle(facts, codec, form);
            facts.subtitles.last_mut().unwrap().index = index;
        }
    });
    let mut hdr = facts.clone();
    uhd(&mut hdr);
    let files = [
        beside("film.en.vtt", "webvtt", "eng", false),
        beside("film.ja.ass", "ass", "jpn", false),
    ];
    let ways = |facts: &MediaFacts, device: Device, server: Server| {
        let mut request = asks(device);
        request.subtitle = Some(SubtitleChoice::Off);
        let keyframes = keyframes();
        let situation = Situation {
            facts,
            keyframes: Some(&keyframes),
            files: &files,
            defaults: &german(),
            request: &request,
        };
        let plan = plan(&situation, &server).unwrap();
        let ways = subtitle_ways(&situation, &plan, &server).into_iter();
        let ways = ways.map(|(choice, _, way)| match choice {
            SubtitleChoice::Track(index) => (index.to_string(), way),
            SubtitleChoice::File(name) => (name, way),
            SubtitleChoice::Off => unreachable!(),
        });
        (plan.method, ways.collect::<Vec<_>>())
    };
    let told = |ways: &[(&str, Way)]| {
        let ways = ways.iter().map(|(name, way)| ((*name).to_owned(), *way));
        ways.collect::<Vec<_>>()
    };
    let (ass, srt) = (SubtitleFormat::Ass, SubtitleFormat::Srt);

    // The original has them, but not the files beside it.
    let (method, found) = ways(&facts, desktop(), Server::Fast);
    assert_eq!(method, Method::Original);
    assert_eq!(
        found,
        told(&[
            ("2", Way::Player),
            ("3", Way::Player),
            ("4", Way::Player),
            ("5", Way::Player),
            ("film.en.vtt", Way::File(srt)),
            ("film.ja.ass", Way::File(ass)),
        ])
    );
    // A simpler player gets what it does not know as a file it does. Only
    // pictures need another stream, and a server that can draw them.
    for (server, pictures) in [(Server::Fast, true), (Server::Plain, false)] {
        let (method, found) = ways(&facts, basic(), server);
        assert_eq!(method, Method::Original);
        let mut all = told(&[
            ("2", Way::Player),
            ("3", Way::File(srt)),
            ("4", Way::Server),
            ("film.en.vtt", Way::File(srt)),
            ("film.ja.ass", Way::File(srt)),
        ]);
        all.retain(|(_, way)| pictures || *way != Way::Server);
        assert_eq!(found, all);
    }
    // A stream brings its text along.
    let (method, found) = ways(&hdr, iphone(), Server::Fast);
    assert_eq!(method, Method::Repackaged);
    assert_eq!(
        found,
        told(&[
            ("2", Way::Player),
            ("3", Way::Player),
            ("4", Way::Server),
            ("film.en.vtt", Way::Player),
            ("film.ja.ass", Way::Player),
        ])
    );
}

#[test]
fn a_stream_starts_with_the_subtitles_that_are_on() {
    let facts = film(|facts| {
        uhd(facts);
        subtitle(facts, "subrip", SubtitleForm::Text);
        subtitle(facts, "hdmv_pgs_subtitle", SubtitleForm::Image);
        facts.subtitles[1].index = 3;
    });
    let files = [beside("film.ja.ass", "ass", "jpn", false)];
    let mut request = asks(iphone());
    request.subtitle = Some(SubtitleChoice::File("film.ja.ass".into()));
    let keyframes = keyframes();
    let situation = Situation {
        facts: &facts,
        keyframes: Some(&keyframes),
        files: &files,
        defaults: &german(),
        request: &request,
    };
    let stream = plan(&situation, &Server::Fast).unwrap().stream.unwrap();
    assert_eq!(
        stream.subtitles,
        [
            SubtitleChoice::Track(2),
            SubtitleChoice::File("film.ja.ass".into())
        ]
    );
    assert_eq!(stream.subtitle, Some(1));
}

#[test]
fn a_slow_connection_steps_down_and_can_climb_back() {
    let facts = film(uhd);
    let mut request = asks(iphone());
    request.connection = Some(4_000_000);
    let plan = answer(&facts, &request);
    assert_eq!(plan.reasons[0].kind, ReasonKind::Connection);
    let stream = plan.stream.as_ref().unwrap();
    let rates = stream
        .video
        .iter()
        .map(|form| match form {
            VideoForm::Copy => u64::MAX,
            VideoForm::Encode(target) => target.bit_rate,
        })
        .collect::<Vec<_>>();
    assert_eq!(stream.video[0], VideoForm::Copy);
    assert!(
        rates.len() == 9 && rates.is_sorted_by(|a, b| a > b),
        "{rates:?}"
    );
    let first = encoded(&plan);
    assert_eq!((first.height, first.transfer), (720, Transfer::Pq));
    assert!(first.bit_rate < 2_500_000);
    // Even the most demanding pictures come faster than they play.
    assert!(first.peak_rate() * 4 + first.buffer() < 4_000_000 * 4);

    // A player that cannot switch gets the one stream that fits.
    let mut request = asks(desktop());
    request.connection = Some(4_000_000);
    let plan = answer(&facts, &request);
    assert_eq!(plan.stream.as_ref().unwrap().video.len(), 1);
    assert_eq!(encoded(&plan).height, 720);
    // A fast enough connection changes nothing.
    request.connection = Some(80_000_000);
    assert_eq!(answer(&facts, &request).method, Method::Original);
    // Sound leaves room for a picture.
    request.connection = Some(500_000);
    let plan = answer(&facts, &request);
    let sound = plan.stream.as_ref().unwrap().audio[0].encode;
    let sound = u64::from(sound.unwrap().bit_rate);
    assert!(encoded(&plan).bit_rate + sound < 400_000);
    assert_eq!(encoded(&plan).height, 360);
    // Even one slower than every step gets something.
    request.connection = Some(100_000);
    assert_eq!(encoded(&answer(&facts, &request)).height, 360);
    // The original with pauses is better than nothing.
    let plan = answer_from(&Server::Idle, &facts, &request).unwrap();
    assert_eq!(plan.method, Method::Original);

    // A player is not led to a quality the server cannot keep up with.
    let mut request = asks(iphone());
    request.connection = Some(4_000_000);
    let plan = answer_from(&Server::Slow(720), &facts, &request).unwrap();
    let forms = plan.stream.unwrap().video;
    let lines = forms.iter().map(|form| match form {
        VideoForm::Copy => 2160,
        VideoForm::Encode(target) => target.height,
    });
    assert_eq!(lines.collect::<Vec<_>>(), [2160, 720, 720, 480, 480, 360]);
}

#[test]
fn nothing_goes_over_a_data_limit() {
    let facts = film(uhd);
    let mut request = asks(iphone());
    request.limit = Some(4_000_000);
    for connection in [None, Some(20_000_000)] {
        request.connection = connection;
        let plan = answer(&facts, &request);
        assert_eq!(encoded(&plan).height, 720);
        assert!(kinds(&plan).contains(&ReasonKind::DataLimit));
        let forms = plan.stream.unwrap().video;
        assert!(forms.len() > 1);
        assert!(forms.iter().all(|form| match form {
            VideoForm::Copy => false,
            VideoForm::Encode(target) => target.bit_rate < 4_000_000,
        }));
    }
    // A server that cannot convert must not cost the viewer money.
    let refused = answer_from(&Server::Idle, &facts, &request).unwrap_err();
    let [cost, slow] = &refused.reasons[..] else {
        panic!("{refused:?}")
    };
    assert_eq!(cost.kind, ReasonKind::DataLimit);
    assert_eq!(cost.detail.as_deref(), Some("60 Mb/s"));
    assert_eq!(slow.kind, ReasonKind::ServerSpeed);
    // Unless they want it so.
    request.quality = Quality::Original;
    assert_eq!(answer(&facts, &request).method, Method::Repackaged);
    // A small picture that takes more than it has to.
    let small = film(|facts| {
        (facts.video[0].width, facts.video[0].height) = (640, 360);
        facts.bit_rate = Some(6_000_000);
    });
    let mut request = asks(desktop());
    request.limit = Some(1_500_000);
    let target = answer(&small, &request);
    assert_eq!(encoded(&target).size(), (640, 360));
    assert!(encoded(&target).bit_rate < 1_500_000);

    // An old codec needs more for a picture that a new one keeps so small.
    let modern = film(|facts| {
        facts.video[0].codec = "av1".into();
        facts.bit_rate = Some(3_500_000);
    });
    let mut request = asks(basic());
    let rate = |plan: &Plan| encoded(plan).bit_rate;
    assert!(rate(&answer(&modern, &request)) > 5_000_000);
    for (limit, connection) in
        [(Some(4_000_000), None), (None, Some(5_000_000))]
    {
        (request.limit, request.connection) = (limit, connection);
        let plan = answer(&modern, &request);
        assert_eq!(encoded(&plan).size(), (1920, 1080));
        assert!(encoded(&plan).steady && rate(&plan) < 4_000_000);
    }
}

#[test]
fn a_chosen_quality_is_what_arrives() {
    let facts = film(uhd);
    let mut request = asks(desktop());
    request.quality = Quality::P1080;
    let plan = answer(&facts, &request);
    assert_eq!(kinds(&plan), [ReasonKind::Quality]);
    let target = encoded(&plan);
    assert_eq!((target.width, target.height), (1920, 1080));
    assert!(target.bit_rate <= 9_500_000);
    // Without a converter there is only the original.
    let plan = answer_from(&Server::Idle, &facts, &request).unwrap();
    assert_eq!(plan.method, Method::Original);
    // A choice made for a larger film changes nothing here.
    let small = film(|_| {});
    assert_eq!(answer(&small, &request).method, Method::Original);

    let offered =
        |width, height, rate| ladder::choices((width, height), Some(rate));
    use Quality::{P480, P720, P1080, P2160};
    assert_eq!(offered(3840, 1600, 60_000_000), [P2160, P1080, P720, P480]);
    assert_eq!(offered(3840, 2160, 15_000_000), [P1080, P720, P480]);
    assert_eq!(offered(1920, 800, 8_000_000), [P720, P480]);
    assert_eq!(offered(1024, 576, 6_000_000), [P480]);
    assert_eq!(offered(640, 352, 1_000_000), []);

    // Only what the server can really make is offered.
    let keyframes = keyframes();
    let situation = Situation {
        facts: &facts,
        keyframes: Some(&keyframes),
        files: &[],
        defaults: &german(),
        request: &request,
    };
    let offered = |server| qualities(&situation, &server);
    assert_eq!(offered(Server::Fast), [P2160, P1080, P720, P480]);
    assert_eq!(offered(Server::Slow(720)), [P720, P480]);
    assert_eq!(offered(Server::Idle), []);
    // A film that others watch now ends some time.
    assert_eq!(offered(Server::Busy(0)), [P2160, P1080, P720, P480]);
    assert_eq!(offered(Server::Off), []);
}

#[test]
fn each_failure_leads_to_something_else_until_nothing_is_left() {
    let facts = film(|facts| {
        uhd(facts);
        dts(facts);
    });
    let try_all = |device, part| {
        let mut request = asks(device);
        let mut seen = Vec::new();
        while let Ok(plan) = answer_from(&Server::Fast, &facts, &request) {
            let what = (plan.player.clone(), plan.method, plan.stream.clone());
            assert!(!seen.contains(&what), "tried again: {what:?}");
            seen.push(what);
            request.failed.push(Attempt {
                player: plan.player,
                method: plan.method,
                part,
            });
        }
        seen
    };
    let seen = try_all(iphone(), None);
    let methods = seen.iter().map(|one| one.1).collect::<Vec<_>>();
    assert_eq!(
        methods,
        [
            Method::AudioConverted,
            Method::VideoConverted,
            Method::Original,
            Method::VideoConverted,
        ]
    );
    let Some(Stream { video, .. }) = &seen[3].2 else {
        panic!()
    };
    assert!(matches!(&video[0], VideoForm::Encode(target)
        if target.codec == VideoCodec::H264 && target.height == 1080));

    // When it is the sound that fails, it gets plainer each time.
    let sound = |device| {
        let seen = try_all(device, Some(Part::Audio)).into_iter();
        let streams = seen.filter_map(|one| one.2);
        let sound = streams.map(|stream| stream.audio[0].encode);
        sound.map(|one| one.unwrap().channels).collect::<Vec<_>>()
    };
    assert_eq!(sound(iphone()), [6, 2]);
    assert_eq!(sound(basic()), [2]);
}

#[test]
fn surround_comes_in_the_layout_every_decoder_knows() {
    for (channels, expected) in [(1, 1), (2, 2), (3, 6), (5, 6), (8, 6)] {
        let facts = film(|facts| {
            facts.audio[0].codec = "flac".into();
            facts.audio[0].channels = channels;
        });
        let plan = answer(&facts, &asks(iphone()));
        let sound = plan.stream.unwrap().audio[0].encode.unwrap();
        assert_eq!(sound.channels, expected, "{channels}");
    }
}

/// Soundtracks that only another variant has stay hidden from the others.
#[test]
fn a_player_that_never_changes_variants_gets_one() {
    for (device, player, one) in
        [(desktop(), "mpv", true), (basic(), "media3", false)]
    {
        let mut request = asks(device);
        request.failed.push(Attempt {
            player: player.into(),
            method: Method::Original,
            part: Some(Part::Video),
        });
        let plan = answer(&film(|_| {}), &request);
        assert_eq!(plan.stream.unwrap().one_variant, one, "{player}");
    }
}

#[test]
fn a_failed_part_is_the_only_one_replaced() {
    let facts = film(|_| {});
    let mut request = asks(basic());
    request.failed.push(Attempt {
        player: "media3".into(),
        method: Method::Original,
        part: Some(Part::Audio),
    });
    let plan = answer(&facts, &request);
    assert_eq!(plan.method, Method::AudioConverted);
    request.failed[0].part = Some(Part::Video);
    let plan = answer(&facts, &request);
    assert_eq!(plan.method, Method::VideoConverted);
    assert_eq!(plan.stream.unwrap().audio[0].encode, None);
}

#[test]
fn a_film_without_an_end_is_only_played_as_it_is() {
    let facts = film(|facts| facts.duration = None);
    assert_eq!(answer(&facts, &asks(basic())).method, Method::Original);
    let facts = film(|facts| {
        facts.duration = None;
        dts(facts);
    });
    let refused = answer_from(&Server::Fast, &facts, &asks(basic()));
    assert_eq!(refused.unwrap_err().reasons[0].kind, ReasonKind::AudioCodec);
}

#[test]
fn a_refusal_says_what_the_server_has_to_do_with_it() {
    let av1 = film(|facts| facts.video[0].codec = "av1".into());
    let why = |server, device| {
        let refused = answer_from(&server, &av1, &asks(device));
        let reasons = refused.unwrap_err().reasons.into_iter();
        reasons.map(|one| one.kind).collect::<Vec<_>>()
    };
    let mut device = basic();
    let codec = ReasonKind::VideoCodec;
    for (server, fault) in [
        (Server::Idle, ReasonKind::ServerSpeed),
        (Server::Busy(0), ReasonKind::ServerBusy),
        (Server::Off, ReasonKind::ServerOff),
    ] {
        assert_eq!(why(server, device.clone()), [codec, fault]);
    }
    device.players[0].stream = None;
    assert_eq!(why(Server::Idle, device), [codec]);
}

#[test]
fn whatever_only_the_device_rules_out_is_tried_once() {
    let av1 = film(|facts| facts.video[0].codec = "av1".into());
    let opens = |server, request: &PlaybackRequest| {
        let opened = decide(plan_or_try, &server, &av1, request);
        let method = opened.as_ref().ok().map(|plan| plan.method);
        let refused = |refused: Unplayable| refused.reasons;
        let reasons = opened.map_or_else(refused, |plan| plan.reasons);
        let kinds = reasons.into_iter().map(|one| one.kind);
        (method, kinds.collect::<Vec<_>>())
    };
    use ReasonKind::{
        DataLimit, Failed, ServerBusy, ServerOff, ServerSpeed, VideoCodec,
    };
    let mut request = asks(basic());
    let tried = (Some(Method::Original), vec![VideoCodec]);
    assert_eq!(opens(Server::Idle, &request), tried);
    assert_eq!(opens(Server::Off, &request), tried);
    // In a while it can be converted.
    let refused = (None, vec![VideoCodec, ServerBusy]);
    assert_eq!(opens(Server::Busy(0), &request), refused);

    request.limit = Some(4_000_000);
    let refused = (None, vec![DataLimit, VideoCodec, ServerSpeed]);
    assert_eq!(opens(Server::Idle, &request), refused);
    request.limit = None;
    request.failed.push(Attempt {
        player: "media3".into(),
        method: Method::Original,
        part: None,
    });
    let refused = (None, vec![Failed, VideoCodec, ServerOff]);
    assert_eq!(opens(Server::Off, &request), refused);
    assert_eq!(
        opens(Server::Fast, &request).0,
        Some(Method::VideoConverted)
    );
}

#[test]
fn the_viewer_hears_why_nothing_smaller_comes() {
    let facts = film(uhd);
    let mut chosen = asks(desktop());
    chosen.quality = Quality::P720;
    let mut slow = asks(desktop());
    slow.connection = Some(4_000_000);
    for request in [chosen, slow] {
        for (server, fault) in [
            (Server::Idle, ReasonKind::ServerSpeed),
            (Server::Busy(0), ReasonKind::ServerBusy),
            (Server::Off, ReasonKind::ServerOff),
        ] {
            let plan = answer_from(&server, &facts, &request).unwrap();
            assert_eq!(plan.method, Method::Original);
            assert_eq!(kinds(&plan), [fault]);
        }
    }
    // Nothing is missing where nothing smaller was wanted.
    let plan = answer_from(&Server::Busy(0), &facts, &asks(desktop()));
    assert_eq!(kinds(&plan.unwrap()), []);
}

#[test]
fn a_smaller_picture_is_the_fault_of_whoever_makes_it_so() {
    let facts = film(|facts| {
        uhd(facts);
        facts.video[0].codec = "av1".into();
    });
    let mut request = asks(iphone());
    request.device.screen = Screen {
        width: 3840,
        height: 2160,
    };
    let made = |server| {
        let plan = answer_from(&server, &facts, &request).unwrap();
        (encoded(&plan).height, kinds(&plan).pop().unwrap())
    };
    assert_eq!(made(Server::Slow(720)), (720, ReasonKind::ServerSpeed));
    assert_eq!(made(Server::Busy(720)), (720, ReasonKind::ServerBusy));
    // The server's owner wants it so.
    assert_eq!(made(Server::Limited), (1080, ReasonKind::VideoCodec));

    let keyframes = keyframes();
    let situation = Situation {
        facts: &facts,
        keyframes: Some(&keyframes),
        files: &[],
        defaults: &german(),
        request: &request,
    };
    let choices = |server| qualities(&situation, &server);
    assert_eq!(choices(Server::Fast), Quality::REDUCED);
    assert_eq!(choices(Server::Limited), Quality::REDUCED[1..]);
}

/// More lines count for more than a newer codec. HDR counts for more than 4K,
/// but not for more than HD.
#[test]
fn a_slow_server_leaves_out_what_is_missed_least() {
    let mut request = asks(iphone());
    request.device.screen = Screen {
        width: 3840,
        height: 2160,
    };
    let made = |transfer, lines| {
        let facts = film(|facts| {
            uhd(facts);
            facts.video[0].codec = "av1".into();
            facts.video[0].transfer = transfer;
        });
        let plan = answer_from(&Server::Uneven(lines), &facts, &request);
        let plan = plan.unwrap();
        assert_eq!(kinds(&plan).last(), Some(&ReasonKind::ServerSpeed));
        let target = encoded(&plan);
        (target.codec, target.height, target.transfer)
    };
    let (sdr, pq) = (Transfer::Sdr, Transfer::Pq);
    let (hevc, h264) = (VideoCodec::Hevc, VideoCodec::H264);
    assert_eq!(made(sdr, [0, 720, 1080]), (h264, 1080, sdr));
    assert_eq!(made(pq, [1080, 2160, 2160]), (hevc, 1080, pq));
    assert_eq!(made(pq, [720, 1080, 1080]), (hevc, 1080, sdr));
}

/// Words from a newer app only cost what they stand for.
#[test]
fn unknown_words_do_not_spoil_a_request() {
    let mut value = serde_json::to_value(asks(iphone())).unwrap();
    value["quality"] = json!("1440p");
    value["failed"] =
        json!([{"player": "x", "method": "original", "part": "smell"}]);
    let player = &mut value["device"]["players"][0];
    player["hdr"] = json!(["hdr10", "hdr12"]);
    player["subtitle_files"] = json!(["ttml", "srt"]);
    let request: PlaybackRequest = serde_json::from_value(value).unwrap();
    assert_eq!(request.quality, Quality::Auto);
    assert_eq!(request.failed[0].part, Some(Part::Unknown));
    assert_eq!(answer(&film(uhd), &request).player, "apple");
}

/// Every combination of common contents on every device: the answer is always
/// something the chosen player takes, and conversion always has a reason.
#[test]
fn every_answer_fits_the_player_it_names() {
    let containers = ["matroska", "mp4", "avi", "m2ts"];
    let codecs = ["h264", "hevc", "av1", "mpeg4", "vc1", "mpeg2video"];
    let sounds = [("aac", 2), ("eac3", 6), ("dts", 8), ("truehd", 8)];
    let subtitles = [None, Some(SubtitleForm::Text), Some(SubtitleForm::Image)];
    let mut checked = 0;
    for container in containers {
        for codec in codecs {
            for (sound, channels) in sounds {
                for shown in subtitles {
                    // These files have no text in them.
                    if shown == Some(SubtitleForm::Text)
                        && matches!(container, "avi" | "m2ts")
                    {
                        continue;
                    }
                    for hdr in [false, true] {
                        for interlaced in [false, true] {
                            let facts = film(|facts| {
                                if hdr {
                                    uhd(facts);
                                }
                                facts.container = container.into();
                                facts.video[0].codec = codec.into();
                                facts.video[0].interlaced = interlaced;
                                facts.audio[0].codec = sound.into();
                                facts.audio[0].channels = channels;
                                let codec = match (shown, container) {
                                    (Some(SubtitleForm::Image), _) => {
                                        "hdmv_pgs_subtitle"
                                    }
                                    (_, "mp4") => "mov_text",
                                    _ => "subrip",
                                };
                                if let Some(form) = shown {
                                    subtitle(facts, codec, form);
                                }
                            });
                            for device in [iphone(), basic(), desktop()] {
                                let request = asks(device);
                                let plan = answer(&facts, &request);
                                check(&facts, &request, &plan);
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(checked, (4 * 3 - 2) * 6 * 4 * 2 * 2 * 3);
}

fn check(facts: &MediaFacts, request: &PlaybackRequest, plan: &Plan) {
    let mut players = request.device.players.iter();
    let player = players.find(|one| one.name == plan.player).unwrap();
    let describe = || format!("{facts:?} on {}: {plan:?}", player.name);
    assert_ne!(
        plan.subtitle.as_ref().map(|one| one.by),
        Some(ShownBy::Nobody)
    );
    let Some(stream) = &plan.stream else {
        assert_eq!(plan.method, Method::Original);
        let mut takes = player.containers.iter();
        assert!(takes.any(|known| fit::names(known, &facts.container)));
        return;
    };
    assert!(!plan.reasons.is_empty(), "{}", describe());
    let support = player.stream.as_ref().unwrap();
    for form in &stream.video {
        let picture = match form {
            VideoForm::Copy => fit::Picture::from(&facts.video[0]),
            VideoForm::Encode(target) => fit::Picture::from(target),
        };
        assert!(fit::takes(player, picture), "{}", describe());
        assert!(support.video.iter().any(|name| name == picture.codec));
    }
    for form in &stream.audio {
        let name = match form.encode {
            Some(target) => target.codec.name(),
            None => &facts.audio[0].codec,
        };
        assert!(support.audio.iter().any(|one| one == name));
    }
}
