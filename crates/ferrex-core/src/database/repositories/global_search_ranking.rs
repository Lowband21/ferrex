//! Deterministic title relevance shared by result ordering and page cursors.
use crate::{api::types::search::*, query::types::SearchField};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub(super) fn normalize(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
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
            },
        }
    }

    pub(super) fn exact() -> Self {
        Self::new(GlobalSearchMatchTier::Exact, 0, 0, 0)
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
                    digits: text.chars().filter(char::is_ascii_digit).count(),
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
        // Only the unfinished final word may be a prefix. Numbers remain exact.
        let matches = |index: usize, word: &str| {
            let token = &self.tokens[index];
            word == token.text
                || (index + 1 == count
                    && token.digits == 0
                    && word.starts_with(&token.text))
        };
        let mut best: Option<TextMatch> = None;
        for start in 0..words.len() {
            if !matches(0, words[start]) {
                continue;
            }
            let mut positions = vec![start];
            let mut next = start + 1;
            for index in 1..count {
                let Some(offset) =
                    words[next..].iter().position(|word| matches(index, word))
                else {
                    break;
                };
                next += offset;
                positions.push(next);
                next += 1;
            }
            if positions.len() != count {
                continue;
            }
            let end = *positions.last().unwrap();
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
        let mut used = vec![false; words.len()];
        let mut positions = Vec::new();
        for index in 0..count {
            let Some(position) = words
                .iter()
                .enumerate()
                .position(|(pos, word)| !used[pos] && matches(index, word))
            else {
                break;
            };
            used[position] = true;
            positions.push(position);
        }
        if positions.len() == count {
            let mut found = TextMatch::new(
                GlobalSearchMatchTier::FullToken,
                3,
                words.len(),
                count,
            );
            found.rank.unordered = true;
            found.rank.start = *positions.iter().min().unwrap();
            found.rank.gaps =
                positions.iter().max().unwrap() + 1 - found.rank.start - count;
            found.rank.completion =
                words[*positions.last().unwrap()].chars().count()
                    - self.tokens[count - 1].length;
            return Some(found);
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
        used.fill(false);
        for token in &mut self.tokens {
            let mut closest = None;
            for (position, word) in words.iter().enumerate() {
                if used[position] {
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
                        word.chars().filter(char::is_ascii_digit).count();
                    if token.length.abs_diff(length) > token.edits
                        || token.digits.abs_diff(digits) > token.edits
                    {
                        continue;
                    }
                    *token
                        .word_edits
                        .entry((*word).to_owned())
                        .or_insert_with(|| edit_distance(&token.text, word))
                };
                if edits <= token.edits
                    && closest.is_none_or(|old| (edits, position) < old)
                {
                    closest = Some((edits, position));
                }
            }
            let (edits, position) = closest?;
            used[position] = true;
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
    article_query: Option<PreparedMatcher>,
    fuzzy: bool,
    matches: HashMap<String, Option<TextMatch>>,
}

impl MatchMemo {
    pub(super) fn new(query: &str, fuzzy: bool, title: bool) -> Self {
        let normalized = normalize(query);
        Self {
            query: PreparedMatcher::new(&normalized),
            article_query: title
                .then(|| PreparedMatcher::new(without_article(&normalized))),
            fuzzy,
            matches: HashMap::new(),
        }
    }

    pub(super) fn get(&mut self, raw: &str) -> Option<TextMatch> {
        if let Some(found) = self.matches.get(raw) {
            return *found;
        }
        let text = normalize(raw);
        let mut found = self.query.score(&text, self.fuzzy);
        if let Some(query) = &mut self.article_query
            && (query.query != self.query.query
                || without_article(&text) != text)
        {
            if let Some(mut alternate) =
                query.score(without_article(&text), self.fuzzy)
            {
                if alternate.rank.kind == 0 {
                    alternate.rank.kind = 1;
                }
                if found.is_none_or(|old| alternate.rank < old.rank) {
                    found = Some(alternate);
                }
            }
        }
        self.matches.insert(raw.to_owned(), found);
        found
    }
}
