//! A film can set up the last exchange through several earlier scenes.
//! Walk back from the recap's setup, one distinct phrase at a time.
//! Each step needs a single earlier scene. A common refrain cannot fill
//! the reminder and a name alone cannot start a new branch.

use super::{
    BTreeMap, BTreeSet, Clip, MOMENT_MS, Played, SAME_SCENE_MS, Topic, excerpt,
    identifier, time_expression, topics,
};

const LINES_PER_SCENE: usize = 12;

/// Anchor the personal reminder in *one* continuous stretch. Prefer
/// a short complete exchange to an isolated line over the credits.
/// Stay close to the return point and never jump across a seek for
/// the other half of a conversation.
pub(super) fn focus(seen: &[Played]) -> Option<(&[Played], Clip)> {
    let i = seen.iter().rposition(|p| {
        p.clip.end_ms - p.clip.start_ms >= super::MIN_REMINDER_MS
    })?;
    let part = &seen[i];
    let through = &seen[..=i];
    let lines = &part.lines;
    let mut single = None;
    let mut latest = None;
    for (i, line) in lines
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, l)| l.dialogue)
        .take(32)
    {
        if latest
            .get_or_insert(line.end_ms)
            .saturating_sub(line.end_ms)
            > 120_000
        {
            break;
        }
        let complete = |last| {
            excerpt(part, i, last, MOMENT_MS)
                .filter(|c| c.end_ms - c.start_ms >= super::MIN_REMINDER_MS)
        };
        if super::adjacent(lines, i)
            .is_some_and(|next| next.dialogue && next.text != line.text)
            && let Some(exchange) = complete(i + 1)
        {
            return Some((through, exchange));
        }
        if single.is_none() {
            single = complete(i);
        }
    }
    if let Some(line) = single {
        return Some((through, line));
    }
    // With no usable text, replay the last stretch by itself. Never
    // concatenate the final seconds of unrelated files.
    if latest.is_some() {
        return None;
    }
    let mut tail = part.clip;
    tail.start_ms = tail.start_ms.max(tail.end_ms.saturating_sub(MOMENT_MS));
    Some((through, tail))
}

/// Only the words inside what will actually play can justify another
/// cut. Names, times, and ambiguous repeated phrases do not qualify.
pub(super) fn lead_in(seen: &[Played], focus: Clip) -> Option<Clip> {
    let clues = keys(seen, focus)
        .into_iter()
        .filter(|t| matches!(t, Topic::Pair(..) | Topic::Run(_)))
        .map(|key| (key, Earlier::default()))
        .collect();
    setup(seen, focus, clues)
        .filter(|c| c.end_ms - c.start_ms >= super::MIN_REMINDER_MS)
        .filter(|c| c.file == focus.file || related(seen, *c, focus))
}

/// A single recurring object can still connect two unrelated
/// episodes. Require evidence beyond the words in the matching phrase.
/// Only count terms the viewer will actually hear in both clips.
fn related(seen: &[Played], first: Clip, second: Clip) -> bool {
    let a = details_in(seen, first);
    let b = details_in(seen, second);
    let mut words = 0;
    let mut characters = 0;
    for token in a.intersection(&b) {
        if super::compact(token) {
            characters += 1;
        } else {
            words += 1;
        }
    }
    // A phrase is two words or a run of four characters. Use a higher
    // threshold for scripts whose words have no explicit separators.
    words >= 3 || characters >= 6
}

fn details_in(seen: &[Played], clip: Clip) -> BTreeSet<&str> {
    let Some(part) = containing(seen, clip) else {
        return BTreeSet::new();
    };
    let start = part.lines.partition_point(|l| l.start_ms < clip.start_ms);
    let words = part.lines[start..]
        .iter()
        .take(LINES_PER_SCENE)
        .take_while(|l| l.start_ms < clip.end_ms)
        .filter(|l| l.dialogue && l.end_ms <= clip.end_ms)
        .flat_map(|l| l.text.split_ascii_whitespace().take(48))
        .collect::<Vec<_>>();
    let mut details = super::details(&words);
    details.extend(words.into_iter().filter(|word| super::compact(word)));
    details
}

fn containing(file: &[Played], clip: Clip) -> Option<&Played> {
    file.iter().find(|part| {
        part.clip.file == clip.file
            && part.clip.start_ms <= clip.start_ms
            && part.clip.end_ms >= clip.end_ms
    })
}

/// Only phrases wholly inside this particular clip can lead us back.
/// Keep a small vocabulary even for an abnormally dense subtitle track.
fn keys(file: &[Played], clip: Clip) -> BTreeSet<Topic<'_>> {
    let mut words = BTreeSet::new();
    let Some(part) = containing(file, clip) else {
        return words;
    };
    let lines = &part.lines;
    let start = lines.partition_point(|line| line.start_ms < clip.start_ms);
    for (i, line) in lines.iter().enumerate().skip(start).take(LINES_PER_SCENE)
    {
        if line.start_ms >= clip.end_ms {
            break;
        }
        topics(lines, i, |topic, last| {
            let distinctive = match topic {
                Topic::Pair(a, b) => !time_expression(a, b),
                Topic::Run(run) => run.iter().any(|&token| token != run[0]),
                Topic::Word(word) => identifier(word),
                _ => false,
            };
            if distinctive
                && line.end_ms <= clip.end_ms
                && lines[last].end_ms <= clip.end_ms
            {
                words.insert(topic);
            }
        });
    }
    words
}

#[derive(Default)]
struct Earlier {
    latest: Option<(usize, Clip)>,
    repeated: bool,
}

impl Earlier {
    fn record(&mut self, index: usize, cut: Clip) {
        // A reply can repeat the question. Count overlapping excerpts
        // only once, even if a second utterance starts slightly earlier.
        let (_, last) = self.latest.get_or_insert((index, cut));
        self.repeated |= cut.file != last.file || cut.end_ms <= last.start_ms;
    }
}

/// Prefer the exchange independently supported by the most different
/// phrases. Only break ties by recency within the same file.
fn setup<'a>(
    file: &'a [Played],
    anchor: Clip,
    mut clues: BTreeMap<Topic<'a>, Earlier>,
) -> Option<Clip> {
    if clues.is_empty() {
        return None;
    }
    let mut by_time = BTreeMap::new();
    for (index, part) in file.iter().enumerate().rev() {
        // File-local timestamps cannot be ordered across episodes.
        let before = if part.clip.file == anchor.file {
            anchor.start_ms.saturating_sub(SAME_SCENE_MS)
        } else {
            part.clip.end_ms
        };
        let lines = &part.lines;
        let end = lines.partition_point(|line| line.start_ms < before);
        for i in (0..end).rev() {
            if lines[i].end_ms > before {
                continue;
            }
            topics(lines, i, |topic, last| {
                if lines[last].end_ms <= before
                    && let Some(hit) = clues.get_mut(&topic)
                    && !hit.repeated
                    && let Some(clip) = excerpt(part, i, last, MOMENT_MS)
                {
                    hit.record(index, clip);
                }
            });
        }
    }
    for hit in clues.into_values() {
        if !hit.repeated
            && let Some((index, clip)) = hit.latest
        {
            let entry = by_time
                .entry((index, clip.start_ms, clip.end_ms))
                .or_insert((0, clip));
            entry.0 += 1;
        }
    }
    let &(strength, best) = by_time.values().max_by_key(|(n, _)| *n)?;
    if by_time
        .values()
        .any(|&(score, other)| score == strength && other.file != best.file)
    {
        return None;
    }
    Some(best)
}

/// The existing two moments are in reverse order, as are the additions.
/// The caller has reserved one full moment per step in the reel budget.
pub(super) fn extend(
    file: &[Played],
    tail: Clip,
    mut first: Clip,
    more: usize,
    clips: &mut Vec<Clip>,
) {
    if more == 0 {
        return;
    }
    let mut used = keys(file, tail);
    for _ in 0..more {
        let candidates = keys(file, first);
        let clues = candidates
            .difference(&used)
            .map(|key| (*key, Earlier::default()))
            .collect();
        let Some(older) = setup(file, first, clues) else {
            break;
        };
        clips.push(older);
        used.extend(candidates);
        first = older;
    }
}
