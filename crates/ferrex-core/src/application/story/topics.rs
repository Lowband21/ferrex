//! A short list of literal searches a viewer can select with a remote.
//! Seed only from recent played dialogue. Verify repetition against the
//! same bounded, redacted material used to build the corresponding reel.
use super::{
    Line, MOMENT_MS, Played, Span, played,
    selection::{earlier, identifier, meaningful, number, recent, temporal},
    text::{adjacent, compact},
};
use crate::api::types::story::{
    MAX_CALLBACK_CHOICES, MAX_THREAD_CHOICES, MAX_THREAD_LABEL, StoryThreads,
};
use std::collections::BTreeMap;
use uuid::Uuid;

const RECENT_LINES: usize = 128;
const MIN_SEPARATION: u64 = 30_000;

#[derive(Clone, Copy, PartialOrd, Ord, PartialEq, Eq)]
enum Term<'a> {
    Single(&'a str),
    Pair(&'a str, &'a str),
    Run([&'a str; 4]),
}

impl Term<'_> {
    fn label(&self) -> String {
        match self {
            Self::Single(s) => s.to_string(),
            Self::Pair(a, b) => format!("{a} {b}"),
            Self::Run(words) => words.concat(),
        }
    }
    fn overlaps(self, other: Self) -> bool {
        match (self, other) {
            (Self::Single(a), Self::Pair(b, c))
            | (Self::Pair(b, c), Self::Single(a)) => a == b || a == c,
            (Self::Pair(a, b), Self::Pair(c, d)) => {
                a == c || a == d || b == c || b == d
            }
            (Self::Run(a), Self::Run(b)) => {
                a.windows(3).any(|w| b.windows(3).any(|v| v == w))
            }
            _ => self == other,
        }
    }
}

fn searchable(word: &str) -> bool {
    word.len() <= MAX_THREAD_LABEL
        && (identifier(word)
            || meaningful(word) && word.chars().any(char::is_alphabetic))
}

fn definite_article(word: &str) -> bool {
    matches!(
        word,
        "the"
            | "that"
            | "those"
            | "this"
            | "these"
            | "my"
            | "our"
            | "his"
            | "her"
            | "their"
            | "your"
    )
}

/// The normalizer separates the characters of scripts that can omit
/// spaces. Two or three of them may spell a name or object. Short runs
/// are useful as literal search buttons but too weak for autoplay.
fn short_runs<'a>(line: &'a Line, mut visit: impl FnMut(Term<'a>)) {
    if line.text.is_ascii() {
        return;
    }
    let mut previous = ["", ""];
    for word in line.text.split_ascii_whitespace().take(48) {
        if !compact(word) || !word.chars().any(char::is_alphabetic) {
            previous = ["", ""];
            continue;
        }
        let [a, b] = previous;
        if !b.is_empty() && b != word {
            visit(Term::Run(["", "", b, word]));
        }
        if !a.is_empty() && (a != b || b != word) {
            visit(Term::Run(["", a, b, word]));
        }
        previous = [b, word];
    }
}

/// Offer only terms from the last exchange, unlike Browse which can
/// start farther back. Ask the viewer to choose between literal searches.
/// A match here does not say that two uses refer to the same thing.
pub(super) fn alternatives(
    seen: &[Played],
    current: Uuid,
    position_ms: u64,
) -> Option<StoryThreads> {
    let now = seen.last().filter(|part| part.clip.file == current)?;
    // At most 3 x 48 x 2 keys, all borrowed. Count uses in one pass,
    // rather than running a full thread search for each possible label.
    let mut candidates = BTreeMap::new();
    let mut has_runs = false;
    for (_, line) in recent(&now.lines, position_ms) {
        if !(100..=MOMENT_MS).contains(&(line.end_ms - line.start_ms)) {
            continue;
        }
        short_runs(line, |term| {
            has_runs = true;
            candidates
                .entry(term)
                .or_insert((line.end_ms, false, 0usize));
        });
        let mut article = false;
        for (i, word) in line.text.split_ascii_whitespace().take(48).enumerate()
        {
            let definite = article;
            article = definite_article(word);
            if compact(word)
                || !searchable(word)
                || temporal(word)
                || number(word)
                || word.chars().count() > 40
            {
                continue;
            }
            let named = line.capitalized & (1 << i) != 0 || identifier(word);
            if named || definite || word.chars().nth(5).is_some() {
                candidates.entry(Term::Single(word)).or_insert((
                    line.end_ms,
                    named || definite,
                    0usize,
                ));
            }
        }
    }
    if candidates.is_empty() {
        return None;
    }
    for part in seen {
        for line in &part.lines {
            if !line.dialogue
                || !(100..=MOMENT_MS).contains(&(line.end_ms - line.start_ms))
                || !earlier(part.clip.file, current, position_ms, line.end_ms)
            {
                continue;
            }
            let mut count = |term| {
                if let Some((_, _, hits)) = candidates.get_mut(&term) {
                    *hits += 1;
                }
            };
            if has_runs {
                short_runs(line, &mut count);
            }
            for word in line.text.split_ascii_whitespace() {
                count(Term::Single(word));
            }
        }
    }
    let mut choices: Vec<_> = candidates
        .into_iter()
        .filter(|(_, (_, _, hits))| *hits > 0)
        .map(|(term, rank)| (term.label(), rank))
        .filter(|(label, _)| {
            label.len() <= MAX_THREAD_LABEL && label.chars().count() <= 40
        })
        .collect();
    choices.sort_by_key(|(word, (end, specific, hits))| {
        use std::cmp::Reverse;
        (
            Reverse(*end),
            Reverse(*specific),
            *hits,
            Reverse(word.chars().count()),
        )
    });
    let mut phrases = Vec::<String>::new();
    for (label, _) in choices {
        // Keep a repeated name intact instead of offering each of its
        // overlapping two-character fragments as separate buttons.
        if compact(&label) && phrases.iter().any(|s| s.contains(&label)) {
            continue;
        }
        phrases.push(label);
        if phrases.len() == MAX_CALLBACK_CHOICES {
            break;
        }
    }
    (!phrases.is_empty()).then_some(StoryThreads { phrases })
}

fn pair<'a>(before: &'a str, word: &'a str) -> Option<Term<'a>> {
    // Never promote a bare number. A platform or locker number is
    // useful when the same literal phrase occurs in another scene.
    (before != word
        && (searchable(word)
            || word.len() <= 4 && word.bytes().all(|c| c.is_ascii_digit())))
    .then_some(Term::Pair(before, word))
}

fn terms<'a>(lines: &'a [Line], index: usize, mut visit: impl FnMut(Term<'a>)) {
    let line = &lines[index];
    if !line.dialogue
        || !(100..=MOMENT_MS).contains(&(line.end_ms - line.start_ms))
    {
        return;
    }
    let mut previous = None;
    let mut run = [""; 4];
    let mut article = false;
    let mut tokens = line.text.split_ascii_whitespace();
    for (i, word) in tokens.by_ref().take(48).enumerate() {
        let definite = article;
        article = definite_article(word);
        if compact(word) {
            previous = None;
            run.rotate_left(1);
            run[3] = word;
            if !run[0].is_empty() && run.iter().any(|token| *token != word) {
                visit(Term::Run(run));
            }
            continue;
        }
        run = [""; 4];
        if let Some(before) = previous
            && let Some(pair) = pair(before, word)
        {
            visit(pair);
        }
        if !searchable(word) {
            previous = None;
            continue;
        }
        if identifier(word)
            || !temporal(word)
                && !number(word)
                && (line.capitalized & (1u64 << i) != 0
                    || definite && word.chars().nth(4).is_some())
        {
            visit(Term::Single(word));
        }
        previous = Some(word);
    }
    // A subtitle wrap is not necessarily a word boundary for the viewer.
    if let Some(before) = previous
        && !line.ends_sentence
        && tokens.next().is_none()
        && let Some(next) = adjacent(lines, index).filter(|cue| cue.dialogue)
        && let Some(word) = next.text.split_ascii_whitespace().next()
        && let Some(pair) = pair(before, word)
    {
        visit(pair);
    }
}

#[derive(Default)]
struct Occurrences {
    file: Option<Uuid>,
    most_recent: usize,
    start_ms: u64,
    episodes: usize,
    scenes: usize,
}

impl Occurrences {
    fn record(&mut self, file: Uuid, start_ms: u64, line: usize) {
        if self.file != Some(file) {
            self.file = Some(file);
            self.episodes += 1;
        } else if start_ms.saturating_sub(self.start_ms) < MIN_SEPARATION {
            return;
        }
        self.scenes += 1;
        self.start_ms = start_ms;
        self.most_recent = line;
    }
}

/// Each label is an exact query found in two or more separate scenes.
/// Do not infer entities or surface vocabulary from other files or viewers.
pub fn threads(spans: &[Span], current: Uuid, position_ms: u64) -> Vec<String> {
    let Some(seen) = played(spans, current, position_ms) else {
        return vec![];
    };
    browse(&seen)
}

pub(super) fn browse(seen: &[Played]) -> Vec<String> {
    let mut choices = BTreeMap::new();
    let recent = seen
        .iter()
        .flat_map(|part| {
            (0..part.lines.len()).map(move |index| (&part.lines, index))
        })
        .rev()
        .filter(|(lines, index)| lines[*index].dialogue);
    for (lines, index) in recent.take(RECENT_LINES) {
        terms(lines, index, |term| {
            choices.entry(term).or_insert_with(Occurrences::default);
        });
    }
    if choices.is_empty() {
        return vec![];
    }
    let mut ordinal = 0;
    for part in seen {
        for (index, line) in part.lines.iter().enumerate() {
            ordinal += 1;
            terms(&part.lines, index, |term| {
                if let Some(count) = choices.get_mut(&term) {
                    count.record(part.clip.file, line.start_ms, ordinal);
                }
            });
        }
    }
    let mut ranked = choices
        .into_iter()
        .filter(|(_, c)| c.scenes >= 2)
        .collect::<Vec<_>>();
    ranked.sort_by_key(|(term, c)| {
        std::cmp::Reverse((
            c.episodes.min(3),
            !matches!(term, Term::Single(_)),
            c.most_recent,
            c.scenes.min(5),
        ))
    });
    let mut chosen = Vec::new();
    let mut labels = Vec::new();
    for (term, _) in ranked {
        if chosen.iter().any(|earlier| term.overlaps(*earlier)) {
            continue;
        }
        let label = term.label();
        if label.len() > MAX_THREAD_LABEL || label.chars().count() > 40 {
            continue;
        }
        labels.push(label);
        chosen.push(term);
        if labels.len() == MAX_THREAD_CHOICES {
            break;
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::story::{Cue, Mode, plan};

    fn part(file: Uuid, lines: &[(u64, &str)]) -> Span {
        Span {
            file,
            start_ms: 1000,
            end_ms: 160_000,
            cues: lines
                .iter()
                .map(|&(ms, s)| Cue {
                    start_ms: ms,
                    end_ms: ms + 1500,
                    text: s.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn every_choice_works_as_a_literal_search_and_excludes_unplayed_lines() {
        let first = Uuid::now_v7();
        let here = Uuid::now_v7();
        let mut spans = vec![
            part(
                first,
                &[
                    (1050, "Find the Blue Envelope for Ana."),
                    (6000, "海上信号消失。"),
                    (17000, "The lighthouse fell."),
                    (30000, "I heard the brass whistle."),
                ],
            ),
            part(
                here,
                &[
                    (3000, "海上信号回来了。"),
                    (26000, "Ana stole the blue envelope."),
                    (46000, "[brass whistle]"),
                    (47900, "The lighthouse fell."),
                ],
            ),
        ];
        let expected = threads(&spans, here, 49_000);
        assert!(expected.iter().any(|s| s == "blue envelope"));
        assert!(expected.iter().any(|s| s == "ana"));
        assert!(expected.iter().any(|s| s == "海上信号"));
        assert_eq!(expected.len(), 3);
        for query in &expected {
            let reel =
                plan(&spans, here, 49_000, Mode::Thread { query, offset: 0 });
            assert_eq!(reel.clips.len(), 2);
        }
        spans[1].cues.last_mut().unwrap().text =
            "A different ending entirely.".into();
        assert_eq!(expected, threads(&spans, here, 49_000));
    }

    #[test]
    fn remote_search_can_follow_objects_wrapped_captions_and_identifiers() {
        let here = Uuid::now_v7();
        let spans = [
            part(
                Uuid::now_v7(),
                &[
                    (2000, "Please return the suitcase."),
                    (6000, "Check the copper"),
                    (7600, "badge."),
                    (12000, "He is in locker 17."),
                    (17000, "Do not lose 8C."),
                ],
            ),
            part(
                here,
                &[
                    (2000, "Where is my suitcase?"),
                    (7000, "Bring the copper badge."),
                    (14000, "Open locker 17."),
                    (18000, "The code is 8C."),
                ],
            ),
        ];
        let labels = threads(&spans, here, 21_000);
        for expected in ["suitcase", "copper badge", "locker 17", "8c"] {
            assert!(labels.iter().any(|label| label == expected), "{labels:?}");
            assert_eq!(
                plan(
                    &spans,
                    here,
                    21_000,
                    Mode::Thread {
                        query: expected,
                        offset: 0
                    }
                )
                .clips
                .len(),
                2
            );
        }
        assert!(
            !labels
                .iter()
                .any(|label| label == "17" || label == "copper")
        );
    }

    #[test]
    fn repeats_in_one_exchange_and_gaps_do_not_create_a_thread() {
        let here = Uuid::now_v7();
        let a = part(
            here,
            &[
                (2000, "Find the Blue Envelope."),
                (4000, "The Blue Envelope!"),
                (30_000, "Keep the Blue Envelope."),
            ],
        );
        assert!(threads(&[a.clone()], here, 29_000).is_empty());
        let mut early = a.clone();
        early.end_ms = 20_000;
        let mut late = a;
        late.start_ms = 50_000;
        assert!(threads(&[early, late], here, 100_000).is_empty());
    }
}
