//! Match explanations for native search; server order and group identity stay intact.
use ferrex_core::{
    api::types::search::{
        GlobalSearchMatch, GlobalSearchMatchTier, fold_search_accents,
    },
    query::types::SearchField,
};
use std::ops::Range;
use unicode_normalization::char::is_combining_mark;

fn word_character(ch: char) -> bool {
    ch.is_alphanumeric() || is_combining_mark(ch)
}

fn folded_word(word: &str) -> String {
    fold_search_accents(
        &word
            .chars()
            .flat_map(char::to_lowercase)
            .collect::<String>(),
    )
}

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
        .split(|c: char| !word_character(c))
        .filter(|word| !word.is_empty())
        .map(folded_word)
        .collect();
    if words.len() > 1 && matches!(words[0].as_str(), "the" | "a" | "an") {
        words.remove(0);
    }
    let title_words: Vec<_> = title
        .split(|c: char| !word_character(c))
        .filter(|word| !word.is_empty())
        .map(folded_word)
        .collect();
    if !words.iter().enumerate().all(|(i, query)| {
        title_words.iter().any(|word| {
            word == query
                || (i + 1 == words.len()
                    && !query.chars().any(char::is_numeric)
                    && word.starts_with(query))
        })
    }) {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut start = None;
    for (index, ch) in title.char_indices().chain([(title.len(), ' ')]) {
        if word_character(ch) {
            start.get_or_insert(index);
        } else if let Some(begin) = start.take() {
            let word = &title[begin..index];
            let lower = folded_word(word);
            let matched = words.iter().enumerate().find(|(i, query)| {
                lower == **query
                    || (*i + 1 == words.len()
                        && !query.chars().any(char::is_numeric)
                        && lower.starts_with(query.as_str()))
            });
            if let Some((_, query)) = matched {
                // Case folding can expand a character and accent folding can
                // remove one. Measure whole original prefixes, then include any
                // following combining marks so emphasis never splits an accent.
                let mut end = word
                    .char_indices()
                    .find_map(|(offset, ch)| {
                        let end = offset + ch.len_utf8();
                        (folded_word(&word[..end]).chars().count()
                            >= query.chars().count())
                        .then_some(end)
                    })
                    .unwrap_or(word.len());
                end += word[end..]
                    .chars()
                    .take_while(|ch| is_combining_mark(*ch))
                    .map(char::len_utf8)
                    .sum::<usize>();
                ranges.push(begin..begin + end);
            }
        }
    }
    ranges
}
