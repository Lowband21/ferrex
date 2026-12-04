//! Deterministic title relevance shared by result ordering and page cursors.
use crate::{api::types::search::*, query::types::SearchField};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::HashMap};
use unicode_normalization::{
    IsNormalized, UnicodeNormalization, char::is_combining_mark, is_nfc_quick,
};

pub(super) fn normalize(text: &str) -> String {
    if text.is_ascii() {
        if !text.starts_with(' ')
            && !text.ends_with(' ')
            && !text.contains("  ")
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b' ')
        {
            return text.to_ascii_lowercase();
        }
        let mut normalized = String::with_capacity(text.len());
        let mut space = false;
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric() {
                if space && !normalized.is_empty() {
                    normalized.push(' ');
                }
                normalized.push(byte.to_ascii_lowercase() as char);
                space = false;
            } else {
                space = true;
            }
        }
        normalized
    } else if is_nfc_quick(text.chars()) == IsNormalized::Yes {
        normalize_chars(text.chars())
    } else {
        normalize_chars(text.nfc())
    }
}

fn normalize_chars(chars: impl Iterator<Item = char>) -> String {
    let mut normalized = String::new();
    let mut space = false;
    for ch in chars.flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() || is_combining_mark(ch) {
            if space && !normalized.is_empty() {
                normalized.push(' ');
            }
            normalized.push(ch);
            space = false;
        } else {
            space = true;
        }
    }
    normalized
}

fn without_article(text: &str) -> &str {
    match text.split_once(' ') {
        Some(("the" | "a" | "an", rest)) if !rest.is_empty() => rest,
        _ => text,
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
struct TextRank {
    // Literal exact, article-equivalent exact, phrase completion, all words, typo.
    kind: u8,
    edits: usize,
    unordered: bool,
    gaps: usize,
    extra_words: usize,
    completion: usize,
    start: usize,
    variant: u8,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TextMatch {
    pub(super) tier: GlobalSearchMatchTier,
    rank: TextRank,
}

impl TextMatch {
    fn new(
        tier: GlobalSearchMatchTier,
        kind: u8,
        words: usize,
        tokens: usize,
    ) -> Self {
        Self {
            tier,
            rank: TextRank {
                kind,
                edits: 0,
                unordered: false,
                gaps: 0,
                extra_words: words.saturating_sub(tokens),
                completion: 0,
                start: 0,
                variant: 0,
            },
        }
    }

    pub(super) fn exact() -> Self {
        Self::new(GlobalSearchMatchTier::Exact, 0, 0, 0)
    }

    pub(super) fn title_variant(mut self, variant: u8) -> Self {
        self.rank.kind = self.rank.kind.max(1);
        // Keep the accent preference inside each source: canonical (0/1),
        // original (2/3), alternate (4/5).
        self.rank.variant += variant;
        self
    }

    pub(super) fn evidence(
        self,
        field: SearchField,
        label: String,
    ) -> RankedMatch {
        let fuzzy = self.tier == GlobalSearchMatchTier::StrongFuzzy;
        let band = match (field, fuzzy) {
            (SearchField::Title, false) => 0,
            (SearchField::Cast | SearchField::Crew, false) => 1,
            (SearchField::Title, true) => 2,
            (SearchField::Cast | SearchField::Crew, true) => 3,
            _ => 4,
        };
        RankedMatch {
            evidence: GlobalSearchMatch {
                tier: self.tier,
                field,
                label,
            },
            rank: SearchRank {
                band,
                text: self.rank,
                field: match field {
                    SearchField::Title => 0,
                    SearchField::Cast => 1,
                    SearchField::Crew => 2,
                    SearchField::Overview => 3,
                    _ => 4,
                },
            },
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
pub(super) struct SearchRank {
    band: u8,
    text: TextRank,
    field: u8,
}

pub(super) struct RankedMatch {
    pub(super) evidence: GlobalSearchMatch,
    pub(super) rank: SearchRank,
}

struct QueryToken {
    text: String,
    length: usize,
    edits: usize,
    digits: usize,
    word_edits: HashMap<String, usize>,
}

struct PreparedMatcher {
    query: String,
    tokens: Vec<QueryToken>,
}

impl PreparedMatcher {
    fn new(query: &str) -> Self {
        let query = normalize(query);
        let tokens = query
            .split_whitespace()
            .map(|text| {
                let length = text.chars().count();
                QueryToken {
                    text: text.to_owned(),
                    length,
                    edits: if length >= 8 { 2 } else { 1 },
                    digits: text.chars().filter(|c| c.is_numeric()).count(),
                    word_edits: HashMap::new(),
                }
            })
            .collect();
        Self { query, tokens }
    }

    fn score(&mut self, text: &str, fuzzy: bool) -> Option<TextMatch> {
        if self.query.is_empty() || text.is_empty() {
            return None;
        }
        if text == self.query {
            return Some(TextMatch::exact());
        }
        // A complete phrase at the start is already the closest possible
        // completion. Broad catalog queries need no position-vector search.
        if text
            .strip_prefix(&self.query)
            .is_some_and(|rest| rest.starts_with(' '))
        {
            return Some(TextMatch::new(
                GlobalSearchMatchTier::Prefix,
                2,
                text.split_whitespace().count(),
                self.tokens.len(),
            ));
        }
        let words: Vec<_> = text.split_whitespace().collect();
        let count = self.tokens.len();
        if words.len() < count {
            return None;
        }
        // Numbers are mandatory literal tokens even during typo matching.
        // Reject impossible sequel/year queries before allocating match paths.
        if self.tokens.iter().any(|token| {
            token.digits > 0 && !words.contains(&token.text.as_str())
        }) {
            return None;
        }
        // Only the unfinished final word may be a prefix. Numbers remain exact.
        let matches = |index: usize, word: &str| {
            let token = &self.tokens[index];
            word == token.text
                || (index + 1 == count
                    && token.digits == 0
                    && word.starts_with(&token.text))
        };
        let mut best: Option<TextMatch> = None;
        let mut first_found = false;
        for start in 0..words.len() {
            if !matches(0, words[start]) {
                continue;
            }
            first_found = true;
            let mut matched = 1;
            let mut end = start;
            let mut next = start + 1;
            for index in 1..count {
                let Some(offset) =
                    words[next..].iter().position(|word| matches(index, word))
                else {
                    break;
                };
                next += offset;
                end = next;
                matched += 1;
                next += 1;
            }
            if matched != count {
                continue;
            }
            let gaps = end + 1 - start - count;
            let mut found = TextMatch::new(
                if gaps == 0 {
                    GlobalSearchMatchTier::Prefix
                } else {
                    GlobalSearchMatchTier::FullToken
                },
                if gaps == 0 { 2 } else { 3 },
                words.len(),
                count,
            );
            found.rank.gaps = gaps;
            found.rank.start = start;
            found.rank.completion =
                words[end].chars().count() - self.tokens[count - 1].length;
            if best.is_none_or(|old| found.rank < old.rank) {
                best = Some(found);
            }
        }
        if best.is_some() {
            return best;
        }
        // Exact earlier words plus a possible final prefix may occur out of order.
        let mut used = Vec::new();
        // A failed one-word match cannot become an unordered match, and every
        // unordered match still needs the first query word somewhere in the title.
        if first_found && count > 1 {
            used.resize(words.len(), false);
            let mut matched = 0;
            let mut first = words.len();
            let mut last = 0;
            let mut final_word = 0;
            for index in 0..count {
                let Some(position) = words
                    .iter()
                    .enumerate()
                    .position(|(pos, word)| !used[pos] && matches(index, word))
                else {
                    break;
                };
                used[position] = true;
                matched += 1;
                first = first.min(position);
                last = last.max(position);
                final_word = position;
            }
            if matched == count {
                let mut found = TextMatch::new(
                    GlobalSearchMatchTier::FullToken,
                    3,
                    words.len(),
                    count,
                );
                found.rank.unordered = true;
                found.rank.start = first;
                found.rank.gaps = last + 1 - first - count;
                found.rank.completion = words[final_word].chars().count()
                    - self.tokens[count - 1].length;
                return Some(found);
            }
        }
        if !fuzzy {
            return None;
        }
        if count == 1 && self.query.chars().count() >= 3 {
            let initials =
                || words.iter().filter_map(|word| word.chars().next());
            if initials().eq(self.query.chars())
                || (without_article(text) != text
                    && initials().skip(1).eq(self.query.chars()))
            {
                return Some(TextMatch::new(
                    GlobalSearchMatchTier::StrongFuzzy,
                    4,
                    words.len(),
                    count,
                ));
            }
        }
        let mut found = TextMatch::new(
            GlobalSearchMatchTier::StrongFuzzy,
            4,
            words.len(),
            count,
        );
        if count > 1 {
            used.resize(words.len(), false);
            used.fill(false);
        }
        for token in &mut self.tokens {
            let mut closest = None;
            for (position, word) in words.iter().enumerate() {
                if count > 1 && used[position] {
                    continue;
                }
                let edits = if *word == token.text {
                    0
                } else {
                    if token.length < 4 || token.digits > 0 {
                        continue;
                    }
                    let length = word.chars().count();
                    let digits =
                        word.chars().filter(|c| c.is_numeric()).count();
                    if token.length.abs_diff(length) > token.edits
                        || token.digits.abs_diff(digits) > token.edits
                    {
                        continue;
                    }
                    if let Some(edits) = token.word_edits.get(*word) {
                        *edits
                    } else {
                        let edits = edit_distance(&token.text, word);
                        token.word_edits.insert((*word).to_owned(), edits);
                        edits
                    }
                };
                if edits <= token.edits
                    && closest.is_none_or(|old| (edits, position) < old)
                {
                    closest = Some((edits, position));
                }
            }
            let (edits, position) = closest?;
            if count > 1 {
                used[position] = true;
            }
            found.rank.edits += edits;
        }
        Some(found)
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<_> = b.chars().collect();
    let mut previous: Vec<_> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut current = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            current[j + 1] = (current[j] + 1)
                .min(previous[j + 1] + 1)
                .min(previous[j] + usize::from(ca != *cb));
        }
        previous = current;
    }
    previous[b.len()]
}

pub(super) struct MatchMemo {
    query: PreparedMatcher,
    literal_non_ascii: Vec<char>,
    article_query: Option<PreparedMatcher>,
    folded_query: PreparedMatcher,
    folded_article_query: Option<PreparedMatcher>,
    fuzzy: bool,
    matches: HashMap<String, Option<TextMatch>>,
}

impl MatchMemo {
    pub(super) fn new(query: &str, fuzzy: bool, title: bool) -> Self {
        let normalized = normalize(query);
        let folded = fold_search_accents(&normalized);
        Self {
            query: PreparedMatcher::new(&normalized),
            literal_non_ascii: normalized
                .chars()
                .filter(|ch| !ch.is_ascii())
                .collect(),
            article_query: title
                .then(|| PreparedMatcher::new(without_article(&normalized))),
            folded_query: PreparedMatcher::new(&folded),
            folded_article_query: title
                .then(|| PreparedMatcher::new(without_article(&folded))),
            fuzzy,
            matches: HashMap::new(),
        }
    }

    pub(super) fn get(&mut self, raw: &str) -> Option<TextMatch> {
        if let Some(found) = self.matches.get(raw) {
            return *found;
        }
        let found = self.score(raw);
        self.matches.insert(raw.to_owned(), found);
        found
    }

    /// Work titles and aliases are usually unique. Keep word-distance reuse,
    /// without allocating a whole-title cache entry for each catalog name.
    /// Repeated episode names still use `get` above.
    pub(super) fn score(&mut self, raw: &str) -> Option<TextMatch> {
        let text = normalize(raw);
        let folded = if text.is_ascii() {
            (self.folded_query.query != self.query.query)
                .then_some(Cow::Borrowed(text.as_str()))
        } else {
            let folded = fold_search_accents(&text);
            (folded != text || self.folded_query.query != self.query.query)
                .then_some(Cow::Owned(folded))
        };
        // A literal match needs every query character. If an accented character
        // is absent, score only the folded spelling rather than an impossible
        // literal spelling, including in titles with different accents.
        let mut found = if folded.is_some()
            && self.literal_non_ascii.iter().any(|ch| !text.contains(*ch))
        {
            None
        } else {
            score_forms(
                &mut self.query,
                &mut self.article_query,
                &text,
                self.fuzzy && folded.is_none(),
            )
        };
        if let Some(folded) = folded
            && let Some(alternate) = score_forms(
                &mut self.folded_query,
                &mut self.folded_article_query,
                &folded,
                self.fuzzy,
            )
            .map(|m| m.title_variant(1))
            && found.is_none_or(|old| alternate.rank < old.rank)
        {
            found = Some(alternate);
        }
        found
    }
}

fn score_forms(
    query: &mut PreparedMatcher,
    article_query: &mut Option<PreparedMatcher>,
    text: &str,
    fuzzy: bool,
) -> Option<TextMatch> {
    let mut found = query.score(text, fuzzy);
    if let Some(article) = article_query
        && (article.query != query.query || without_article(text) != text)
        && let Some(mut alternate) = article.score(without_article(text), fuzzy)
    {
        alternate.rank.kind = alternate.rank.kind.max(1);
        if found.is_none_or(|old| alternate.rank < old.rank) {
            found = Some(alternate);
        }
    }
    found
}
