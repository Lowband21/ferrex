//! A manual inventory and a watched change enter through the same resolver.
//! Match notifications to stored dependencies, including absent fallback art.
//! Any event affecting attribution or membership requires a complete walk.
use crate::{
    api::types::catalog::{LibraryId, ScanReport},
    database::repositories::catalog::{
        CatalogSource, PostgresCatalogRepository,
    },
    domain::scan::{
        actors::folder::ScannerFileFilterPolicy,
        catalog::{MediaTools, list_selected, path::safe_relative},
    },
    error::{MediaError, Result},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::sync::{Mutex, Semaphore};

type Targets = BTreeMap<(PathBuf, PathBuf), HashSet<PathBuf>>;

#[derive(Clone, Debug)]
pub struct CatalogScanner {
    repository: PostgresCatalogRepository,
    filters: ScannerFileFilterPolicy,
    tools: MediaTools,
    grace: Duration,
    queues: Arc<Mutex<HashMap<LibraryId, Weak<Mutex<()>>>>>,
    budget: Arc<Semaphore>,
}

impl CatalogScanner {
    pub fn new(
        repository: PostgresCatalogRepository,
        filters: ScannerFileFilterPolicy,
        tools: MediaTools,
        grace: Duration,
    ) -> Self {
        Self {
            repository,
            filters,
            tools,
            grace,
            queues: Default::default(),
            budget: Arc::new(Semaphore::new(2)),
        }
    }

    pub async fn full(&self, source: &CatalogSource) -> Result<ScanReport> {
        self.run(source, &[]).await
    }

    /// Empty batches, overflow and structural changes fall back to a full
    /// walk. A sidecar edit visits only its owning folders and cannot mark
    /// files in another folder as missing.
    pub async fn changed(
        &self,
        source: &CatalogSource,
        paths: &[PathBuf],
    ) -> Result<ScanReport> {
        self.run(source, paths).await
    }

    async fn run(
        &self,
        source: &CatalogSource,
        paths: &[PathBuf],
    ) -> Result<ScanReport> {
        let lock = {
            let mut queues = self.queues.lock().await;
            queues.retain(|_, q| q.strong_count() > 0);
            let weak = queues.entry(source.id).or_default();
            weak.upgrade().unwrap_or_else(|| {
                let lock = Arc::new(Mutex::new(()));
                *weak = Arc::downgrade(&lock);
                lock
            })
        };
        let _exclusive = lock.lock().await;
        let _permit = self
            .budget
            .acquire()
            .await
            .map_err(|_| MediaError::Internal("catalog_stopped".into()))?;
        let mut report = ScanReport::default();
        let run = self.repository.start_inventory(source).await?;
        let targeted = self.targeted(source, paths).await?;
        let full = targeted.is_none();
        let mut todo: VecDeque<_> = match &targeted {
            Some(dirs) => dirs.keys().cloned().collect(),
            None => source
                .roots
                .iter()
                .map(|root| (root.clone(), PathBuf::new()))
                .collect(),
        };
        while let Some((root, relative)) = todo.pop_front() {
            let selected = targeted
                .as_ref()
                .and_then(|dirs| dirs.get(&(root.clone(), relative.clone())));
            let folder = list_selected(
                &root,
                &relative,
                source.family,
                &self.filters,
                selected,
            )
            .await?;
            for candidate in folder.candidates {
                let inspected = self
                    .repository
                    .inspect_asset(&run, candidate, &self.tools)
                    .await?;
                self.repository.admit(&run, inspected, &mut report).await?;
            }
            if full {
                todo.extend(
                    folder
                        .directories
                        .into_iter()
                        .map(|dir| (root.clone(), dir)),
                );
            }
        }
        if full {
            for root in &source.roots {
                if &tokio::fs::canonicalize(root).await? != root
                    || !tokio::fs::metadata(root).await?.is_dir()
                {
                    return Err(MediaError::InvalidMedia(
                        "catalog_root_offline".into(),
                    ));
                }
            }
        }
        self.repository
            .complete_inventory(&run, full, self.grace, &mut report)
            .await?;
        Ok(report)
    }

    async fn targeted(
        &self,
        source: &CatalogSource,
        paths: &[PathBuf],
    ) -> Result<Option<Targets>> {
        if paths.is_empty() || paths.len() > 512 {
            return Ok(None);
        }
        let mut by_root: HashMap<&Path, Vec<String>> = HashMap::new();
        for path in paths {
            let Some(root) =
                source.roots.iter().find(|root| path.starts_with(root))
            else {
                return Ok(None);
            };
            let Ok(relative) = path.strip_prefix(root) else {
                return Ok(None);
            };
            if !safe_relative(relative)
                || !relative.extension().and_then(|s| s.to_str()).is_some_and(
                    |s| {
                        matches!(
                            s.to_ascii_lowercase().as_str(),
                            "jpg" | "jpeg" | "png" | "webp" | "json" | "jsonld"
                        )
                    },
                )
            {
                return Ok(None);
            }
            by_root
                .entry(root)
                .or_default()
                .push(relative.to_string_lossy().into_owned());
        }
        let mut dirs = Targets::new();
        for (root, paths) in by_root {
            let owners = self
                .repository
                .dependent_files(source.id, root, &paths)
                .await?;
            for file in owners {
                if let Some(dir) = file.parent() {
                    dirs.entry((root.to_owned(), dir.to_owned()))
                        .or_default()
                        .insert(file);
                }
            }
        }
        // New directories have no recorded dependencies until their first walk.
        Ok((!dirs.is_empty()).then_some(dirs))
    }
}
