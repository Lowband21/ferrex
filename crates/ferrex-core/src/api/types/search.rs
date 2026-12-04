//! Deterministic, account-scoped global search. Pagination counts groups, never
//! individual episodes. Display cards are independent of client library caches.

use crate::query::types::{MediaFilters, SearchField};
use ferrex_model::{LibraryId, Media, MediaID};
use serde::{Deserialize, Serialize};
use unicode_normalization::{
    IsNormalized, UnicodeNormalization,
    char::{decompose_canonical, is_combining_mark},
    is_nfc_quick,
};
use uuid::Uuid;

/// Ignore Latin diacritics without erasing meaningful marks in other scripts.
/// Canonical composition keeps typed and decomposed spellings equivalent.
pub fn fold_search_accents(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let mut latin = false;
    let mut folded = String::with_capacity(text.len());
    let mut emit = |ch: char| {
        if is_combining_mark(ch) {
            if !latin {
                folded.push(ch);
            }
        } else {
            latin = ch.is_ascii_alphabetic()
                || matches!(ch, '\u{00c0}'..='\u{024f}' | '\u{1e00}'..='\u{1eff}');
            folded.push(ch);
        }
    };
    // Decompose only non-ASCII codepoints; most catalog text around an accented
    // name is already ASCII and needs no normalization buffer.
    for ch in text.chars() {
        if ch.is_ascii() {
            emit(ch);
        } else {
            decompose_canonical(ch, &mut emit);
        }
    }
    if is_nfc_quick(folded.chars()) == IsNormalized::Yes {
        folded
    } else {
        folded.nfc().collect()
    }
}

pub const GLOBAL_SEARCH_DEFAULT_PAGE_SIZE: usize = 20;
pub const GLOBAL_SEARCH_MAX_PAGE_SIZE: usize = 100;

/// Parent result kind, independent of the kinds of independently matching items.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GlobalSearchGroupType {
    Movie,
    Series,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalSearchRequest {
    pub text: String,
    #[serde(default = "default_fuzzy")]
    pub fuzzy: bool,
    #[serde(default = "default_fields")]
    pub fields: Vec<SearchField>,
    #[serde(default)]
    pub filters: MediaFilters,
    /// Select parent groups without excluding episode matches in Series groups.
    /// Omission preserves the existing request bytes and cursor fingerprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_type: Option<GlobalSearchGroupType>,
    #[serde(default = "default_page_size")]
    pub page_size: usize,
    #[serde(default)]
    pub cursor: Option<String>,
}

fn default_fuzzy() -> bool {
    true
}
fn default_fields() -> Vec<SearchField> {
    vec![SearchField::Title, SearchField::Cast, SearchField::Crew]
}
fn default_page_size() -> usize {
    GLOBAL_SEARCH_DEFAULT_PAGE_SIZE
}

impl GlobalSearchRequest {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            fuzzy: true,
            fields: default_fields(),
            filters: MediaFilters::default(),
            group_type: None,
            page_size: default_page_size(),
            cursor: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalSearchResponse {
    pub groups: Vec<GlobalSearchGroup>,
    pub total_groups: usize,
    pub next_cursor: Option<String>,
    pub policy_revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_type: Option<GlobalSearchGroupType>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalSearchGroup {
    pub id: String,
    pub card: GlobalSearchCard,
    /// None means this series is only the authorized anchor of episode matches.
    pub primary_match: Option<GlobalSearchMatch>,
    /// Only independently matching episodes; a series match creates none.
    pub episodes: Vec<GlobalSearchEpisode>,
    pub total_matching_episodes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalSearchEpisode {
    pub card: GlobalSearchCard,
    pub matched: GlobalSearchMatch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalSearchCard {
    pub id: String,
    pub media_id: MediaID,
    pub library_id: LibraryId,
    pub title: String,
    pub subtitle: Option<String>,
    pub year: Option<u16>,
    pub poster_iid: Option<Uuid>,
    pub poster_path: Option<String>,
    /// Canonical navigation/playback identity and metadata for native clients.
    pub media: Media,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlobalSearchMatch {
    pub tier: GlobalSearchMatchTier,
    pub field: SearchField,
    /// Human-readable evidence, e.g. "Cast: Sigourney Weaver".
    pub label: String,
}

/// These are ordered relevance categories, not confidence percentages.
#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum GlobalSearchMatchTier {
    Exact,
    Prefix,
    FullToken,
    StrongFuzzy,
}
