//! Match explanations for native search; server order and group identity stay intact.
use ferrex_core::{
    api::types::search::{GlobalSearchMatch, GlobalSearchMatchTier},
    query::types::SearchField,
};
use std::ops::Range;

/// The server's relevance bands, including the distinction between exact people
/// and speculative title spellings. Episode evidence belongs to its parent group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SearchResultSection {
    Titles,
    People,
    SimilarTitles,
    SimilarPeople,
    Other,
}

impl SearchResultSection {
    pub fn for_match(matched: &GlobalSearchMatch) -> Self {
        match (
            matched.field,
            matched.tier == GlobalSearchMatchTier::StrongFuzzy,
        ) {
            (SearchField::Title, false) => Self::Titles,
            (SearchField::Cast | SearchField::Crew, false) => Self::People,
            (SearchField::Title, true) => Self::SimilarTitles,
            (SearchField::Cast | SearchField::Crew, true) => {
                Self::SimilarPeople
            }
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Titles => "Title matches",
            Self::People => "Cast & crew matches",
            Self::SimilarTitles => "Similar titles",
            Self::SimilarPeople => "Similar cast & crew names",
            Self::Other => "Other matches",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SearchMatchPresentation {
    pub section: SearchResultSection,
    /// Only actual title evidence is highlighted, never an anchoring series,
    /// credit-only result, or guessed spelling.
    pub highlight_title: bool,
}

/// UTF-8 ranges in the displayed title. Match whole words, allowing only the
/// last query word to complete; numerical tokens must always match in full.
pub fn title_highlights(title: &str, query: &str) -> Vec<Range<usize>> {
    let mut words: Vec<_> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words.len() > 1 && matches!(words[0].as_str(), "the" | "a" | "an") {
        words.remove(0);
    }
    let title_words: Vec<_> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    if !words.iter().enumerate().all(|(i, query)| {
        title_words.iter().any(|word| {
            word == query
                || (i + 1 == words.len()
                    && !query.chars().all(char::is_numeric)
                    && word.starts_with(query))
        })
    }) {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut start = None;
    for (index, ch) in title.char_indices().chain([(title.len(), ' ')]) {
        if ch.is_alphanumeric() {
            start.get_or_insert(index);
        } else if let Some(begin) = start.take() {
            let word = &title[begin..index];
            let lower = word.to_lowercase();
            let matched = words.iter().enumerate().find(|(i, query)| {
                lower == **query
                    || (*i + 1 == words.len()
                        && !query.chars().all(char::is_numeric)
                        && lower.starts_with(query.as_str()))
            });
            if let Some((_, query)) = matched {
                // Lowercasing can expand a codepoint. Map the normalized prefix
                // back to a complete original character, never slice a codepoint.
                let mut count = 0;
                let end = word
                    .char_indices()
                    .find_map(|(offset, ch)| {
                        count += ch.to_lowercase().count();
                        (count >= query.chars().count())
                            .then_some(begin + offset + ch.len_utf8())
                    })
                    .unwrap_or(index);
                ranges.push(begin..end);
            }
        }
    }
    ranges
}
