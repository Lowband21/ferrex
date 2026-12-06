//! The engine rule over the media matrix and its edges (`playback_engine`).

use ferrex_presentation::playback_engine::{
    EngineChoice, EngineDecision, EngineFacts, EngineReason, SourceContainer,
    choose_playback_engine, copy,
};

fn facts(
    extension: &str,
    video: Option<&str>,
    audio: Option<&str>,
    transfer: Option<&str>,
) -> EngineFacts {
    EngineFacts {
        file_extension: Some(extension.into()),
        video_codec: video.map(Into::into),
        audio_codec: audio.map(Into::into),
        color_transfer: transfer.map(Into::into),
        local_engine: true,
        primary_refused: false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Expect {
    Primary,
    Local,
}

/// The media matrix as library sync reports it: FFmpeg decoder names (DTS is
/// `dca`), the first audio stream only, and ffprobe's transfer names. The
/// engineering acceptance (`OwnerEngineAcceptanceTests`) plays each clip on
/// the engine this table names.
const MATRIX: &[(&str, &str, Option<&str>, Option<&str>, Expect)] = &[
    ("video.mp4", "h264", None, None, Expect::Primary),
    ("direct-aac.mp4", "h264", Some("aac"), None, Expect::Primary),
    (
        "text-subtitles.mp4",
        "h264",
        Some("aac"),
        None,
        Expect::Primary,
    ),
    (
        "surround-ac3.mp4",
        "h264",
        Some("ac3"),
        None,
        Expect::Primary,
    ),
    (
        "surround-eac3.mp4",
        "h264",
        Some("eac3"),
        None,
        Expect::Primary,
    ),
    (
        "surround-pcm.mov",
        "h264",
        Some("pcm_s16le"),
        None,
        Expect::Primary,
    ),
    (
        "hdr10.mp4",
        "hevc",
        None,
        Some("smpte2084"),
        Expect::Primary,
    ),
    (
        "hlg.mp4",
        "hevc",
        None,
        Some("arib-std-b67"),
        Expect::Primary,
    ),
    ("remux-aac.mkv", "h264", Some("aac"), None, Expect::Local),
    (
        "convert-flac.mkv",
        "h264",
        Some("flac"),
        None,
        Expect::Local,
    ),
    (
        "alternate-audio.mkv",
        "h264",
        Some("flac"),
        None,
        Expect::Local,
    ),
    ("surround-dts.mkv", "h264", Some("dca"), None, Expect::Local),
    (
        "surround-truehd.mkv",
        "h264",
        Some("truehd"),
        None,
        Expect::Local,
    ),
    (
        "text-subtitles.mkv",
        "h264",
        Some("aac"),
        None,
        Expect::Local,
    ),
    (
        "styled-subtitles.mkv",
        "h264",
        Some("aac"),
        None,
        Expect::Local,
    ),
];

fn extension(name: &str) -> &str {
    name.rsplit('.').next().unwrap()
}

#[test]
fn the_media_matrix_routes_as_its_table_says() {
    for (name, video, audio, transfer, expect) in MATRIX {
        let decision = choose_playback_engine(&facts(
            extension(name),
            Some(*video),
            *audio,
            *transfer,
        ));
        let engine = match decision.engine {
            EngineChoice::Primary => Expect::Primary,
            EngineChoice::Local => Expect::Local,
            EngineChoice::Unplayable { .. } => panic!("{name}: unplayable"),
        };
        assert_eq!(engine, *expect, "{name}");
        let reason = if name.ends_with(".mkv") {
            EngineReason::ContainerNeedsLocal
        } else {
            EngineReason::PrimaryCompatible
        };
        assert_eq!(decision.reason, reason, "{name}");
        assert_eq!(decision.hdr, transfer.is_some(), "{name}");
    }
}

#[test]
fn mp4_with_codecs_the_platform_cannot_decode_goes_local() {
    for audio in ["dca", "dts", "truehd", "mlp", "opus", "vorbis", "wmav2"] {
        let decision = choose_playback_engine(&facts(
            "mp4",
            Some("h264"),
            Some(audio),
            None,
        ));
        assert_eq!(decision.engine, EngineChoice::Local, "{audio}");
        assert_eq!(decision.reason, EngineReason::CodecNeedsLocal, "{audio}");
    }
    for video in ["libdav1d", "av1", "vp9", "mpeg4", "mpeg2video", "vc1"] {
        let decision = choose_playback_engine(&facts(
            "mov",
            Some(video),
            Some("aac"),
            None,
        ));
        assert_eq!(decision.engine, EngineChoice::Local, "{video}");
    }
}

#[test]
fn decoder_name_variants_normalize_to_their_family() {
    for audio in [
        "aac",
        "aac_fixed",
        "AAC",
        "ac3",
        "ac3_fixed",
        "eac3",
        "alac",
        "mp3",
        "mp3float",
        "flac",
        "pcm_s16le",
        "pcm_s24le",
        "pcm_f32le",
    ] {
        let decision = choose_playback_engine(&facts(
            "m4v",
            Some("H264"),
            Some(audio),
            None,
        ));
        assert_eq!(decision.engine, EngineChoice::Primary, "{audio}");
    }
    let hevc = choose_playback_engine(&facts("MP4", Some("hevc"), None, None));
    assert_eq!(hevc.engine, EngineChoice::Primary);
    assert_eq!(hevc.container, SourceContainer::Mp4Family);
}

#[test]
fn missing_metadata_tries_primary_for_mp4_and_local_for_the_rest() {
    let mp4 = choose_playback_engine(&facts("mp4", None, None, None));
    assert_eq!(mp4.engine, EngineChoice::Primary);
    assert_eq!(mp4.reason, EngineReason::PrimaryUnverified);
    let blank =
        choose_playback_engine(&facts("mp4", Some(" "), Some(""), None));
    assert_eq!(blank.reason, EngineReason::PrimaryUnverified);
    for extension in ["mkv", "avi", "ts", "webm"] {
        let decision =
            choose_playback_engine(&facts(extension, None, None, None));
        assert_eq!(decision.engine, EngineChoice::Local, "{extension}");
        assert_eq!(decision.reason, EngineReason::ContainerNeedsLocal);
    }
}

#[test]
fn a_primary_refusal_never_returns_primary() {
    for (name, video, audio, transfer, _) in MATRIX {
        let mut refused =
            facts(extension(name), Some(*video), *audio, *transfer);
        refused.primary_refused = true;
        let decision = choose_playback_engine(&refused);
        assert_eq!(decision.engine, EngineChoice::Local, "{name}");
        assert_eq!(decision.reason, EngineReason::PrimaryRefused, "{name}");
        refused.local_engine = false;
        let decision = choose_playback_engine(&refused);
        assert!(
            matches!(decision.engine, EngineChoice::Unplayable { .. }),
            "{name}"
        );
        assert_eq!(decision.reason, EngineReason::NoEngine);
    }
}

#[test]
fn without_a_local_engine_nothing_routes_local() {
    for (name, video, audio, transfer, expect) in MATRIX {
        let mut primary_only =
            facts(extension(name), Some(*video), *audio, *transfer);
        primary_only.local_engine = false;
        let decision = choose_playback_engine(&primary_only);
        match expect {
            Expect::Primary => {
                assert_eq!(decision.engine, EngineChoice::Primary)
            }
            Expect::Local => assert!(
                matches!(decision.engine, EngineChoice::Unplayable { .. }),
                "{name}"
            ),
        }
    }
}

#[test]
fn unknown_containers_are_unplayable_with_copy() {
    let mut unknown = facts("wmv", Some("wmv3"), Some("wmav2"), None);
    let EngineDecision {
        engine,
        reason,
        container,
        ..
    } = choose_playback_engine(&unknown);
    assert_eq!(container, SourceContainer::Unknown);
    assert_eq!(reason, EngineReason::NoEngine);
    let EngineChoice::Unplayable { copy: text } = engine else {
        panic!("an unknown container played");
    };
    assert_eq!(text.key, copy::UNPLAYABLE);
    assert_eq!(
        text.en,
        "This device can't play this file (an unsupported container, wmv3, wmav2)."
    );
    unknown.file_extension = None;
    let decision = choose_playback_engine(&unknown);
    assert_eq!(decision.container, SourceContainer::Unknown);
    assert!(matches!(decision.engine, EngineChoice::Unplayable { .. }));
}

#[test]
fn unplayable_copy_names_the_container_and_codecs() {
    let mut mkv = facts("mkv", Some("h264"), Some("dca"), None);
    mkv.local_engine = false;
    let EngineChoice::Unplayable { copy: text } =
        choose_playback_engine(&mkv).engine
    else {
        panic!("played without a local engine");
    };
    assert_eq!(
        text.en,
        "This device can't play this file (Matroska, h264, dca)."
    );
}

#[test]
fn extensions_map_in_any_case_with_or_without_a_dot() {
    for (extension, container) in [
        ("mp4", SourceContainer::Mp4Family),
        (".MOV", SourceContainer::Mp4Family),
        ("M4V", SourceContainer::Mp4Family),
        ("3gp", SourceContainer::Mp4Family),
        ("3G2", SourceContainer::Mp4Family),
        ("mkv", SourceContainer::Matroska),
        ("WebM", SourceContainer::Matroska),
        ("avi", SourceContainer::Avi),
        ("ts", SourceContainer::MpegTs),
        ("", SourceContainer::Unknown),
        ("flv", SourceContainer::Unknown),
    ] {
        assert_eq!(
            SourceContainer::from_extension(extension),
            container,
            "{extension}"
        );
    }
}

#[test]
fn hdr_never_changes_the_engine() {
    let pq = choose_playback_engine(&facts(
        "mp4",
        Some("hevc"),
        None,
        Some("smpte2084"),
    ));
    assert_eq!(pq.engine, EngineChoice::Primary);
    assert!(pq.hdr);
    let hlg_mkv = choose_playback_engine(&facts(
        "mkv",
        Some("hevc"),
        Some("aac"),
        Some("ARIB-STD-B67"),
    ));
    assert_eq!(hlg_mkv.engine, EngineChoice::Local);
    assert!(hlg_mkv.hdr);
    let sdr = choose_playback_engine(&facts(
        "mp4",
        Some("hevc"),
        None,
        Some("bt709"),
    ));
    assert!(!sdr.hdr);
}
