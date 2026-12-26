//! A question and its answer can supply different halves of a clue.
//! Look for a *single* earlier exchange containing the same two details.
//! Consider at most three adjacent captions per exchange, never a whole
//! episode's bag of words. Whichever order the speakers mention the clues
//! in, include both lines in the replay.
use super::{
    Clip, Line, MOMENT_MS, Moments, Played, Uuid, adjacent, clue_word, compact,
    earlier, excerpt, number, recent, root, temporal, title,
};
use std::collections::BTreeMap;

const MAX_HITS: usize = 6;
const LINES: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reference {
    Ordinary,
    Introduced,
    Counted,
    Definite,
    Pointed,
}

impl Reference {
    fn before(word: &str) -> Self {
        match word {
            "a" | "an" => Self::Introduced,
            "one" => Self::Counted,
            "the" | "your" | "his" | "her" | "our" | "their" | "my"
            | "this" | "these" => Self::Definite,
            "those" | "that" => Self::Pointed,
            _ => Self::Ordinary,
        }
    }
    // A pointed reference may recall an explicitly counted object.
    // An indefinite article only helps if there is a second detail.
    fn recalls(self, earlier: Self) -> bool {
        matches!(
            (self, earlier),
            (
                Self::Pointed,
                Self::Counted | Self::Definite | Self::Pointed
            ) | (Self::Definite, Self::Pointed)
        )
    }
}

fn words<'a>(
    line: &'a Line,
    recent: bool,
    mut visit: impl FnMut(&'a str, Reference),
) {
    let mut reference = Reference::Ordinary;
    for (index, word) in line.text.split_ascii_whitespace().take(48).enumerate()
    {
        if matches!(word, "little" | "big" | "old" | "new" | "very" | "tiny") {
            continue;
        }
        let marker = reference;
        reference = Reference::before(word);
        if compact(word)
            || !clue_word(word)
            || (recent && line.addressed & (1 << index) != 0)
            || title(word) && line.capitalized & (1 << (index + 1)) != 0
        {
            continue;
        }
        visit(root(word), marker);
    }
}

#[derive(Clone, Copy)]
struct Hit<'a> {
    span: usize,
    line: usize,
    heard_at: usize,
    stem: &'a str,
    points_back: bool,
    // "a key" becoming "the key" helps corroborate a second short clue.
    referenced: bool,
}

struct Signal<'a> {
    heard_at: usize,
    marker: Reference,
    hits: Vec<Hit<'a>>,
}

// Restrict matches to contiguous turns, including any intervening line.
fn contiguous(lines: &[Line], first: usize, last: usize) -> bool {
    last - first < LINES
        && lines[last].end_ms - lines[first].start_ms <= MOMENT_MS
        && (first..last)
            .all(|i| adjacent(lines, i).is_some_and(|next| next.dialogue))
}

pub(super) fn setup(
    seen: &[Played],
    current: Uuid,
    position: u64,
) -> Option<Moments<'_>> {
    let now = seen.last().filter(|part| part.clip.file == current)?;
    let mut turns = recent(&now.lines, position).peekable();
    let last = turns.peek()?.0;
    let mut signals = BTreeMap::new();
    for (heard_at, line) in turns {
        if !contiguous(&now.lines, heard_at, last) {
            break;
        }
        words(line, true, |stem, marker| {
            signals.entry(stem).or_insert_with(|| Signal {
                heard_at,
                marker,
                hits: Vec::new(),
            });
        });
    }
    if signals.is_empty() {
        return None;
    }
    for (span, part) in seen.iter().enumerate() {
        for (line, cue) in part.lines.iter().enumerate() {
            if !cue.dialogue
                || !earlier(part.clip.file, current, position, cue.end_ms)
            {
                continue;
            }
            words(cue, false, |stem, marker| {
                let Some(signal) = signals.get_mut(stem) else {
                    return;
                };
                if signal.hits.len() > MAX_HITS {
                    return;
                }
                let points_back = stem.chars().nth(4).is_some()
                    && signal.marker.recalls(marker);
                let referenced = matches!(
                    signal.marker,
                    Reference::Definite | Reference::Pointed
                ) && marker != Reference::Ordinary;
                if let Some(hit) = signal.hits.last_mut()
                    && (hit.span, hit.line) == (span, line)
                {
                    hit.points_back |= points_back;
                    hit.referenced |= referenced;
                    return;
                }
                signal.hits.push(Hit {
                    span,
                    line,
                    heard_at: signal.heard_at,
                    stem,
                    points_back,
                    referenced,
                });
            });
        }
    }
    // Cap the amount of work on frequently repeated dialogue. At most
    // 3 x 48 distinct terms, each appearing in up to six earlier lines.
    let mut hits = signals
        .into_values()
        .filter(|s| s.hits.len() <= MAX_HITS)
        .flat_map(|s| s.hits)
        .collect::<Vec<_>>();
    hits.sort_unstable_by_key(|h| (h.span, h.line, h.stem));
    let mut strongest = 0;
    let mut best: Option<(Clip, &Played, usize, usize)> = None;
    let mut tied = false;
    for (index, first) in hits.iter().enumerate() {
        let part = &seen[first.span];
        let mut distinct = std::collections::BTreeSet::new();
        let mut specific = false;
        let mut substantial = false;
        let mut linked = false;
        let mut across = false;
        for hit in &hits[index..] {
            if first.span != hit.span
                || !contiguous(&part.lines, first.line, hit.line)
            {
                break;
            }
            if !distinct.insert(hit.stem) {
                continue;
            }
            if !temporal(hit.stem) && !number(hit.stem) {
                specific |= hit.stem.chars().nth(3).is_some();
                substantial |=
                    hit.stem.chars().nth(4).is_some() || hit.referenced;
            }
            linked |= hit.points_back;
            across |= hit.line != first.line || hit.heard_at != first.heard_at;
            if !specific || !(across && distinct.len() >= 2 || linked) {
                continue;
            }
            // Two short terms split between speakers in *both* scenes
            // can coincide by chance. Look for a third detail or a
            // stronger link before offering that exchange.
            if !substantial
                && distinct.len() == 2
                && hit.line != first.line
                && hit.heard_at != first.heard_at
            {
                continue;
            }
            let score = distinct.len();
            if score < strongest {
                continue;
            }
            let Some(clip) = excerpt(part, first.line, hit.line, MOMENT_MS)
            else {
                continue;
            };
            if score == strongest {
                if best.is_some_and(|(other, _, _, _)| {
                    other.file != clip.file || other.end_ms <= clip.start_ms
                }) {
                    tied = true;
                }
            } else {
                strongest = score;
                best = Some((clip, part, first.line, hit.line));
                tied = false;
            }
        }
    }
    best.filter(|_| !tied)
        .map(|(clip, part, first, last)| Moments::one(clip, part, first, last))
}
