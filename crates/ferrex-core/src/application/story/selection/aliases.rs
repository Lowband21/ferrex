//! One extra step for an explicit change of name. The viewer must already
//! have watched the line connecting the names. There is no permanent cast
//! table and no inference from a synopsis or from the rest of an episode.
use super::{Clip, Line, Played, Topic, meaningful, mentions, title};

/// Recognize a small set of complete declarations. No partial match inside
/// a question, conditional, negation, or sentence with a second speaker.
fn connects(words: &[&str]) -> bool {
    matches!(
        words,
        ["now", "goes", "by"]
            | ["used", "to", "go", "by"]
            | ["used", "to", "be", "called"]
            | ["used", "to", "be", "known", "as"]
            | ["is", "now", "called"]
            | ["is", "now", "known", "as"]
            | ["is", "also", "known", "as"]
            | ["was", "formerly", "known", "as"]
            | ["was", "renamed"]
            | ["changed", "his" | "her" | "their" | "its", "name", "to"]
            | ["is", "an", "alias", "for"]
            | ["is", "the", "alias", "of"]
            | ["is", "code", "for"]
            | ["is", "the", "code", "name", "for"]
            | ["is", "the", "codename", "for"]
            | ["s", "real", "name", "is"]
    )
}

fn name<'a>(words: &[&'a str], capitals: u64) -> Option<Topic<'a>> {
    if words.iter().enumerate().any(|(i, w)| {
        capitals & (1 << i) == 0
            || !meaningful(w)
            || !w.chars().all(char::is_alphabetic)
    }) {
        return None;
    }
    match words {
        [a, b] if a != b => Some(Topic::Named(a, b)),
        [a] if !title(a) && a.chars().count() >= 4 => Some(Topic::Word(a)),
        _ => None,
    }
}

fn other<'a>(line: &'a Line, heard: Topic<'_>) -> Option<Topic<'a>> {
    if !line.dialogue || line.question || line.capitalized.count_ones() < 2 {
        return None;
    }
    let words = line
        .text
        .split_ascii_whitespace()
        .take(11)
        .collect::<Vec<_>>();
    if !(4..=10).contains(&words.len()) {
        return None;
    }
    for first in 1..=2 {
        for last in words.len() - 2..words.len() {
            if !connects(&words[first..last]) {
                continue;
            }
            let a = name(&words[..first], line.capitalized)?;
            let b = name(&words[last..], line.capitalized >> last)?;
            if a == b {
                return None;
            }
            if a == heard {
                return Some(b);
            }
            if b == heard {
                return Some(a);
            }
        }
    }
    None
}

/// Only an unambiguous earlier scene is useful. Repeated names in distinct
/// scenes, competing statements and further renames do not expand a replay.
pub(super) fn introduction(
    seen: &[Played],
    direct: Clip,
    heard: Topic<'_>,
) -> Option<Clip> {
    if !matches!(heard, Topic::Word(_) | Topic::Named(..)) {
        return None;
    }
    let index = seen.iter().position(|p| {
        p.clip.file == direct.file
            && direct.start_ms >= p.clip.start_ms
            && direct.end_ms <= p.clip.end_ms
    })?;
    let mut names = seen[index]
        .lines
        .iter()
        .filter(|line| {
            direct.start_ms <= line.start_ms && line.end_ms <= direct.end_ms
        })
        .filter_map(|line| other(line, heard));
    let alias = names.next()?;
    if names.any(|candidate| candidate != alias) {
        return None;
    }

    // Use exactly the same matching, gap, dialogue and padding rules as
    // the direct replay. Stop at the introduction to the new name.
    let previous = mentions(
        &seen[..=index],
        direct.file,
        direct.start_ms,
        None,
        Some(alias),
    );
    match previous.clips.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}
