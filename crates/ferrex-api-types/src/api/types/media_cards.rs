//! Bounded presentation summaries, independent of canonical full `Media`.
use super::catalog_indices::AllLibraryIndexStamp;
use ferrex_model::{LibraryId, MediaID};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MEDIA_CARDS_VERSION: u16 = 1;
pub const MEDIA_CARDS_LIMIT: usize = 50;
pub const MEDIA_CARDS_SYNOPSIS_CHARACTERS: usize = 200;
pub const MEDIA_CARDS_MAX_RESPONSE_BYTES: usize = 256 * 1024;
pub const MEDIA_CARDS_DEADLINE_SECONDS: u64 = 5;

/// Only Movie and Series identities are accepted by schema version 1.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveMediaCardsRequest {
    pub schema_version: u16,
    pub request_id: Uuid,
    pub media_ids: Vec<MediaID>,
    pub expected: Option<AllLibraryIndexStamp>,
}

/// Extra facts for the visible card window only. Resolution is the stored
/// height, file size is in bytes. For series these are the maximum height
/// and the sum of the available episodes' sizes, as in the catalog order.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaCardFacts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_minutes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating_tenths: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_rating: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_size: Option<u64>,
    /// Up to two short names to fill remaining space in Wide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
}

impl MediaCardFacts {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Optional metadata is unknown when absent. This is never a partial `Media`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaCardSummary {
    pub title: String,
    pub year: Option<i32>,
    /// At most 200 Unicode characters of retained source text, never generated.
    pub synopsis: Option<String>,
    pub poster_iid: Option<Uuid>,
    pub backdrop_iid: Option<Uuid>,
    /// Canonical reference color, preserving the native color-parser input.
    #[serde(default)]
    pub theme_color: Option<String>,
    /// Local season-reference count, matching native series-bundle captions.
    #[serde(default)]
    pub available_seasons: Option<u16>,
    /// Snapshot presence, including null, takes precedence over normalized data.
    #[serde(default)]
    pub number_of_seasons: Option<u16>,
    #[serde(default, skip_serializing_if = "MediaCardFacts::is_empty")]
    pub facts: MediaCardFacts,
}

impl MediaCardSummary {
    /// Retained struct and owned string allocation bytes. Cache owners add their
    /// own entry/key overhead; new poster scalars are included here together.
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.title.capacity()
            + self.synopsis.as_ref().map_or(0, String::capacity)
            + self.theme_color.as_ref().map_or(0, String::capacity)
            + self
                .facts
                .content_rating
                .as_ref()
                .map_or(0, String::capacity)
            + self.facts.genres.capacity() * std::mem::size_of::<String>()
            + self
                .facts
                .genres
                .iter()
                .map(String::capacity)
                .sum::<usize>()
    }
}

/// One result per requested identity in request order. Both optional fields
/// are null for denied, missing or physically unavailable media.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolvedMediaCard {
    pub media_id: MediaID,
    pub library_id: Option<LibraryId>,
    pub summary: Option<MediaCardSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveMediaCardsResponse {
    pub schema_version: u16,
    pub request_id: Uuid,
    pub stamp: AllLibraryIndexStamp,
    pub items: Vec<ResolvedMediaCard>,
}
