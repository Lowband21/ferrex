use async_trait::async_trait;

use crate::error::Result;
use crate::types::details::LibraryReference;
use crate::types::ids::LibraryId;
use crate::types::library::Library;

/// Repository port for library management within the catalog bounded context.
///
/// Implementations live in infra adapters (e.g., Postgres) and
/// must not leak infra types into domain/application layers.
#[async_trait]
pub trait LibraryRepository: Send + Sync {
    /// Create a library and return its identifier. That is another one than
    /// asked for if a library with the same folders was deleted lately: it is
    /// the same library then, and people find in it what they left.
    async fn create_library(&self, library: Library) -> Result<LibraryId>;

    /// Fetch a library by id.
    async fn get_library(&self, id: LibraryId) -> Result<Option<Library>>;

    /// An optional scanner preference on an existing video library.
    async fn anime_profile(&self, _id: LibraryId) -> Result<bool> {
        Ok(false)
    }

    /// Alternate names are file-specific and never select a provider ID.
    async fn refresh_film_names(
        &self,
        _library: LibraryId,
        _files: &[(String, Vec<String>)],
    ) -> Result<()> {
        Ok(())
    }

    /// A local ordering edit leaves the file, membership and watch key intact.
    async fn refresh_episode_orders(
        &self,
        _library: LibraryId,
        _files: &[(uuid::Uuid, crate::api::types::catalog::AnimeTags)],
    ) -> Result<()> {
        Ok(())
    }

    /// List all libraries.
    async fn list_libraries(&self) -> Result<Vec<Library>>;

    /// Changes a library. That is refused if somebody else has changed it
    /// since it `was` read, because it would undo what they did.
    async fn update_library(
        &self,
        was: &Library,
        library: Library,
    ) -> Result<()>;

    /// Delete a library by id.
    async fn delete_library(&self, id: LibraryId) -> Result<()>;

    /// Update the library's last_scan timestamp to now.
    async fn update_library_last_scan(&self, id: LibraryId) -> Result<()>;

    /// Lightweight library references for navigation and APIs.
    async fn list_library_references(&self) -> Result<Vec<LibraryReference>>;

    /// All families visible to this account, without filesystem paths.
    async fn catalog_directory(
        &self,
        _corpus: &crate::domain::content_access::AuthorizedCorpus,
    ) -> Result<Vec<ferrex_model::catalog::CatalogLibrary>> {
        Err(crate::error::MediaError::Internal(
            "Catalog directory is unavailable".into(),
        ))
    }

    /// Film/series archive consumers must never load an unrelated family
    /// as a movie. Include disabled roots so administrators can re-enable them.
    async fn video_references_in(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
    ) -> Result<Vec<LibraryReference>> {
        let mut result = Vec::new();
        for id in corpus.library_ids() {
            result.push(self.get_library_reference(id.0).await?);
        }
        Ok(result)
    }

    /// Fetch a single library reference by id (UUID of the library).
    async fn get_library_reference(
        &self,
        id: uuid::Uuid,
    ) -> Result<LibraryReference>;
}
