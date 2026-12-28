//! Two manual ways back into a film. Neither path finds cross-episode
//! matches, scores viewer attention or treats a shot change as a scene.
use super::{Clip, Cue, MAX_CUE_BYTES, MAX_CUES, Reel, Span, StoryMiss, text};
use crate::api::types::story::{
    MAX_EXCHANGE_MS, MAX_PLACE_MARKS, MAX_PLACE_MS, StoryMark, StoryMarkKind,
};

fn speech(c: &Cue) -> bool {
    let line = c.text.trim();
    c.start_ms < c.end_ms
        && line.len() <= MAX_CUE_BYTES
        && !line.chars().any(|c| c.is_control() && !c.is_whitespace())
        && text::dialogue(line)
        && line.chars().any(char::is_alphanumeric)
}

fn ending(c: &Cue) -> Option<char> {
    c.text
        .trim_end_matches(|ch: char| {
            ch.is_whitespace()
                || matches!(ch, '"' | '”' | '’' | '»' | '」' | '』')
        })
        .chars()
        .next_back()
}

fn question(c: &Cue) -> bool {
    matches!(ending(c), Some('?' | '？' | '؟'))
}

fn finished(c: &Cue) -> bool {
    question(c)
        || matches!(ending(c), Some('.' | '!' | '！' | '。' | '…' | '।' | '۔'))
}

/// Select a single intact run on the current file's clock. The caller has
/// already clipped to the viewer's uninterrupted interval. A short reaction
/// after an answer is useful. Twelve seconds of subsequent silence isn't.
pub fn exchange(span: &Span) -> Result<Reel, StoryMiss> {
    let length = span.end_ms.saturating_sub(span.start_ms);
    if !(1..=MAX_EXCHANGE_MS).contains(&length) || span.cues.len() > MAX_CUES {
        return Err(StoryMiss::NoMatch);
    }
    let mut lines = span
        .cues
        .iter()
        .filter(|c| {
            c.start_ms >= span.start_ms && c.end_ms <= span.end_ms && speech(c)
        })
        .collect::<Vec<_>>();
    lines.sort_unstable_by_key(|c| (c.start_ms, c.end_ms));
    let Some(last) = lines.last().copied() else {
        return Err(StoryMiss::NoDialogue);
    };
    if span.end_ms - last.end_ms > 16_000 {
        return Err(StoryMiss::NoRecentLine);
    }
    // Walk whole clauses back from the last turn. Keep a neighboring
    // question even across a brief reaction. Do not chain questions back
    // through a rapid conversation or cross a long silence.
    let mut first = lines.len() - 1;
    let mut turn = first;
    let mut have_question = question(last);
    while first > 0 {
        let before = lines[first - 1];
        let here = lines[first];
        let gap = here.start_ms.saturating_sub(before.end_ms);
        let joined = !finished(before) && gap <= 1_450;
        let asks = question(before) && !have_question && gap <= 4_500;
        let context = turn == lines.len() - 1 && !have_question && gap <= 1_800;
        if (!joined && !asks && !context)
            || lines.len() - first >= 7
            || last.end_ms - before.start_ms > 22_000
        {
            break;
        }
        first -= 1;
        if !joined {
            turn = first;
        }
        have_question |= asks;
    }
    let from = lines[first].start_ms;
    let before = lines[..first]
        .iter()
        .map(|c| c.end_ms)
        .max()
        .unwrap_or(span.start_ms);
    let until = lines[first..]
        .iter()
        .map(|c| c.end_ms)
        .max()
        .unwrap_or(last.end_ms);
    if before > from || until - from > 23_000 {
        return Err(StoryMiss::NoMatch);
    }
    let start_ms = from.saturating_sub(420).max(span.start_ms).max(before);
    let end_ms = (until + 360).min(span.end_ms);
    if end_ms - start_ms < 500
        || span
            .cues
            .iter()
            .filter(|c| c.start_ms >= start_ms && c.end_ms <= end_ms)
            .count()
            > 256
    {
        return Err(StoryMiss::NoMatch);
    }
    Ok(Reel {
        clips: vec![Clip {
            file: span.file,
            start_ms,
            end_ms,
        }],
        next_offset: None,
    })
}

#[derive(Clone, Copy)]
struct Candidate {
    start: u64,
    kind: StoryMarkKind,
    weight: u64,
    offset: u64,
}

/// Use editorial chapter timing first, then natural gaps between speech
/// groups. Fill long runs with ordinary time marks. Labels and stills
/// deliberately do not assert that an interval is a semantic scene.
pub fn places(limit: u64, chapters: &[u64], cues: &[Cue]) -> Vec<StoryMark> {
    if !(1..=MAX_PLACE_MS).contains(&limit) {
        return Vec::new();
    }
    use StoryMarkKind::{Chapter, Dialogue, Interval};
    let spacing = (limit / 55)
        .clamp(12_000, 38_000)
        .max(limit.div_ceil(MAX_PLACE_MARKS as u64));
    let max_step = (limit / 18).clamp(25_000, 105_000).max(2 * spacing);
    let mut candidates = Vec::new();
    for &start in chapters.iter().take(4096) {
        if start < limit {
            candidates.push(Candidate {
                start,
                kind: Chapter,
                weight: 100_000,
                offset: 2_000,
            });
        }
    }
    let mut end = None::<u64>;
    // A fixed early frame often lands on the same network ident across
    // the whole season. Try the first line of dialogue in the opening,
    // still before the next entrance. Playback always starts at zero.
    let mut opening = None;
    for c in cues
        .iter()
        .take(MAX_CUES)
        .filter(|c| c.end_ms <= limit && speech(c))
    {
        if opening.is_none() && c.start_ms < 25_000 {
            opening = Some(c.start_ms + ((c.end_ms - c.start_ms) / 2).min(850));
        }
        if let Some(prev) = end {
            let gap = c.start_ms.saturating_sub(prev);
            if gap >= 4_000 {
                // Re-enter just before the line. Prefer a picture of the
                // setup to a frame late in the conversation.
                candidates.push(Candidate {
                    start: c.start_ms - 2_100,
                    kind: Dialogue,
                    weight: gap.min(30_000),
                    offset: 1_550,
                });
            }
        }
        end = Some(end.unwrap_or(0).max(c.end_ms));
    }
    candidates.sort_unstable_by_key(|c| (std::cmp::Reverse(c.weight), c.start));
    let mut selected = std::collections::BTreeMap::new();
    let initial = if chapters.contains(&0) {
        Chapter
    } else {
        Interval
    };
    selected.insert(
        0,
        Candidate {
            start: 0,
            kind: initial,
            weight: 0,
            offset: opening.unwrap_or(6_000),
        },
    );
    for c in candidates {
        if limit - c.start < spacing.min(8_000)
            || selected.len() >= MAX_PLACE_MARKS
        {
            continue;
        }
        let near = c.start.saturating_sub(spacing - 1)..=c.start + spacing - 1;
        if selected.range(near).next().is_none() {
            selected.insert(c.start, c);
        }
    }
    let mut out = Vec::new();
    let mut entries = selected.into_values().peekable();
    while let Some(c) = entries.next() {
        let next = entries.peek().map_or(limit, |m| m.start);
        let length = next - c.start;
        let steps = length.div_ceil(max_step);
        for i in 0..steps {
            if out.len() == MAX_PLACE_MARKS {
                break;
            }
            let start_ms = c.start + length * i / steps;
            let width = c.start + length * (i + 1) / steps - start_ms;
            let (kind, offset) = if i == 0 {
                (c.kind, c.offset)
            } else {
                (Interval, 1_000)
            };
            out.push(StoryMark {
                start_ms,
                still_ms: start_ms + offset.min(width / 2),
                kind,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;
    fn cue(start: u64, end: u64, line: &str) -> Cue {
        Cue {
            start_ms: start,
            end_ms: end,
            text: line.to_owned(),
        }
    }
    fn window(lines: Vec<Cue>) -> Span {
        Span {
            file: Uuid::from_u128(8),
            start_ms: 10_000,
            end_ms: 40_000,
            cues: lines,
        }
    }
    #[test]
    fn story_exchange_keeps_the_question_and_answer_before_the_reaction() {
        let s = window(vec![
            cue(11_000, 13_000, "We are done."),
            cue(16_000, 18_000, "When you were at the gate,"),
            cue(18_400, 21_000, "who did you see?"),
            cue(22_800, 25_200, "The woman"),
            cue(25_500, 28_000, "in the scarf."),
            cue(31_000, 34_000, "[Silence]"),
            cue(39_000, 42_000, "A future line."),
        ]);
        let reel = exchange(&s).unwrap();
        assert_eq!(
            reel.clips,
            vec![Clip {
                file: s.file,
                start_ms: 15_580,
                end_ms: 28_360
            }]
        );
    }
    #[test]
    fn story_exchange_stops_at_a_seek_or_a_long_gap_and_never_joins_distant_questions()
     {
        let s = window(vec![
            cue(9_000, 11_000, "Before the seek?"),
            cue(15_000, 20_000, "An old question?"),
            cue(31_000, 33_000, "¿Ahora?"),
            cue(37_000, 40_000, "¡Sí!"),
        ]);
        let c = exchange(&s).unwrap().clips[0];
        assert_eq!((c.start_ms, c.end_ms), (30_580, 40_000));
        assert_eq!(
            exchange(&window(vec![cue(11_000, 13_000, "Finished.")])),
            Err(StoryMiss::NoRecentLine)
        );
        for line in ["[Waves]", "♪ A song ♪", "(noise)", "...", " "] {
            assert_eq!(
                exchange(&window(vec![cue(38_000, 39_000, line)])),
                Err(StoryMiss::NoDialogue)
            );
        }
    }
    #[test]
    fn story_exchange_honors_a_partial_first_visit_and_alternate_punctuation() {
        let mut s = window(vec![
            cue(28_000, 30_900, "你去哪儿？"),
            cue(34_200, 36_000, "码头。"),
        ]);
        assert_eq!(exchange(&s).unwrap().clips[0].start_ms, 27_580);
        s.start_ms = 34_200;
        assert_eq!(exchange(&s).unwrap().clips[0].start_ms, 34_200);
        s.end_ms = 35_900;
        assert_eq!(exchange(&s), Err(StoryMiss::NoDialogue));
    }
    #[test]
    fn story_places_prioritize_chapters_and_speech_breaks_over_fixed_intervals()
    {
        let cues = [
            cue(13_000, 20_000, "One."),
            cue(21_000, 24_000, "Two."),
            cue(58_000, 61_000, "Three."),
            cue(118_000, 120_000, "Four."),
        ];
        let map = places(180_000, &[0, 52_000], &cues);
        assert!(
            map.iter()
                .any(|m| m.start_ms == 52_000
                    && m.kind == StoryMarkKind::Chapter)
        );
        assert!(!map.iter().any(|m| m.start_ms == 55_900));
        assert!(map.iter().any(|m| m.start_ms == 115_900
            && m.still_ms < 118_000
            && m.kind == StoryMarkKind::Dialogue));
    }
    #[test]
    fn story_places_open_after_an_ident_without_jumping_past_an_entrance() {
        let cues = [
            cue(1000, 3200, "[Music]"),
            cue(13_000, 15_000, "Can you see the boat?"),
        ];
        let marks = places(3_600_000, &[], &cues);
        assert_eq!(marks[0].start_ms, 0);
        assert_eq!(marks[0].still_ms, 13_850);
        let shorter = places(50_000, &[12_000], &cues);
        assert!(shorter[0].still_ms < 12_000);
        assert!(places(5000, &[], &cues)[0].still_ms < 5000);
    }

    #[test]
    fn story_places_bound_every_still_and_keep_a_silent_movie_browsable() {
        for end in [1, 99, 2000, 35_000, 2_800_000, 9_000_000, MAX_PLACE_MS] {
            let map = places(end, &[], &[]);
            assert!(map.len() <= MAX_PLACE_MARKS);
            assert_eq!(map[0].start_ms, 0);
            assert!(map.iter().all(|m| m.kind == StoryMarkKind::Interval
                && m.still_ms >= m.start_ms
                && m.still_ms < end));
            assert!(map.windows(2).all(|m| m[0].still_ms < m[1].start_ms));
            if end >= 35_000 {
                assert!(map.len() >= 2);
            }
        }
        assert!(places(0, &[], &[]).is_empty());
    }
}
