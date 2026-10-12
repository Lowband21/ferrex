use super::archive_publication::ArchiveCache;
pub use super::archive_publication::ArchiveWireFormat as SeriesBundleWireFormat;
use axum::{body::Bytes, http::StatusCode};
use ferrex_core::{
    application::unit_of_work::AppUnitOfWork,
    database::repository_ports::media_references::{
        ArchiveKey, SeriesBundleVersionRecord,
    },
    types::{LibraryId, SeriesID},
};
use std::sync::Arc;
#[derive(Debug, Default)]
pub struct SeriesBundlesCache {
    archives: ArchiveCache,
}
impl SeriesBundlesCache {
    pub fn new() -> Self {
        Self::default()
    }
    pub async fn manifest(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
    ) -> Result<Vec<SeriesBundleVersionRecord>, StatusCode> {
        Ok(self
            .archives
            .manifest(uow, library, "series")
            .await?
            .into_iter()
            .filter_map(|s| match s.key {
                ArchiveKey::Series(series_id) => {
                    Some(SeriesBundleVersionRecord {
                        series_id,
                        version: s.version,
                    })
                }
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
            SeriesBundleWireFormat::Rkyv,
        )
        .await
    }
    pub async fn get_library_bundle_with_format(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        format: SeriesBundleWireFormat,
    ) -> Result<Bytes, StatusCode> {
        self.archives
            .bundle(uow, library, "series", None, format)
            .await
    }
    pub async fn get_series_bundle(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        id: SeriesID,
    ) -> Result<Bytes, StatusCode> {
        self.get_series_bundle_with_format(
            uow,
            library,
            id,
            SeriesBundleWireFormat::Rkyv,
        )
        .await
    }
    pub async fn get_series_bundle_with_format(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        id: SeriesID,
        format: SeriesBundleWireFormat,
    ) -> Result<Bytes, StatusCode> {
        self.archives
            .single(uow, library, ArchiveKey::Series(id), format)
            .await
    }
    pub async fn ensure_series_versioning(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        ids: Vec<SeriesID>,
    ) -> Result<(), StatusCode> {
        // Kept for internal callers; selective refresh does not build current entries.
        if !ids.is_empty() {
            self.manifest(uow, library).await?;
        }
        Ok(())
    }
    pub async fn get_series_bundle_subset(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        ids: Vec<SeriesID>,
    ) -> Result<Bytes, StatusCode> {
        self.get_series_bundle_subset_with_format(
            uow,
            library,
            ids,
            SeriesBundleWireFormat::Rkyv,
        )
        .await
    }
    pub async fn get_series_bundle_subset_with_format(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        ids: Vec<SeriesID>,
        format: SeriesBundleWireFormat,
    ) -> Result<Bytes, StatusCode> {
        self.archives
            .bundle(
                uow,
                library,
                "series",
                Some(ids.into_iter().map(ArchiveKey::Series).collect()),
                format,
            )
            .await
    }
}
