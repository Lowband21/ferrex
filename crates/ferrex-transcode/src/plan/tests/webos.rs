//! The same report fixture is asserted at the webOS client boundary.
use super::*;

const REPORT: &str =
    include_str!("../../../../ferrex-model/tests/fixtures/webos-26.json");

fn television() -> PlaybackRequest {
    asks(serde_json::from_str(REPORT).unwrap())
}

#[test]
fn existing_clients_keep_their_pixel_budget_without_a_fixed_limit() {
    let mut report: Value = serde_json::from_str(REPORT).unwrap();
    for video in report["players"][0]["video"].as_array_mut().unwrap() {
        video.as_object_mut().unwrap().remove("frame_rate_limit");
    }
    let device = serde_json::from_value(report).unwrap();
    let encoded = serde_json::to_string(&device).unwrap();
    assert!(!encoded.contains("frame_rate_limit"));
    let fast = film(|facts| facts.video[0].frame_rate = Ratio::new(120, 1));
    assert_eq!(answer(&fast, &asks(device)).method, Method::Original);
}

#[test]
fn plays_the_supported_containers_picture_and_sound_unchanged() {
    let request = television();
    for (codec, profile) in [
        ("h264", "High"),
        ("hevc", "Main 10"),
        ("vp9", "Profile 2"),
        ("av1", "Main"),
    ] {
        for (sound, channels) in [("aac", 2), ("ac3", 6), ("eac3", 8)] {
            let facts = film(|facts| {
                uhd(facts);
                let v = &mut facts.video[0];
                v.profile = Some(profile.into());
                v.codec = codec.into();
                v.frame_rate = Ratio::new(60, 1);
                if codec == "h264" {
                    v.bit_depth = 8;
                    v.transfer = Transfer::Sdr;
                }
                facts.audio[0].codec = sound.into();
                facts.audio[0].channels = channels;
            });
            assert_eq!(
                answer(&facts, &request).method,
                Method::Original,
                "{codec}/{sound}"
            );
        }
    }
    let mut facts = film(uhd);
    facts.video[0].transfer = Transfer::Hlg;
    facts.video[0].frame_rate = Ratio::new(120, 1);
    assert_eq!(answer(&facts, &request).method, Method::Original);
    facts.container = "avi".into();
    assert_eq!(answer(&facts, &request).method, Method::Repackaged);
}

#[test]
fn preserves_the_hdr_and_the_dolby_digital_plus_bitstream() {
    for (profile, compatibility) in [(5, 0), (7, 6), (8, 1)] {
        let facts = film(|facts| {
            uhd(facts);
            facts.container =
                if profile == 7 { "matroska" } else { "mp4" }.into();
            facts.audio[0].codec = "eac3".into();
            facts.audio[0].channels = 6;
            facts.video[0].dolby_vision =
                Some(ferrex_model::playback::facts::DolbyVision {
                    profile,
                    level: 6,
                    compatibility,
                    enhancement_layer: profile == 7,
                });
        });
        let plan = answer(&facts, &television());
        assert_eq!(plan.method, Method::Original, "profile {profile}");
    }
}

#[test]
fn converts_only_the_missing_sound_or_picture() {
    for codec in ["dts", "truehd", "flac"] {
        let facts = film(|facts| {
            uhd(facts);
            facts.audio[0].codec = codec.into();
            facts.audio[0].channels = 8;
        });
        let plan = answer(&facts, &television());
        assert_eq!(plan.method, Method::AudioConverted, "{codec}");
        let stream = plan.stream.unwrap();
        assert_eq!(stream.video[stream.first], VideoForm::Copy);
        let sound = stream.audio[0].encode.unwrap();
        assert_eq!((sound.codec, sound.channels), (AudioCodec::Eac3, 6));
    }
    let old = film(|facts| {
        facts.container = "mpegts".into();
        facts.video[0].codec = "mpeg2video".into();
        facts.audio[0].codec = "mp2".into();
    });
    let plan = answer(&old, &television());
    assert_eq!(plan.method, Method::VideoConverted);
    assert!(matches!(
        encoded(&plan).codec,
        VideoCodec::H264 | VideoCodec::Hevc
    ));
    assert_eq!(
        plan.stream.unwrap().audio[0].encode.unwrap().codec,
        AudioCodec::Aac
    );
}

#[test]
fn honours_frame_rate_even_when_the_picture_is_small() {
    let fast = film(|facts| facts.video[0].frame_rate = Ratio::new(120, 1));
    let plan = answer(&fast, &television());
    assert_eq!(kinds(&plan), [ReasonKind::FrameRate]);
    assert_eq!(encoded(&plan).frame_rate, Ratio::new(120, 2));
    let oversized = film(|facts| facts.video[0].width = 4352);
    assert_eq!(
        kinds(&answer(&oversized, &television())),
        [ReasonKind::VideoSize]
    );
    let chroma = film(|facts| {
        facts.video[0].chroma = ferrex_model::playback::facts::Chroma::C422
    });
    assert_eq!(kinds(&answer(&chroma, &television())), [ReasonKind::Chroma]);
}

#[test]
fn lets_the_tv_draw_its_three_subtitle_types() {
    for (codec, form) in [
        ("subrip", SubtitleForm::Text),
        ("ass", SubtitleForm::Text),
        ("hdmv_pgs_subtitle", SubtitleForm::Image),
    ] {
        let facts = film(|facts| subtitle(facts, codec, form));
        let plan = answer(&facts, &television());
        assert_eq!(plan.method, Method::Original);
        assert_eq!(plan.subtitle.unwrap().by, ShownBy::Player);
    }
}
