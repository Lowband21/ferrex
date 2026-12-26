use super::*;

// Keep all disabled states in sync with the independent manual requests.
fn preview(spans: &[Span], file: u64, at: u64) -> Pause {
    let current = id(file);
    let hint = pause(spans, current, at);
    let miss = personal_preview(spans, current, at, Mode::Callback).err();
    assert_eq!(hint.callback, miss.as_ref().map(|m| m.reason));
    assert_eq!(hint.suggestions, miss.and_then(|m| m.suggestions));
    assert_eq!(
        hint.recap,
        personal_preview(spans, current, at, Mode::Recap)
            .err()
            .map(|m| m.reason)
    );
    assert_eq!(hint.thread, select(spans, current, at, thread("")).err());
    assert_eq!(hint.threads.phrases, threads(spans, current, at));
    assert!(hint.threads.valid());
    let replay = recent(spans, current, at);
    if hint.recent_ms == 0 {
        assert!(replay.is_err());
    } else {
        let reel = replay.unwrap();
        assert_eq!(reel.clips.len(), 1);
        assert_eq!(reel.next_offset, None);
        let clip = reel.clips[0];
        assert_eq!(clip.file, current);
        assert!(clip.end_ms <= at);
        assert_eq!(clip.end_ms - clip.start_ms, hint.recent_ms);
        assert!((1_000..=12_000).contains(&hint.recent_ms));
    }
    hint
}

#[test]
fn recent_replay_is_useful_from_the_first_second_without_dialogue() {
    let spans = [span(1, 0, 59_000, vec![])];
    let empty = preview(&spans, 1, 0);
    assert_eq!(empty.callback, Some(StoryMiss::NoCoverage));
    assert!(empty.line.is_none() && empty.earlier.is_none());
    assert!(empty.suggestions.is_none() && empty.threads.phrases.is_empty());
    assert_eq!(empty, preview(&[], 1, 42_000));
    assert_eq!(preview(&spans, 1, 999).recent_ms, 0);
    assert_eq!(preview(&spans, 1, 999).recap, Some(StoryMiss::NoCoverage));
    for at in [1_000, 5_000, 11_999, 12_000, 15_000] {
        let hint = preview(&spans, 1, at);
        assert_eq!(hint.recent_ms, at.min(12_000));
        assert_eq!(hint.callback, Some(StoryMiss::NoDialogue));
        assert_eq!(hint.recap, None);
        assert!(!hint.can_search);
        assert_eq!(
            recent(&spans, id(1), at).unwrap().clips,
            [clip(1, at.saturating_sub(12_000), at)]
        );
    }
}

#[test]
fn a_seek_sample_never_becomes_a_flashing_recap() {
    let spans = [span(1, 0, 900, vec![]), span(2, 8_000, 8_900, vec![])];
    assert_eq!(preview(&spans, 2, 8_900).recap, Some(StoryMiss::NoCoverage));
    let spans = [span(1, 0, 8_000, vec![]), span(2, 8_000, 8_900, vec![])];
    assert_eq!(preview(&spans, 2, 8_900).recap, None);
    let reel = personal_preview(&spans, id(2), 8_900, Mode::Recap).unwrap();
    assert_eq!(reel.clips, [clip(1, 0, 8_000)]);
}

#[test]
fn recent_replay_never_fills_a_seek_gap_or_uses_another_file() {
    let mut spans = [
        span(1, 0, 110_000, vec![]),
        span(2, 0, 50_000, vec![]),
        span(2, 50_001, 54_000, vec![]),
        span(2, 54_000, 56_000, vec![]),
    ];
    assert_eq!(preview(&spans, 2, 57_500).recent_ms, 5_999);
    assert_eq!(
        recent(&spans, id(2), 57_500).unwrap().clips,
        [clip(2, 50_001, 56_000)]
    );
    assert_eq!(preview(&spans, 2, 57_501).recent_ms, 0);
    assert_eq!(preview(&spans, 2, 110_000).recent_ms, 0);
    assert_eq!(preview(&spans, 3, 56_000).recent_ms, 0);
    // A rewatch before the seek only uses the watched prefix.
    assert_eq!(
        recent(&spans, id(2), 39_000).unwrap().clips,
        [clip(2, 27_000, 39_000)]
    );
    spans[3].start_ms += 1;
    assert_eq!(preview(&spans, 2, 54_050).recent_ms, 0);
    assert_eq!(preview(&spans, 2, 54_999).recent_ms, 0);
    assert_eq!(preview(&spans, 2, 56_000).recent_ms, 1_999);
    spans[3].start_ms -= 2;
    let invalid = preview(&spans, 2, 56_000);
    assert_eq!(invalid.recap, Some(StoryMiss::NoMatch));
    assert_eq!(invalid.recent_ms, 0);
}

#[test]
fn pause_quotes_the_last_complete_dialogue_and_the_actual_matching_line() {
    let mut spans = story();
    spans[0].cues.extend([
        cue(7_000, 8_900, "Did you eat?"),
        cue(12_100, 13_900, "Yes, the soup was good."),
        cue(10_000, 12_000, "[Music]"),
    ]);
    spans[3].cues.extend([
        cue(29_000, 29_700, "[door opens]"),
        cue(29_700, 30_001, "Unseen answer."),
    ]);
    let hint = preview(&spans, 1, 30_000);
    assert!(
        hint.can_search && hint.callback.is_none() && hint.thread.is_none()
    );
    assert!(!format!("{hint:?}").contains("envelope"));
    let earlier = hint.earlier.as_ref().unwrap();
    assert_eq!(earlier.file, id(7));
    assert_eq!(earlier.start_ms, 10_000);
    assert_eq!(earlier.text, "Seal the BLUE envelope.");
    assert_eq!(hint.line.as_ref().unwrap().text, "I don't know.");
    assert!(hint.threads.phrases.iter().any(|q| q == "blue envelope"));
    for span in &mut spans {
        span.cues.reverse();
    }
    assert_eq!(hint, preview(&spans, 1, 30_000));
    // Rewatch a split cue. No fragment of the matched phrase is supplied
    // by the portion after the head.
    let during = preview(&spans, 1, 27_999);
    assert_eq!(during.line.unwrap().text, "We have to talk.");
    assert!(during.earlier.is_none());
}

#[test]
fn pause_never_reads_across_a_gap_a_rewatch_or_a_later_episode() {
    let mut spans = [
        span(1, 0, 2_999, vec![cue(1_000, 3_000, "The stolen map.")]),
        span(1, 3_001, 8_000, vec![cue(3_000, 6_000, "The stolen map.")]),
        span(2, 0, 55_000, vec![cue(4_000, 5_000, "The stolen map?")]),
        span(3, 0, 12_000, vec![cue(4_000, 5_000, "The stolen map.")]),
    ];
    let hint = preview(&spans, 2, 5_000);
    assert_eq!(hint.callback, Some(StoryMiss::NoMatch));
    assert!(hint.earlier.is_none());
    assert!(hint.threads.phrases.is_empty() && hint.suggestions.is_none());
    spans[0].cues.clear();
    spans[1].cues.clear();
    assert_eq!(hint, preview(&spans[..3], 2, 5_000));
    assert_eq!(preview(&spans, 2, 4_999).line, None);
    assert_eq!(preview(&spans, 2, 20_000).line, hint.line);
    let old = preview(&spans, 2, 20_001);
    assert_eq!(old.callback, Some(StoryMiss::NoRecentLine));
    assert!(old.line.is_none() && old.can_search);
    // An earlier episode may still be searchable at the next cold open.
    let opening = preview(&spans[..3], 3, 1_000);
    assert!(opening.line.is_none() && opening.can_search);
    assert_eq!(opening.callback, Some(StoryMiss::NoRecentLine));
    assert_eq!(opening.recent_ms, 0);
}

#[test]
fn a_recent_question_can_quote_an_introduction_or_adjacent_exchange() {
    let mut spans = [
        span(
            1,
            0,
            50_000,
            vec![
                cue(1_000, 2_000, "Did Alma see the ferry?"),
                cue(3_000, 4_000, "My name is Alma Reed."),
            ],
        ),
        span(2, 0, 50_000, vec![cue(1_000, 2_000, "Who is Alma?")]),
    ];
    let hint = preview(&spans, 2, 2_000);
    assert_eq!(hint.earlier.unwrap().text, "My name is Alma Reed.");
    spans[0].cues.push(cue(6_000, 7_000, "Meet Alma Swift."));
    let unclear = preview(&spans, 2, 2_000);
    assert_eq!(unclear.callback, Some(StoryMiss::NoMatch));
    assert!(unclear.earlier.is_none());
    spans[0].cues = vec![
        cue(2_000, 3_500, "Is the aviary open?"),
        cue(3_800, 5_000, "Only for the beekeeper."),
        cue(5_200, 6_500, "Is it raining?"),
    ];
    spans[1].cues = vec![
        cue(3_000, 4_000, "Did you invite the beekeeper?"),
        cue(4_200, 5_500, "She has to unlock the aviary."),
    ];
    let hint = preview(&spans, 2, 6_000);
    assert_eq!(
        hint.earlier.unwrap().text,
        "Is the aviary open? Only for the beekeeper."
    );
    assert_eq!(hint.thread, Some(StoryMiss::NoMatch));
}

#[test]
fn short_literal_choices_and_unspaced_scripts_keep_their_source_spelling() {
    let mut spans = [
        span(1, 0, 5_000, vec![cue(1_000, 2_000, "我带来了信封。")]),
        span(2, 0, 5_000, vec![cue(1_000, 2_000, "信封呢？")]),
    ];
    let hint = preview(&spans, 2, 2_000);
    assert!(hint.earlier.is_none());
    assert_eq!(hint.suggestions.unwrap().phrases, ["信封"]);
    spans[0].cues[0].text = "あの青い封筒を見て".to_owned();
    spans[1].cues[0].text = "青い封筒はどこだ".to_owned();
    let hint = preview(&spans, 2, 2_000);
    assert_eq!(hint.earlier.unwrap().text, "あの青い封筒を見て");
    assert_eq!(hint.line.unwrap().text, "青い封筒はどこだ");
    assert!(hint.suggestions.is_none());
}

#[test]
fn quotes_are_single_line_utf8_bounded_and_safe_for_diagnostics() {
    let mut spans = [span(
        1,
        0,
        9_000,
        vec![cue(
            500,
            1_500,
            "\u{202e}Très\u{0000}\r\n \t bien\u{2066} [REDACTED:email]!\u{200f}",
        )],
    )];
    let hint = preview(&spans, 1, 2_000);
    assert!(!format!("{hint:?}").contains("Très"));
    assert_eq!(hint.line.unwrap().text, "Très bien [REDACTED:email]!");
    for text in ["x".repeat(121), "𠀀".repeat(103)] {
        spans[0].cues[0].text = text;
        let display = preview(&spans, 1, 2_000).line.unwrap().text;
        assert!(display.chars().count() <= 120);
        assert!(display.len() <= 384);
        assert!(display.ends_with('…'));
    }
    spans[0].cues[0].text = "x".repeat(MAX_CUE_BYTES + 1);
    assert!(preview(&spans, 1, 2_000).line.is_none());
    spans[0].cues = vec![cue(500, 1_500, "x"); MAX_CUES + 1];
    let over = preview(&spans, 1, 2_000);
    assert_eq!(over.callback, Some(StoryMiss::NoMatch));
    assert!(over.line.is_none() && !over.can_search);
    assert_eq!(over.recent_ms, 0);
}
