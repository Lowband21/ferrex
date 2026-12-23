use crate::{
    api::types::{RatingValue, ScalarRange},
    domain::watch::{ItemWatchStatus, WatchStatusFilter},
};
use ferrex_model::MediaID;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

/// Main query structure that works everywhere
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MediaQuery {
    /// Additional validated Boolean predicates, shared with Discover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<super::expression::QueryExpression>,
    pub filters: MediaFilters,
    pub sort: SortCriteria,
    pub search: Option<SearchQuery>,
    pub pagination: Pagination,
    pub user_context: Option<Uuid>, // For watch status integration
}

/// Media filtering options
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MediaFilters {
    pub media_type: Option<MediaTypeFilter>,
    pub watch_status: Option<WatchStatusFilter>,
    pub genres: Vec<String>,
    /// Match any of these primary parental ratings. Empty includes every title.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub content_ratings: Vec<String>,
    pub year_range: Option<ScalarRange<u16>>,
    pub rating_range: Option<ScalarRange<RatingValue>>,
    pub resolution_range: Option<ScalarRange<u16>>,
    pub library_ids: Vec<Uuid>,
}

/// Filter by media type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum MediaTypeFilter {
    Movie,
    Series,
    Season,
    Episode,
}

/// Sort criteria for queries
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SortCriteria {
    pub primary: SortBy,
    pub order: SortOrder,
    pub secondary: Option<SortBy>, // For stable sorting
}

impl Default for SortCriteria {
    fn default() -> Self {
        Self {
            primary: SortBy::Title,
            order: SortOrder::Ascending,
            secondary: None,
        }
    }
}

/// Fields available for sorting
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    Title,
    DateAdded,
    CreatedAt,
    ReleaseDate,
    LastWatched,   // Requires user context
    WatchProgress, // Requires user context
    Rating,
    Runtime,
    Popularity,
    Bitrate,
    FileSize,
    ContentRating,
    Resolution,
}

impl SortBy {
    /// Initial direction when a person selects a different sort field.
    /// Stored queries and explicit directions must not be rewritten with this default.
    pub const fn default_order(self) -> SortOrder {
        match self {
            Self::Title | Self::ContentRating => SortOrder::Ascending,
            Self::DateAdded
            | Self::CreatedAt
            | Self::ReleaseDate
            | Self::LastWatched
            | Self::WatchProgress
            | Self::Rating
            | Self::Runtime
            | Self::Popularity
            | Self::Bitrate
            | Self::FileSize
            | Self::Resolution => SortOrder::Descending,
        }
    }
}

/// Sort order
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum SortOrder {
    Ascending,
    Descending,
}

/// Search query options
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchQuery {
    pub text: String,
    pub fields: Vec<SearchField>,
    pub fuzzy: bool,
}

/// Fields to search in
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchField {
    Title,
    Overview,
    Cast,
    Crew,
    Genre,
    All,
}

/// Pagination options
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Pagination {
    pub offset: usize,
    pub limit: usize,
}

impl Default for Pagination {
    fn default() -> Self {
        Self {
            offset: 0,
            limit: 20,
        }
    }
}

/// Query result types - indicates where data comes from
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum QueryResult<T> {
    /// Client-side immediate results
    Local(Vec<T>),
    /// Server query needed
    Remote(QueryEndpoint),
    /// Hybrid approach - some local, may need more from server
    Partial {
        local: Vec<T>,
        remote: Option<QueryEndpoint>,
    },
}

/// Remote query endpoint specification
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryEndpoint {
    pub url: String,
    pub params: HashMap<String, String>,
}

/// Combined media ID with user watch status
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaWithStatus {
    pub id: MediaID,
    pub watch_status: Option<ItemWatchStatus>,
}

impl MediaWithStatus {
    /// Note: returns false if inner watch status is none
    pub fn is_completed(&self) -> bool {
        match &self.watch_status {
            Some(iws) => match iws {
                ItemWatchStatus::InProgress(_) => false,
                ItemWatchStatus::Completed(_) => true,
            },
            None => false,
        }
    }
}

/// Query execution error
#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error)]
pub enum QueryError {
    #[error("Invalid query parameters")]
    InvalidQuery(String),

    #[error("Network error")]
    NetworkError,

    #[error("Server error")]
    ServerError(String),

    #[error("Deserialization error")]
    DeserializationError,
}
