//! Cursor-based incremental maintenance sweep planning.
//!
//! The planner keeps maintenance bounded by combining durable scan cursors with
//! root-level discovery. Runtime code owns when plans are executed and when a
//! completed run updates library metadata.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use tokio::fs;

use crate::domain::scan::actors::folder::{
    ScannerFileFilterPolicy, is_hidden, is_media_file_path, links::LibraryLinks,
};
use crate::domain::scan::orchestration::context::{
    FolderScanContext, MovieFolderScanContext, MovieRootPath, SeasonFolderPath,
    SeasonFolderScanContext, SeriesFolderScanContext, SeriesRootPath,
};
use crate::domain::scan::orchestration::job::{
    EnqueueRequest, JobPriority, ScanReason,
};
use crate::domain::scan::orchestration::scan_cursor::{
    ScanCursor, ScanCursorRepository, normalize_path,
};
use crate::domain::scan::orchestration::work_planning::{
    PlanningError, folder_scan_enqueue_request,
};
use crate::error::{MediaError, Result};
use crate::types::{ids::LibraryId, library::LibraryType};

/// Library fields needed by the maintenance planner.
#[derive(Clone, Debug)]
pub struct MaintenanceLibrary {
    pub id: LibraryId,
    pub name: String,
    pub library_type: LibraryType,
    pub paths: Vec<PathBuf>,
    pub scan_interval_minutes: u32,
    pub last_scan: Option<DateTime<Utc>>,
    pub enabled: bool,
    pub auto_scan: bool,
    pub watch_for_changes: bool,
    /// What scans leave out. A library does not say that by itself.
    pub file_filters: ScannerFileFilterPolicy,
}

impl MaintenanceLibrary {
    pub fn from_library(library: &crate::types::library::Library) -> Self {
        Self {
            id: library.id,
            name: library.name.clone(),
            library_type: library.library_type,
            paths: library.paths.clone(),
            scan_interval_minutes: library.scan_interval_minutes,
            last_scan: library.last_scan,
            enabled: library.enabled,
            auto_scan: library.auto_scan,
            watch_for_changes: library.watch_for_changes,
            file_filters: ScannerFileFilterPolicy::default(),
        }
    }

    pub fn scan_interval(&self) -> Duration {
        Duration::minutes(self.scan_interval_minutes.max(1) as i64)
    }
}

/// Bounds applied to a single maintenance planning pass.
#[derive(Clone, Copy, Debug)]
pub struct MaintenancePlanningLimits {
    pub max_jobs_per_library: usize,
    pub max_root_entries_per_library: usize,
}

impl MaintenancePlanningLimits {
    pub fn new(
        max_jobs_per_library: usize,
        max_root_entries_per_library: usize,
    ) -> Self {
        Self {
            max_jobs_per_library: max_jobs_per_library.max(1),
            max_root_entries_per_library: max_root_entries_per_library.max(1),
        }
    }
}

/// Minimal cursor fields needed by the maintenance planner.
#[derive(Clone, Debug)]
pub struct MaintenanceCursorSummary {
    pub folder_path_norm: String,
    pub last_scan_at: DateTime<Utc>,
}

impl From<&ScanCursor> for MaintenanceCursorSummary {
    fn from(cursor: &ScanCursor) -> Self {
        Self {
            folder_path_norm: cursor.folder_path_norm.clone(),
            last_scan_at: cursor.last_scan_at,
        }
    }
}

/// Explicit inputs for one bounded maintenance planning pass.
#[derive(Debug)]
pub struct MaintenanceSweepPlanningInput<'a> {
    pub library: &'a MaintenanceLibrary,
    pub cursor_summaries: &'a [MaintenanceCursorSummary],
    pub limits: MaintenancePlanningLimits,
    pub now: DateTime<Utc>,
}

/// Bounded work selected for one library at one scheduler tick.
#[derive(Clone, Debug)]
pub struct MaintenancePlan {
    pub library_id: LibraryId,
    pub due: bool,
    pub requests: Vec<EnqueueRequest>,
    pub stale_cursor_count: usize,
    pub new_root_folder_count: usize,
    pub skipped_root_entries: usize,
    /// Whether root discovery deferred otherwise eligible folders because the
    /// configured per-pass discovery bound was reached.
    pub root_discovery_truncated: bool,
    /// Number of eligible root folders deferred to a later planning pass.
    pub deferred_root_entries: usize,
    /// Folders that were scanned once and are in no folder of the library any
    /// more. What is remembered about them can go.
    pub abandoned_folders: Vec<String>,
    pub errors: Vec<PlanningError>,
    /// Folders in the wrong place and links, which no scan looks at. Somebody
    /// has to hear of them, but the sweep has not failed.
    pub left_out: Vec<PlanningError>,
}

impl MaintenancePlan {
    fn empty(library_id: LibraryId, due: bool) -> Self {
        Self {
            library_id,
            due,
            requests: Vec::new(),
            stale_cursor_count: 0,
            new_root_folder_count: 0,
            skipped_root_entries: 0,
            root_discovery_truncated: false,
            deferred_root_entries: 0,
            abandoned_folders: Vec::new(),
            errors: Vec::new(),
            left_out: Vec::new(),
        }
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }
}

/// Returns whether a library is eligible and due for interval maintenance.
///
/// `watch_for_changes` deliberately does not participate in this predicate:
/// disabling live watchers should not disable interval maintenance.
pub fn library_due_for_maintenance(
    library: &MaintenanceLibrary,
    now: DateTime<Utc>,
) -> bool {
    if !library.enabled || !library.auto_scan {
        return false;
    }

    match library.last_scan {
        None => true,
        Some(last_scan) => {
            now.signed_duration_since(last_scan) >= library.scan_interval()
        }
    }
}

/// Build bounded `MaintenanceSweep` enqueue requests for one due library.
pub async fn plan_maintenance_sweep<C>(
    library: &MaintenanceLibrary,
    cursors: &C,
    limits: MaintenancePlanningLimits,
    now: DateTime<Utc>,
) -> Result<MaintenancePlan>
where
    C: ScanCursorRepository + ?Sized,
{
    let all_cursors = cursors.list_by_library(library.id).await?;
    let cursor_summaries: Vec<MaintenanceCursorSummary> = all_cursors
        .iter()
        .map(MaintenanceCursorSummary::from)
        .collect();

    plan_maintenance_sweep_from_summaries(MaintenanceSweepPlanningInput {
        library,
        cursor_summaries: &cursor_summaries,
        limits,
        now,
    })
    .await
}

/// Build bounded `MaintenanceSweep` enqueue requests from explicit cursor summaries.
pub async fn plan_maintenance_sweep_from_summaries(
    input: MaintenanceSweepPlanningInput<'_>,
) -> Result<MaintenancePlan> {
    let due = library_due_for_maintenance(input.library, input.now);
    let mut plan = MaintenancePlan::empty(input.library.id, due);
    if !due {
        return Ok(plan);
    }

    let known_cursor_paths: HashSet<String> = input
        .cursor_summaries
        .iter()
        .map(|cursor| cursor.folder_path_norm.clone())
        .collect();

    let mut planned_paths = HashSet::new();

    let root_discovery = discover_new_root_folders(
        input.library,
        &known_cursor_paths,
        input
            .limits
            .max_root_entries_per_library
            .min(input.limits.max_jobs_per_library),
        input.now,
    )
    .await;
    plan.skipped_root_entries += root_discovery.skipped_entries;
    plan.root_discovery_truncated = root_discovery.truncated;
    plan.deferred_root_entries = root_discovery.deferred_entries;
    let roots_are_there = root_discovery.errors.is_empty();
    let filled = root_discovery.filled;
    plan.errors.extend(root_discovery.errors);
    plan.left_out.extend(root_discovery.left_out);

    for folder_path_norm in root_discovery.folders {
        if plan.requests.len() >= input.limits.max_jobs_per_library {
            break;
        }
        if !planned_paths.insert(folder_path_norm.clone()) {
            continue;
        }
        match maintenance_request(
            input.library,
            folder_path_norm.clone(),
            input.now,
        ) {
            Ok(request) => {
                plan.new_root_folder_count += 1;
                plan.requests.push(request);
            }
            Err(err) => plan
                .left_out
                .push(PlanningError::misplaced(folder_path_norm, err)),
        }
    }

    let older_than = input.now - input.library.scan_interval();
    let mut stale: Vec<MaintenanceCursorSummary> = input
        .cursor_summaries
        .iter()
        .filter(|cursor| cursor.last_scan_at < older_than)
        .cloned()
        .collect();
    stale.sort_by_key(|cursor| cursor.last_scan_at);

    let roots: Vec<PathBuf> = input
        .library
        .paths
        .iter()
        .map(|root| {
            normalize_path(root).map_or_else(|_| root.clone(), PathBuf::from)
        })
        .collect();
    let is_in = |cursor: &MaintenanceCursorSummary, roots: &[PathBuf]| {
        let folder = Path::new(&cursor.folder_path_norm);
        roots.iter().any(|root| folder.starts_with(root))
    };
    let (mut stale, outside): (Vec<_>, Vec<_>) =
        stale.into_iter().partition(|cursor| is_in(cursor, &roots));
    // A root can be a link, and cursors name the place it leads to. While its
    // disk is away that place is unknown, which is no reason to forget it.
    if roots_are_there {
        plan.abandoned_folders = outside
            .into_iter()
            .map(|cursor| cursor.folder_path_norm)
            .collect();
    }
    // The folder of a share that is off lists nothing. No scan could say
    // whether what was in there is gone.
    stale.retain(|cursor| is_in(cursor, &filled));
    plan.stale_cursor_count = stale.len();

    if plan.requests.len() < input.limits.max_jobs_per_library {
        for cursor in stale {
            if plan.requests.len() >= input.limits.max_jobs_per_library {
                break;
            }
            if !planned_paths.insert(cursor.folder_path_norm.clone()) {
                continue;
            }
            match maintenance_request(
                input.library,
                cursor.folder_path_norm.clone(),
                input.now,
            ) {
                Ok(request) => plan.requests.push(request),
                Err(err) => plan.left_out.push(PlanningError::misplaced(
                    cursor.folder_path_norm,
                    err,
                )),
            }
        }
    }

    Ok(plan)
}

/// Scans for the folders directly in a library that nobody has read yet, and
/// whether all of them have been read. A full scan lists them only when it
/// begins, so they can have come since then, or have got another name.
pub async fn plan_new_folders(
    library: &MaintenanceLibrary,
    known: &HashSet<String>,
    now: DateTime<Utc>,
) -> (Vec<EnqueueRequest>, bool) {
    let new = discover_new_root_folders(library, known, usize::MAX, now).await;
    let mut scans = Vec::new();
    for folder in new.folders {
        // Every scan reports those that it may not read, or that are in the
        // wrong place, by itself. There is no use in waiting for them.
        if !is_shut(&folder).await {
            scans.extend(maintenance_request(library, folder, now).ok());
        }
    }
    let is_known = scans.is_empty() && new.errors.is_empty();
    (scans, is_known)
}

/// Whether nobody can look into a folder, because the server may not, or because
/// its name is none that can be written down.
async fn is_shut(folder: &str) -> bool {
    let read = fs::read_dir(folder).await;
    let why = read.err().map(|error| error.kind());
    matches!(why, Some(ErrorKind::PermissionDenied | ErrorKind::NotFound))
}

fn maintenance_request(
    library: &MaintenanceLibrary,
    folder_path_norm: String,
    now: DateTime<Utc>,
) -> Result<EnqueueRequest> {
    let context = build_maintenance_context(library, &folder_path_norm)?;
    Ok(folder_scan_enqueue_request(
        context,
        JobPriority::P2,
        ScanReason::MaintenanceSweep,
        None,
        now,
    ))
}

/// Reconstruct the scan context for a persisted cursor or root child.
pub fn build_maintenance_context(
    library: &MaintenanceLibrary,
    folder_path_norm: &str,
) -> Result<FolderScanContext> {
    let folder_path = Path::new(folder_path_norm);
    let (root_norm, root_path) = matching_root(library, folder_path)?;
    let relative = folder_path.strip_prefix(&root_path).map_err(|_| {
        MediaError::InvalidMedia(format!(
            "folder {folder_path_norm} is not under library root {root_norm}"
        ))
    })?;

    let components: Vec<_> = relative.components().collect();
    match library.library_type {
        LibraryType::Movies => {
            if components.is_empty() {
                return Ok(FolderScanContext::MovieLibraryRoot(
                    MovieFolderScanContext {
                        library_id: library.id,
                        movie_root_path: MovieRootPath::try_new(
                            folder_path_norm,
                        )?,
                    },
                ));
            }
            if components.len() != 1 {
                return Err(MediaError::InvalidMedia(format!(
                    "movie maintenance scans are limited to top-level movie folders: {folder_path_norm}"
                )));
            }
            let movie_root_path = MovieRootPath::try_new_under_library_root(
                &root_norm,
                folder_path_norm.to_owned(),
            )?;
            Ok(FolderScanContext::Movie(MovieFolderScanContext {
                library_id: library.id,
                movie_root_path,
            }))
        }
        LibraryType::Series => match components.len() {
            1 => {
                let series_root_path =
                    SeriesRootPath::try_new_under_library_root(
                        &root_norm,
                        folder_path_norm.to_owned(),
                    )?;
                Ok(FolderScanContext::Series(SeriesFolderScanContext {
                    library_id: library.id,
                    series_root_path,
                }))
            }
            2 => {
                let series_root_path_norm = root_path
                    .join(components[0].as_os_str())
                    .to_string_lossy()
                    .to_string();
                let series_root_path =
                    SeriesRootPath::try_new_under_library_root(
                        &root_norm,
                        series_root_path_norm,
                    )?;
                let (season_folder_path, season_number) =
                    SeasonFolderPath::try_new_under_series_root(
                        &series_root_path,
                        folder_path_norm.to_owned(),
                    )?;
                Ok(FolderScanContext::Season(SeasonFolderScanContext {
                    library_id: library.id,
                    series_root_path,
                    season_folder_path,
                    season_number,
                }))
            }
            _ => Err(MediaError::InvalidMedia(format!(
                "series maintenance scans are limited to series roots and season folders: {folder_path_norm}"
            ))),
        },
    }
}

fn matching_root(
    library: &MaintenanceLibrary,
    folder_path: &Path,
) -> Result<(String, PathBuf)> {
    let mut best: Option<(String, PathBuf)> = None;

    for root in &library.paths {
        let root_norm = normalize_path(root)
            .unwrap_or_else(|_| root.to_string_lossy().to_string());
        let root_path = PathBuf::from(&root_norm);
        if folder_path.starts_with(&root_path) {
            let replace = best
                .as_ref()
                .map(|(_, current)| {
                    root_path.components().count()
                        > current.components().count()
                })
                .unwrap_or(true);
            if replace {
                best = Some((root_norm, root_path));
            }
        }
    }

    best.ok_or_else(|| {
        MediaError::InvalidMedia(format!(
            "folder {} is not under any configured library root",
            folder_path.display()
        ))
    })
}

#[derive(Debug, Default)]
struct RootDiscovery {
    folders: Vec<String>,
    /// The folders of the library that list something.
    filled: Vec<PathBuf>,
    skipped_entries: usize,
    truncated: bool,
    deferred_entries: usize,
    errors: Vec<PlanningError>,
    left_out: Vec<PlanningError>,
}

async fn discover_new_root_folders(
    library: &MaintenanceLibrary,
    known_cursor_paths: &HashSet<String>,
    max_root_entries: usize,
    now: DateTime<Utc>,
) -> RootDiscovery {
    let mut discovery = RootDiscovery::default();

    for root in &library.paths {
        let root_norm = match normalize_path(root) {
            Ok(path) => path,
            Err(err) => {
                discovery
                    .errors
                    .push(PlanningError::unreadable(root.display(), err));
                continue;
            }
        };

        let mut rd = match fs::read_dir(&root_norm).await {
            Ok(rd) => rd,
            Err(err) => {
                discovery
                    .errors
                    .push(PlanningError::unreadable(&root_norm, err));
                continue;
            }
        };

        let mut links = LibraryLinks::new(
            library.library_type,
            Path::new(&root_norm),
            &library.file_filters,
        )
        .await;
        let mut is_filled = false;
        loop {
            let entry = match rd.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => break,
                Err(err) => {
                    discovery.skipped_entries += 1;
                    discovery
                        .errors
                        .push(PlanningError::unreadable(&root_norm, err));
                    continue;
                }
            };

            is_filled = true;
            let name = entry.file_name();
            if is_hidden(&name.to_string_lossy()) {
                continue;
            }

            let file_type = match entry.file_type().await {
                Ok(file_type) => file_type,
                Err(err) => {
                    discovery.skipped_entries += 1;
                    discovery.errors.push(PlanningError::unreadable(
                        entry.path().display(),
                        err,
                    ));
                    continue;
                }
            };

            if !file_type.is_dir() {
                if file_type.is_symlink() && links.finds(&entry.path()).await {
                    discovery.left_out.push(PlanningError::links(&root_norm));
                }
                // The movie root scan handles files directly in the library.
                if is_media_file_path(&entry.path()) {
                    if library.library_type == LibraryType::Movies {
                        if !known_cursor_paths.contains(&root_norm)
                            && !discovery.folders.contains(&root_norm)
                        {
                            discovery.folders.push(root_norm.clone());
                        }
                    } else {
                        discovery.skipped_entries += 1;
                    }
                }
                continue;
            }

            let path_norm = match normalize_path(&entry.path()) {
                Ok(path) => path,
                Err(err) => {
                    discovery.skipped_entries += 1;
                    discovery.errors.push(PlanningError::unreadable(
                        entry.path().display(),
                        err,
                    ));
                    continue;
                }
            };

            discovery.folders.push(path_norm);
        }
        if is_filled {
            discovery.filled.push(root_norm.into());
        }
    }

    // Directory iteration order is filesystem-specific. Sort the eligible
    // folders into deterministic partitions, then rotate the active partition
    // by maintenance epoch. The library UUID supplies a stable offset so large
    // libraries do not all enumerate the same partition at once. Rotation is
    // independent of job completion and survives restarts without another
    // persistence table.
    discovery
        .folders
        .retain(|path| !known_cursor_paths.contains(path));
    discovery.folders.sort_unstable();
    discovery.folders.dedup();
    if discovery.folders.len() > max_root_entries {
        discovery.truncated = true;
        let total_entries = discovery.folders.len();
        let page_count = total_entries.div_ceil(max_root_entries);
        let page_index =
            root_discovery_partition_index(library, now, page_count);
        let page_start = page_index.saturating_mul(max_root_entries);
        let page_end = page_start
            .saturating_add(max_root_entries)
            .min(total_entries);
        discovery.deferred_entries =
            total_entries.saturating_sub(page_end - page_start);
        discovery.folders = discovery.folders[page_start..page_end].to_vec();
    }
    discovery
}

fn root_discovery_partition_index(
    library: &MaintenanceLibrary,
    now: DateTime<Utc>,
    page_count: usize,
) -> usize {
    if page_count <= 1 {
        return 0;
    }

    let interval_seconds = library.scan_interval().num_seconds().max(1);
    let epoch = now.timestamp().div_euclid(interval_seconds);
    let page_count_i64 = i64::try_from(page_count).unwrap_or(i64::MAX);
    let epoch_index = epoch.rem_euclid(page_count_i64) as usize;
    let stable_offset = (library.id.0.as_u128() % page_count as u128) as usize;
    (stable_offset + epoch_index) % page_count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::scan::orchestration::job::JobPayload;
    use async_trait::async_trait;
    use std::sync::Arc;
    use tokio::sync::Mutex;
    use uuid::Uuid;

    #[derive(Clone, Default)]
    struct FakeCursorRepository {
        cursors: Arc<Mutex<Vec<ScanCursor>>>,
    }

    impl FakeCursorRepository {
        async fn insert(&self, cursor: ScanCursor) {
            self.cursors.lock().await.push(cursor);
        }
    }

    #[async_trait]
    impl ScanCursorRepository for FakeCursorRepository {
        async fn get(
            &self,
            id: &crate::domain::scan::orchestration::scan_cursor::ScanCursorId,
        ) -> Result<Option<ScanCursor>> {
            Ok(self
                .cursors
                .lock()
                .await
                .iter()
                .find(|cursor| cursor.id == *id)
                .cloned())
        }

        async fn list_by_library(
            &self,
            library_id: LibraryId,
        ) -> Result<Vec<ScanCursor>> {
            Ok(self
                .cursors
                .lock()
                .await
                .iter()
                .filter(|cursor| cursor.id.library_id == library_id)
                .cloned()
                .collect())
        }

        async fn upsert(&self, cursor: ScanCursor) -> Result<()> {
            self.cursors.lock().await.push(cursor);
            Ok(())
        }

        async fn delete_by_library(
            &self,
            library_id: LibraryId,
        ) -> Result<usize> {
            let mut guard = self.cursors.lock().await;
            let before = guard.len();
            guard.retain(|cursor| cursor.id.library_id != library_id);
            Ok(before - guard.len())
        }

        async fn list_stale(
            &self,
            library_id: LibraryId,
            older_than: DateTime<Utc>,
        ) -> Result<Vec<ScanCursor>> {
            Ok(self
                .cursors
                .lock()
                .await
                .iter()
                .filter(|cursor| {
                    cursor.id.library_id == library_id
                        && cursor.last_scan_at < older_than
                })
                .cloned()
                .collect())
        }
    }

    fn test_library(
        root: PathBuf,
        last_scan: Option<DateTime<Utc>>,
        watch_for_changes: bool,
    ) -> MaintenanceLibrary {
        MaintenanceLibrary {
            id: LibraryId(Uuid::from_u128(0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)),
            name: "Test".into(),
            library_type: LibraryType::Movies,
            paths: vec![root],
            scan_interval_minutes: 60,
            last_scan,
            enabled: true,
            auto_scan: true,
            watch_for_changes,
            file_filters: ScannerFileFilterPolicy::default(),
        }
    }

    #[test]
    fn due_maintenance_does_not_require_live_watchers() {
        let now = Utc::now();
        let root = PathBuf::from("/library");
        let library =
            test_library(root, Some(now - Duration::minutes(61)), false);

        assert!(library_due_for_maintenance(&library, now));

        let mut disabled_auto = library.clone();
        disabled_auto.auto_scan = false;
        assert!(!library_due_for_maintenance(&disabled_auto, now));
    }

    #[tokio::test]
    async fn plan_discovers_new_top_level_folders_without_watch_events() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        std::fs::create_dir_all(root.join("New Movie")).expect("movie dir");
        std::fs::create_dir(root.join("#recycle")).expect("recycle bin");
        let library = test_library(root, None, false);
        let repo = FakeCursorRepository::default();

        let plan = plan_maintenance_sweep(
            &library,
            &repo,
            MaintenancePlanningLimits::new(16, 16),
            Utc::now(),
        )
        .await
        .expect("plan");

        assert!(plan.due);
        assert_eq!(plan.new_root_folder_count, 1);
        assert_eq!(plan.requests.len(), 1);
        let request = &plan.requests[0];
        assert_eq!(request.priority, JobPriority::P2);
        let JobPayload::FolderScan(job) = &request.payload else {
            panic!("expected folder scan")
        };
        assert_eq!(job.scan_reason, ScanReason::MaintenanceSweep);
        assert!(job.context.folder_path_norm().ends_with("New Movie"));
    }

    /// What a library seems to miss can be in such a folder by now.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_library_is_not_known_before_all_its_folders_are_read() {
        use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
        let temp = tempfile::tempdir().expect("tempdir");
        let home = temp.path().canonicalize().expect("a real folder");
        let (films, share) = (home.join("films"), home.join("share"));
        let film = films.join("Heat (1995)");
        std::fs::create_dir_all(&film).expect("film");
        let mut library = test_library(films, None, false);
        library.paths.push(share.clone());
        let read = HashSet::from([film.to_string_lossy().into_owned()]);
        let look = async |known: &HashSet<String>| {
            let new = plan_new_folders(&library, known, Utc::now()).await;
            (new.0.len(), new.1)
        };

        assert_eq!(look(&read).await, (0, false), "the share is missing");
        std::fs::create_dir(&share).expect("share");
        assert_eq!(look(&HashSet::new()).await, (1, false));
        assert_eq!(look(&read).await, (0, true));

        // A disk can refuse such a name as well.
        let name = std::ffi::OsStr::from_bytes(b"Am\xe9lie (2001)");
        if std::fs::create_dir(share.join(name)).is_ok() {
            assert_eq!(look(&read).await, (0, true));
        }

        // Nothing is closed to root.
        let closed = share.join("Ronin (1998)");
        std::fs::create_dir(&closed).expect("closed folder");
        let allow = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(&closed, mode).expect("rights");
        };
        allow(0o000);
        if std::fs::read_dir(&closed).is_err() {
            assert_eq!(look(&read).await, (0, true));
        }
        allow(0o700);
        assert_eq!(look(&read).await, (1, false));
    }

    #[tokio::test]
    async fn root_discovery_rotates_beyond_entry_512_without_completed_jobs() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        for index in 0..513 {
            std::fs::create_dir(root.join(format!("Movie {index:04}")))
                .expect("movie dir");
        }

        let library = test_library(root, None, false);
        let repo = FakeCursorRepository::default();
        let mut first_epoch =
            DateTime::<Utc>::from_timestamp(0, 0).expect("unix epoch");
        while root_discovery_partition_index(&library, first_epoch, 2) != 0 {
            first_epoch += library.scan_interval();
        }
        let first = plan_maintenance_sweep(
            &library,
            &repo,
            MaintenancePlanningLimits::new(512, 512),
            first_epoch,
        )
        .await
        .expect("first plan");

        assert_eq!(first.requests.len(), 512);
        assert!(first.root_discovery_truncated);
        assert_eq!(first.deferred_root_entries, 1);

        // Do not write cursors for the first page. The next maintenance epoch
        // must rotate independently of whether those jobs succeeded.
        let second = plan_maintenance_sweep(
            &library,
            &repo,
            MaintenancePlanningLimits::new(512, 512),
            first_epoch + library.scan_interval(),
        )
        .await
        .expect("second plan");

        assert_eq!(second.requests.len(), 1);
        assert!(second.root_discovery_truncated);
        assert_eq!(second.deferred_root_entries, 512);
        let JobPayload::FolderScan(job) = &second.requests[0].payload else {
            panic!("expected folder scan")
        };
        assert!(job.context.folder_path_norm().ends_with("Movie 0512"));
    }

    #[tokio::test]
    async fn plan_discovers_loose_movies_but_not_manifests() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        std::fs::write(root.join("loose-root-video.mkv"), b"fixture")
            .expect("root media file");
        std::fs::write(root.join("manifest.json"), b"{}")
            .expect("manifest file");
        let library = test_library(root, None, false);
        let repo = FakeCursorRepository::default();

        let plan = plan_maintenance_sweep(
            &library,
            &repo,
            MaintenancePlanningLimits::new(16, 16),
            Utc::now(),
        )
        .await
        .expect("plan");

        assert!(plan.due);
        assert_eq!(plan.requests.len(), 1);
        assert_eq!(plan.new_root_folder_count, 1);
        assert_eq!(plan.skipped_root_entries, 0);
        let JobPayload::FolderScan(job) = &plan.requests[0].payload else {
            panic!("expected folder scan");
        };
        assert!(matches!(
            job.context,
            FolderScanContext::MovieLibraryRoot(_)
        ));
    }

    #[tokio::test]
    async fn plan_prioritizes_new_root_folder_before_stale_cursor_when_limited()
    {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let new_dir = root.join("New Movie");
        let stale_dir = root.join("Stale Movie");
        std::fs::create_dir_all(&new_dir).expect("new dir");
        std::fs::create_dir_all(&stale_dir).expect("stale dir");
        let now = Utc::now();
        let library =
            test_library(root.clone(), Some(now - Duration::minutes(61)), true);
        let repo = FakeCursorRepository::default();
        let stale_path_norm = normalize_path(&stale_dir).expect("normalize");
        repo.insert(ScanCursor {
            id: crate::domain::scan::orchestration::scan_cursor::ScanCursorId::new(
                library.id,
                &vec![PathBuf::from(&stale_path_norm)],
            ),
            folder_path_norm: stale_path_norm,
            listing_hash: "hash".into(),
            entry_count: 0,
            last_scan_at: now - Duration::minutes(90),
            last_modified_at: None,
            device_id: None,
        })
        .await;

        let plan = plan_maintenance_sweep(
            &library,
            &repo,
            MaintenancePlanningLimits::new(1, 16),
            now,
        )
        .await
        .expect("plan");

        assert_eq!(plan.requests.len(), 1);
        assert_eq!(plan.new_root_folder_count, 1);
        assert_eq!(plan.stale_cursor_count, 1);
        let JobPayload::FolderScan(job) = &plan.requests[0].payload else {
            panic!("expected folder scan")
        };
        assert!(job.context.folder_path_norm().ends_with("New Movie"));
    }

    #[tokio::test]
    async fn plan_enqueues_only_stale_existing_cursors() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let stale_dir = root.join("Stale Movie");
        let fresh_dir = root.join("Fresh Movie");
        std::fs::create_dir_all(&stale_dir).expect("stale dir");
        std::fs::create_dir_all(&fresh_dir).expect("fresh dir");
        let now = Utc::now();
        let library =
            test_library(root.clone(), Some(now - Duration::minutes(61)), true);
        let repo = FakeCursorRepository::default();

        for (path, last_scan_at) in [
            (stale_dir, now - Duration::minutes(90)),
            (fresh_dir, now - Duration::minutes(5)),
        ] {
            let path_norm = normalize_path(&path).expect("normalize");
            repo.insert(ScanCursor {
                id: crate::domain::scan::orchestration::scan_cursor::ScanCursorId::new(
                    library.id,
                    &vec![PathBuf::from(&path_norm)],
                ),
                folder_path_norm: path_norm,
                listing_hash: "hash".into(),
                entry_count: 0,
                last_scan_at,
                last_modified_at: None,
                device_id: None,
            })
            .await;
        }

        let plan = plan_maintenance_sweep(
            &library,
            &repo,
            MaintenancePlanningLimits::new(16, 16),
            now,
        )
        .await
        .expect("plan");

        assert_eq!(plan.stale_cursor_count, 1);
        assert_eq!(plan.requests.len(), 1);
        let JobPayload::FolderScan(job) = &plan.requests[0].payload else {
            panic!("expected folder scan")
        };
        assert!(job.context.folder_path_norm().ends_with("Stale Movie"));
    }

    #[tokio::test]
    async fn a_sweep_asks_for_no_folder_of_a_share_that_is_off() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = PathBuf::from(normalize_path(temp.path())?);
        let (films, share) = (home.join("films"), home.join("share"));
        for folder in [films.join("Another Film"), share.clone()] {
            std::fs::create_dir_all(folder)?;
        }
        let library = MaintenanceLibrary {
            paths: vec![films.clone(), share.clone()],
            ..test_library(films.clone(), None, false)
        };
        let now = Utc::now();
        let gone = [&films, &share].map(|root| MaintenanceCursorSummary {
            folder_path_norm: root.join("Film").display().to_string(),
            last_scan_at: now - Duration::days(1),
        });
        let asked = async || {
            let input = MaintenanceSweepPlanningInput {
                library: &library,
                cursor_summaries: &gone,
                limits: MaintenancePlanningLimits::new(16, 16),
                now,
            };
            let plan = plan_maintenance_sweep_from_summaries(input).await?;
            assert!(plan.abandoned_folders.is_empty());
            let asked = plan.requests.iter().map(|request| {
                let JobPayload::FolderScan(job) = &request.payload else {
                    panic!("expected folder scan")
                };
                let folder = Path::new(job.context.folder_path_norm());
                folder.strip_prefix(&home).unwrap().to_owned()
            });
            Ok::<Vec<_>, MediaError>(asked.collect())
        };

        let there = ["films/Another Film", "films/Film"].map(PathBuf::from);
        assert_eq!(asked().await?, there);
        std::fs::remove_dir(&share)?;
        assert_eq!(asked().await?, there, "it has no folder either");
        std::fs::create_dir_all(share.join("Another Film"))?;
        let back = ["share/Another Film", "share/Film"].map(PathBuf::from);
        let mut all = asked().await?;
        all.sort();
        assert_eq!(all, [there, back].concat());
        Ok(())
    }

    #[tokio::test]
    async fn a_season_without_its_series_fails_no_sweep() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PathBuf::from(normalize_path(temp.path())?);
        for folder in ["Season 1", "Show A"] {
            std::fs::create_dir(root.join(folder))?;
        }
        let library = MaintenanceLibrary {
            library_type: LibraryType::Series,
            ..test_library(root.clone(), None, false)
        };
        let plan = plan_maintenance_sweep(
            &library,
            &FakeCursorRepository::default(),
            MaintenancePlanningLimits::new(16, 16),
            Utc::now(),
        )
        .await?;
        assert_eq!(plan.requests.len(), 1);
        assert!(!plan.has_errors(), "{:?}", plan.errors);
        assert_eq!(plan.left_out.len(), 1);
        let left_out = &plan.left_out[0];
        assert_eq!(Path::new(&left_out.path), root.join("Season 1"));
        assert_eq!(left_out.code.as_str(), "folder_not_scannable");
        Ok(())
    }

    #[tokio::test]
    async fn a_folder_that_left_the_library_is_forgotten_and_fails_no_sweep() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("films");
        std::fs::create_dir(&root).expect("library dir");
        let library = test_library(root.clone(), None, false);
        let elsewhere = "/synthetic/elsewhere/Film".to_string();
        let now = Utc::now();
        let cursors = [MaintenanceCursorSummary {
            folder_path_norm: elsewhere.clone(),
            last_scan_at: now - Duration::days(1),
        }];
        let plan = async || {
            plan_maintenance_sweep_from_summaries(
                MaintenanceSweepPlanningInput {
                    library: &library,
                    cursor_summaries: &cursors,
                    limits: MaintenancePlanningLimits::new(16, 16),
                    now,
                },
            )
            .await
            .expect("plan")
        };

        let with_root = plan().await;
        assert!(with_root.requests.is_empty());
        assert!(!with_root.has_errors());
        assert_eq!(with_root.abandoned_folders, vec![elsewhere]);

        std::fs::remove_dir(&root).expect("library dir");
        let without_root = plan().await;
        assert_eq!(without_root.errors.len(), 1, "only the root itself");
        assert!(without_root.abandoned_folders.is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn links_to_series_are_named_and_fail_no_sweep() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PathBuf::from(normalize_path(temp.path())?).join("series");
        std::fs::create_dir_all(&root)?;
        for name in ["Show A", "Show B"] {
            std::os::unix::fs::symlink(temp.path(), root.join(name))?;
        }
        let mut library = MaintenanceLibrary {
            library_type: LibraryType::Series,
            ..test_library(root.clone(), None, false)
        };
        let now = Utc::now();
        let left = [MaintenanceCursorSummary {
            folder_path_norm: "/synthetic/elsewhere/Show".into(),
            last_scan_at: now - Duration::days(1),
        }];
        let sweep = async |library: &MaintenanceLibrary| {
            let input = MaintenanceSweepPlanningInput {
                library,
                cursor_summaries: &left,
                limits: MaintenancePlanningLimits::new(16, 16),
                now,
            };
            plan_maintenance_sweep_from_summaries(input).await
        };
        let plan = sweep(&library).await?;
        assert!(plan.requests.is_empty());
        assert!(!plan.has_errors(), "{:?}", plan.errors);
        assert_eq!(plan.left_out, [PlanningError::links(root.display())]);
        assert_eq!(plan.abandoned_folders, ["/synthetic/elsewhere/Show"]);

        // Somebody leaves them out.
        library.file_filters = ScannerFileFilterPolicy::default()
            .with_ignored_path_patterns(vec!["Show *".into()]);
        assert!(sweep(&library).await?.left_out.is_empty());
        Ok(())
    }
}
