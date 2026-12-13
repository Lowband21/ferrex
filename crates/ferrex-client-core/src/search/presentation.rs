//! Search result bands and Android-compatible UTF-16 display ranges.
use ferrex_api_types::{
    api::types::search::{
        GlobalSearchMatch, GlobalSearchMatchTier, fold_search_accents,
    },
    query::types::SearchField,
};
use regex::Regex;
use std::sync::LazyLock;
use unicode_normalization::char::is_combining_mark;

/// Section of a whole group, including its independently matched episodes.
/// The ordering selects the best evidence without reordering groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SearchSection {
    /// A title matched.
    Titles,
    /// A person matched.
    People,
    /// A similar title matched.
    SimilarTitles,
    /// A similar name matched.
    SimilarPeople,
    /// Another field matched.
    Other,
}

impl SearchSection {
    pub(super) fn of(evidence: &GlobalSearchMatch) -> Self {
        match (evidence.field, evidence.tier) {
            (SearchField::Title, GlobalSearchMatchTier::StrongFuzzy) => {
                Self::SimilarTitles
            }
            (SearchField::Title, _) => Self::Titles,
            (
                SearchField::Cast | SearchField::Crew,
                GlobalSearchMatchTier::StrongFuzzy,
            ) => Self::SimilarPeople,
            (SearchField::Cast | SearchField::Crew, _) => Self::People,
            _ => Self::Other,
        }
    }
}

/// Half-open interval in the displayed title, including any episode prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchHighlight {
    /// First highlighted UTF-16 code unit.
    pub start: u32,
    /// First code unit after the match.
    pub end: u32,
}

fn fold(text: &str) -> String {
    fold_search_accents(&text.to_lowercase())
}

static WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\pL\pN][\pL\pN\pM]*").expect("valid word expression")
});
static DIGIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{Nd}").expect("valid digit expression"));

pub(super) struct Terms {
    words: Vec<String>,
    prefix: bool,
}

impl Terms {
    pub(super) fn new(query: &str) -> Self {
        let mut words: Vec<_> =
            WORD.find_iter(query).map(|m| fold(m.as_str())).collect();
        if words.len() > 1 && matches!(words[0].as_str(), "a" | "an" | "the") {
            words.remove(0);
        }
        let prefix = words.last().is_some_and(|last| !DIGIT.is_match(last));
        Self { words, prefix }
    }

    pub(super) fn highlights(&self, title: &str) -> Vec<SearchHighlight> {
        if self.words.is_empty() {
            return Vec::new();
        }
        let mut ranges = Vec::new();
        let mut found = vec![false; self.words.len()];
        let mut offset = 0;
        let mut last = 0;
        for token in WORD.find_iter(title) {
            offset += title[last..token.start()].encode_utf16().count();
            last = token.start();
            let word = fold(token.as_str());
            let mut first = None;
            for (index, needle) in self.words.iter().enumerate() {
                if word == *needle
                    || (self.prefix
                        && index + 1 == self.words.len()
                        && word.starts_with(needle))
                {
                    found[index] = true;
                    first.get_or_insert(needle);
                }
            }
            if let Some(needle) = first {
                if ranges.len() == crate::WINDOW_MAX {
                    // Decoration is all-or-nothing. Never truncate a match.
                    return Vec::new();
                }
                let count = highlighted_units(token.as_str(), needle);
                ranges.push(SearchHighlight {
                    start: offset as u32,
                    end: (offset + count) as u32,
                });
            }
        }
        if found.contains(&false) {
            Vec::new()
        } else {
            ranges
        }
    }
}

// Fold only the prefix consumed so far. Counting bytes of the normalized
// string would address the wrong glyph after a decomposed accent or emoji.
fn highlighted_units(word: &str, needle: &str) -> usize {
    let target = needle.encode_utf16().count();
    let mut chars = word.char_indices().peekable();
    let mut units = 0;
    while let Some((offset, ch)) = chars.next() {
        units += ch.len_utf16();
        if fold(&word[..offset + ch.len_utf8()]).encode_utf16().count()
            >= target
        {
            while let Some((_, mark)) =
                chars.next_if(|(_, c)| is_combining_mark(*c))
            {
                units += mark.len_utf16();
            }
            break;
        }
    }
    units
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn highlights_use_display_units_and_require_all_terms() {
        let ranges = |title: &str, query: &str| {
            Terms::new(query)
                .highlights(title)
                .into_iter()
                .map(|r| (r.start, r.end))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ranges("🎥 Café Café Noir", "the cafe no"),
            [(3, 7), (8, 13), (14, 16)]
        );
        assert_eq!(ranges("The 12th", "1"), []);
        assert_eq!(ranges("Midnight Sun", "mid sun"), []);
        assert_eq!(ranges("ガ カ", "カ"), [(2, 3)]);
        assert_eq!(ranges("↳ The Deep", "deep deep"), [(6, 10)]);
    }
}
