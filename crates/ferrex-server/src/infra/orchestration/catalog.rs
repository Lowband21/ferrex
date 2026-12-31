//! Watch notifications for catalog families enter the same durable event
//! bus as film notifications. Route before the film actor assigns a media ID.
use super::{
    LibraryActorCommand, LibraryCommandExecutor, LibraryRootsId,
    ScanOrchestrator, ScannerFileFilterPolicy,
};
use chrono::{DateTime, Utc};
use ferrex_console::libraries::{Order, Scan, State};
use ferrex_core::{
    api::types::catalog::{LibraryId, ScanReport},
    database::repositories::catalog::{
        CatalogFeatures, CatalogSource, CompletedWalk,
        PostgresCatalogRepository,
    },
    domain::scan::{
        catalog::MediaTools,
        orchestration::{
            FileSystemEventKind,
            catalog::{CatalogScanner, ScanState, WalkControl},
        },
    },
    error::{MediaError, Result},
};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::RwLock;

#[derive(Clone)]
struct Walk {
    began: DateTime<Utc>,
    control: WalkControl,
}

pub(super) struct CatalogCommands {
    fallback: Arc<dyn LibraryCommandExecutor>,
    sources: RwLock<HashMap<LibraryId, CatalogSource>>,
    scanner: OnceLock<CatalogScanner>,
    music_cover_archive: OnceLock<()>,
    directory:
        OnceLock<Arc<dyn ferrex_core::domain::scan::catalog::AnimeDirectory>>,
    walks: RwLock<HashMap<LibraryId, Walk>>,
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
            walks: Default::default(),
            scanner: OnceLock::new(),
            music_cover_archive: OnceLock::new(),
            directory: OnceLock::new(),
        }
    }
    fn configure(&self, tools: MediaTools) -> &CatalogScanner {
        self.scanner.get_or_init(|| {
            let mut scanner = CatalogScanner::new(
                self.repository.clone(),
                self.filters.clone(),
                tools,
                self.grace,
            );
            if self.music_cover_archive.get().is_some() {
                scanner = scanner.with_music_cover_archive();
            }
            if let Some(directory) = self.directory.get() {
                scanner.with_anime_directory(directory.clone())
            } else {
                scanner
            }
        })
    }
    pub(super) async fn remove(&self, id: LibraryId) {
        self.sources.write().await.remove(&id);
        if let Some(walk) = self.walks.read().await.get(&id) {
            walk.control.change(ScanState::Stopped);
        }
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
    /// Startup only. All scheduled and watched scans share one client.
    pub fn configure_music_cover_archive(&self) {
        let _ = self.catalog.music_cover_archive.set(());
    }

    /// Configure before starting watchers or scheduled scans. Only libraries
    /// explicitly enabled for automatic matching are included.
    pub fn configure_anime_directory(
        &self,
        provider: Arc<ferrex_core::infra::media::providers::TmdbApiProvider>,
    ) {
        let service = crate::handlers::admin::review::anime_directory(
            provider,
            &self.catalog.repository,
        );
        let _ = self.catalog.directory.set(service);
    }
    pub async fn restore_catalog_watches(
        &self,
        features: CatalogFeatures,
        tools: MediaTools,
    ) -> Result<()> {
        for source in self.catalog.repository.watched_sources().await? {
            if !features.permits(source.family) {
                continue;
            }
            let id = source.id;
            // An optional share can be absent while other libraries work.
            if self.watch_catalog(source, tools.clone()).await.is_err() {
                tracing::warn!(library_id=%id, "Could not restore library watch");
            }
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
        // The connection can disappear before a long scan finishes.
        // Let the job save its outcome and release its slot in that case.
        let walk = self.catalog.begin(source.id).await?;
        let catalog = self.catalog.clone();
        let source = source.clone();
        tokio::spawn(
            async move { catalog.finish(&source, walk, tools, true).await },
        )
        .await
        .map_err(|_| MediaError::Internal("catalog_scan_failed".into()))?
    }
}

impl CatalogCommands {
    async fn begin(&self, id: LibraryId) -> Result<Walk> {
        let mut walks = self.walks.write().await;
        if walks.contains_key(&id) {
            return Err(MediaError::Conflict(
                "This library is being scanned".into(),
            ));
        }
        let walk = Walk {
            began: Utc::now(),
            control: WalkControl::default(),
        };
        walks.insert(id, walk.clone());
        Ok(walk)
    }

    async fn finish(
        &self,
        source: &CatalogSource,
        walk: Walk,
        tools: MediaTools,
        asked: bool,
    ) -> Result<ScanReport> {
        let result = self
            .configure(tools)
            .controlled(source, &walk.control)
            .await;
        let progress = walk.control.progress();
        let status = if result.is_ok() {
            "completed"
        } else if walk.control.state() == ScanState::Stopped {
            "canceled"
        } else {
            "failed"
        };
        let record = CompletedWalk {
            library: source.id,
            asked,
            began: walk.began,
            result: status,
            folders: progress.folders,
            inspected: progress.inspected,
            problems: result.as_ref().map_or(progress.warnings, |report| {
                report.warnings + report.quarantined + report.unavailable
            }),
        };
        if let Err(error) = self.repository.record_walk(&record).await {
            tracing::warn!(library_id=%source.id, %error, "Could not save scan history");
        }
        self.walks.write().await.remove(&source.id);
        result
    }
}

impl ScanOrchestrator {
    pub async fn catalog_progress(&self, id: LibraryId) -> Option<Scan> {
        let walk = self.catalog.walks.read().await.get(&id)?.clone();
        let progress = walk.control.progress();
        Some(Scan {
            state: match walk.control.state() {
                ScanState::Paused => State::Paused,
                ScanState::Running if progress.total == 0 => State::Waiting,
                _ => State::Running,
            },
            since: walk.began.to_rfc3339(),
            done: progress.folders,
            total: progress.total,
            now: Some(format!("{} files inspected", progress.inspected)),
            problems: progress.warnings,
        })
    }

    pub async fn catalog_order(
        &self,
        source: CatalogSource,
        tools: MediaTools,
        order: Order,
        asked: bool,
    ) -> Result<()> {
        let command = match order {
            Order::Pause => ScanState::Paused,
            Order::Resume => ScanState::Running,
            Order::Stop => ScanState::Stopped,
            Order::Start => {
                let walk = self.catalog.begin(source.id).await?;
                let catalog = self.catalog.clone();
                tokio::spawn(async move {
                    if let Err(error) =
                        catalog.finish(&source, walk, tools, asked).await
                    {
                        tracing::warn!(library_id=%source.id, %error, "Library scan ended early");
                    }
                });
                return Ok(());
            }
        };
        let walks = self.catalog.walks.read().await;
        if walks
            .get(&source.id)
            .is_some_and(|walk| walk.control.change(command))
        {
            Ok(())
        } else {
            Err(MediaError::Conflict("The scan has already changed".into()))
        }
    }

    /// Keep mount availability outside the server startup dependency chain.
    pub fn schedule_catalog(
        self: &Arc<Self>,
        features: CatalogFeatures,
        tools: MediaTools,
    ) {
        if features.music {
            // A single consumer resumes completed walks on startup. The
            // scanner, watcher and local playback never wait for a permit.
            let weak = Arc::downgrade(self);
            let repo = self.catalog.repository.clone().with_features(features);
            tokio::spawn(async move {
                let Some(mut service) =
                    crate::handlers::admin::review::MusicBrainz::new(repo)
                else {
                    tracing::warn!("Music metadata client unavailable");
                    return;
                };
                while weak.strong_count() != 0 {
                    let delay = match service.step().await {
                        Ok(true) => Duration::from_millis(25),
                        Ok(false) => Duration::from_secs(10),
                        Err(_) => {
                            tracing::warn!(
                                "Could not process a Music comparison"
                            );
                            Duration::from_secs(30)
                        }
                    };
                    tokio::time::sleep(delay).await;
                }
            });
        }
        let weak = Arc::downgrade(self);
        if features.music
            && self.catalog.music_cover_archive.get().is_some()
            && let Some(mut covers) =
                self.catalog.configure(tools.clone()).background_covers()
        {
            let owner = weak.clone();
            tokio::spawn(async move {
                while owner.upgrade().is_some() {
                    let delay = match covers.step().await {
                        Ok(next) => next,
                        Err(_) => {
                            tracing::warn!(
                                "Could not check for missing album covers"
                            );
                            Duration::from_secs(60)
                        }
                    };
                    tokio::time::sleep(delay).await;
                }
            });
        }
        tokio::spawn(async move {
            let mut timer = tokio::time::interval(Duration::from_secs(60));
            timer.set_missed_tick_behavior(
                tokio::time::MissedTickBehavior::Skip,
            );
            loop {
                timer.tick().await;
                let Some(orchestrator) = weak.upgrade() else {
                    return;
                };
                let repo = orchestrator
                    .catalog
                    .repository
                    .clone()
                    .with_features(features);
                let sources = match repo.due_sources().await {
                    Ok(sources) => sources,
                    Err(error) => {
                        tracing::warn!(%error, "Could not check library schedules");
                        continue;
                    }
                };
                for source in sources {
                    if orchestrator.catalog_progress(source.id).await.is_none()
                    {
                        let _ = orchestrator
                            .catalog_order(
                                source,
                                tools.clone(),
                                Order::Start,
                                false,
                            )
                            .await;
                    }
                }
            }
        });
    }
}
