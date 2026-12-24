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
    /// Prepare the complete JSON envelope under one authority/catalog/watch
    /// fence. Commit is the response's linearization point; callers disclose
    /// these bytes without a later unlocked stamp check.
    async fn prepare_media_cards_authorized(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _request: crate::api::types::media_cards::ResolveMediaCardsRequest,
    ) -> Result<Vec<u8>> {
        Err(crate::error::MediaError::InvalidMedia(
            "Card summaries unavailable".into(),
        ))
    }

    async fn prepare_all_indices_authorized(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
        _request: crate::api::types::catalog_indices::AllLibraryIndicesRequest,
    ) -> Result<Vec<u8>> {
        Err(crate::error::MediaError::InvalidMedia(
            "Combined indices unavailable".into(),
        ))
    }

    /// Optional presentation prefix for first display. Implementations
    /// without the extension return the regular index unchanged.
    async fn prepare_browse_page_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        request: crate::api::types::catalog_indices::AllLibraryIndicesRequest,
        _first_cards: usize,
    ) -> Result<Vec<u8>> {
        self.prepare_all_indices_authorized(corpus, request).await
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
