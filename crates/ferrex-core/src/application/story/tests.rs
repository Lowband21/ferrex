use super::*;

mod context;

fn id(n: u64) -> Uuid {
    Uuid::from_u128(u128::from(n))
}

fn cue(start_ms: u64, end_ms: u64, text: &str) -> Cue {
    Cue {
        start_ms,
        end_ms,
        text: text.to_owned(),
    }
}

fn span(n: u64, start_ms: u64, end_ms: u64, cues: Vec<Cue>) -> Span {
    Span {
        file: id(n),
        start_ms,
        end_ms,
        cues,
    }
}

fn clip(n: u64, start_ms: u64, end_ms: u64) -> Clip {
    Clip {
        file: id(n),
        start_ms,
        end_ms,
    }
}

fn thread(query: &str) -> Mode<'_> {
    Mode::Thread { query, offset: 0 }
}

fn story() -> Vec<Span> {
    vec![
        span(
            7,
            0,
            90_000,
            vec![
                cue(3_500, 5_500, "We have to talk."),
                cue(10_000, 12_000, "Seal the BLUE envelope."),
                cue(15_000, 17_000, "If you insist."),
                cue(75_000, 76_000, "I don't know."),
            ],
        ),
        span(
            3,
            0,
            45_000,
            vec![
                cue(1_000, 2_000, "Where did you leave the envelope?"),
                cue(22_000, 24_000, "The blue envelope has arrived."),
            ],
        ),
        span(
            5,
            35_000,
            75_000,
            vec![
                cue(48_000, 50_000, "They switched the blue"),
                cue(50_300, 51_000, "envelope!"),
            ],
        ),
        span(
            1,
            0,
            100_000,
            vec![
                cue(22_000, 23_000, "We have to talk."),
                cue(26_000, 28_000, "The blue envelope?"),
                cue(28_100, 29_000, "I don't know."),
            ],
        ),
    ]
}

#[test]
fn first_and_last_setup_in_story_order_keep_each_whole_line() {
    let spans = story();
    let reel = plan(&spans, id(1), 30_000, Mode::Callback);
    // Padding would cut the lines before and after the first match.
    assert_eq!(
        reel.clips,
        [clip(7, 5_500, 15_000), clip(5, 42_600, 54_600)]
    );
    assert_eq!(reel.next_offset, None);
    let mut shuffled = spans;
    for span in &mut shuffled {
        span.cues.reverse();
        span.cues.push(span.cues[0].clone());
    }
    assert_eq!(plan(&shuffled, id(1), 30_000, Mode::Callback), reel);
}

#[test]
fn follow_every_reference_but_skip_incidental_word_matches() {
    let reel = plan(&story(), id(1), 30_000, thread(""));
    assert_eq!(
        reel.clips,
        [
            clip(7, 5_500, 15_000),
            clip(3, 16_000, 28_000),
            clip(5, 42_600, 54_600),
        ]
    );
    let explicit = plan(&story(), id(1), 30_000, thread("blue-envelope"));
    assert_eq!(explicit.clips[..3], reel.clips);
    assert_eq!(explicit.clips[3], clip(1, 18_000, 30_000));
}

#[test]
fn generic_or_unanswered_dialogue_yields_no_automatic_offer() {
    let mut spans = story();
    for words in [
        "I don't know.",
        "We HAVE to talk!",
        "What happened here?",
        "The sapphire pendulum?",
    ] {
        spans[3].cues = vec![cue(28_000, 29_000, words)];
        for mode in [Mode::Callback, thread(" ")] {
            assert_eq!(plan(&spans, id(1), 30_000, mode), Reel::default());
        }
    }
    // A viewer may still ask to follow a common line explicitly.
    let exact = plan(&spans, id(1), 30_000, thread("we have to talk"));
    assert!(!exact.clips.is_empty());
}

#[test]
fn short_name_links_without_promoting_incidental_lowercase_words() {
    let input = [
        span(1, 0, 8_000, vec![cue(2_000, 4_000, "Mara left at noon.")]),
        span(2, 0, 9_000, vec![cue(2_000, 4_000, "I left at noon.")]),
        span(3, 0, 9_000, vec![cue(2_000, 4_000, "Who was Mara?")]),
    ];
    let reel = plan(&input, id(3), 5_000, Mode::Callback);
    assert_eq!(reel.clips, [clip(1, 0, 8_000)]);
}

#[test]
fn sound_descriptions_and_theme_captions_are_only_explicit_matches() {
    let cues = vec![
        cue(1_000, 2_000, "[steel door creaks]"),
        cue(2_000, 3_000, "♪ Across distant seas ♪"),
    ];
    let spans = [span(1, 0, 7_000, cues.clone()), span(2, 0, 5_000, cues)];
    for mode in [Mode::Callback, thread("")] {
        assert!(plan(&spans, id(2), 5_000, mode).clips.is_empty());
    }
    for phrase in ["door creaks", "distant seas"] {
        assert_eq!(plan(&spans, id(2), 5_000, thread(phrase)).clips.len(), 2);
    }
}

#[test]
fn callback_requires_recent_dialogue_and_a_separate_setup() {
    let spans = [span(
        9,
        0,
        75_000,
        vec![
            cue(1_000, 2_000, "Ravenswood."),
            cue(10_000, 11_000, "Ravenswood?"),
            cue(43_000, 44_000, "Ravenswood!"),
        ],
    )];
    let at = |ms| plan(&spans, id(9), ms, Mode::Callback);
    assert!(at(12_000).clips.is_empty());
    assert_eq!(at(45_000).clips, [clip(9, 0, 15_400)]);
    assert!(at(70_000).clips.is_empty());
    assert!(plan(&spans, id(10), 0, Mode::Callback).clips.is_empty());
}

#[test]
fn changing_unplayed_dialogue_and_the_ending_cannot_change_a_plan() {
    let original = story();
    let mut changed = original.clone();
    changed[2].cues.extend([
        cue(30_000, 34_000, "Who sent the blue envelope?"),
        cue(34_999, 36_000, "The sapphire pendulum."),
        cue(74_000, 75_001, "We burnt the blue envelope."),
    ]);
    changed[3].cues.extend([
        cue(29_999, 30_001, "The sapphire pendulum."),
        cue(31_000, 33_000, "Hide the blue envelope!"),
    ]);
    changed.push(span(
        8,
        0,
        30_000,
        vec![cue(14_000, 16_000, "The blue envelope!")],
    ));
    for mode in [
        Mode::Recap,
        Mode::Callback,
        thread(""),
        thread("blue envelope"),
        thread("pendulum"),
    ] {
        assert_eq!(
            plan(&original, id(1), 30_000, mode),
            plan(&changed, id(1), 30_000, mode)
        );
    }
}

#[test]
fn a_seek_is_a_hard_boundary_for_dialogue_and_padding() {
    let spans = [
        span(1, 0, 2_000, vec![cue(1_000, 2_000, "Midnight")]),
        span(1, 2_100, 9_000, vec![cue(2_100, 3_100, "train")]),
    ];
    let at = |q| plan(&spans, id(1), 5_500, thread(q));
    assert!(at("midnight train").clips.is_empty());
    assert_eq!(at("train").clips, [clip(1, 2_100, 5_500)]);
    assert_eq!(at("midnight").clips, [clip(1, 0, 2_000)]);
}

#[test]
fn split_phrase_requires_adjacent_captions_and_bounded_context() {
    let spans = [span(
        1,
        0,
        50_000,
        vec![
            cue(1_000, 2_000, "Midnight"),
            cue(2_100, 2_800, "on the"),
            cue(3_000, 4_000, "Northern line"),
            cue(25_000, 26_000, "midnight"),
            cue(28_000, 29_000, "on the"),
            cue(29_100, 30_000, "northern line"),
        ],
    )];
    let mode = thread("midnight on the northern line");
    assert_eq!(
        plan(&spans, id(1), 50_000, mode).clips,
        [clip(1, 0, 12_000)]
    );
}

#[test]
fn repeated_prefixes_match_across_multiple_captions_in_linear_order() {
    let spans = [span(
        1,
        0,
        40_000,
        vec![
            cue(1_000, 1_500, "Tap tap tap"),
            cue(1_600, 1_900, "tap"),
            cue(2_000, 2_500, "knock."),
            cue(20_000, 21_000, "tap tap tap"),
            cue(21_500, 22_000, "knock"),
        ],
    )];
    let mode = thread("tap tap knock");
    let reel = plan(&spans, id(1), 40_000, mode);
    assert_eq!(reel.clips, [clip(1, 0, 12_000), clip(1, 14_000, 26_000)]);
}

#[test]
fn exact_search_respects_unicode_words_and_rejects_punctuation_only() {
    let spans = [span(
        1,
        0,
        80_000,
        vec![
            cue(5_000, 6_000, "A Cafeteria."),
            cue(30_000, 32_000, "Un CAFÉ, bleu."),
            cue(55_000, 56_000, "Встреча ночью."),
        ],
    )];
    let at = |q| plan(&spans, id(1), 80_000, thread(q));
    assert_eq!(at("cafe\u{301} BLEU").clips, [clip(1, 24_000, 36_000)]);
    assert_eq!(at("НОЧЬЮ").clips, [clip(1, 48_400, 60_400)]);
    assert!(at("cafe").clips.is_empty());
    assert!(at("?!").clips.is_empty());
}

#[test]
fn repeated_sequences_in_unspaced_dialogue_link_across_episodes() {
    for (then, now, query) in [
        ("他们拿走了蓝色信封。", "蓝色信封是谁的？", "蓝色信封"),
        ("あの青い封筒を見て", "青い封筒はどこだ", "青い封筒"),
        ("우린푸른봉투를찾아", "저푸른봉투는뭐야", "푸른봉투"),
        ("ตามหาจดหมายนี้", "จดหมายอยู่ไหน", "จดหมาย"),
    ] {
        let spans = [
            span(1, 0, 7_000, vec![cue(1_000, 2_000, then)]),
            span(2, 0, 7_000, vec![cue(1_000, 2_000, now)]),
        ];
        let at = |mode| plan(&spans, id(2), 5_000, mode).clips;
        assert_eq!(at(Mode::Callback), [clip(1, 0, 7_000)]);
        assert_eq!(at(thread(query)), [clip(1, 0, 7_000), clip(2, 0, 5_000)]);
    }
}

#[test]
fn short_unspaced_terms_offer_a_literal_choice_without_autoplay() {
    for (then, now, query) in [
        ("我带来了信封。", "信封呢？", "信封"),
        ("带我去图书馆。", "图书馆在哪？", "图书馆"),
        ("あの封筒を見て", "封筒はどこだ", "封筒"),
        ("우린봉투를찾아", "저봉투는뭐야", "봉투"),
    ] {
        let mut spans = [
            span(1, 0, 7_000, vec![cue(1_000, 2_000, then)]),
            span(2, 0, 7_000, vec![cue(1_000, 2_000, now)]),
        ];
        let ask = |spans: &[Span]| {
            personal_preview(spans, id(2), 5_000, Mode::Callback).unwrap_err()
        };
        assert_eq!(ask(&spans).suggestions.unwrap().phrases, [query]);
        assert_eq!(
            plan(&spans, id(2), 5_000, thread(query)).clips,
            [clip(1, 0, 7_000), clip(2, 0, 5_000)]
        );
        // Even a single missing millisecond disqualifies the whole line.
        spans[0].end_ms = 1_999;
        assert!(ask(&spans).suggestions.is_none());
    }
}

#[test]
fn a_combining_mark_stays_attached_to_its_base_letter() {
    let spans = [span(
        1,
        0,
        10_000,
        vec![
            cue(1_000, 2_000, "किताब"),
            cue(3_000, 4_000, "上のガラス"),
            cue(5_000, 6_000, "Ο ΦΑΡΟΣ"),
        ],
    )];
    let found = |q| !plan(&spans, id(1), 10_000, thread(q)).clips.is_empty();
    assert!(found("किताब"));
    assert!(!found("कतब"));
    assert!(found("カ\u{3099}ラス"));
    assert!(!found("カラス"));
    assert!(found("φαρος"));
}

#[test]
fn recap_prefers_a_setup_and_leaves_the_latest_dialogue_last() {
    let reel = plan(&story(), id(1), 30_000, Mode::Recap);
    assert_eq!(reel.clips[0].file, id(7));
    assert!(reel.clips[0].start_ms <= 10_000);
    assert!(reel.clips[0].end_ms >= 12_000);
    assert_eq!(reel.clips.last().unwrap().end_ms, 30_000);
    assert_eq!(reel.next_offset, None);
}

#[test]
fn recap_without_cues_or_current_coverage_uses_recent_played_tails() {
    let spans: Vec<_> =
        (1..=64).map(|n| span(n, 30_000, 50_000, vec![])).collect();
    let reel = plan(&spans, id(65), 0, Mode::Recap);
    let expected: Vec<_> = (53..=64).map(|n| clip(n, 42_500, 50_000)).collect();
    assert_eq!(reel.clips, expected);
    assert_eq!(reel.next_offset, None);
}

#[test]
fn a_brief_seek_preview_cannot_displace_a_silent_scene() {
    let history = [
        span(1, 4_000, 17_000, vec![]),
        span(1, 45_000, 56_000, vec![]),
        span(1, 70_000, 70_400, vec![]),
    ];
    assert_eq!(
        plan(&history, id(1), 70_400, Mode::Recap).clips,
        [clip(1, 45_000, 56_000)]
    );
    assert_eq!(
        plan(&history, id(1), 45_300, Mode::Recap).clips,
        [clip(1, 5_000, 17_000)]
    );
}

#[test]
fn pages_respect_both_budgets_without_losing_an_occurrence() {
    for (duration, page_size) in [(3_000, 12usize), (35_000, 7)] {
        let spans: Vec<_> = (1..=32)
            .map(|n| span(n, 0, duration, vec![cue(1_000, 2_000, "Lark")]))
            .collect();
        let mut offset = 0;
        let mut files = Vec::new();
        loop {
            let mode = Mode::Thread {
                query: "lark",
                offset,
            };
            let page = plan(&spans, id(33), 0, mode);
            let total: u64 =
                page.clips.iter().map(|c| c.end_ms - c.start_ms).sum();
            assert!(total <= MAX_REEL_MS);
            assert_eq!(page.clips.len(), page_size.min(32 - offset));
            files.extend(page.clips.iter().map(|c| c.file));
            let Some(next) = page.next_offset else { break };
            assert_eq!(next, files.len());
            offset = next;
        }
        assert_eq!(files, (1..=32).map(id).collect::<Vec<_>>());
    }
}

#[test]
fn malformed_and_excessive_inputs_fail_closed() {
    let repeated = span(1, 0, 60_000, vec![]);
    let empty = |input: &[Span]| {
        assert_eq!(plan(input, id(2), 0, Mode::Recap), Reel::default());
    };
    empty(&[repeated.clone(), repeated]);
    empty(&[span(1, 9, 5, vec![])]);
    empty(&[span(1, 0, 500, vec![cue(1, 2, "line"); MAX_CUES + 1])]);
    let many: Vec<_> = (1..=65).map(|i| span(i, 0, 100, vec![])).collect();
    assert_eq!(plan(&many, id(66), 0, Mode::Recap), Reel::default());
    let text = "a".repeat(MAX_QUERY_BYTES + 1);
    assert_eq!(
        plan(&story(), id(1), 30_000, thread(&text)),
        Reel::default()
    );
}

#[test]
fn diagnostic_output_omits_queries_and_subtitle_text() {
    let line = cue(0, 100, "private dialogue");
    let query = thread("private query");
    assert!(!format!("{line:?} {query:?}").contains("private"));
}

#[test]
fn an_incomplete_report_at_the_playhead_cannot_spoil_a_whole_reel() {
    // Source coverage can be longer than the part behind the playhead.
    // The encoder needs at least 100 ms and the end must never round up.
    let input = [
        span(1, 0, 4_000, vec![]),
        span(2, 2_000, 3_000, vec![cue(2_010, 2_020, "Look")]),
    ];
    let short = plan(&input, id(2), 2_099, Mode::Recap);
    assert_eq!(short.clips, [clip(1, 0, 4_000)]);
    let exact = plan(&input, id(2), 2_100, Mode::Recap);
    assert_eq!(exact.clips, [clip(1, 0, 4_000), clip(2, 2_000, 2_100)]);
}

#[test]
fn dense_repetitions_across_pages_stay_ordered_and_within_played_time() {
    let lines = (0..500)
        .map(|i| cue(i * 400, i * 400 + 300, "Blue envelope"))
        .collect();
    let input = [span(1, 0, 200_000, lines)];
    let mut offset = 0;
    let mut prior = 0;
    loop {
        let mode = Mode::Thread {
            query: "blue envelope",
            offset,
        };
        let page = plan(&input, id(1), 192_900, mode);
        assert!(!page.clips.is_empty());
        for cut in page.clips {
            assert_eq!(cut.start_ms, prior);
            assert!(cut.end_ms - cut.start_ms >= 100);
            assert!(cut.end_ms <= 192_900);
            prior = cut.end_ms;
        }
        let Some(next) = page.next_offset else { break };
        assert!(next > offset);
        offset = next;
    }
    assert_eq!(prior, 192_900);
}

#[test]
fn two_nearby_clues_can_change_order_but_one_shared_noun_cannot_explain_a_scene()
 {
    let mut input = [
        span(
            1,
            0,
            18_000,
            vec![cue(2_000, 3_500, "I left my coat at the pier.")],
        ),
        span(
            2,
            0,
            20_000,
            vec![cue(3_000, 4_000, "At the pier, whose coat was that?")],
        ),
    ];
    assert_eq!(
        plan(&input, id(2), 5_000, Mode::Callback).clips,
        [clip(1, 0, 12_000)]
    );
    for (past, now) in [
        (
            "Wait for a minute at the station.",
            "An officer of his station?",
        ),
        (
            "Mrs Rivera teaches English.",
            "Ask Eva Rivera about the deal.",
        ),
        ("The pitcher hit a home run.", "Get a pitcher of water."),
    ] {
        input[0].cues[0].text = past.to_owned();
        input[1].cues[0].text = now.to_owned();
        assert!(plan(&input, id(2), 5_000, Mode::Callback).clips.is_empty());
    }
    assert_eq!(plan(&input, id(2), 5_000, thread("pitcher")).clips.len(), 2);
}

#[test]
fn a_character_name_alone_cannot_disambiguate_several_episodes() {
    let input = [
        span(
            1,
            0,
            10_000,
            vec![cue(1_000, 2_000, "I saw Viola at the market.")],
        ),
        span(
            2,
            0,
            10_000,
            vec![cue(1_000, 2_000, "Viola is coming for lunch.")],
        ),
        span(3, 0, 10_000, vec![cue(1_000, 2_000, "Where is Viola?")]),
    ];
    assert!(plan(&input, id(3), 5_000, Mode::Callback).clips.is_empty());
    assert_eq!(plan(&input, id(3), 5_000, thread("viola")).clips.len(), 3);
}

#[test]
fn privacy_labels_are_never_evidence_of_a_shared_story() {
    let input = [
        span(
            1,
            0,
            10_000,
            vec![cue(1_000, 2_000, "Please write to [REDACTED:email]")],
        ),
        span(
            2,
            0,
            10_000,
            vec![cue(1_000, 2_000, "Message [REDACTED:email] now!")],
        ),
    ];
    assert!(threads(&input, id(2), 3_000).is_empty());
    assert!(plan(&input, id(2), 3_000, Mode::Callback).clips.is_empty());
    assert!(
        plan(&input, id(2), 3_000, thread("redacted"))
            .clips
            .is_empty()
    );
    assert_eq!(
        plan(&input, id(2), 3_000, thread("please write"))
            .clips
            .len(),
        1
    );
}

#[test]
fn skipped_dialogue_cannot_exhaust_the_selection_budget() {
    let mut input = story();
    let expected = plan(&input, id(1), 30_000, Mode::Callback);
    let labels = threads(&input, id(1), 30_000);
    input[3].cues.extend(std::iter::repeat_n(
        cue(29_900, 30_001, "The discarded ending."),
        MAX_CUES + 1,
    ));
    input.extend(std::iter::repeat_n(
        span(1, 31_000, 42_000, vec![]),
        MAX_SPANS + 1,
    ));
    assert!(!expected.clips.is_empty());
    assert_eq!(expected, plan(&input, id(1), 30_000, Mode::Callback));
    assert_eq!(labels, threads(&input, id(1), 30_000));
}

#[test]
fn evidence_distinguishes_names_from_descriptions_and_preserves_identifiers() {
    for (earlier, recent, match_expected) in [
        (
            "Find Inspector Vela after the show.",
            "Can Vela get us inside?",
            true,
        ),
        (
            "We marked them with a red star.",
            "Red Star is our new sponsor.",
            false,
        ),
        (
            "No one believed the markings were hers.",
            "The guards marked the gate.",
            false,
        ),
        (
            "We sealed every crate at the loading dock.",
            "The seals on that crate were broken.",
            true,
        ),
        (
            "There's a message in locker 17.",
            "Locker 17 has been emptied.",
            true,
        ),
        (
            "The freight is in D41 behind the counter.",
            "Where did D41 go?",
            true,
        ),
        (
            "The freight is in D41 behind the counter.",
            "Where did D42 go?",
            false,
        ),
    ] {
        let spans = [
            span(1, 0, 9_000, vec![cue(2_000, 4_000, earlier)]),
            span(2, 0, 9_000, vec![cue(3_000, 5_000, recent)]),
        ];
        assert_eq!(
            !plan(&spans, id(2), 6_000, Mode::Callback).clips.is_empty(),
            match_expected,
            "{earlier} / {recent}"
        );
    }
}

#[test]
fn a_callback_can_follow_a_witnessed_change_of_name_once() {
    let mut chapters = [
        span(
            1,
            0,
            15_000,
            vec![cue(2_000, 3_000, "Evelyn Stone booked this compartment.")],
        ),
        span(
            2,
            0,
            15_000,
            vec![cue(2_000, 3_000, "Evelyn Stone now goes by Nora Bell.")],
        ),
        span(
            3,
            0,
            15_000,
            vec![cue(2_000, 3_000, "We are here for Nora Bell.")],
        ),
    ];
    let replay = |s: &[Span]| plan(s, id(3), 4_000, Mode::Callback).clips;
    let chain = [clip(1, 0, 12_000), clip(2, 0, 12_000)];
    assert_eq!(replay(&chapters), chain);
    // Explicit searches stay literal and include the current mention.
    assert_eq!(
        plan(&chapters, id(3), 4_000, thread("Nora Bell")).clips,
        [chain[1], clip(3, 0, 4_000)]
    );
    chapters[1].cues[0].text = "Nora Bell's real name is Evelyn Stone.".into();
    assert_eq!(replay(&chapters), chain);
    for uncertain in [
        "Evelyn Stone now goes by Nora Bell?",
        "Evelyn Stone and Nora Bell.",
        "If Evelyn Stone now goes by Nora Bell, hide.",
        "Evelyn Stone never went by Nora Bell.",
        "Evelyn Stone now goes by Nora Bell, according to the paper.",
    ] {
        chapters[1].cues[0].text = uncertain.into();
        assert_eq!(replay(&chapters), [chain[1]]);
    }
    chapters[1].cues[0].text = "Evelyn Stone now goes by Nora Bell.".into();
    chapters[0].start_ms = 2_001;
    assert_eq!(replay(&chapters), [chain[1]]);
    chapters[0].start_ms = 0;
    chapters[1].end_ms = 2_999;
    assert!(replay(&chapters).is_empty());
}

#[test]
fn a_code_name_requires_a_unique_earlier_scene_and_never_leaps_a_gap() {
    let mut chapters = [
        span(
            1,
            0,
            60_000,
            vec![cue(5_000, 6_000, "They have closed Winter Harbor.")],
        ),
        span(
            2,
            0,
            12_000,
            vec![cue(1_000, 2_000, "Larkspur is code for Winter Harbor.")],
        ),
        span(3, 0, 8_000, vec![cue(2_000, 3_000, "Take me to Larkspur.")]),
    ];
    let replay = |s: &[Span]| plan(s, id(3), 4_000, Mode::Callback).clips;
    assert_eq!(replay(&chapters), [clip(1, 0, 12_000), clip(2, 0, 12_000)]);
    chapters[0]
        .cues
        .push(cue(40_000, 42_000, "Winter Harbor is open again."));
    assert_eq!(replay(&chapters), [clip(2, 0, 12_000)]);
    chapters[0].end_ms = 40_000;
    chapters[1].cues.push(cue(
        5_000,
        6_000,
        "Larkspur is code for Black River.",
    ));
    assert_eq!(replay(&chapters), [clip(2, 0, 12_000)]);
    // The second declaration is unplayed. Nothing about its wording
    // can affect which introduction was selected.
    chapters[1].end_ms = 5_999;
    assert_eq!(replay(&chapters), [clip(1, 0, 12_000), clip(2, 0, 5_999)]);
}

#[test]
fn empty_replay_guidance_uses_only_eligible_dialogue() {
    let callback = |spans: &[Span], at| {
        select(spans, id(1), at, Mode::Callback).unwrap_err()
    };
    assert_eq!(callback(&[], 50_000), StoryMiss::NoCoverage);
    let mut past = span(
        1,
        0,
        60_000,
        vec![
            cue(49_000, 50_001, "Turn the bronze handle."),
            cue(53_000, 54_000, "We need the bronze handle again."),
        ],
    );
    let later = span(
        2,
        0,
        60_000,
        vec![cue(1_000, 2_000, "Where is the bronze handle?")],
    );
    assert_eq!(
        callback(&[past.clone(), later.clone()], 50_000),
        StoryMiss::NoDialogue
    );
    past.cues.push(cue(5_000, 6_000, "I broke my shoe."));
    assert_eq!(
        callback(&[past.clone(), later], 50_000),
        StoryMiss::NoRecentLine
    );
    assert_eq!(
        select(&[past.clone()], id(1), 50_000, thread("handle")),
        Err(StoryMiss::NoMatch)
    );
    assert_eq!(callback(&[past], 50_001), StoryMiss::NoMatch);
}

#[test]
fn a_miss_can_offer_literal_mentions_without_guessing_or_exposing_a_gap() {
    let mut spans = [
        span(
            1,
            0,
            9_000,
            vec![
                cue(2_000, 3_500, "Hide the telescope."),
                cue(8_000, 9_001, "Leave the bicycle at the station."),
            ],
        ),
        span(
            2,
            0,
            20_000,
            vec![
                cue(1_000, 2_000, "Can you fix the bicycle?"),
                cue(4_000, 6_000, "I lent him the telescope."),
                cue(6_050, 7_000, "Hide the telescope."),
            ],
        ),
        span(3, 0, 10_000, vec![cue(3_000, 5_000, "A bicycle.")]),
    ];
    let choices = |s: &[Span]| {
        personal_preview(s, id(2), 6_200, Mode::Callback).unwrap_err()
    };
    let miss = choices(&spans);
    assert_eq!(miss.reason, StoryMiss::NoMatch);
    let offered = miss.suggestions.as_ref().unwrap();
    assert_eq!(offered.phrases, ["telescope"]);
    assert!(!format!("{miss:?}").contains("telescope"));
    assert_eq!(
        plan(&spans, id(2), 6_200, thread(&offered.phrases[0]))
            .clips
            .len(),
        2
    );
    spans[0].cues.pop();
    spans[1].cues.pop();
    assert_eq!(choices(&spans[..2]), miss);
    assert!(
        personal_preview(&spans, id(2), 6_200, thread("x"))
            .unwrap_err()
            .suggestions
            .is_none()
    );
    spans[0].end_ms = 3_499;
    assert!(choices(&spans).suggestions.is_none());
}

#[test]
fn a_second_short_clue_can_refer_to_a_specific_item_in_a_different_turn() {
    let history = [
        span(
            1,
            0,
            9_000,
            vec![
                cue(1_000, 2_000, "I left a key."),
                cue(2_200, 3_000, "Check the desk."),
            ],
        ),
        span(
            2,
            0,
            9_000,
            vec![
                cue(1_000, 2_000, "They moved the desk."),
                cue(2_200, 3_000, "Where is the key?"),
            ],
        ),
    ];
    assert_eq!(
        plan(&history, id(2), 4_000, Mode::Callback).clips,
        [clip(1, 0, 9_000)]
    );
}

#[test]
fn a_question_and_an_answer_can_recall_a_shared_exchange() {
    let mut input = [
        span(
            1,
            0,
            16_000,
            vec![
                cue(2_000, 3_500, "Is the aviary open?"),
                cue(3_800, 5_000, "Only for the beekeeper."),
            ],
        ),
        span(
            2,
            0,
            12_000,
            vec![cue(3_000, 4_000, "What about the beekeeper?")],
        ),
        span(
            3,
            0,
            20_000,
            vec![
                cue(3_000, 4_000, "Did you invite the beekeeper?"),
                cue(4_200, 5_500, "She has to unlock the aviary."),
            ],
        ),
    ];
    let replay = |s: &[Span]| plan(s, id(3), 6_000, Mode::Callback).clips;
    assert_eq!(replay(&input), [clip(1, 0, 12_000)]);
    // Both sides need adjacent dialogue. A clipped reply, a long pause,
    // a second equally persuasive setup and an unseen cue all invalidate it.
    input[0].end_ms = 4_999;
    assert!(replay(&input).is_empty());
    input[0].end_ms = 16_000;
    input[0].cues[1] = cue(9_000, 10_000, "Only for the beekeeper.");
    assert!(replay(&input).is_empty());
    input[0].cues[1] = cue(3_800, 5_000, "Only for the beekeeper.");
    input[1].cues.push(cue(4_100, 4_500, "At the aviary."));
    assert!(replay(&input).is_empty());
    input[1].cues.pop();
    input[2].cues[1].end_ms = 6_001;
    assert!(replay(&input).is_empty());
}

#[test]
fn specific_references_are_stronger_than_a_shared_time_or_greeting() {
    for (a, b, expected) in [
        (
            "We will open on Tuesday evening.",
            "On Tuesday evening they released the results.",
            false,
        ),
        (
            "You have three hours.",
            "The next bus leaves in three hours.",
            false,
        ),
        (
            "Good luck at school, Sam.",
            "Please pass the pepper, Sam.",
            false,
        ),
        (
            "Hide that umbrella.",
            "Where did you put the umbrella?",
            true,
        ),
        ("Buy an umbrella.", "I need an umbrella.", false),
        ("Buy an umbrella.", "Fold that umbrella.", false),
        ("We have one cylinder.", "Save that cylinder.", true),
        ("Look in 7Q.", "Did anyone open 7Q?", true),
        ("Look in 7Q.", "Did anyone open Q7?", false),
    ] {
        let spans = [
            span(1, 0, 9_000, vec![cue(2_000, 4_000, a)]),
            span(2, 0, 9_000, vec![cue(3_000, 5_000, b)]),
        ];
        assert_eq!(
            !plan(&spans, id(2), 6_000, Mode::Callback).clips.is_empty(),
            expected,
            "{a} / {b}"
        );
    }
}

#[test]
fn a_recent_distinctive_pair_wins_but_does_not_hide_the_previous_exchange_on_a_miss()
 {
    let earliest = span(
        1,
        0,
        20_000,
        vec![cue(2_000, 4_000, "Seal the blue envelope.")],
    );
    let later = span(
        2,
        0,
        20_000,
        vec![cue(1_000, 3_500, "I sold the copper locket.")],
    );
    let current = span(
        3,
        0,
        10_000,
        vec![
            cue(1_000, 3_000, "You kept the blue envelope?"),
            cue(4_000, 6_000, "I kept the copper locket."),
        ],
    );
    let mut input = [earliest, later, current];
    let replay = |input: &[Span]| {
        plan(input, id(3), 6_100, Mode::Callback)
            .clips
            .into_iter()
            .map(|clip| clip.file)
            .collect::<Vec<_>>()
    };
    assert_eq!(replay(&input), [id(2)]);
    input[2].cues[1].text = "I kept the brass key.".into();
    assert_eq!(replay(&input), [id(1)]);
    input[2].cues[1].text = "I kept the copper lockets.".into();
    assert_eq!(replay(&input), [id(2)]);
    input[2].cues[1].text = "I kept the coppersmith's padlock.".into();
    assert_eq!(replay(&input), [id(1)]);
}

#[test]
fn every_edge_of_a_skipped_exchange_and_rewatch_hides_the_same_material_as_removing_it()
 {
    // The viewer has been past the playhead before. Slide a one millisecond
    // hole across the original exchange and move the rewatch clock to
    // either side of the new line. Compare every surface with a reference
    // input that never had the other dialogue.
    let earlier = vec![
        cue(500, 1_500, "Try the blue envelope."),
        cue(1_700, 2_900, "Deliver it to Evelyn Stone."),
        cue(3_700, 4_300, "There is only one brass key."),
    ];
    let later = vec![
        cue(600, 1_200, "Evelyn Stone now goes by Nora Bell."),
        cue(1_250, 2_300, "Who sent Nora Bell the blue envelope?"),
        cue(3_800, 4_500, "The key was inside."),
    ];
    let edges = |lines: &[Cue]| {
        lines
            .iter()
            .flat_map(|line| [line.start_ms, line.end_ms])
            .flat_map(|time| [time - 1, time, time + 1])
            .collect::<Vec<_>>()
    };
    for gap in edges(&earlier) {
        for at in edges(&later) {
            let input = [
                span(1, 0, gap, earlier.clone()),
                span(1, gap + 1, 5_000, earlier.clone()),
                span(2, 0, 5_000, later.clone()),
            ];
            let mut reference = input.clone();
            for part in &mut reference {
                if part.file == id(2) {
                    part.end_ms = at;
                }
                part.cues.retain(|line| {
                    part.start_ms <= line.start_ms && line.end_ms <= part.end_ms
                });
            }
            assert_eq!(
                threads(&input, id(2), at),
                threads(&reference, id(2), at)
            );
            for mode in [
                Mode::Callback,
                Mode::Recap,
                thread(""),
                thread("blue envelope"),
                Mode::Thread {
                    query: "Evelyn Stone",
                    offset: 1,
                },
            ] {
                let result = select(&input, id(2), at, mode);
                assert_eq!(
                    result,
                    select(&reference, id(2), at, mode),
                    "{mode:?} {gap} {at}"
                );
                for clip in result.into_iter().flat_map(|reel| reel.clips) {
                    assert!(reference.iter().any(|seen| seen.file
                        == clip.file
                        && seen.start_ms <= clip.start_ms
                        && clip.start_ms < clip.end_ms
                        && clip.end_ms <= seen.end_ms));
                }
            }
        }
    }
}

#[test]
fn speaking_to_a_person_is_different_from_asking_about_them() {
    for current in [
        "Will you take the wheel, Petra?",
        "Petra, will you take the wheel?",
        "Will you, Petra, take the wheel?",
        "Will you take the wheel，Petra?",
        "Will you take the wheel، Petra?",
    ] {
        let mut scenes = [
            span(
                1,
                0,
                10_000,
                vec![cue(3_000, 4_000, "Petra can mend the wheel.")],
            ),
            span(2, 0, 10_000, vec![cue(3_000, 4_000, current)]),
        ];
        // Even the connection to the noun in this exchange is uncertain.
        assert!(
            plan(&scenes, id(2), 6_000, Mode::Callback).clips.is_empty(),
            "{current}"
        );
        assert_eq!(plan(&scenes, id(2), 6_000, thread("Petra")).clips.len(), 2);
        for question in ["Petra?", "Who is Petra?"] {
            scenes[1].cues[0].text = question.into();
            assert_eq!(
                plan(&scenes, id(2), 6_000, Mode::Callback).clips,
                [clip(1, 0, 10_000)]
            );
        }
    }
}

#[test]
fn incidental_details_in_different_phrases_do_not_make_a_callback() {
    for (a, b) in [
        (
            "There's a silver ring by the door.",
            "A silver coin fell into the ring.",
        ),
        (
            "Are you taking this bicycle?",
            "Can anyone repair the bicycle?",
        ),
        ("My jacket is in the kitchen.", "Do you like my jacket?"),
    ] {
        let scenes = [
            span(1, 0, 10_000, vec![cue(2_000, 4_000, a)]),
            span(2, 0, 10_000, vec![cue(2_000, 4_000, b)]),
        ];
        assert!(
            plan(&scenes, id(2), 6_000, Mode::Callback).clips.is_empty(),
            "{a} / {b}"
        );
    }
}

#[test]
fn a_movie_recap_can_trace_a_series_of_different_setups() {
    let mut movie = span(
        1,
        0,
        600_000,
        vec![
            cue(
                8_000,
                10_000,
                "That freight tunnel runs below the hospital.",
            ),
            cue(143_000, 145_000, "The freight tunnel?"),
            cue(145_300, 146_000, "Only with the brass token."),
            cue(
                269_000,
                271_000,
                "The brass token is inside the carved bird.",
            ),
            cue(376_000, 377_000, "She gave me the carved bird."),
            cue(377_100, 378_000, "Take it to the night porter."),
            cue(484_000, 486_000, "Is the night porter still here?"),
            cue(
                502_000,
                504_000,
                "I have the carved bird and the brass token.",
            ),
        ],
    );
    let reminder = |file: &Span| {
        plan(std::slice::from_ref(file), id(1), 488_000, Mode::Recap)
    };
    let reel = reminder(&movie);
    let contains = |clip: &Clip, at| clip.start_ms <= at && at < clip.end_ms;
    assert_eq!(reel.clips.len(), 5, "{reel:?}");
    assert!(
        reel.clips
            .iter()
            .zip([8_500, 144_000, 270_000, 377_500, 485_000])
            .all(|(clip, at)| contains(clip, at))
    );
    assert!(reel.next_offset.is_none());
    movie.cues.pop();
    assert_eq!(reel, reminder(&movie));
    // An unseen portion removes the bridge, including the two things
    // it connected. A later unplayed mention cannot replace it.
    let mut before = movie.clone();
    before.end_ms = 270_900;
    movie.start_ms = 271_100;
    let skipped = plan(&[before, movie], id(1), 488_000, Mode::Recap);
    assert_eq!(skipped.clips, &reel.clips[3..]);
}

#[test]
fn a_refrain_and_a_second_possible_setup_do_not_extend_the_recap() {
    let history = [span(
        1,
        0,
        750_000,
        vec![
            cue(10_000, 12_000, "I'll buy the circus tickets."),
            cue(130_000, 132_000, "We lost the circus tickets."),
            cue(230_000, 232_000, "Wake the night porter."),
            cue(450_000, 452_000, "Ask the night porter for circus tickets."),
            cue(650_000, 652_000, "Did the night porter leave?"),
        ],
    )];
    let reel = plan(&history, id(1), 660_000, Mode::Recap);
    assert_eq!(reel.clips.len(), 2, "{reel:?}");
    assert!(reel.clips[0].start_ms > 430_000);
}

#[test]
fn who_is_replays_a_unique_introduction_even_after_many_mentions() {
    let mut history = vec![
        span(
            1,
            0,
            50_000,
            vec![cue(3_000, 4_000, "Has anyone seen Alma?")],
        ),
        span(
            2,
            0,
            20_000,
            vec![cue(3_000, 4_000, "My name is Alma Reed.")],
        ),
    ];
    for n in 3..=44 {
        history.push(span(
            n,
            0,
            50_000,
            vec![cue(3_000, 4_000, "Alma took the stairs.")],
        ));
    }
    history.push(span(
        45,
        0,
        50_000,
        vec![
            cue(1_000, 2_000, "Who is Alma again?"),
            cue(4_000, 5_000, "This is Alma Swift."),
        ],
    ));
    let callback =
        |spans: &[Span]| plan(spans, id(45), 4_999, Mode::Callback).clips;
    for task in [
        "Who is Alma again?",
        "Who’s Alma?",
        "Who was Alma Reed?",
        "Do you remember Alma?",
    ] {
        history.last_mut().unwrap().cues[0].text = task.into();
        assert_eq!(callback(&history), [clip(2, 0, 12_000)], "{task}");
    }
    // An explicit search still includes casual mentions.
    let thread = plan(&history, id(45), 4_999, thread("Alma"));
    assert_eq!(thread.clips[0].file, id(1));
    assert!(thread.next_offset.is_some());
    history[0].cues.push(cue(8_000, 9_000, "Meet Alma Swift."));
    assert!(callback(&history).is_empty());
    history.last_mut().unwrap().cues[0].text =
        "Who exactly is Alma Reed?".into();
    assert_eq!(callback(&history), [clip(2, 0, 12_000)]);
    history.last_mut().unwrap().cues[0].text = "Who is Alma?".into();
    history[0].end_ms = 8_999;
    assert_eq!(callback(&history), [clip(2, 0, 12_000)]);
    history[1].start_ms = 3_001;
    assert!(callback(&history).is_empty());
}

#[test]
fn questions_and_possessives_are_not_introductions() {
    let mut history = [
        span(1, 0, 20_000, vec![cue(3_000, 4_000, "Is Alma working?")]),
        span(2, 0, 20_000, vec![cue(3_000, 4_000, "Alma is here.")]),
        span(4, 0, 20_000, vec![cue(3_000, 4_000, "Tell Alma about it.")]),
        span(3, 0, 20_000, vec![cue(3_000, 4_000, "Who's Alma?")]),
    ];
    for text in [
        "This is Alma's ticket.",
        "Meet Alma at the ferry.",
        "I am Alma?",
        "If this is Alma, leave.",
        "I am not Alma.",
    ] {
        history[0].cues[0].text = text.into();
        assert!(
            plan(&history, id(3), 5_000, Mode::Callback)
                .clips
                .is_empty(),
            "{text}"
        );
    }
    for text in [
        "This is Alma.",
        "I'm Alma.",
        "Please meet Alma.",
        "My name’s Alma.",
    ] {
        history[0].cues[0].text = text.into();
        assert_eq!(
            plan(&history, id(3), 5_000, Mode::Callback).clips,
            [clip(1, 0, 12_000)],
            "{text}"
        );
    }
}

#[test]
fn competing_introductions_and_name_only_hits_in_one_movie_stay_quiet() {
    let mut story = [span(
        1,
        0,
        150_000,
        vec![
            cue(3_000, 4_000, "Meet Alma Reed."),
            cue(6_000, 7_000, "This is Alma Swift."),
            cue(120_000, 121_000, "Who is Alma?"),
        ],
    )];
    assert!(
        plan(&story, id(1), 122_000, Mode::Callback)
            .clips
            .is_empty()
    );
    story[0].cues[0] = cue(3_000, 4_000, "Tell Alma to wait.");
    story[0].cues[1] = cue(60_000, 61_000, "Alma took the stairs.");
    assert!(
        plan(&story, id(1), 122_000, Mode::Callback)
            .clips
            .is_empty()
    );
    assert_eq!(plan(&story, id(1), 122_000, thread("Alma")).clips.len(), 3);
}

#[test]
fn a_sentence_break_between_speakers_does_not_make_a_phrase() {
    let mut history = [
        span(
            1,
            0,
            20_000,
            vec![
                cue(1_000, 2_000, "We've emptied the tank."),
                cue(2_100, 3_000, "Roll the carpet up."),
            ],
        ),
        span(
            2,
            0,
            20_000,
            vec![
                cue(1_000, 2_000, "Do you drive a tank?”"),
                cue(2_100, 3_000, "Roll the dice."),
            ],
        ),
    ];
    assert!(
        plan(&history, id(2), 5_000, Mode::Callback)
            .clips
            .is_empty()
    );
    assert!(
        !threads(&history, id(2), 5_000)
            .iter()
            .any(|s| s == "tank roll")
    );
    assert_eq!(
        plan(&history, id(2), 5_000, thread("tank roll"))
            .clips
            .len(),
        2
    );
    // A phrase wrapped onto another subtitle still works.
    history[0].cues[0].text = "Buy the plum".into();
    history[0].cues[1].text = "roll at the stall.".into();
    history[1].cues[0].text = "I lost the plum".into();
    history[1].cues[1].text = "roll on the way home!".into();
    assert_eq!(
        plan(&history, id(2), 5_000, Mode::Callback).clips,
        [clip(1, 0, 12_000)]
    );
}
