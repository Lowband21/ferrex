//! Shared playback policy across languages, soundtrack roles and output routes.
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
fn an_unknown_mix_cannot_replace_a_playable_default_on_headphones() {
    let mut input = facts();
    let mut program =
        audio("surround", Some("eng"), 6, AudioOutputFit::Downmix);
    program.is_default = true;
    program.role = AudioTrackRole::Unknown;
    let mut stereo = audio("stereo", Some("en"), 2, AudioOutputFit::Native);
    stereo.role = AudioTrackRole::Unknown;
    input.current_audio_id = Some(stereo.id.clone());
    input.audio = vec![stereo, program];
    for preference in [None, Some("en"), Some("en-US"), Some("fr")] {
        input.preferred_language = preference.map(str::to_owned);
        let choice = select_tracks(input.clone());
        assert_eq!(choice.audio_id.as_deref(), Some("surround"));
        input.audio.reverse();
        assert_eq!(select_tracks(input.clone()), choice);
    }
    input.manual_audio_language = Some("eng".into());
    assert_eq!(
        select_tracks(input.clone()).audio_id.as_deref(),
        Some("surround")
    );
    input.manual_audio_id = Some("stereo".into());
    assert_eq!(
        select_tracks(input.clone()).audio_id.as_deref(),
        Some("stereo")
    );
    input.manual_audio_id = None;
    input.audio[1].playable = false;
    assert_eq!(
        select_tracks(input.clone()).audio_id.as_deref(),
        Some("stereo")
    );
    input.audio[1].playable = true;
    input.audio[0].role = AudioTrackRole::Main;
    assert_eq!(
        select_tracks(input.clone()).audio_id.as_deref(),
        Some("stereo")
    );
    input.audio[1].output_fit = AudioOutputFit::Native;
    assert_eq!(select_tracks(input).audio_id.as_deref(), Some("surround"));
}

#[test]
fn hardware_does_not_decide_language_or_turn_a_special_track_into_a_dub() {
    let mut input = facts();
    let mut original =
        audio("original", Some("ja"), 6, AudioOutputFit::Downmix);
    original.is_default = true;
    input.audio.push(original);
    input.preferred_language = None;
    assert_eq!(
        select_tracks(input.clone()).audio_id.as_deref(),
        Some("original")
    );
    input.preferred_language = Some("en".into());
    assert_eq!(
        select_tracks(input.clone()).audio_id.as_deref(),
        Some("english")
    );
    input.audio[0].role = AudioTrackRole::Description;
    let selected = select_tracks(input.clone());
    assert_eq!(selected.audio_id.as_deref(), Some("original"));
    assert_eq!(selected.subtitle_id.as_deref(), Some("english-sub"));
    input.manual_audio_id = Some("english".into());
    assert_eq!(select_tracks(input.clone()).subtitle_id, None);
    input.manual_audio_id = None;
    input.prefer_audio_description = true;
    let selected = select_tracks(input.clone());
    assert_eq!(selected.audio_id.as_deref(), Some("english"));
    assert_eq!(selected.subtitle_id, None);
    input.manual_audio_language = Some("de".into());
    assert_eq!(
        select_tracks(input.clone()).audio_id.as_deref(),
        Some("english")
    );
    input.manual_audio_language = None;
    input.manual_audio_id = Some("original".into());
    assert_eq!(
        select_tracks(input.clone()).audio_id.as_deref(),
        Some("original")
    );
    input.manual_audio_id = None;
    input.preferred_language = Some("ja".into());
    assert_eq!(select_tracks(input).audio_id.as_deref(), Some("original"));
}

#[test]
fn accessibility_and_program_labels_require_explicit_terms() {
    for label in [
        "English Audio Description",
        "Descriptive Audio (2.0)",
        "Described Video",
        "Audio-described",
        "English [AD]",
        "English DVS",
        "Visually Impaired",
        "Audiodeskription",
        "Français - Audiodescription",
        "Audio Description - Main",
    ] {
        for reported in [AudioTrackRole::Unknown, AudioTrackRole::Main] {
            assert_eq!(
                resolve_audio_track_role(reported, Some(label)),
                AudioTrackRole::Description,
                "{label}"
            );
        }
    }
    for label in [
        "English stereo",
        "English AC-3 2.0",
        "Director's Cut",
        "Added music",
        "No audio description",
        "Without Descriptive Audio",
        "AD-free",
        "Main theme",
        "No Audio Description [AD]",
    ] {
        assert_eq!(
            resolve_audio_track_role(AudioTrackRole::Unknown, Some(label)),
            AudioTrackRole::Unknown,
            "{label}"
        );
    }
    assert_eq!(
        resolve_audio_track_role(
            AudioTrackRole::Unknown,
            Some("English Main Mix 2.0")
        ),
        AudioTrackRole::Main
    );
    assert_eq!(
        resolve_audio_track_role(AudioTrackRole::Unknown, Some("Main Stereo")),
        AudioTrackRole::Main
    );
    assert_eq!(
        resolve_audio_track_role(
            AudioTrackRole::Unknown,
            Some("Main Feature Commentary")
        ),
        AudioTrackRole::Commentary
    );
}

#[test]
fn a_matching_sample_never_overrules_a_special_role_or_title() {
    use AudioTrackRole::*;
    assert_eq!(source_audio_role(Unknown, None, false, false, true), Main);
    assert_eq!(
        source_audio_role(Main, Some("English [AD]"), false, false, true),
        Description
    );
    assert_eq!(
        source_audio_role(Main, None, false, true, true),
        Description
    );
    assert_eq!(
        source_audio_role(Description, None, false, false, true),
        Description
    );
    assert_eq!(
        source_audio_role(Unknown, Some("Commentary"), false, false, true),
        Commentary
    );
    assert_eq!(source_audio_role(Main, None, true, false, true), Commentary);
    assert_eq!(
        source_audio_role(Commentary, None, false, false, true),
        Commentary
    );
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
fn commentary_cannot_win_language_hardware_or_defaults_over_other_audio() {
    for role in [
        AudioTrackRole::Main,
        AudioTrackRole::Unknown,
        AudioTrackRole::Description,
    ] {
        let mut input = facts();
        let commentary = &mut input.audio[0];
        commentary.role = AudioTrackRole::Commentary;
        commentary.language = Some("en-US".into());
        commentary.channels = Some(8);
        commentary.output_fit = AudioOutputFit::Passthrough;
        commentary.is_default = true;
        input.current_audio_id = Some(commentary.id.clone());
        let mut program =
            audio("program", Some("ja"), 6, AudioOutputFit::Downmix);
        program.role = role;
        input.audio.push(program);
        // A portable language preference is not an explicit commentary choice.
        input.manual_audio_language = Some("en-US".into());
        let selected = select_tracks(input.clone());
        assert_eq!(selected.audio_id.as_deref(), Some("program"), "{role:?}");
        assert_eq!(selected.subtitle_id.as_deref(), Some("english-sub"));
        assert_eq!(
            selected.subtitle_reason,
            TrackSelectionReason::ForeignAudio
        );
        input.audio.reverse();
        assert_eq!(select_tracks(input.clone()), selected);
        input.manual_audio_id = Some("english".into());
        let manual = select_tracks(input);
        assert_eq!(manual.audio_id.as_deref(), Some("english"));
        assert_eq!(manual.audio_reason, TrackSelectionReason::Manual);
    }
}

#[test]
fn unavailable_alternatives_do_not_disable_the_only_playable_audio() {
    let mut input = facts();
    input.audio[0].role = AudioTrackRole::Commentary;
    let mut unsupported =
        audio("unsupported", Some("en"), 2, AudioOutputFit::Native);
    unsupported.playable = false;
    input.audio.push(unsupported);
    input
        .audio
        .push(audio("", Some("en"), 2, AudioOutputFit::Native));
    assert_eq!(
        select_tracks(input.clone()).audio_id.as_deref(),
        Some("english")
    );
    input.audio[1].playable = true;
    assert_eq!(
        select_tracks(input).audio_id.as_deref(),
        Some("unsupported")
    );
}

#[test]
fn explicit_track_labels_refine_generic_roles_without_guessing() {
    for title in [
        "Commentary",
        "Director’s COMMENTARY",
        "English (audio commentary)",
        "Cast commentaries",
        "Commentary: No Country for Old Men",
    ] {
        for reported in [AudioTrackRole::Unknown, AudioTrackRole::Main] {
            assert_eq!(
                resolve_audio_track_role(reported, Some(title)),
                AudioTrackRole::Commentary,
                "{title}"
            );
        }
    }
    for title in [
        "English 2.0",
        "Director's cut",
        "Comments",
        "Uncommentary",
        "No commentary",
        "Without audio commentary",
        "Non-commentary mix",
        "Not a commentary",
        "Commentary-free",
    ] {
        assert_eq!(
            resolve_audio_track_role(AudioTrackRole::Main, Some(title)),
            AudioTrackRole::Main,
            "{title}"
        );
    }
    assert_eq!(
        resolve_audio_track_role(
            AudioTrackRole::Commentary,
            Some("No commentary")
        ),
        AudioTrackRole::Commentary
    );
    assert_eq!(
        resolve_audio_track_role(
            AudioTrackRole::Description,
            Some("Descriptive commentary")
        ),
        AudioTrackRole::Description
    );
    assert_eq!(
        resolve_audio_track_role(AudioTrackRole::Unknown, None),
        AudioTrackRole::Unknown
    );
    assert_eq!(
        resolve_audio_track_role(
            AudioTrackRole::Unknown,
            Some(&format!("{} commentary", "x".repeat(4096)))
        ),
        AudioTrackRole::Unknown
    );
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
