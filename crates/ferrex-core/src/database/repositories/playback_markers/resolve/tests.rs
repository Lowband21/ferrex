use super::*;

const D: u64 = 7_200_000;

fn segment(kind: Kind, start_ms: u64, end_ms: u64) -> Segment {
    Segment {
        kind,
        start_ms,
        end_ms,
    }
}

fn cues(segments: &[Segment], warning: bool) -> PlaybackCues {
    let file = Uuid::new_v4();
    let answer = compile(file, D, segments, None, &[]).bind(
        file,
        Uuid::new_v4(),
        D,
        &MarkerPolicy::default(),
        0.95,
        warning,
        None,
    );
    assert!(answer.valid_for(file, None));
    answer
}

#[test]
fn two_rolls_and_a_scene_in_the_last_minute() {
    let answer = cues(
        &[
            segment(Kind::Credits, 6_600_000, 6_900_000),
            segment(Kind::ExtraScene, 6_900_000, 6_930_000),
            segment(Kind::Credits, 6_930_000, 7_165_000),
            segment(Kind::ExtraScene, 7_165_000, 7_185_000),
            segment(Kind::Credits, 7_185_000, D),
        ],
        false,
    );
    assert_eq!(answer.first_credits_ms, Some(6_600_000));
    assert_eq!(answer.finish_at_ms, Some(7_185_000));
    assert_eq!(answer.offers.len(), 2);
    assert_eq!(answer.scenes.len(), 2);
    for (o, s) in answer.offers.iter().zip(&answer.scenes) {
        assert!(o.scene && !o.automatic);
        assert_eq!(o.to_ms, s.target_ms);
        assert_eq!(o.to_ms, s.onset_ms - 800);
        assert_eq!(o.until_ms, s.target_ms - 2_000);
    }
}

#[test]
fn roll_requires_a_continuous_tail_and_no_warning() {
    let full = segment(Kind::Credits, 6_600_000, D);
    assert_eq!(cues(&[full], false).finish_at_ms, Some(6_600_000));
    assert_eq!(cues(&[full], true).finish_at_ms, None);
    assert!(cues(&[full], true).scene_hint);
    assert_eq!(
        cues(&[segment(Kind::Credits, 7_000_000, D)], false).finish_at_ms,
        Some(6_840_000)
    );
    assert_eq!(
        cues(&[segment(Kind::Credits, 5_000_000, D)], false).finish_at_ms,
        None
    );
    assert_eq!(
        cues(&[segment(Kind::Credits, 6_600_000, D - 1)], false).finish_at_ms,
        None
    );
    let preview = segment(Kind::Preview, D - 60_000, D);
    for gap in [0, 1] {
        let roll = segment(Kind::Credits, 6_600_000, preview.start_ms - gap);
        let answer = cues(&[roll, preview], false);
        assert_eq!(answer.finish_at_ms, (gap == 0).then_some(6_600_000));
        assert!(answer.offers.is_empty());
    }
}

#[test]
fn a_destination_does_not_prove_a_jump() {
    let scene = segment(Kind::ExtraScene, 7_100_000, D);
    let answer = cues(
        &[segment(Kind::Credits, 6_600_000, 7_099_999), scene],
        false,
    );
    assert_eq!(answer.finish_at_ms, Some(D));
    assert!(answer.offers.is_empty());
    assert_eq!(answer.scenes[0].target_ms, 7_099_200);
    assert_eq!(
        cues(&[segment(Kind::ExtraScene, 6_500_000, 6_505_000)], false)
            .finish_at_ms,
        Some(6_840_000)
    );
}

#[test]
fn invalid_maps_never_cover_unknown_content_or_overlap_a_scene() {
    let mut map = MarkerMap {
        segments: vec![
            segment(Kind::ExtraScene, 6_800_000, 6_810_000),
            segment(Kind::Credits, 6_810_000, D),
        ],
        finish_at_ms: Some(6_809_999),
    };
    assert!(!valid(&map, D));
    map.finish_at_ms = Some(6_810_000);
    assert!(valid(&map, D));
    map.segments[1].start_ms += 1;
    assert!(!valid(&map, D));
    map.segments[1].start_ms -= 2;
    assert!(!valid(&map, D));
    map.segments[1].start_ms += 1;
    map.segments[1].end_ms += 1;
    assert!(!valid(&map, D));
}

#[test]
fn saved_empty_suppresses_and_reviewed_tail_can_move_earlier() {
    let named = [segment(Kind::Credits, 6_600_000, D)];
    let file = Uuid::new_v4();
    let apply = |map: &MarkerMap| {
        compile(file, D, &named, Some(map), &[]).bind(
            file,
            Uuid::new_v4(),
            D,
            &MarkerPolicy::default(),
            0.95,
            true,
            None,
        )
    };
    assert_eq!(apply(&MarkerMap::default()).finish_at_ms, None);
    let reviewed = MarkerMap {
        segments: vec![
            segment(Kind::ExtraScene, 6_500_000, 6_505_000),
            segment(Kind::Credits, 6_505_000, D),
        ],
        finish_at_ms: Some(6_505_000),
    };
    assert!(valid(&reviewed, D));
    assert_eq!(apply(&reviewed).finish_at_ms, reviewed.finish_at_ms);
}

#[test]
fn match_the_whole_normalized_label_in_context() {
    for (name, movie, series) in [
        (
            "After Credits Scene",
            Some(Kind::ExtraScene),
            Some(Kind::ExtraScene),
        ),
        (
            "Mid–Credits Scene",
            Some(Kind::ExtraScene),
            Some(Kind::ExtraScene),
        ),
        (" ＥＤ ", None, Some(Kind::Ending)),
        ("Ending", None, Some(Kind::Ending)),
        ("Credits where due", None, None),
        ("エンドロール", Some(Kind::Credits), Some(Kind::Credits)),
        ("End Titles", Some(Kind::Credits), Some(Kind::Credits)),
    ] {
        let chapter = Chapter {
            start_ms: D - 90_000,
            end_ms: D,
            title: name.into(),
        };
        let labels = normalize(&[chapter], D).unwrap();
        assert_eq!(classify(&labels[0], false, D), movie);
        assert_eq!(classify(&labels[0], true, D), series);
    }
    for name in ["Grand opening", "Opening statement", "Opening"] {
        let label = Label {
            name: name.to_lowercase(),
            start: 0,
            end: 90_000,
        };
        assert_eq!(classify(&label, false, D), None);
        assert_eq!(
            classify(&label, true, D),
            (name == "Opening").then_some(Kind::Opening)
        );
    }
    assert!(
        normalize(
            &[Chapter {
                start_ms: D - 1,
                end_ms: D + 1,
                title: "Credits".into()
            }],
            D
        )
        .is_none()
    );
}

#[test]
fn intro_and_cold_open_cannot_create_a_second_skip_before_the_theme() {
    for (title, length, expected) in [
        (" ＯＰ #2 ", 90_000, 1),
        ("Opening Titles", 18_000, 1),
        ("オープニング", 18_000, 0),
    ] {
        let chapters = [
            Chapter {
                start_ms: 0,
                end_ms: 30_000,
                title: "Intro".into(),
            },
            Chapter {
                start_ms: 30_000,
                end_ms: 30_000 + length,
                title: title.into(),
            },
        ];
        let labels = normalize(&chapters, D).unwrap();
        let marks = recognize(&labels, true, D);
        assert_eq!(marks[0], segment(Kind::Protected, 0, 30_000));
        let answer = cues(&marks, false);
        assert_eq!(answer.offers.len(), expected);
        for o in answer.offers {
            assert_eq!(o.from_ms, 30_000 + CUE_GUARD_MS);
            assert_eq!(o.to_ms, 30_000 + length - CUE_GUARD_MS);
        }
    }
    let label = Label {
        start: 0,
        end: 30_000,
        name: "intro".into(),
    };
    let marks = recognize(std::slice::from_ref(&label), true, D);
    assert_eq!(marks, [segment(Kind::Opening, 0, 30_000)]);
    let cold = Label {
        name: "cold open".into(),
        ..label
    };
    let marks = recognize(&[cold], true, D);
    assert_eq!(marks, [segment(Kind::Protected, 0, 30_000)]);
    assert!(cues(&marks, false).offers.is_empty());
}

#[test]
fn an_early_heading_cannot_authorize_skipping_most_of_a_short_file() {
    for title in ["opening credits", "intro", "recap", "op"] {
        let label = Label {
            name: title.into(),
            start: 0,
            end: 90_000,
        };
        assert!(recognize(&[label], true, 120_000).is_empty());
    }
}

#[test]
fn a_possible_early_line_inside_the_landing_guard_blocks_a_credit_skip() {
    let file = Uuid::new_v4();
    let onset = 7_150_000;
    let marks = [
        segment(Kind::Credits, 6_800_000, onset),
        segment(Kind::ExtraScene, onset, D),
    ];
    for (lead, offers) in [(0, 1), (1, 0), (700, 0), (800, 0)] {
        let hint = Suggestion {
            segment: segment(Kind::ExtraScene, onset - lead, D),
            evidence: Evidence::Interruption,
            safe: None,
            theme_id: None,
            video: 0,
            audio: Some(1),
        };
        let route = compile(file, D, &marks, None, &[hint]);
        assert_eq!(route.offers.len(), offers);
        assert_eq!(route.scenes.len(), 1);
    }
}

#[test]
fn a_possible_line_already_in_progress_cannot_be_cut_off_by_scene_replay() {
    let file = Uuid::new_v4();
    let onset = 7_150_000;
    let marks = [
        segment(Kind::Credits, 6_800_000, onset),
        segment(Kind::ExtraScene, onset, D),
    ];
    for evidence in [Evidence::Interruption, Evidence::Uncertain] {
        let hint = Suggestion {
            segment: segment(Kind::ExtraScene, onset - 1500, onset + 500),
            evidence,
            safe: None,
            theme_id: None,
            video: 0,
            audio: Some(1),
        };
        let plan = |map: Option<&MarkerMap>| {
            compile(file, D, &marks, map, std::slice::from_ref(&hint)).bind(
                file,
                Uuid::new_v4(),
                D,
                &MarkerPolicy::default(),
                0.95,
                false,
                None,
            )
        };
        let inherited = plan(None);
        assert!(inherited.valid_for(file, None));
        assert!(inherited.offers.is_empty() && inherited.scenes.is_empty());
        assert_eq!(inherited.finish_at_ms, Some(D));
        // The editor can explicitly check and correct both boundaries.
        let corrected = MarkerMap {
            segments: vec![
                segment(Kind::Credits, 6_800_000, onset - 1500),
                segment(Kind::ExtraScene, onset - 1500, D),
            ],
            finish_at_ms: None,
        };
        let fixed = plan(Some(&corrected));
        assert!(fixed.valid_for(file, None));
        assert_eq!(fixed.offers[0].to_ms, onset - 1500 - CUE_GUARD_MS);
        assert_eq!(fixed.scenes[0].target_ms, fixed.offers[0].to_ms);
    }
}

#[test]
fn a_live_approved_example_is_required_for_template_offers() {
    let file = Uuid::new_v4();
    let id = Uuid::new_v4();
    let hint = Suggestion {
        segment: segment(Kind::Opening, 4_000, 94_000),
        evidence: Evidence::Template,
        safe: Some([5_000, 93_000]),
        theme_id: Some(id),
        video: 0,
        audio: Some(1),
    };
    let apply = |approved, use_templates| {
        compile(file, D, &[], None, std::slice::from_ref(&hint)).bind(
            file,
            Uuid::new_v4(),
            D,
            &MarkerPolicy {
                use_templates,
                ..Default::default()
            },
            0.95,
            false,
            approved,
        )
    };
    assert!(apply(None, true).offers.is_empty());
    assert!(apply(Some(id), false).offers.is_empty());
    assert!(apply(Some(Uuid::new_v4()), true).offers.is_empty());
    let o = &apply(Some(id), true).offers[0];
    assert_eq!((o.from_ms, o.to_ms), (5_000, 93_000));
    assert!(o.automatic);
    for protected in [
        segment(Kind::Protected, 0, 4_201),
        segment(Kind::Protected, 93_799, 94_000),
    ] {
        let proposal =
            compile(file, D, &[protected], None, std::slice::from_ref(&hint));
        assert!(proposal.template.is_none());
    }
    for range in [[4000, 93_000], [5000, 93_201]] {
        let mut unsafe_hint = hint.clone();
        unsafe_hint.safe = Some(range);
        let proposed = compile(file, D, &[], None, &[unsafe_hint]);
        assert!(proposed.template.is_none());
    }
}

#[test]
fn a_possible_scene_vetoes_a_jump_without_inventing_a_destination() {
    let file = Uuid::new_v4();
    let hint = Suggestion {
        segment: segment(Kind::Protected, 6_805_000, 6_805_100),
        evidence: Evidence::Uncertain,
        safe: None,
        theme_id: None,
        video: 0,
        audio: Some(1),
    };
    let bind = |marks: &[Segment]| {
        compile(file, D, marks, None, std::slice::from_ref(&hint)).bind(
            file,
            Uuid::new_v4(),
            D,
            &MarkerPolicy::default(),
            0.95,
            false,
            None,
        )
    };
    let full = bind(&[segment(Kind::Credits, 6_600_000, D)]);
    assert_eq!(full.finish_at_ms, None);
    assert!(full.scenes.is_empty());
    let interrupted = bind(&[
        segment(Kind::Credits, 6_600_000, 7_100_000),
        segment(Kind::ExtraScene, 7_100_000, 7_150_000),
    ]);
    assert!(interrupted.offers.is_empty());
    assert_eq!(interrupted.scenes.len(), 1);
    assert_eq!(interrupted.finish_at_ms, Some(7_150_000));
}

#[test]
fn numbered_tags_and_short_episode_intros_must_still_be_explicit() {
    let film = [
        Chapter {
            start_ms: 6_600_000,
            end_ms: 6_900_000,
            title: "Credits Part 1".into(),
        },
        Chapter {
            start_ms: 6_900_000,
            end_ms: 6_930_000,
            title: "Mid-Credits Scene #1".into(),
        },
        Chapter {
            start_ms: 6_930_000,
            end_ms: 7_165_000,
            title: "Credits Part 2".into(),
        },
        Chapter {
            start_ms: 7_165_000,
            end_ms: D,
            title: "Post Credits Scene 02".into(),
        },
    ];
    let labels = normalize(&film, D).unwrap();
    let answer = cues(&recognize(&labels, false, D), false);
    assert_eq!(answer.scenes.len(), 2);
    assert_eq!(answer.offers.len(), 2);
    assert_eq!(answer.finish_at_ms, Some(D));
    for name in [
        "Post Credits Scene commentary",
        "Credits 2001",
        "No Stinger",
        "Intro",
    ] {
        let label = Label {
            start: D - 18_000,
            end: D,
            name: name.to_lowercase(),
        };
        assert_eq!(classify(&label, false, D), None);
    }
    let label = Label {
        start: 10_000,
        end: 28_000,
        name: "intro".into(),
    };
    assert_eq!(classify(&label, true, D), Some(Kind::Opening));
    assert_eq!(classify(&label, false, D), None);
}

#[test]
fn adjoining_credit_chapters_form_one_route_without_crossing_unknown_frames() {
    let cast = segment(Kind::Credits, 6_600_000, 6_840_000);
    let titles = segment(Kind::Credits, 6_840_000, 7_165_000);
    let tag = segment(Kind::ExtraScene, 7_165_000, D);
    let entire = cues(&[cast, titles, tag], false);
    assert_eq!(entire.offers.len(), 1);
    assert_eq!(entire.offers[0].from_ms, cast.start_ms + CUE_GUARD_MS);
    assert_eq!(entire.offers[0].to_ms, tag.start_ms - CUE_GUARD_MS);
    let earlier = Segment {
        end_ms: cast.end_ms - 1,
        ..cast
    };
    let partial = cues(&[earlier, titles, tag], false);
    assert_eq!(partial.offers[0].from_ms, titles.start_ms + CUE_GUARD_MS);
}

#[test]
fn a_generic_epilogue_needs_a_contiguous_explicit_roll() {
    let tag = Label {
        start: 7_150_000,
        end: D,
        name: "epilogue".into(),
    };
    for (title, end, count) in [
        ("Credits", tag.start, 1),
        ("Story", tag.start, 0),
        ("Credits", tag.start - 1, 0),
    ] {
        let before = Label {
            start: 6_700_000,
            end,
            name: title.to_lowercase(),
        };
        let marks = recognize(&[before, tag.clone()], false, D);
        let answer = cues(&marks, false);
        assert_eq!(answer.scenes.len(), count);
        assert_eq!(answer.offers.len(), count);
    }
}

#[test]
fn a_local_return_after_credits_may_hint_but_cannot_publish_a_jump_or_finish() {
    let file = Uuid::new_v4();
    let roll = Suggestion {
        segment: segment(Kind::Credits, 6_600_000, 7_140_000),
        evidence: Evidence::Image,
        safe: Some([6_601_000, 7_139_000]),
        theme_id: None,
        audio: Some(1),
        video: 0,
    };
    let scene = Suggestion {
        segment: segment(Kind::ExtraScene, 7_140_000, 7_180_000),
        evidence: Evidence::Interruption,
        safe: None,
        theme_id: None,
        audio: Some(1),
        video: 0,
    };
    let bind =
        |map: Option<&MarkerMap>, hints: &[Suggestion], keyword: bool| {
            compile(file, D, &[], map, hints).bind(
                file,
                Uuid::new_v4(),
                D,
                &MarkerPolicy::default(),
                0.95,
                keyword,
                None,
            )
        };
    assert!(!bind(None, std::slice::from_ref(&scene), false).scene_hint);
    let both = [roll, scene];
    let answer = bind(None, &both, false);
    assert!(answer.scene_hint);
    assert_eq!((answer.first_credits_ms, answer.finish_at_ms), (None, None));
    assert!(answer.offers.is_empty() && answer.scenes.is_empty());
    assert!(!bind(Some(&MarkerMap::default()), &both, true).scene_hint);
}
