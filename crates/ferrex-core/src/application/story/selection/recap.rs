//! A film can set up the last exchange through several earlier scenes.
//! Walk back from the recap's setup, one distinct phrase at a time.
//! Each step needs a single earlier scene. A common refrain cannot fill
//! the reminder and a name alone cannot start a new branch.

use super::{
    BTreeMap, BTreeSet, Clip, MOMENT_MS, Played, SAME_SCENE_MS, Topic, excerpt,
    identifier, time_expression, topics,
};

const LINES_PER_SCENE: usize = 12;

/// Only phrases wholly inside this particular clip can lead us back.
/// Keep a small vocabulary even for an abnormally dense subtitle track.
fn keys(file: &[Played], clip: Clip) -> BTreeSet<Topic<'_>> {
    let mut words = BTreeSet::new();
    let Some(part) = file.iter().find(|part| {
        part.clip.start_ms <= clip.start_ms && part.clip.end_ms >= clip.end_ms
    }) else {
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
    latest: Option<Clip>,
    repeated: bool,
}

impl Earlier {
    fn record(&mut self, cut: Clip) {
        // A reply can repeat the question. Count overlapping excerpts
        // only once, even if a second utterance starts slightly earlier.
        let last = self.latest.get_or_insert(cut);
        self.repeated |= cut.end_ms <= last.start_ms;
    }
}

/// Prefer the exchange independently supported by the most different
/// phrases. If several scenes fit equally well, use the more recent one.
fn setup<'a>(
    file: &'a [Played],
    before: u64,
    mut clues: BTreeMap<Topic<'a>, Earlier>,
) -> Option<Clip> {
    if clues.is_empty() {
        return None;
    }
    let mut by_time = BTreeMap::new();
    for part in file.iter().rev() {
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
                    hit.record(clip);
                }
            });
        }
    }
    for hit in clues.into_values() {
        if !hit.repeated
            && let Some(clip) = hit.latest
        {
            let entry = by_time
                .entry((clip.start_ms, clip.end_ms))
                .or_insert((0, clip));
            entry.0 += 1;
        }
    }
    by_time
        .into_values()
        .max_by_key(|(n, clip)| (*n, clip.start_ms))
        .map(|(_, clip)| clip)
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
        let Some(older) =
            setup(file, first.start_ms.saturating_sub(SAME_SCENE_MS), clues)
        else {
            break;
        };
        clips.push(older);
        used.extend(candidates);
        first = older;
    }
}
