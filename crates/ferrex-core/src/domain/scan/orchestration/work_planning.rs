//! Bounded scan work-planning contracts shared by library actors and schedulers.
//!
//! The planner APIs take explicit library/root configuration, start modes,
//! filesystem event bursts, scan reasons, correlations, and limits, then return
//! stable `EnqueueRequest`/`FolderScanJob` plans. Runtime actors remain
//! responsible for mailbox state, outstanding-job admission, and throttling.

use std::collections::{BTreeSet, HashSet};
use std::fmt::{self, Display};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::fs;
use tracing::warn;
use uuid::Uuid;

use crate::domain::media::tv_parser::TvParser;
use crate::domain::scan::actors::folder::{
    ScannerFileFilterPolicy, is_hidden, is_hidden_in, is_ignore_marker,
    is_scan_sidecar, links::LibraryLinks,
};
use crate::domain::scan::orchestration::context::{
    FolderScanContext, MovieFolderScanContext, MovieRootPath,
    SeriesFolderScanContext, SeriesRootPath,
};
use crate::domain::scan::orchestration::job::{
    EnqueueRequest, FolderScanJob, JobPayload, JobPriority, ScanReason,
};
use crate::domain::scan::orchestration::problem::{ProblemCode, links_in};
use crate::domain::scan::orchestration::scan_cursor::normalize_path;
use crate::error::{MediaError, Result};
use crate::types::prelude::LibraryReference;

/// Start command mode used by scan work planners.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanStartPlanningMode {
    Bulk,
    Maintenance,
    Resume,
}

/// Filesystem event kind used by scan work planners.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanFilesystemEventKind {
    Created,
    Modified,
    Deleted,
    Moved,
    Overflow,
}

/// Minimal filesystem event fields needed to plan folder scan work.
#[derive(Clone, Debug)]
pub struct ScanFilesystemEvent {
    pub correlation_id: Option<Uuid>,
    pub path: PathBuf,
    pub old_path: Option<PathBuf>,
    pub kind: ScanFilesystemEventKind,
}

/// Library root descriptor consumed by scan work planners.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScanPlanningRoot {
    pub root_id: u16,
    pub path: PathBuf,
    pub path_norm: String,
}

impl ScanPlanningRoot {
    pub fn new(root_id: u16, path: PathBuf) -> Self {
        let path_norm = path.to_string_lossy().to_string();
        Self {
            root_id,
            path,
            path_norm,
        }
    }

    pub fn with_path_norm(
        root_id: u16,
        path: PathBuf,
        path_norm: String,
    ) -> Self {
        Self {
            root_id,
            path,
            path_norm,
        }
    }
}

/// Bounds applied to one scan planning pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanPlanningLimits {
    pub max_jobs: usize,
    pub max_root_entries: usize,
}

impl ScanPlanningLimits {
    pub fn new(max_jobs: usize, max_root_entries: usize) -> Self {
        Self {
            max_jobs: max_jobs.max(1),
            max_root_entries: max_root_entries.max(1),
        }
    }

    /// Preserve legacy actor behavior when the caller only wants the planner
    /// boundary and will apply admission/throttling elsewhere.
    pub fn unbounded() -> Self {
        Self {
            max_jobs: usize::MAX,
            max_root_entries: usize::MAX,
        }
    }
}

/// Bounded folder scan work selected by one planner invocation.
#[derive(Clone, Debug, Default)]
pub struct ScanWorkPlan {
    pub requests: Vec<EnqueueRequest>,
    pub skipped_entries: usize,
    pub dropped_events: usize,
    pub errors: Vec<PlanningError>,
}

/// A place that could not be planned, although it should have been.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PlanningError {
    pub path: String,
    pub code: ProblemCode,
    pub message: String,
}

impl PlanningError {
    /// The folder, or an entry in it, could not be read.
    pub(super) fn unreadable(path: impl Display, error: impl Display) -> Self {
        let message = error.to_string();
        let denied = message.to_lowercase().contains("permission denied");
        Self {
            path: path.to_string(),
            code: if denied {
                ProblemCode::FolderNotPermitted
            } else {
                ProblemCode::FolderUnreadable
            },
            message,
        }
    }

    /// The scanner does not look at folders in this place.
    pub(super) fn misplaced(path: impl Display, error: impl Display) -> Self {
        Self {
            path: path.to_string(),
            code: ProblemCode::FolderNotScannable,
            message: error.to_string(),
        }
    }

    /// Links in this folder of a library lead to other folders.
    pub(super) fn links(folder: impl Display) -> Self {
        let code = ProblemCode::FolderWithLinks;
        Self {
            path: links_in(folder),
            code,
            message: code.brief().into(),
        }
    }

    /// Links are left out on purpose, so nothing has failed because of them.
    pub fn is_failure(&self) -> bool {
        self.code != ProblemCode::FolderWithLinks
    }
}

impl Display for PlanningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl ScanWorkPlan {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn planned_jobs(&self) -> usize {
        self.requests.len()
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }
}

/// Explicit inputs for library start-command planning.
#[derive(Debug)]
pub struct LibraryStartPlanningInput<'a> {
    pub library: &'a LibraryReference,
    pub roots: &'a [ScanPlanningRoot],
    pub mode: ScanStartPlanningMode,
    pub correlation_id: Option<Uuid>,
    pub file_filters: &'a ScannerFileFilterPolicy,
    pub limits: ScanPlanningLimits,
    pub now: DateTime<Utc>,
}

/// Explicit inputs for filesystem watcher burst planning.
#[derive(Debug)]
pub struct FsEventPlanningInput<'a> {
    pub library: &'a LibraryReference,
    pub root: ScanPlanningRoot,
    pub events: Vec<ScanFilesystemEvent>,
    pub command_correlation_id: Option<Uuid>,
    pub state_correlation_id: Option<Uuid>,
    pub file_filters: &'a ScannerFileFilterPolicy,
    pub limits: ScanPlanningLimits,
    pub now: DateTime<Utc>,
}

#[derive(Clone, Debug)]
struct RootFolderPlanEntry {
    root_path_norm: String,
    folder_path_norm: String,
}

#[derive(Clone, Debug, Default)]
struct RootFolderEnumeration {
    folders: Vec<RootFolderPlanEntry>,
    readable_roots: Vec<String>,
    skipped_entries: usize,
    errors: Vec<PlanningError>,
}

/// Plan folder scans for a library start command.
pub async fn plan_library_start(
    input: LibraryStartPlanningInput<'_>,
) -> Result<ScanWorkPlan> {
    match input.mode {
        ScanStartPlanningMode::Bulk => {
            plan_root_child_folder_scans(
                input.library,
                input.roots,
                JobPriority::P1,
                ScanReason::BulkSeed,
                input.correlation_id,
                input.file_filters,
                input.limits,
                input.now,
            )
            .await
        }
        ScanStartPlanningMode::Maintenance | ScanStartPlanningMode::Resume => {
            Ok(ScanWorkPlan::empty())
        }
    }
}

/// The places in a library that a scan could not look at if it began now.
pub async fn find_unplanned(
    library: &LibraryReference,
    file_filters: &ScannerFileFilterPolicy,
) -> Result<Vec<PlanningError>> {
    let roots = library.paths.iter().zip(0..);
    let roots: Vec<_> = roots
        .map(|(path, id)| ScanPlanningRoot::new(id, path.clone()))
        .collect();
    let plan = plan_library_start(LibraryStartPlanningInput {
        library,
        roots: &roots,
        mode: ScanStartPlanningMode::Bulk,
        correlation_id: None,
        file_filters,
        limits: ScanPlanningLimits::unbounded(),
        now: Utc::now(),
    });
    Ok(plan.await?.errors)
}

/// Plan folder scans for one debounced filesystem event burst.
pub async fn plan_fs_event_burst(
    input: FsEventPlanningInput<'_>,
) -> Result<ScanWorkPlan> {
    let burst_correlation = input
        .command_correlation_id
        .or(input.state_correlation_id)
        .or_else(|| input.events.iter().find_map(|event| event.correlation_id));

    let (overflow, changes): (Vec<_>, Vec<_>) =
        input.events.into_iter().partition(|event| {
            event.kind == ScanFilesystemEventKind::Overflow
                || std::iter::once(&event.path)
                    .chain(event.old_path.as_ref())
                    .any(|path| {
                        path.parent() == Some(input.root.path.as_path())
                            && is_ignore_marker(path)
                    })
        });

    let mut plan = ScanWorkPlan::empty();

    if !overflow.is_empty() && plan.requests.len() < input.limits.max_jobs {
        let roots = [input.root.clone()];
        let overflow_plan = plan_root_child_folder_scans(
            input.library,
            &roots,
            JobPriority::P0,
            ScanReason::WatcherOverflow,
            burst_correlation,
            input.file_filters,
            input.limits,
            input.now,
        )
        .await?;
        plan.skipped_entries += overflow_plan.skipped_entries;
        plan.errors.extend(overflow_plan.errors);
        plan.requests.extend(overflow_plan.requests);
    }

    if changes.is_empty() || plan.requests.len() >= input.limits.max_jobs {
        return Ok(plan);
    }

    let root_path = input.root.path;
    let root_path_norm = input.root.path_norm;
    let total_changes = changes.len();
    let renamed_within_root = rename_sources_within_root(&root_path, &changes);
    let classify_root = root_path.clone();
    // Watched roots may be NFS/SMB mounts where a stat can stall, so classify
    // the whole burst in one trip to the blocking pool.
    let classified: Vec<(ScanFilesystemEvent, EventPathState)> =
        tokio::task::spawn_blocking(move || {
            changes
                .into_iter()
                .map(|event| {
                    let state = EventPathState::of(
                        &classify_root,
                        &event,
                        &renamed_within_root,
                    );
                    (event, state)
                })
                .collect()
        })
        .await
        .map_err(|err| {
            MediaError::Internal(format!(
                "fs event classification failed: {err}"
            ))
        })?;
    let filtered: Vec<(ScanFilesystemEvent, EventPathState)> = classified
        .into_iter()
        .filter(|(event, state)| {
            *state != EventPathState::Other
                || input.file_filters.is_media_file_path(&event.path)
                || is_scan_sidecar(&event.path)
                || event
                    .old_path
                    .as_ref()
                    .is_some_and(|old| is_scan_sidecar(old))
        })
        .collect();
    plan.dropped_events += total_changes.saturating_sub(filtered.len());

    let mut targets = BTreeSet::new();
    for (event, state) in &filtered {
        let target = match state {
            EventPathState::MovedOutRootChild
                if input.file_filters.is_media_file_path(&event.path)
                    || is_scan_sidecar(&event.path) =>
            {
                Some(root_path_norm.clone())
            }
            EventPathState::MovedOutRootChild => {
                moved_out_root_child_target(&root_path_norm, &event.path)
            }
            EventPathState::Directory => {
                scan_target_under_root(&root_path, &event.path, true)
            }
            EventPathState::Other => {
                scan_target_under_root(&root_path, &event.path, false)
            }
        };
        if let Some(target) = target {
            targets.insert(target);
        }
        // Review can have a line about a folder in the wrong place. It has to
        // go when somebody moves that folder. The files of a season are first
        // looked for where they are now, so that nobody misses them. That is
        // of no use if they are in a recycle bin.
        let was_unknown = |old: &Path| {
            let films = crate::types::LibraryType::Movies;
            *state == EventPathState::Directory
                && old.parent() != Some(root_path.as_path())
                && (input.library.library_type == films
                    || is_hidden_in(&root_path, &event.path)
                    || TvParser::parse_season_from_parent(old).is_none())
        };
        if let Some(old) = &event.old_path
            && (is_scan_sidecar(old)
                || was_unknown(old)
                || (old.parent() == Some(root_path.as_path())
                    && input.file_filters.is_media_file_path(old)))
            && let Some(target) = scan_target_under_root(&root_path, old, false)
        {
            targets.insert(target);
        }
    }

    for folder_path_norm in targets {
        if plan.requests.len() >= input.limits.max_jobs {
            break;
        }
        // A batch is retried as a unit, so one target that is not a valid
        // scan unit (a vanished "Season 1" directly under a series root)
        // must not hold back the others.
        let context = match build_root_scan_context(
            input.library,
            &root_path_norm,
            folder_path_norm.clone(),
        ) {
            Ok(context) => context,
            Err(err) => {
                plan.errors
                    .push(PlanningError::misplaced(folder_path_norm, err));
                continue;
            }
        };
        plan.requests.push(folder_scan_enqueue_request(
            context,
            JobPriority::P0,
            ScanReason::HotChange,
            burst_correlation,
            input.now,
        ));
    }

    Ok(plan)
}

async fn plan_root_child_folder_scans(
    library: &LibraryReference,
    roots: &[ScanPlanningRoot],
    priority: JobPriority,
    reason: ScanReason,
    correlation_id: Option<Uuid>,
    file_filters: &ScannerFileFilterPolicy,
    limits: ScanPlanningLimits,
    now: DateTime<Utc>,
) -> Result<ScanWorkPlan> {
    let enumeration = enumerate_first_level_folders(
        library,
        roots,
        file_filters,
        limits.max_root_entries,
    )
    .await;
    let mut plan = ScanWorkPlan {
        skipped_entries: enumeration.skipped_entries,
        errors: enumeration.errors,
        ..ScanWorkPlan::empty()
    };

    if library.library_type == crate::types::library::LibraryType::Movies {
        for root_path in enumeration.readable_roots.iter().take(limits.max_jobs)
        {
            let context =
                build_root_scan_context(library, root_path, root_path.clone())?;
            plan.requests.push(folder_scan_enqueue_request(
                context,
                priority,
                reason,
                correlation_id,
                now,
            ));
        }
    }

    for entry in enumeration.folders {
        if plan.requests.len() >= limits.max_jobs {
            break;
        }
        // One folder that cannot be scanned, such as a season without its
        // series, must not hold back the others.
        let context = match build_root_scan_context(
            library,
            &entry.root_path_norm,
            entry.folder_path_norm.clone(),
        ) {
            Ok(context) => context,
            Err(err) => {
                plan.errors.push(PlanningError::misplaced(
                    entry.folder_path_norm,
                    err,
                ));
                continue;
            }
        };
        plan.requests.push(folder_scan_enqueue_request(
            context,
            priority,
            reason,
            correlation_id,
            now,
        ));
    }

    Ok(plan)
}

/// Construct the queue request for one folder scan unit.
pub fn folder_scan_enqueue_request(
    context: FolderScanContext,
    priority: JobPriority,
    reason: ScanReason,
    correlation_id: Option<Uuid>,
    now: DateTime<Utc>,
) -> EnqueueRequest {
    let job = FolderScanJob {
        context,
        scan_reason: reason,
        enqueue_time: now,
        device_id: None,
    };
    let mut request =
        EnqueueRequest::new(priority, JobPayload::FolderScan(job));
    request.requested_at = now;
    request.correlation_id = correlation_id;
    request
}

/// Build the supported folder scan unit for a root child under a library root.
pub fn build_root_scan_context(
    library: &LibraryReference,
    library_root_path_norm: &str,
    folder_path_norm: String,
) -> Result<FolderScanContext> {
    match library.library_type {
        crate::types::library::LibraryType::Movies => {
            if library_root_path_norm == folder_path_norm {
                return Ok(FolderScanContext::MovieLibraryRoot(
                    MovieFolderScanContext {
                        library_id: library.id,
                        movie_root_path: MovieRootPath::try_new(
                            folder_path_norm,
                        )?,
                    },
                ));
            }
            let movie_root_path = MovieRootPath::try_new_under_library_root(
                library_root_path_norm,
                folder_path_norm,
            )?;
            Ok(FolderScanContext::Movie(MovieFolderScanContext {
                library_id: library.id,
                movie_root_path,
            }))
        }
        crate::types::library::LibraryType::Series => {
            let series_root_path = SeriesRootPath::try_new_under_library_root(
                library_root_path_norm,
                folder_path_norm,
            )?;
            Ok(FolderScanContext::Series(SeriesFolderScanContext {
                library_id: library.id,
                series_root_path,
            }))
        }
    }
}

/// The scan that looks once more at a file or a folder, because somebody wants
/// that.
pub fn plan_another_look(
    library: &LibraryReference,
    path: &Path,
    now: DateTime<Utc>,
) -> Result<EnqueueRequest> {
    Ok(folder_scan_enqueue_request(
        folder_around(library, path)?,
        JobPriority::P0,
        ScanReason::UserRequested,
        None,
        now,
    ))
}

/// The folder whose scan finds a file or a folder. That is one directly in the
/// folder of a library, or this one itself for a film beside others.
pub fn folder_around(
    library: &LibraryReference,
    path: &Path,
) -> Result<FolderScanContext> {
    let holds_series =
        library.library_type == crate::types::library::LibraryType::Series;
    for root in &library.paths {
        let root = normalize_path(root)?;
        // What lies directly in the library is the folder of a series, even
        // after it is gone. The scan finds that out.
        let is_series = holds_series && path.parent() == Some(Path::new(&root));
        let is_dir = is_series || path.is_dir();
        let inside = scan_target_under_root(Path::new(&root), path, is_dir);
        if let Some(folder) = inside {
            return build_root_scan_context(library, &root, folder);
        }
    }
    Err(MediaError::NotFound(format!(
        "{} is in no folder of {}",
        path.display(),
        library.name
    )))
}

async fn enumerate_first_level_folders(
    library: &LibraryReference,
    roots: &[ScanPlanningRoot],
    file_filters: &ScannerFileFilterPolicy,
    max_root_entries: usize,
) -> RootFolderEnumeration {
    let mut enumeration = RootFolderEnumeration::default();
    let mut visited_entries = 0usize;

    'roots: for root in roots {
        // The folder of a library can be a link. What lies in it is named
        // after the place where it really is, so this one has to be as well.
        let root_path_norm = normalize_path(Path::new(&root.path_norm))
            .unwrap_or_else(|_| root.path_norm.clone());
        let mut rd = match fs::read_dir(&root_path_norm).await {
            Ok(rd) => rd,
            Err(err) => {
                enumeration.skipped_entries += 1;
                warn!(
                    target: "scan::planning",
                    root_id = root.root_id,
                    path = %root_path_norm,
                    error = %err,
                    "skipping directory due to read_dir error"
                );
                enumeration
                    .errors
                    .push(PlanningError::unreadable(&root_path_norm, err));
                continue;
            }
        };

        enumeration.readable_roots.push(root_path_norm.clone());
        let root_path = Path::new(&root_path_norm);
        let mut links =
            LibraryLinks::new(library.library_type, root_path, file_filters)
                .await;
        loop {
            if visited_entries >= max_root_entries {
                break 'roots;
            }

            let entry = match rd.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => break,
                Err(err) => {
                    enumeration.skipped_entries += 1;
                    warn!(
                        target: "scan::planning",
                        root_id = root.root_id,
                        path = %root_path_norm,
                        error = %err,
                        "skipping entry due to read_dir error"
                    );
                    enumeration
                        .errors
                        .push(PlanningError::unreadable(&root_path_norm, err));
                    continue;
                }
            };
            visited_entries += 1;

            let name = entry.file_name();
            if is_hidden(&name.to_string_lossy()) {
                continue;
            }

            match entry.metadata().await {
                Ok(meta) if meta.is_dir() => {
                    if let Ok(folder_path_norm) = normalize_path(&entry.path())
                    {
                        enumeration.folders.push(RootFolderPlanEntry {
                            root_path_norm: root_path_norm.clone(),
                            folder_path_norm,
                        });
                    }
                }
                Ok(meta) if meta.is_symlink() => {
                    if links.finds(&entry.path()).await {
                        enumeration
                            .errors
                            .push(PlanningError::links(&root_path_norm));
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    enumeration.skipped_entries += 1;
                    warn!(
                        target: "scan::planning",
                        root_id = root.root_id,
                        path = %entry.path().display(),
                        error = %err,
                        "skipping entry due to metadata error"
                    );
                    enumeration.errors.push(PlanningError::unreadable(
                        entry.path().display(),
                        err,
                    ));
                }
            }
        }
    }

    enumeration
}

/// What one watcher event path is on disk when its burst is planned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EventPathState {
    Directory,
    /// A root child that a move took out of the root: it is gone and is not
    /// the source of a rename whose destination this burst reports inside
    /// the root. Its folder scan reconciles the stored media as missing.
    MovedOutRootChild,
    Other,
}

impl EventPathState {
    fn of(
        root_path: &Path,
        event: &ScanFilesystemEvent,
        renamed_within_root: &HashSet<PathBuf>,
    ) -> Self {
        match std::fs::metadata(&event.path) {
            Ok(metadata) if metadata.is_dir() => Self::Directory,
            Err(err)
                if err.kind() == std::io::ErrorKind::NotFound
                    && event.kind == ScanFilesystemEventKind::Moved
                    && event.path.parent() == Some(root_path)
                    && !renamed_within_root.contains(&event.path) =>
            {
                Self::MovedOutRootChild
            }
            _ => Self::Other,
        }
    }
}

/// Source paths of renames whose destination this burst reports inside the
/// root. inotify reports such a rename as `From` (path and old path are the
/// source) followed by `Both` (path is the destination). The destination's
/// folder scan moves the stored media, so the source must not also be
/// reconciled as missing. No scan finds what went into a hidden folder, such
/// as a recycle bin, so that has to be.
fn rename_sources_within_root(
    root_path: &Path,
    events: &[ScanFilesystemEvent],
) -> HashSet<PathBuf> {
    events
        .iter()
        .filter(|event| {
            event.kind == ScanFilesystemEventKind::Moved
                && !is_hidden_in(root_path, &event.path)
        })
        .filter_map(|event| {
            event
                .old_path
                .as_ref()
                .filter(|old| **old != event.path)
                .cloned()
        })
        .collect()
}

/// The path no longer exists, so build it on the normalized root rather
/// than resolving it; stored folder paths use the normalized root too.
fn moved_out_root_child_target(
    root_path_norm: &str,
    path: &Path,
) -> Option<String> {
    let name = path.file_name()?;
    normalize_path(&Path::new(root_path_norm).join(name)).ok()
}

fn scan_target_under_root(
    root_path: &Path,
    path: &Path,
    is_dir: bool,
) -> Option<String> {
    if path.as_os_str().is_empty() {
        return None;
    }

    let candidate = if is_dir { path } else { path.parent()? };

    if !candidate.starts_with(root_path) {
        return None;
    }

    let rel = candidate.strip_prefix(root_path).ok()?;
    let Some(child) = rel.components().next() else {
        return normalize_path(root_path).ok();
    };

    let mut target = root_path.to_path_buf();
    target.push(child.as_os_str());
    normalize_path(&target).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::scan::orchestration::problem::folder_of_links;
    use crate::types::{LibraryType, ids::LibraryId};

    fn test_library(root: PathBuf) -> LibraryReference {
        LibraryReference {
            id: LibraryId(Uuid::from_u128(0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)),
            name: "Test".into(),
            library_type: LibraryType::Movies,
            paths: vec![root],
        }
    }

    fn folder_jobs(plan: &ScanWorkPlan) -> Vec<&FolderScanJob> {
        plan.requests
            .iter()
            .filter_map(|request| match &request.payload {
                JobPayload::FolderScan(job) => Some(job),
                _ => None,
            })
            .collect()
    }

    fn event(
        path: PathBuf,
        kind: ScanFilesystemEventKind,
    ) -> ScanFilesystemEvent {
        ScanFilesystemEvent {
            correlation_id: None,
            path,
            old_path: None,
            kind,
        }
    }

    #[tokio::test]
    async fn bulk_seed_plans_loose_movies_and_movie_folders() -> Result<()> {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let movie = root.join("Seed Movie");
        std::fs::create_dir_all(&movie).expect("movie dir");
        std::fs::create_dir(root.join("#recycle")).expect("recycle bin");
        std::fs::write(root.join("root-video.mkv"), b"fixture")
            .expect("root media file");
        let library = test_library(root.clone());
        let correlation = Uuid::now_v7();
        let now = Utc::now();
        let roots = [ScanPlanningRoot::new(0, root)];

        let plan = plan_library_start(LibraryStartPlanningInput {
            library: &library,
            roots: &roots,
            mode: ScanStartPlanningMode::Bulk,
            correlation_id: Some(correlation),
            file_filters: &ScannerFileFilterPolicy::default(),
            limits: ScanPlanningLimits::new(8, 8),
            now,
        })
        .await?;

        assert_eq!(plan.planned_jobs(), 2);
        assert_eq!(plan.requests[0].priority, JobPriority::P1);
        assert_eq!(plan.requests[0].requested_at, now);
        assert_eq!(plan.requests[0].correlation_id, Some(correlation));
        let jobs = folder_jobs(&plan);
        assert_eq!(jobs[0].scan_reason, ScanReason::BulkSeed);
        assert_eq!(jobs[0].enqueue_time, now);
        assert!(matches!(
            jobs[0].context,
            FolderScanContext::MovieLibraryRoot(_)
        ));
        assert_eq!(jobs[1].context.folder_path_norm(), normalize_path(&movie)?);

        Ok(())
    }

    #[tokio::test]
    async fn bulk_seed_leaves_out_a_season_without_its_series() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PathBuf::from(normalize_path(temp.path())?);
        for folder in ["Season 1", "Show A", "Specials"] {
            std::fs::create_dir(root.join(folder))?;
        }
        let library = LibraryReference {
            library_type: LibraryType::Series,
            ..test_library(root.clone())
        };
        let plan = plan_library_start(LibraryStartPlanningInput {
            library: &library,
            roots: &[ScanPlanningRoot::new(0, root.clone())],
            mode: ScanStartPlanningMode::Bulk,
            correlation_id: None,
            file_filters: &ScannerFileFilterPolicy::default(),
            limits: ScanPlanningLimits::unbounded(),
            now: Utc::now(),
        })
        .await?;
        let jobs = folder_jobs(&plan);
        assert_eq!(jobs.len(), 1);
        let show = root.join("Show A");
        assert_eq!(Path::new(jobs[0].context.folder_path_norm()), show);
        let errors = plan.errors.into_iter();
        let mut left_out: Vec<_> = errors
            .map(|error| (PathBuf::from(error.path), error.code))
            .collect();
        left_out.sort_by(|one, other| one.0.cmp(&other.0));
        let expected = ["Season 1", "Specials"]
            .map(|one| (root.join(one), ProblemCode::FolderNotScannable));
        assert_eq!(left_out, expected);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bulk_seed_plans_a_library_that_is_a_link() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PathBuf::from(normalize_path(temp.path())?);
        let show = root.join("disk/Show A");
        std::fs::create_dir_all(&show)?;
        let link = root.join("Series");
        std::os::unix::fs::symlink(root.join("disk"), &link)?;
        let library = LibraryReference {
            library_type: LibraryType::Series,
            ..test_library(link.clone())
        };
        let plan = plan_library_start(LibraryStartPlanningInput {
            library: &library,
            roots: &[ScanPlanningRoot::new(0, link)],
            mode: ScanStartPlanningMode::Bulk,
            correlation_id: None,
            file_filters: &ScannerFileFilterPolicy::default(),
            limits: ScanPlanningLimits::unbounded(),
            now: Utc::now(),
        })
        .await?;
        assert!(plan.errors.is_empty(), "{:?}", plan.errors);
        let jobs = folder_jobs(&plan);
        assert_eq!(jobs.len(), 1);
        assert_eq!(Path::new(jobs[0].context.folder_path_norm()), show);
        Ok(())
    }

    #[tokio::test]
    async fn what_no_scan_looks_at_is_found_without_one() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PathBuf::from(normalize_path(temp.path())?);
        for folder in ["Season 1", "Show A"] {
            std::fs::create_dir(root.join(folder))?;
        }
        let away = root.join("away");
        let library = LibraryReference {
            library_type: LibraryType::Series,
            paths: vec![root.clone(), away.clone()],
            ..test_library(root.clone())
        };
        let filters = ScannerFileFilterPolicy::default();
        let found = find_unplanned(&library, &filters).await?.into_iter();
        let found: Vec<_> = found
            .map(|error| (PathBuf::from(error.path), error.code))
            .collect();
        let expected = [
            (away, ProblemCode::FolderUnreadable),
            (root.join("Season 1"), ProblemCode::FolderNotScannable),
        ];
        assert_eq!(found, expected);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn links_to_series_are_named_once_and_not_followed() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PathBuf::from(normalize_path(temp.path())?).join("series");
        std::fs::create_dir_all(root.join("Show A"))?;
        for name in ["Show B", "Show C"] {
            std::os::unix::fs::symlink(temp.path(), root.join(name))?;
        }
        let mut library = LibraryReference {
            library_type: LibraryType::Series,
            ..test_library(root.clone())
        };
        let mut filters = ScannerFileFilterPolicy::default();
        let found = find_unplanned(&library, &filters).await?;
        assert_eq!(found, [PlanningError::links(root.display())]);
        assert_eq!(folder_of_links(&found[0].path), root.to_str());
        // The folder of a film library has a scan that finds them.
        library.library_type = LibraryType::Movies;
        assert!(find_unplanned(&library, &filters).await?.is_empty());

        // Somebody leaves out one of them, and then both.
        library.library_type = LibraryType::Series;
        std::fs::write(root.join(".ignore"), "Show B/\n")?;
        assert_eq!(find_unplanned(&library, &filters).await?, found);
        filters = filters.with_ignored_path_patterns(vec!["Show C".into()]);
        assert!(find_unplanned(&library, &filters).await?.is_empty());
        Ok(())
    }

    #[test]
    fn a_series_that_is_gone_is_looked_for_where_it_was() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PathBuf::from(normalize_path(temp.path())?);
        let gone = root.join("Show A");
        let mut library = test_library(root.clone());
        // A film can have been a file beside the others.
        let films = folder_around(&library, &gone)?;
        assert_eq!(Path::new(films.folder_path_norm()), root);
        library.library_type = LibraryType::Series;
        let series = folder_around(&library, &gone)?;
        assert_eq!(Path::new(series.folder_path_norm()), gone);
        Ok(())
    }

    #[tokio::test]
    async fn watcher_burst_filters_and_coalesces_to_folder_scan_units()
    -> Result<()> {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let movie = root.join("Changed Movie");
        std::fs::create_dir_all(&movie).expect("movie dir");
        let media = movie.join("feature.mkv");
        let sidecar = movie.join("poster.jpg");
        std::fs::write(&media, b"fixture").expect("media file");
        std::fs::write(&sidecar, b"fixture").expect("sidecar file");
        let library = test_library(root.clone());
        let command_correlation = Uuid::now_v7();
        let event_correlation = Uuid::now_v7();
        let roots = ScanPlanningRoot::new(0, root.clone());
        let now = Utc::now();

        let plan = plan_fs_event_burst(FsEventPlanningInput {
            library: &library,
            root: roots,
            events: vec![
                ScanFilesystemEvent {
                    correlation_id: Some(event_correlation),
                    path: media.clone(),
                    old_path: None,
                    kind: ScanFilesystemEventKind::Created,
                },
                event(media.clone(), ScanFilesystemEventKind::Modified),
                event(sidecar, ScanFilesystemEventKind::Modified),
            ],
            command_correlation_id: Some(command_correlation),
            state_correlation_id: None,
            file_filters: &ScannerFileFilterPolicy::default(),
            limits: ScanPlanningLimits::new(8, 8),
            now,
        })
        .await?;

        assert_eq!(plan.planned_jobs(), 1);
        assert_eq!(plan.dropped_events, 1);
        assert_eq!(plan.requests[0].priority, JobPriority::P0);
        assert_eq!(plan.requests[0].correlation_id, Some(command_correlation));
        let jobs = folder_jobs(&plan);
        assert_eq!(jobs[0].scan_reason, ScanReason::HotChange);
        assert_eq!(jobs[0].context.folder_path_norm(), normalize_path(&movie)?);

        Ok(())
    }

    #[tokio::test]
    async fn overflow_falls_back_to_root_child_folder_planning() -> Result<()> {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let movie = root.join("Overflow Movie");
        std::fs::create_dir_all(&movie).expect("movie dir");
        let library = test_library(root.clone());
        let state_correlation = Uuid::now_v7();
        let now = Utc::now();

        let plan = plan_fs_event_burst(FsEventPlanningInput {
            library: &library,
            root: ScanPlanningRoot::new(0, root),
            events: vec![event(
                PathBuf::from("overflow"),
                ScanFilesystemEventKind::Overflow,
            )],
            command_correlation_id: None,
            state_correlation_id: Some(state_correlation),
            file_filters: &ScannerFileFilterPolicy::default(),
            limits: ScanPlanningLimits::new(8, 8),
            now,
        })
        .await?;

        assert_eq!(plan.planned_jobs(), 2);
        assert_eq!(plan.requests[0].priority, JobPriority::P0);
        assert_eq!(plan.requests[0].correlation_id, Some(state_correlation));
        let jobs = folder_jobs(&plan);
        assert_eq!(jobs[0].scan_reason, ScanReason::WatcherOverflow);
        assert!(matches!(
            jobs[0].context,
            FolderScanContext::MovieLibraryRoot(_)
        ));
        assert_eq!(jobs[1].context.folder_path_norm(), normalize_path(&movie)?);

        Ok(())
    }

    fn moved(path: PathBuf, old_path: PathBuf) -> ScanFilesystemEvent {
        ScanFilesystemEvent {
            correlation_id: None,
            path,
            old_path: Some(old_path),
            kind: ScanFilesystemEventKind::Moved,
        }
    }

    async fn plan_watcher_burst(
        library: &LibraryReference,
        root: PathBuf,
        events: Vec<ScanFilesystemEvent>,
    ) -> Result<ScanWorkPlan> {
        plan_fs_event_burst(FsEventPlanningInput {
            library,
            root: ScanPlanningRoot::new(0, root),
            events,
            command_correlation_id: None,
            state_correlation_id: None,
            file_filters: &ScannerFileFilterPolicy::default(),
            limits: ScanPlanningLimits::new(8, 8),
            now: Utc::now(),
        })
        .await
    }

    #[tokio::test]
    async fn watcher_replans_loose_files_and_root_rule_changes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let movie = root.join("Some Movie");
        fs::create_dir(&movie).await?;
        let library = test_library(root.to_path_buf());
        let old = root.join("Old Movie.mkv");
        let new = root.join("New Movie.mkv");
        let loose = plan_watcher_burst(
            &library,
            root.to_path_buf(),
            vec![
                event(old.clone(), ScanFilesystemEventKind::Created),
                moved(new, old.clone()),
                event(old, ScanFilesystemEventKind::Deleted),
            ],
        )
        .await?;
        assert_eq!(folder_jobs(&loose).len(), 1);
        assert!(matches!(
            folder_jobs(&loose)[0].context,
            FolderScanContext::MovieLibraryRoot(_)
        ));
        let ignore = plan_watcher_burst(
            &library,
            root.to_path_buf(),
            vec![moved(root.join("old.ignore.txt"), root.join(".ignore"))],
        )
        .await?;
        assert_eq!(folder_jobs(&ignore).len(), 2);
        assert!(folder_jobs(&ignore).iter().any(|job| {
            job.context.folder_path_norm() == movie.to_str().unwrap()
        }));
        Ok(())
    }

    #[tokio::test]
    async fn watcher_burst_rescans_root_child_moved_out_of_root() -> Result<()>
    {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let gone = root.join("Gone Movie");
        let library = test_library(root.clone());

        // A folder moved out of the root (or to the trash) reports only its
        // old path. Deleted non-media paths stay ignored.
        let plan = plan_watcher_burst(
            &library,
            root.clone(),
            vec![
                moved(gone.clone(), gone.clone()),
                event(
                    root.join("Kept Movie/poster.jpg"),
                    ScanFilesystemEventKind::Deleted,
                ),
                event(root.join(".DS_Store"), ScanFilesystemEventKind::Deleted),
            ],
        )
        .await?;

        assert_eq!(plan.planned_jobs(), 1);
        assert_eq!(plan.dropped_events, 2);
        assert_eq!(plan.requests[0].priority, JobPriority::P0);
        let jobs = folder_jobs(&plan);
        assert_eq!(jobs[0].scan_reason, ScanReason::HotChange);
        assert_eq!(jobs[0].context.folder_path_norm(), normalize_path(&gone)?);

        Ok(())
    }

    #[tokio::test]
    async fn watcher_burst_looks_where_a_film_was_in_the_wrong_place()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().to_path_buf();
        let (old, new) = (root.join("Kids"), root.join("Movie (2001)"));
        std::fs::create_dir_all(&old)?;
        std::fs::create_dir_all(&new)?;
        let library = test_library(root.clone());
        let from = old.join("Movie (2001)");
        let events = vec![moved(from.clone(), from.clone()), moved(new, from)];
        let plan = plan_watcher_burst(&library, root.clone(), events).await?;
        let jobs = folder_jobs(&plan);
        let folders: Vec<_> = jobs
            .iter()
            .map(|job| job.context.folder_path_norm())
            .collect();
        let root = normalize_path(&root)?;
        let expected = ["Kids", "Movie (2001)"].map(|one| {
            Path::new(&root).join(one).to_string_lossy().into_owned()
        });
        assert_eq!(folders, expected);
        Ok(())
    }

    #[tokio::test]
    async fn watcher_burst_looks_where_a_folder_was_that_is_no_season()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().to_path_buf();
        let library = LibraryReference {
            library_type: LibraryType::Series,
            ..test_library(root.clone())
        };
        let old = normalize_path(&root.join("Show A"))?;
        let folders = [("Show B S01", true), ("Season 1", false)];
        for (folder, is_unknown) in folders {
            let new = root.join("Show B").join(folder);
            std::fs::create_dir_all(&new)?;
            let events = vec![moved(new, root.join("Show A").join(folder))];
            let plan =
                plan_watcher_burst(&library, root.clone(), events).await?;
            let mut jobs = folder_jobs(&plan).into_iter();
            let looks = jobs.any(|job| job.context.folder_path_norm() == old);
            assert_eq!(looks, is_unknown, "{folder}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn watcher_burst_looks_where_something_was_that_is_in_a_recycle_bin()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = PathBuf::from(normalize_path(temp.path())?);
        let library = LibraryReference {
            library_type: LibraryType::Series,
            ..test_library(root.clone())
        };
        std::fs::create_dir(root.join("Show B"))?;
        let deleted = [("Show A", "Show A"), ("Show B/Season 1", "Show B")];
        for (folder, show) in deleted {
            let was = root.join(folder);
            let bin = root.join("#recycle").join(folder);
            std::fs::create_dir_all(&bin)?;
            let events = vec![moved(was.clone(), was.clone()), moved(bin, was)];
            let plan =
                plan_watcher_burst(&library, root.clone(), events).await?;
            let show = root.join(show);
            let mut jobs = folder_jobs(&plan).into_iter();
            let looks = jobs
                .any(|job| Path::new(job.context.folder_path_norm()) == show);
            assert!(looks, "{folder}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn watcher_burst_scans_only_destination_of_rename_within_root()
    -> Result<()> {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let old = root.join("Movie Typo");
        let new = root.join("Movie (2001)");
        std::fs::create_dir_all(&new).expect("renamed movie dir");
        let library = test_library(root.clone());

        // inotify reports the rename as From (old path) then Both (new path).
        // The destination's scan moves the stored media; scanning the source
        // as missing would tombstone it first.
        let plan = plan_watcher_burst(
            &library,
            root.clone(),
            vec![moved(old.clone(), old.clone()), moved(new.clone(), old)],
        )
        .await?;

        assert_eq!(plan.planned_jobs(), 1);
        let jobs = folder_jobs(&plan);
        assert_eq!(jobs[0].context.folder_path_norm(), normalize_path(&new)?);

        Ok(())
    }

    #[tokio::test]
    async fn watcher_burst_skips_invalid_target_and_plans_the_rest()
    -> Result<()> {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let season = root.join("Season 1");
        let show = root.join("Show A");
        std::fs::create_dir_all(&show).expect("show dir");
        let library = LibraryReference {
            library_type: LibraryType::Series,
            ..test_library(root.clone())
        };

        let plan = plan_watcher_burst(
            &library,
            root.clone(),
            vec![
                moved(season.clone(), season),
                event(show.clone(), ScanFilesystemEventKind::Created),
            ],
        )
        .await?;

        assert!(plan.has_errors());
        assert_eq!(plan.planned_jobs(), 1);
        let jobs = folder_jobs(&plan);
        assert_eq!(jobs[0].context.folder_path_norm(), normalize_path(&show)?);

        Ok(())
    }
}
