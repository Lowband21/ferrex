use ferrex_presentation::track_selection::*;

fn audio(
    id: &str,
    language: Option<&str>,
    channels: u32,
    fit: AudioOutputFit,
) -> SelectionAudioTrack {
    SelectionAudioTrack {
        id: id.into(),
        language: language.map(Into::into),
        channels: Some(channels),
        is_default: false,
        playable: true,
        role: AudioTrackRole::Main,
        output_fit: fit,
    }
}
fn subtitle(id: &str, language: Option<&str>) -> SelectionSubtitleTrack {
    SelectionSubtitleTrack {
        id: id.into(),
        language: language.map(Into::into),
        is_default: false,
        is_forced: false,
        hearing_impaired: false,
        playable: true,
    }
}
fn facts() -> TrackSelectionInput {
    TrackSelectionInput {
        preferred_language: Some("en-US".into()),
        audio: vec![audio("english", Some("eng"), 2, AudioOutputFit::Native)],
        subtitles: vec![subtitle("english-sub", Some("eng"))],
        ..Default::default()
    }
}

#[test]
fn configured_language_wins_over_foreign_surround_and_container_default() {
    let mut input = facts();
    let mut foreign =
        audio("foreign", Some("ja"), 8, AudioOutputFit::Passthrough);
    foreign.is_default = true;
    input.audio.push(foreign);
    input.current_audio_id = Some("foreign".into());
    let decision = select_tracks(input);
    assert_eq!(decision.audio_id.as_deref(), Some("english"));
    assert_eq!(decision.subtitle_id, None);
    assert_eq!(
        decision.subtitle_reason,
        TrackSelectionReason::MatchingAudio
    );
}

#[test]
fn output_route_changes_choose_only_compatible_renditions() {
    for (stereo_fit, surround_fit, wide_fit, expected) in [
        (
            AudioOutputFit::Native,
            AudioOutputFit::Downmix,
            AudioOutputFit::Downmix,
            "stereo",
        ),
        (
            AudioOutputFit::Native,
            AudioOutputFit::Native,
            AudioOutputFit::Downmix,
            "surround",
        ),
        (
            AudioOutputFit::Native,
            AudioOutputFit::Native,
            AudioOutputFit::Passthrough,
            "wide",
        ),
        (
            AudioOutputFit::Native,
            AudioOutputFit::Spatialized,
            AudioOutputFit::Spatialized,
            "wide",
        ),
    ] {
        let mut input = facts();
        input.audio = vec![
            audio("stereo", Some("eng"), 2, stereo_fit),
            audio("surround", Some("en"), 6, surround_fit),
            audio("wide", Some("en"), 8, wide_fit),
        ];
        assert_eq!(select_tracks(input).audio_id.as_deref(), Some(expected));
    }
}

#[test]
fn unknown_output_does_not_maximize_channels() {
    let mut input = facts();
    input.audio = vec![
        audio("stereo", Some("en"), 2, AudioOutputFit::Unknown),
        audio("wide", Some("en"), 8, AudioOutputFit::Unknown),
    ];
    input.current_audio_id = Some("stereo".into());
    assert_eq!(select_tracks(input).audio_id.as_deref(), Some("stereo"));
}

#[test]
fn unsupported_matching_audio_does_not_suppress_foreign_audio_subtitles() {
    let mut input = facts();
    input.audio[0].playable = false;
    input
        .audio
        .push(audio("foreign", Some("ja"), 6, AudioOutputFit::Downmix));
    let decision = select_tracks(input);
    assert_eq!(decision.audio_id.as_deref(), Some("foreign"));
    assert_eq!(decision.subtitle_id.as_deref(), Some("english-sub"));
    assert_eq!(decision.subtitle_reason, TrackSelectionReason::ForeignAudio);
}

#[test]
fn auto_does_not_treat_missing_or_invalid_tags_as_foreign_dialogue() {
    for language in [
        None,
        Some("und"),
        Some("mul"),
        Some("zxx"),
        Some("unknown"),
        Some("en--US"),
    ] {
        let mut input = facts();
        input.audio[0].language = language.map(Into::into);
        let decision = select_tracks(input);
        assert_eq!(decision.subtitle_id, None);
        assert_eq!(
            decision.subtitle_reason,
            TrackSelectionReason::UnknownLanguage
        );
    }
}

#[test]
fn automatic_subtitles_never_fall_back_to_an_unrelated_language() {
    let mut input = facts();
    input.audio[0].language = Some("ja".into());
    input.subtitles[0].language = Some("de".into());
    let decision = select_tracks(input);
    assert_eq!(decision.subtitle_id, None);
    assert_eq!(
        decision.subtitle_reason,
        TrackSelectionReason::NoMatchingSubtitle
    );
}

#[test]
fn subtitle_modes_and_manual_intent_are_separate_from_engine_selection() {
    let mut input = facts();
    input.subtitle_mode = SubtitleMode::On;
    assert_eq!(
        select_tracks(input.clone()).subtitle_id.as_deref(),
        Some("english-sub")
    );
    input.subtitle_mode = SubtitleMode::Off;
    assert_eq!(select_tracks(input.clone()).subtitle_id, None);
    input.manual_subtitle_id = Some("english-sub".into());
    assert_eq!(
        select_tracks(input.clone()).subtitle_id.as_deref(),
        Some("english-sub")
    );
    input.manual_subtitles_off = true;
    assert_eq!(select_tracks(input).subtitle_id, None);
}

#[test]
fn forced_subtitles_do_not_override_auto_and_full_dialogue_is_preferred() {
    let mut input = facts();
    input.subtitles[0].is_forced = true;
    input.subtitles[0].is_default = true;
    input.current_subtitle_id = Some("english-sub".into());
    assert_eq!(select_tracks(input.clone()).subtitle_id, None);
    input.audio[0].language = Some("ja".into());
    input.subtitles.push(subtitle("full", Some("en")));
    assert_eq!(select_tracks(input).subtitle_id.as_deref(), Some("full"));
}

#[test]
fn commentary_does_not_masquerade_as_translated_dialogue() {
    let mut input = facts();
    input.audio[0].role = AudioTrackRole::Commentary;
    input.audio.push(audio(
        "japanese-main",
        Some("ja"),
        6,
        AudioOutputFit::Native,
    ));
    let decision = select_tracks(input.clone());
    assert_eq!(decision.audio_id.as_deref(), Some("japanese-main"));
    assert_eq!(decision.subtitle_id.as_deref(), Some("english-sub"));
    input.manual_audio_id = Some("english".into());
    assert_eq!(select_tracks(input).audio_id.as_deref(), Some("english"));
}

#[test]
fn stale_explicit_ids_cannot_be_returned_after_media_replacement() {
    let mut input = facts();
    input.manual_audio_id = Some("previous-file-audio".into());
    input.manual_subtitle_id = Some("previous-file-sub".into());
    let decision = select_tracks(input);
    assert_eq!(decision.audio_id.as_deref(), Some("english"));
    assert_eq!(decision.subtitle_id, None);
}

#[test]
fn language_aliases_regions_and_explicit_scripts_are_respected() {
    for (source, expected) in [
        ("eng_US", "en-us"),
        ("fre", "fr"),
        ("fra", "fr"),
        ("ger", "de"),
        ("deu", "de"),
        ("alb", "sq"),
        ("sqi", "sq"),
        ("chi-Hant-TW", "zh-hant-tw"),
        ("zho-Hans", "zh-hans"),
        ("iw", "he"),
        ("yue", "yue"),
    ] {
        assert_eq!(normalize_language_tag(source).as_deref(), Some(expected));
    }
    let mut input = facts();
    input.preferred_language = Some("pt".into());
    input.preferred_region = Some("BR".into());
    input.audio = vec![
        audio("portugal", Some("por-PT"), 6, AudioOutputFit::Native),
        audio("brazil", Some("pt-BR"), 2, AudioOutputFit::Native),
    ];
    assert_eq!(
        select_tracks(input.clone()).audio_id.as_deref(),
        Some("brazil")
    );
    input.preferred_language = Some("pt-PT".into());
    assert_eq!(select_tracks(input).audio_id.as_deref(), Some("portugal"));
    let mut input = facts();
    input.preferred_language = Some("zh-Hant".into());
    input.subtitle_mode = SubtitleMode::On;
    input.subtitles = vec![
        subtitle("simplified", Some("zh-Hans")),
        subtitle("traditional", Some("zho-Hant-TW")),
    ];
    assert_eq!(
        select_tracks(input).subtitle_id.as_deref(),
        Some("traditional")
    );
}

#[test]
fn transferred_semantic_subtitle_language_can_differ_from_audio() {
    let mut input = facts();
    input.preferred_language = Some("ja".into());
    input.preferred_subtitle_language = Some("en".into());
    input.subtitle_mode = SubtitleMode::On;
    input.audio[0].language = Some("ja".into());
    assert_eq!(
        select_tracks(input).subtitle_id.as_deref(),
        Some("english-sub")
    );
}

#[test]
fn catalog_reorder_and_unknown_locale_do_not_invent_preferences() {
    let mut input = facts();
    input.preferred_language = None;
    input
        .audio
        .push(audio("japanese", Some("ja"), 2, AudioOutputFit::Native));
    input.current_audio_id = Some("japanese".into());
    let first = select_tracks(input.clone());
    input.audio.reverse();
    assert_eq!(select_tracks(input), first);
    assert_eq!(first.audio_id.as_deref(), Some("japanese"));
    assert_eq!(first.subtitle_id, None);
}

#[test]
fn invalid_language_and_identity_inputs_are_bounded() {
    assert_eq!(normalize_language_tag(&"e".repeat(1000)), None);
    assert_eq!(normalize_language_tag("日本語"), None);
    let mut input = facts();
    input.audio[0].id = String::new();
    assert_eq!(
        select_tracks(input).audio_reason,
        TrackSelectionReason::NoPlayableTrack
    );
}

#[test]
fn portable_manual_language_keeps_server_locale_for_auto_subtitles() {
    let mut input = facts();
    input.audio = vec![audio(
        "local-japanese",
        Some("ja"),
        6,
        AudioOutputFit::Native,
    )];
    input.manual_audio_language = Some("jpn".into());
    let decision = select_tracks(input.clone());
    assert_eq!(decision.audio_reason, TrackSelectionReason::Manual);
    assert_eq!(decision.subtitle_id.as_deref(), Some("english-sub"));
    input.audio.push(audio(
        "local-english",
        Some("en"),
        2,
        AudioOutputFit::Native,
    ));
    let decision = select_tracks(input);
    assert_eq!(decision.audio_id.as_deref(), Some("local-japanese"));
    assert_eq!(decision.subtitle_id, None);
    assert_eq!(
        decision.subtitle_reason,
        TrackSelectionReason::MatchingAudio
    );
}

#[test]
fn portable_manual_subtitles_preserve_explicit_on_and_off() {
    let mut input = facts();
    input.subtitle_mode = SubtitleMode::Off;
    input.manual_subtitle_language = Some("eng".into());
    assert_eq!(
        select_tracks(input.clone()).subtitle_id.as_deref(),
        Some("english-sub")
    );
    // A receiver may publish the same tracks in a different order after discovery.
    input
        .subtitles
        .push(subtitle("other-english-sub", Some("en")));
    let before = select_tracks(input.clone());
    input.subtitles.reverse();
    assert_eq!(select_tracks(input.clone()), before);
    assert_eq!(before.subtitle_id.as_deref(), Some("english-sub"));
    input.manual_subtitles_off = true;
    assert_eq!(select_tracks(input).subtitle_id, None);
}
