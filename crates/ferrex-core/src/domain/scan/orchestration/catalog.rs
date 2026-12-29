//! A manual inventory and a watched change enter through the same resolver.
//! Match notifications to stored dependencies, including absent fallback art.
//! Any event affecting attribution or membership requires a complete walk.
use crate::{
    api::types::catalog::{LibraryFamily, LibraryId, ScanReport},
    database::repositories::catalog::{
        CatalogSource, PostgresCatalogRepository,
    },
    domain::scan::{
        actors::folder::ScannerFileFilterPolicy,
        catalog::{MediaTools, list_selected, m3u, path::safe_relative},
    },
    error::{MediaError, Result},
};
use futures::StreamExt;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::sync::{Mutex, Semaphore, watch};

/// The scanner yields at folder and file boundaries. A stop never publishes
/// the probe in flight or treats the remaining folders as missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanState {
    Running,
    Paused,
    Stopped,
}

#[derive(Clone, Debug, Default)]
pub struct WalkProgress {
    pub folders: u64,
    pub total: u64,
    pub inspected: u64,
    pub warnings: u64,
}

/// One control per manual or scheduled walk. Filesystem notifications
/// continue to coalesce behind the per-library lock.
#[derive(Clone, Debug)]
pub struct WalkControl {
    state: watch::Sender<ScanState>,
    progress: watch::Sender<WalkProgress>,
}

impl Default for WalkControl {
    fn default() -> Self {
        Self {
            state: watch::channel(ScanState::Running).0,
            progress: watch::channel(WalkProgress::default()).0,
        }
    }
}

impl WalkControl {
    pub fn change(&self, state: ScanState) -> bool {
        self.state.send_if_modified(|old| {
            if *old == ScanState::Stopped || *old == state {
                return false;
            }
            *old = state;
            true
        })
    }

    pub fn state(&self) -> ScanState {
        *self.state.borrow()
    }

    pub fn progress(&self) -> WalkProgress {
        self.progress.borrow().clone()
    }

    async fn checkpoint(&self) -> Result<()> {
        let mut state = self.state.subscribe();
        loop {
            let current = *state.borrow_and_update();
            match current {
                ScanState::Running => return Ok(()),
                ScanState::Stopped => {
                    return Err(MediaError::Conflict(
                        "catalog_scan_stopped".into(),
                    ));
                }
                ScanState::Paused => {
                    state.changed().await.map_err(|_| {
                        MediaError::Internal("catalog_stopped".into())
                    })?;
                }
            }
        }
    }
}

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
        self.controlled(source, &WalkControl::default()).await
    }

    pub async fn controlled(
        &self,
        source: &CatalogSource,
        control: &WalkControl,
    ) -> Result<ScanReport> {
        self.run(source, &[], control).await
    }

    /// Empty batches, overflow and structural changes fall back to a full
    /// walk. A sidecar edit visits only its owning folders and cannot mark
    /// files in another folder as missing.
    pub async fn changed(
        &self,
        source: &CatalogSource,
        paths: &[PathBuf],
    ) -> Result<ScanReport> {
        self.run(source, paths, &WalkControl::default()).await
    }

    async fn run(
        &self,
        source: &CatalogSource,
        paths: &[PathBuf],
        control: &WalkControl,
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
        control.checkpoint().await?;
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
        let mut visited = HashSet::new();
        let mut playlists = Vec::new();
        let mut progress = WalkProgress::default();
        while let Some((root, relative)) = todo.pop_front() {
            control.checkpoint().await?;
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
            if !folder.candidates.is_empty() {
                visited.insert(root.clone());
            }
            progress.total = progress.folders
                + 1
                + todo.len() as u64
                + folder.directories.len() as u64;
            control.progress.send_replace(progress.clone());
            playlists.extend(
                folder
                    .playlists
                    .into_iter()
                    .map(|path| (root.clone(), path)),
            );
            // Probe independently but publish in listing order. Two names
            // for one inode may compete to inherit a missing file's identity.
            // Resolve those folders serially. There is still just one shared
            // probe budget across all libraries and no detached work on stop.
            let independent = matches!(
                source.family,
                LibraryFamily::Music | LibraryFamily::MixedVideo
            ) && {
                let mut seen = HashSet::new();
                folder
                    .candidates
                    .iter()
                    .filter_map(|c| c.observed.file_key.as_deref())
                    .all(|key| seen.insert(key))
            };
            let inventory = &run;
            let inspections = futures::stream::iter(folder.candidates)
                .map(|candidate| async move {
                    control.checkpoint().await?;
                    let _permit =
                        self.budget.acquire().await.map_err(|_| {
                            MediaError::Internal("catalog_stopped".into())
                        })?;
                    self.repository
                        .inspect_asset(inventory, candidate, &self.tools)
                        .await
                })
                .buffered(if independent { 2 } else { 1 });
            futures::pin_mut!(inspections);
            while let Some(inspected) = inspections.next().await {
                let inspected = inspected?;
                control.checkpoint().await?;
                self.repository.admit(&run, inspected, &mut report).await?;
                progress.inspected = report.inspected;
                progress.warnings = report.quarantined + report.warnings;
                control.progress.send_replace(progress.clone());
            }
            progress.folders += 1;
            control.progress.send_replace(progress.clone());
            if full {
                todo.extend(
                    folder
                        .directories
                        .into_iter()
                        .map(|dir| (root.clone(), dir)),
                );
            }
        }
        control.checkpoint().await?;
        let mut settle = full;
        if full {
            for root in &source.roots {
                if matches!(
                    source.family,
                    LibraryFamily::Music | LibraryFamily::MixedVideo
                ) && !visited.contains(root)
                {
                    // An empty mount point is indistinguishable from a
                    // disconnected share. Retain the last good inventory.
                    settle = false;
                    report.warnings += 1;
                }
                if &tokio::fs::canonicalize(root).await? != root
                    || !tokio::fs::metadata(root).await?.is_dir()
                {
                    return Err(MediaError::InvalidMedia(
                        "catalog_root_offline".into(),
                    ));
                }
            }
        }
        // Wait for every folder to be admitted. A playlist may refer to
        // a later album or to a music video in a different directory.
        for (root, relative) in playlists {
            control.checkpoint().await?;
            let import = m3u::read(&root, &relative).await;
            control.checkpoint().await?;
            self.repository
                .import_playlist(&run, &root, &relative, import, &mut report)
                .await?;
        }
        control.checkpoint().await?;
        self.repository
            .complete_inventory(&run, settle, self.grace, &mut report)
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
                            "jpg"
                                | "jpeg"
                                | "png"
                                | "webp"
                                | "json"
                                | "jsonld"
                                | "lrc"
                                | "txt"
                                | "cue"
                                | "m3u"
                                | "m3u8"
                                | "nfo"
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
            if source.family == LibraryFamily::Music {
                for path in
                    paths.iter().map(PathBuf::from).filter(|p| m3u::matches(p))
                {
                    if let Some(parent) = path.parent() {
                        dirs.entry((root.to_owned(), parent.to_owned()))
                            .or_default()
                            .insert(path);
                    }
                }
            }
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
