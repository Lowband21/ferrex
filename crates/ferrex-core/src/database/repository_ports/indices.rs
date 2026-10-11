use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    api::types::FilterIndicesRequest,
    error::Result,
    query::types::{SortBy, SortOrder},
    types::LibraryId,
};

/// Repository for working with precomputed index data such as
/// `movie_sort_positions` and filtered index lookups.
#[async_trait]
pub trait IndicesRepository: Send + Sync {
    async fn resolve_media_cards_authorized(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _request: crate::api::types::media_cards::ResolveMediaCardsRequest,
    ) -> Result<crate::api::types::media_cards::ResolveMediaCardsResponse> {
        Err(crate::error::MediaError::InvalidMedia(
            "Card summaries unavailable".into(),
        ))
    }

    async fn media_card_stamp_is_current(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _stamp: &crate::api::types::catalog_indices::AllLibraryIndexStamp,
    ) -> Result<bool> {
        Err(crate::error::MediaError::InvalidMedia(
            "Card stamp verification unavailable".into(),
        ))
    }

    async fn fetch_all_indices_authorized(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _request: crate::api::types::catalog_indices::AllLibraryIndicesRequest,
    ) -> Result<crate::api::types::catalog_indices::AllLibraryIndicesResponse>
    {
        Err(crate::error::MediaError::InvalidMedia(
            "Combined indices unavailable".into(),
        ))
    }

    /// Shared expressive engine, fenced by server-derived catalog authority.
    async fn fetch_filtered_indices_authorized(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _library_id: LibraryId,
        _kind: crate::query::types::MediaTypeFilter,
        _spec: &FilterIndicesRequest,
    ) -> Result<Vec<u32>> {
        Err(crate::error::MediaError::InvalidMedia(
            "Shared library filtering unavailable".into(),
        ))
    }

    /// Rebuild the precomputed movie sort positions for a library.
    async fn rebuild_movie_sort_positions(
        &self,
        library_id: LibraryId,
    ) -> Result<()>;

    /// Fetch presorted movie indices for the given library using the
    /// precomputed position columns. Returns zero-based offsets.
    async fn fetch_sorted_movie_indices(
        &self,
        library_id: LibraryId,
        sort: SortBy,
        order: SortOrder,
        offset: Option<usize>,
        limit: Option<usize>,
    ) -> Result<Vec<u32>>;

    /// Fetch filtered movie indices for the given library based on the
    /// provided filter specification. Returns zero-based offsets matching the
    /// order defined in the query.
    async fn fetch_filtered_movie_indices(
        &self,
        library_id: LibraryId,
        spec: &FilterIndicesRequest,
        user_id: Option<Uuid>,
    ) -> Result<Vec<u32>>;
}
