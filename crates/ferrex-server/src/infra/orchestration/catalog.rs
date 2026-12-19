//! Watch notifications for catalog families enter the same durable event
//! bus as film notifications. Route before the film actor assigns a media ID.
use super::{
    LibraryActorCommand, LibraryCommandExecutor, LibraryRootsId,
    ScanOrchestrator, ScannerFileFilterPolicy,
};
use ferrex_core::{
    api::types::catalog::{LibraryId, ScanReport},
    database::repositories::catalog::{
        CatalogSource, PostgresCatalogRepository,
    },
    domain::scan::{
        catalog::MediaTools,
        orchestration::{FileSystemEventKind, catalog::CatalogScanner},
    },
    error::{MediaError, Result},
};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::RwLock;

pub(super) struct CatalogCommands {
    fallback: Arc<dyn LibraryCommandExecutor>,
    sources: RwLock<HashMap<LibraryId, CatalogSource>>,
    scanner: OnceLock<CatalogScanner>,
    repository: PostgresCatalogRepository,
    filters: ScannerFileFilterPolicy,
    grace: Duration,
}

impl CatalogCommands {
    pub(super) fn new(
        fallback: Arc<dyn LibraryCommandExecutor>,
        repository: PostgresCatalogRepository,
        filters: ScannerFileFilterPolicy,
        grace: Duration,
    ) -> Self {
        Self {
            fallback,
            repository,
            filters,
            grace,
            sources: Default::default(),
            scanner: OnceLock::new(),
        }
    }
    fn configure(&self, tools: MediaTools) -> &CatalogScanner {
        self.scanner.get_or_init(|| {
            CatalogScanner::new(
                self.repository.clone(),
                self.filters.clone(),
                tools,
                self.grace,
            )
        })
    }
    pub(super) async fn remove(&self, id: LibraryId) {
        self.sources.write().await.remove(&id);
    }
}

#[async_trait::async_trait]
impl LibraryCommandExecutor for CatalogCommands {
    async fn execute_library_command(
        &self,
        library: LibraryId,
        command: LibraryActorCommand,
    ) -> Result<()> {
        let source = self.sources.read().await.get(&library).cloned();
        let Some(source) = source else {
            return self
                .fallback
                .execute_library_command(library, command)
                .await;
        };
        let LibraryActorCommand::FsEvents { events, .. } = command else {
            return Err(MediaError::InvalidMedia(
                "invalid_catalog_notification".into(),
            ));
        };
        let mut paths = Vec::new();
        for event in events {
            if event.library_id != library {
                return Err(MediaError::InvalidMedia(
                    "invalid_catalog_notification".into(),
                ));
            }
            if matches!(event.kind, FileSystemEventKind::Overflow) {
                paths.clear();
                break;
            }
            paths.push(event.path);
            paths.extend(event.old_path);
        }
        self.scanner
            .get()
            .ok_or_else(|| {
                MediaError::Internal("catalog_scanner_unavailable".into())
            })?
            .changed(&source, &paths)
            .await
            .map(|_| ())
            .map_err(|_| {
                MediaError::Internal("catalog_watch_scan_failed".into())
            })
    }
}

impl ScanOrchestrator {
    pub async fn restore_catalog_watches(
        &self,
        tools: MediaTools,
    ) -> Result<()> {
        for source in self.catalog.repository.watched_sources().await? {
            self.watch_catalog(source, tools.clone()).await?;
        }
        Ok(())
    }

    pub async fn watch_catalog(
        &self,
        source: CatalogSource,
        tools: MediaTools,
    ) -> Result<()> {
        if !source.watch {
            return Ok(());
        }
        self.catalog.configure(tools);
        let roots = source
            .roots
            .iter()
            .enumerate()
            .map(|(i, p)| (LibraryRootsId(i as u16), p.clone()))
            .collect();
        let id = source.id;
        self.catalog.sources.write().await.insert(id, source);
        if let Err(err) = self.watchers.register_library(id, roots).await {
            self.catalog.remove(id).await;
            return Err(err);
        }
        Ok(())
    }

    pub async fn scan_catalog(
        &self,
        source: &CatalogSource,
        tools: MediaTools,
    ) -> Result<ScanReport> {
        self.catalog.configure(tools).full(source).await
    }
}
