//! Global search, bound to the requesting authority and tab.
mod discovery;
use ferrex_client_core::{
    ResponseError,
    catalog_index::CatalogMediaKind,
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::ContentRoute,
    search::{
        SearchCard, SearchGroup, SearchHighlight, SearchPage, SearchQuery,
        SearchRequest, SearchSection,
    },
};
use std::sync::Arc;

#[uniffi::remote(Enum)]
pub enum SearchSection {
    Titles,
    People,
    SimilarTitles,
    SimilarPeople,
    Other,
}

#[uniffi::remote(Record)]
pub struct SearchHighlight {
    pub start: u32,
    pub end: u32,
}

#[uniffi::remote(Record)]
pub struct SearchQuery {
    pub text: String,
    pub tab: CatalogMediaKind,
    pub libraries: Vec<String>,
    pub page_size: u32,
    pub cursor: Option<String>,
}

#[uniffi::remote(Record)]
pub struct SearchCard {
    pub route: ContentRoute,
    pub title: String,
    pub subtitle: String,
    pub poster_id: Option<String>,
    pub highlights: Vec<SearchHighlight>,
}

#[uniffi::remote(Record)]
pub struct SearchGroup {
    pub id: String,
    pub section: SearchSection,
    pub parent: SearchCard,
    pub episodes: Vec<SearchCard>,
    pub matching_episodes: u32,
}

#[uniffi::remote(Record)]
pub struct SearchPage {
    pub query: String,
    pub groups: Vec<SearchGroup>,
    pub total_groups: u32,
    pub next_cursor: Option<String>,
}

/// A page request paired with its answer decoder.
#[derive(Debug, uniffi::Object)]
pub struct SearchRequestHandle(SearchRequest);

#[uniffi::export]
impl SearchRequestHandle {
    #[uniffi::constructor]
    pub fn new(
        grant: FeatureGrant,
        query: SearchQuery,
    ) -> Result<Arc<Self>, FeatureRequestError> {
        Ok(Arc::new(Self(SearchRequest::new(grant, query)?)))
    }

    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.request()
    }

    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<SearchPage, ResponseError> {
        self.0.decode(status, retry_after.as_deref(), &body)
    }
}
