use super::archive_publication::ArchiveCache;
pub use super::archive_publication::ArchiveWireFormat as MovieBatchWireFormat;
use axum::{body::Bytes, http::StatusCode};
use ferrex_core::{
    application::unit_of_work::AppUnitOfWork,
    database::repository_ports::media_references::{
        ArchiveKey, MovieBatchManifestRecord,
    },
    types::{LibraryId, MovieBatchId},
};
use std::sync::Arc;
#[derive(Debug, Default)]
pub struct MovieBatchesCache {
    archives: ArchiveCache,
}
impl MovieBatchesCache {
    pub fn new() -> Self {
        Self::default()
    }
    pub async fn manifest(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
    ) -> Result<Vec<MovieBatchManifestRecord>, StatusCode> {
        Ok(self
            .archives
            .manifest(uow, library, "movie")
            .await?
            .into_iter()
            .filter_map(|s| match s.key {
                ArchiveKey::Movie(batch_id) => Some(MovieBatchManifestRecord {
                    batch_id,
                    version: s.version,
                    content_hash: s.content_hash,
                }),
                _ => None,
            })
            .collect())
    }
    pub async fn get_library_bundle(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
    ) -> Result<Bytes, StatusCode> {
        self.get_library_bundle_with_format(
            uow,
            library,
            MovieBatchWireFormat::Rkyv,
        )
        .await
    }
    pub async fn get_library_bundle_with_format(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        format: MovieBatchWireFormat,
    ) -> Result<Bytes, StatusCode> {
        self.archives
            .bundle(uow, library, "movie", None, format)
            .await
    }
    pub async fn get_batch(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        id: MovieBatchId,
    ) -> Result<Bytes, StatusCode> {
        self.get_batch_with_format(uow, library, id, MovieBatchWireFormat::Rkyv)
            .await
    }
    pub async fn get_batch_with_format(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        id: MovieBatchId,
        format: MovieBatchWireFormat,
    ) -> Result<Bytes, StatusCode> {
        self.archives
            .single(uow, library, ArchiveKey::Movie(id), format)
            .await
    }
    pub async fn get_batch_subset(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        ids: Vec<MovieBatchId>,
    ) -> Result<Bytes, StatusCode> {
        self.get_batch_subset_with_format(
            uow,
            library,
            ids,
            MovieBatchWireFormat::Rkyv,
        )
        .await
    }
    pub async fn get_batch_subset_with_format(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        ids: Vec<MovieBatchId>,
        format: MovieBatchWireFormat,
    ) -> Result<Bytes, StatusCode> {
        self.archives
            .bundle(
                uow,
                library,
                "movie",
                Some(ids.into_iter().map(ArchiveKey::Movie).collect()),
                format,
            )
            .await
    }
}
