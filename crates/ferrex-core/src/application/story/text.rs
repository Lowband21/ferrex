//! Text normalization and exact phrase search on one played span at a time.

use super::{Line, MOMENT_MS};
use unicode_normalization::{
    IsNormalized, UnicodeNormalization, char::is_combining_mark, is_nfc_quick,
};

const ADJACENT_MS: u64 = 1_500;

/// Sound descriptions and song captions are searchable on request. Avoid
/// inferring a connection from a repeated door creak or theme tune.
pub(super) fn dialogue(text: &str) -> bool {
    let line = text.trim();
    !(line.starts_with(['♪', '♫'])
        || line.ends_with(['♪', '♫'])
        || (line.starts_with('[') && line.ends_with(']'))
        || (line.starts_with('(') && line.ends_with(')')))
}

// For these scripts, keep each base character with its combining marks.
// This permits a literal sequence to start or end inside a subtitle that
// contains no spaces, without a dictionary or a locale from the viewer.
fn compact_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0e00..=0x0eff // Thai, Lao
            | 0x1000..=0x109f | 0xa9e0..=0xa9ff | 0xaa60..=0xaa7f // Myanmar
            | 0x1780..=0x17ff // Khmer
            | 0x3040..=0x30ff | 0x31f0..=0x31ff | 0xff66..=0xff9f // Kana
            | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff // Han
            | 0x20000..=0x323af
            | 0xac00..=0xd7af // Hangul
    )
}

pub(super) fn compact(word: &str) -> bool {
    word.chars().next().is_some_and(compact_char)
}

/// Preserve initial capitals and likely terms of address as bits per token.
/// Only the first 48 tokens of a caption participate in automatic links.
/// Explicit queries can match anywhere in the caption and ignore this mask.
pub(super) fn normalize(text: &str) -> (String, u64, u64) {
    let mut result = String::with_capacity(text.len());
    let mut capitalized = 0;
    let mut comma_after = 0;
    let mut last = 0;
    let mut bit = 1u64;
    let mut space = false;
    let mut separate = false;
    let mut emit = |ch: char| {
        if !ch.is_ascii()
            && !space
            && !result.is_empty()
            && is_combining_mark(ch)
        {
            result.push(ch);
        } else if ch.is_alphanumeric() {
            let single = !ch.is_ascii() && compact_char(ch);
            if space || separate || single || result.is_empty() {
                if !result.is_empty() {
                    result.push(' ');
                }
                if ch.is_uppercase() {
                    capitalized |= bit;
                }
                last = bit;
                bit <<= 1;
            }
            if ch.is_ascii() {
                result.push(ch.to_ascii_lowercase());
            } else if ch == 'ς' {
                // A Greek final sigma is the same letter at a word boundary.
                result.push('σ');
            } else {
                result.extend(ch.to_lowercase());
            }
            space = false;
            separate = single;
        } else {
            if matches!(ch, ',' | '，' | '،') {
                comma_after |= last;
            }
            space = true;
            separate = false;
        }
    };
    if text.is_ascii() || is_nfc_quick(text.chars()) == IsNormalized::Yes {
        text.chars().for_each(&mut emit);
    } else {
        text.nfc().for_each(&mut emit);
    }
    // "Rosa, look", "where, Rosa, is it?" and "look, Rosa?" address
    // Rosa. "Where is Rosa?" and "Rosa?" ask about her. Keep all words
    // in the normalized text so an explicit search can find either use.
    let preceded = comma_after << 1;
    let addressed =
        capitalized & (comma_after & (1 | preceded) | last & preceded);
    (result, capitalized, addressed)
}

/// The scanner and transient reader insert the same privacy labels.
/// Leave them visible in captions, but never turn two masked addresses
/// into a repeated name or an offered "redacted email" thread.
pub(super) fn dialogue_words(text: &str) -> (String, u64, u64) {
    if !text.contains("[REDACTED:") {
        return normalize(text);
    }
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("[REDACTED:") {
        clean.push_str(before);
        clean.push(' ');
        rest = after.split_once(']').map_or("", |(_, end)| end);
    }
    clean.push_str(rest);
    normalize(&clean)
}

pub(super) fn adjacent(lines: &[Line], i: usize) -> Option<&Line> {
    lines.get(i + 1).filter(|next| {
        next.start_ms.saturating_sub(lines[i].end_ms) <= ADJACENT_MS
            && next.end_ms > lines[i].end_ms
            && next.end_ms - lines[i].start_ms <= MOMENT_MS
    })
}

/// Knuth-Morris-Pratt over normalized tokens. A repetitive query costs
/// linear work, including matches across several adjacent captions.
pub(super) struct Phrase<'a> {
    words: Vec<&'a str>,
    fallback: Vec<usize>,
}

impl<'a> Phrase<'a> {
    pub(super) fn new(normalized: &'a str) -> Option<Self> {
        let words: Vec<_> = normalized.split_ascii_whitespace().collect();
        if words.is_empty() {
            return None;
        }
        let mut phrase = Self {
            fallback: vec![0; words.len()],
            words,
        };
        for i in 1..phrase.words.len() {
            let prefix = phrase.fallback[i - 1];
            phrase.fallback[i] = phrase.advance(prefix, phrase.words[i]);
        }
        Some(phrase)
    }

    fn advance(&self, mut matched: usize, word: &str) -> usize {
        while matched > 0 && self.words[matched] != word {
            matched = self.fallback[matched - 1];
        }
        matched + usize::from(self.words[matched] == word)
    }

    pub(super) fn matches(
        &self,
        lines: &[Line],
        mut visit: impl FnMut(usize, usize),
    ) {
        // Only the most recent phrase-length of line numbers is needed
        // to find the start of a hit that spans multiple captions.
        let n = self.words.len();
        let mut recent = vec![0; n];
        let mut cursor = 0;
        let mut matched = 0;
        let mut previous = None;
        for (i, line) in lines.iter().enumerate() {
            if matched > 0 && adjacent(lines, i - 1).is_none() {
                matched = 0;
            }
            for word in line.text.split_ascii_whitespace() {
                recent[cursor] = i;
                cursor = (cursor + 1) % n;
                matched = self.advance(matched, word);
                if matched == n {
                    let first = recent[cursor];
                    if previous != Some((first, i))
                        && line.end_ms - lines[first].start_ms <= MOMENT_MS
                    {
                        visit(first, i);
                        previous = Some((first, i));
                    }
                    matched = self.fallback[n - 1];
                }
            }
        }
    }
}
