//! One low-priority, cancellable worker. It shares inspection facts and
//! yields to real viewers. Expiring a dormant viewing remains independent of
//! the time a particular decoder or disk needs.
use crate::infra::app_state::AppState;
use ferrex_core::{
    api::types::{
        catalog::{Marker, MarkerKind},
        playback::markers::{
            MarkerFailure, MarkerMap, MarkerStage, MarkerWorker, Segment,
            SegmentKind,
        },
    },
    database::repositories::{
        playback_markers::{
            MarkerJob, MarkerResult, MarkerWork, PlaybackMarkers, source_stamp,
        },
        watch_status::PostgresWatchStatusRepository,
    },
    error::MediaError,
    infra::media::catalog_file,
};
use ferrex_transcode::{
    inspect::{self, Stamp},
    tools::Tools,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    task::JoinHandle,
    time::{self, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

#[cfg(target_os = "linux")]
mod analysis;
mod monitor;
pub(crate) use monitor::Monitor;

/// Small, process-local abuse limit. Its counters have no connection to
/// a particular file or playback and never enter the review data or logs.
#[derive(Default)]
pub(super) struct ReportWindow {
    started: Option<std::time::Instant>,
    counts: std::collections::HashMap<uuid::Uuid, u8>,
}

impl std::fmt::Debug for ReportWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReportWindow").finish_non_exhaustive()
    }
}

impl ReportWindow {
    pub(super) fn allow(
        &mut self,
        account: uuid::Uuid,
        now: std::time::Instant,
    ) -> bool {
        if self.started.is_none_or(|then| {
            now.duration_since(then) >= Duration::from_secs(60)
        }) {
            self.started = Some(now);
            self.counts.clear();
        }
        if self.counts.len() >= 4096 && !self.counts.contains_key(&account) {
            return false;
        }
        let count = self.counts.entry(account).or_default();
        if *count >= 6 {
            return false;
        }
        *count += 1;
        true
    }
}

pub fn spawn(state: AppState, shutdown: CancellationToken) -> JoinHandle<()> {
    let pool = state.postgres().pool().clone();
    let store = PlaybackMarkers::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool);
    tokio::spawn(async move {
        tokio::select! {
            () = maintain(&store, &watch) => {}
            () = run(&state, &store, &shutdown) => {}
        }
    })
}

async fn maintain(
    store: &PlaybackMarkers,
    watch: &PostgresWatchStatusRepository,
) {
    let mut tick = time::interval(Duration::from_secs(60));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        if let Err(error) = watch.expire_ordinary_endings(128).await {
            tracing::warn!(%error, "could not close dormant viewings");
        }
        if let Err(error) = store.discard_old_imports().await {
            tracing::warn!(%error, "could not expire old chapter observations");
        }
    }
}

/// Wait for an idle slot between jobs. Only the idle wait can be cancelled
/// immediately. Once a claim is issued we need its token for clean shutdown.
async fn run(
    state: &AppState,
    store: &PlaybackMarkers,
    shutdown: &CancellationToken,
) {
    let worker = &state.playbacks().marker_worker;
    while !shutdown.is_cancelled() {
        let wait = if let Some(reason) = state.playbacks().marker_block() {
            worker.waiting(reason);
            Duration::from_secs(10)
        } else {
            worker.waiting(MarkerWorker::Ready);
            match store.claim().await {
                Ok(Some(job)) => {
                    worker.start(&job);
                    work_one(state, store, &job, shutdown).await;
                    continue;
                }
                Ok(None) => {}
                Err(error) => {
                    worker.waiting(MarkerWorker::Storage);
                    tracing::warn!(%error, "could not request a playback marker job");
                }
            }
            Duration::from_secs(5)
        };
        tokio::select! {
            () = shutdown.cancelled() => break,
            () = worker.wake.notified() => {},
            () = time::sleep(wait) => {}
        }
    }
    worker.waiting(MarkerWorker::Offline);
}

// Renewal can wait on the job row locked by publication. Keep polling the
// publisher and the two cancellation paths while that SQL request is pending.
// Dropping the losing futures also drops any active decoder before release.
async fn while_leased<T>(
    shutdown: &CancellationToken,
    busy: impl Fn() -> bool,
    renew: impl Future<Output = ()>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let interrupted = async {
        loop {
            time::sleep(Duration::from_secs(2)).await;
            if busy() {
                return;
            }
        }
    };
    tokio::select! {
        biased;
        () = shutdown.cancelled() => None,
        () = interrupted => None,
        result = work => Some(result),
        () = renew => None,
    }
}

async fn work_one(
    state: &AppState,
    store: &PlaybackMarkers,
    job: &MarkerJob,
    shutdown: &CancellationToken,
) {
    let worker = &state.playbacks().marker_worker;
    let renew = async {
        loop {
            time::sleep(Duration::from_secs(10)).await;
            // Leave ample headroom inside the two-minute lease.
            let renewal =
                time::timeout(Duration::from_secs(30), store.keep(job)).await;
            if !matches!(renewal, Ok(Ok(true))) {
                return;
            }
            worker.advance(None);
        }
    };
    let outcome = while_leased(
        shutdown,
        || state.playbacks().marker_block().is_some(),
        renew,
        // All decoder windows plus source checks have their own limits.
        // Keep a final deadline so a stalled dependency cannot renew forever.
        async {
            time::timeout(
                Duration::from_secs(15 * 60),
                process(
                    store,
                    job,
                    state.inspector().marker_tools(),
                    |stage| worker.advance(Some(stage)),
                ),
            )
            .await
            .unwrap_or(Err(MarkerFailure::Timeout))
        },
    )
    .await;
    let failed = match outcome {
        Some(Ok(true)) => return,
        // No paths, local titles, subprocess output or markers in logs.
        Some(Err(reason)) => {
            tracing::debug!(file = %job.file, ?reason, "playback marker job deferred");
            Some(reason)
        }
        // Publication checks the live window once more inside the transaction.
        // A replaced or explicitly cancelled token makes release a no-op.
        Some(Ok(false)) | None => None,
    };
    if let Err(error) = store.release_with(job, failed).await {
        tracing::warn!(%error, "could not release a playback marker job");
    }
}

// Metadata and sidecar reads may block on a disconnected mount outside
// FFmpeg's own deadlines. Do not keep renewing one file for the whole queue.
const FILE_WAIT: Duration = Duration::from_secs(30);

struct Source {
    root: PathBuf,
    relative: PathBuf,
    observation: catalog_file::Observation,
    stamp: String,
    modified_ms: i64,
}

impl Source {
    async fn read(
        path: &Path,
        roots: &[String],
        size: u64,
    ) -> Result<Self, MarkerFailure> {
        for root in roots {
            let Ok(root) = tokio::fs::canonicalize(root).await else {
                continue;
            };
            let Ok(relative) = path.strip_prefix(&root) else {
                continue;
            };
            if !catalog_file::safe_relative(relative) {
                continue;
            }
            let observation = catalog_file::observe(&root, relative)
                .await
                .map_err(|_| MarkerFailure::Source)?;
            let metadata = tokio::fs::metadata(path)
                .await
                .map_err(|_| MarkerFailure::Source)?;
            let fingerprint = Stamp::from_metadata(&metadata)
                .map_err(|_| MarkerFailure::Source)?;
            if fingerprint.size != size
                || observation.byte_len as u64 != fingerprint.size
            {
                return Err(MarkerFailure::Changed);
            }
            return Ok(Self {
                root,
                relative: relative.to_owned(),
                observation,
                stamp: source_stamp(path, &metadata),
                modified_ms: fingerprint.modified_ms,
            });
        }
        Err(MarkerFailure::Source)
    }

    #[cfg(target_os = "linux")]
    async fn open(&self) -> Result<std::fs::File, MarkerFailure> {
        let file = catalog_file::open_checked(
            &self.root,
            &self.relative,
            &self.observation,
        )
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidData => MarkerFailure::Changed,
            _ => MarkerFailure::Source,
        })?;
        Ok(file.into_std().await)
    }

    async fn recheck(&self, path: &Path) -> Result<(), MarkerFailure> {
        let current = catalog_file::observe(&self.root, &self.relative)
            .await
            .map_err(|_| MarkerFailure::Source)?;
        let metadata = tokio::fs::metadata(path)
            .await
            .map_err(|_| MarkerFailure::Source)?;
        if current != self.observation
            || self.stamp != source_stamp(path, &metadata)
        {
            return Err(MarkerFailure::Changed);
        }
        Ok(())
    }

    async fn editorial(
        &self,
        work: MarkerWork,
        chapters: Option<&[inspect::Chapter]>,
    ) -> Result<Option<MarkerMap>, MarkerFailure> {
        let map = time::timeout(FILE_WAIT, sidecar(&self.root, &self.relative))
            .await
            .map_err(|_| MarkerFailure::Timeout)?
            .map_err(|_| MarkerFailure::Sidecar)?;
        // A complete empty table is a useful negative result. An unknown
        // table is not. Local analysis and imports can still publish other
        // evidence, and an explicit sidecar owns the entire cut.
        if work == MarkerWork::Chapters && chapters.is_none() && map.is_none() {
            return Err(MarkerFailure::Header);
        }
        Ok(map)
    }
}

fn unavailable() -> MediaError {
    MediaError::InvalidMedia("marker_source_unavailable".into())
}

#[derive(serde::Deserialize)]
struct Sidecar {
    markers: Option<Vec<Marker>>,
}

fn parse_sidecar(bytes: &[u8]) -> serde_json::Result<Option<MarkerMap>> {
    let sidecar: Sidecar = serde_json::from_slice(bytes)?;
    Ok(sidecar.markers.map(|markers| MarkerMap {
        segments: markers
            .into_iter()
            .map(|m| Segment {
                kind: match m.kind {
                    MarkerKind::Opening => SegmentKind::Opening,
                    MarkerKind::Ending => SegmentKind::Ending,
                    MarkerKind::Recap => SegmentKind::Recap,
                    MarkerKind::Preview => SegmentKind::Preview,
                    MarkerKind::PostCredits => SegmentKind::ExtraScene,
                },
                start_ms: m.start_ms,
                end_ms: m.end_ms,
            })
            .collect(),
        finish_at_ms: None,
    }))
}

async fn sidecar(
    root: &Path,
    relative: &Path,
) -> ferrex_core::error::Result<Option<MarkerMap>> {
    // Filename-qualified metadata always wins, including an explicit
    // omission. Also support the established stem convention when it has
    // a unique owner. Never attach one cut's ranges to a sibling encode.
    let name = relative.file_name().ok_or_else(unavailable)?;
    let mut exact = name.to_os_string();
    exact.push(".ferrex.json");
    let exact = relative.with_file_name(exact);
    if let Some(bytes) =
        catalog_file::read_bounded(root, &exact, 128 * 1024).await?
    {
        return parse_sidecar(&bytes).map_err(Into::into);
    }
    let file = relative.with_extension("ferrex.json");
    let Some(bytes) =
        catalog_file::read_bounded(root, &file, 128 * 1024).await?
    else {
        return Ok(None);
    };
    let Some(map) = parse_sidecar(&bytes)? else {
        return Ok(None);
    };
    if map.segments.is_empty() {
        return Ok(Some(map));
    }
    let stem = relative.file_stem().ok_or_else(unavailable)?;
    let folder = root.join(relative.parent().ok_or_else(unavailable)?);
    let mut siblings = tokio::fs::read_dir(folder).await?;
    // Only a nonempty stem-based override needs a directory lookup.
    // Bound the work even in a flat network folder with many thousands
    // of entries. An explicit filename is unambiguous at any size.
    for _ in 0..8192 {
        let Some(entry) = siblings.next_entry().await? else {
            return Ok(Some(map));
        };
        let sibling = entry.file_name();
        let path = Path::new(&sibling);
        if sibling == name {
            continue;
        }
        // A sibling with this exact name could own the fully qualified
        // sidecar itself. Treat unknown extensions as potential videos.
        if sibling == stem {
            return Ok(None);
        }
        if path.file_stem() != Some(stem) {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if !matches!(
            ext.to_ascii_lowercase().as_str(),
            "nfo"
                | "xml"
                | "jpg"
                | "jpeg"
                | "png"
                | "webp"
                | "srt"
                | "vtt"
                | "ass"
                | "ssa"
                | "sub"
                | "sup"
                | "idx"
                | "json"
                | "txt"
                | "lrc"
        ) {
            return Ok(None);
        }
    }
    Ok(None)
}

#[cfg(target_os = "linux")]
async fn header(
    tools: &Tools,
    file: &std::fs::File,
    mut duration: Option<u64>,
    mut chapters: Option<Vec<inspect::Chapter>>,
) -> (Option<u64>, Option<Vec<inspect::Chapter>>) {
    if chapters.is_none() {
        // A missing or invalid table remains distinct from an empty one.
        // It can still be supplemented by a valid sidecar or local analysis.
        chapters = inspect::chapters_from_handle(tools, file).await.ok();
    }
    // Catalog runtimes can be rounded to seconds. Before discarding a table
    // that appears too long, ask the checked descriptor for its precise clock.
    let last = chapters.as_ref().and_then(|list| list.last());
    if duration.is_none_or(|d| last.is_some_and(|c| c.end_ms > d)) {
        let exact = inspect::from_handle(tools, file)
            .await
            .ok()
            .and_then(|f| inspect::chapter_duration_ms(f.duration, &[]));
        duration = exact.or(duration);
    }
    if last.is_some_and(|c| duration.is_none_or(|d| c.end_ms > d)) {
        chapters = None;
    }
    (duration, chapters)
}

async fn process(
    store: &PlaybackMarkers,
    job: &MarkerJob,
    tools: &Tools,
    stage: impl Fn(MarkerStage),
) -> Result<bool, MarkerFailure> {
    stage(MarkerStage::Reading);
    let source =
        time::timeout(FILE_WAIT, Source::read(&job.path, &job.roots, job.size))
            .await
            .map_err(|_| MarkerFailure::Timeout)??;
    let observation = store
        .observation(job, &source.stamp)
        .await
        .map_err(|_| MarkerFailure::Storage)?;
    let duration = observation
        .as_ref()
        .map(|o| o.duration_ms)
        .or_else(|| {
            job.inspection
                .filter(|i| i.0 == source.modified_ms)
                .map(|i| i.1)
        })
        .or(job.duration_ms);
    let chapters = observation.map(|o| o.chapters);
    #[cfg(target_os = "linux")]
    let (duration, chapters, file) = {
        let probe = duration.is_none()
            || (chapters.is_none() && job.work != MarkerWork::Match);
        if probe || job.work == MarkerWork::Analyze {
            let handle = time::timeout(FILE_WAIT, source.open())
                .await
                .map_err(|_| MarkerFailure::Timeout)??;
            let (duration, chapters) = if probe {
                stage(MarkerStage::Chapters);
                header(tools, &handle, duration, chapters).await
            } else {
                (duration, chapters)
            };
            (duration, chapters, Some(handle))
        } else {
            (duration, chapters, None)
        }
    };

    let mut result = MarkerResult {
        stamp: source.stamp.clone(),
        duration_ms: duration
            .filter(|&ms| (1..=i64::MAX as u64).contains(&ms))
            .ok_or(MarkerFailure::Header)?,
        chapters,
        analysis: None,
        sidecar: None,
    };
    if matches!(job.work, MarkerWork::Analyze | MarkerWork::Match) {
        #[cfg(target_os = "linux")]
        {
            result.analysis = analysis::analyze(
                store,
                job,
                tools,
                file.as_ref(),
                &result,
                &stage,
            )
            .await?;
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = tools;
            return Err(MarkerFailure::Unsupported);
        }
    }
    // Do not expose paths, titles, subprocess output or sidecar contents
    // through a failure. Check editorial changes again after the long read.
    stage(MarkerStage::Saving);
    result.sidecar = source
        .editorial(job.work, result.chapters.as_deref())
        .await?;
    time::timeout(FILE_WAIT, source.recheck(&job.path))
        .await
        .map_err(|_| MarkerFailure::Timeout)??;
    let supplied = result.sidecar.is_some();
    store
        .publish(job, result)
        .await
        .map_err(|error| match error {
            // Publication validates time ranges against the current cut and
            // detects unbound sidecars from a previous version of this file.
            MediaError::InvalidMedia(_) if supplied => MarkerFailure::Sidecar,
            _ => MarkerFailure::Storage,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_missing_source_and_a_replaced_cut_have_distinct_failures() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let roots = [root.to_string_lossy().into_owned()];
        let path = root.join("private.mkv");
        assert!(matches!(
            Source::read(&path, &roots, 4).await,
            Err(MarkerFailure::Source)
        ));
        std::fs::write(&path, b"test").unwrap();
        assert!(matches!(
            Source::read(&path, &roots, 8).await,
            Err(MarkerFailure::Changed)
        ));
        let source = Source::read(&path, &roots, 4).await.unwrap();
        assert_eq!(source.recheck(&path).await, Ok(()));
        std::fs::write(&path, b"longer").unwrap();
        assert_eq!(source.recheck(&path).await, Err(MarkerFailure::Changed));
    }

    #[tokio::test]
    async fn invalid_sidecar_and_unreadable_chapters_are_not_empty_results() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let roots = [root.to_string_lossy().into_owned()];
        let path = root.join("film.mkv");
        std::fs::write(&path, b"film").unwrap();
        let source = Source::read(&path, &roots, 4).await.unwrap();
        let check = MarkerWork::Chapters;
        assert_eq!(source.editorial(check, Some(&[])).await, Ok(None));
        assert_eq!(
            source.editorial(check, None).await,
            Err(MarkerFailure::Header)
        );
        assert_eq!(source.editorial(MarkerWork::Analyze, None).await, Ok(None));
        let exact = root.join("film.mkv.ferrex.json");
        std::fs::write(&exact, b"invalid").unwrap();
        assert_eq!(
            source.editorial(check, Some(&[])).await,
            Err(MarkerFailure::Sidecar)
        );
        std::fs::write(&exact, br#"{"markers":[]}"#).unwrap();
        assert_eq!(
            source.editorial(check, None).await,
            Ok(Some(MarkerMap::default()))
        );
    }

    #[tokio::test]
    async fn a_blocked_renewal_cannot_hold_up_publication_or_shutdown() {
        use std::future::pending;
        let shutdown = CancellationToken::new();
        let (waiting, locked) = tokio::sync::oneshot::channel();
        let renewal = async {
            waiting.send(()).unwrap();
            // The lease query needs the same row as the publisher.
            pending::<()>().await;
        };
        let publish = async {
            locked.await.unwrap();
            "committed"
        };
        let outcome = time::timeout(
            Duration::from_secs(2),
            while_leased(&shutdown, || false, renewal, publish),
        )
        .await
        .unwrap();
        assert_eq!(outcome, Some("committed"));

        let cancel = async {
            shutdown.cancel();
            pending::<()>().await;
        };
        assert_eq!(
            time::timeout(
                Duration::from_secs(2),
                while_leased(&shutdown, || false, cancel, pending::<()>()),
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(
            while_leased(
                &CancellationToken::new(),
                || false,
                async {},
                pending::<()>()
            )
            .await,
            None
        );
    }

    #[tokio::test]
    async fn a_shared_stem_requires_a_filename_qualified_sidecar() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let mkv = Path::new("Special.mkv");
        let mp4 = Path::new("Special.mp4");
        let content = br#"{"markers":[{"kind":"opening","start_ms":1000,"end_ms":51000}]}"#;
        std::fs::write(root.join("Special.ferrex.json"), content).unwrap();
        std::fs::write(root.join("Special.srt"), []).unwrap();
        std::fs::write(root.join(mkv), []).unwrap();
        assert_eq!(
            sidecar(&root, mkv).await.unwrap(),
            parse_sidecar(content).unwrap()
        );
        std::fs::write(root.join(mp4), []).unwrap();
        assert_eq!(sidecar(&root, mp4).await.unwrap(), None);
        assert_eq!(sidecar(&root, mkv).await.unwrap(), None);
        std::fs::write(root.join("Special.mp4.ferrex.json"), content).unwrap();
        assert_eq!(
            sidecar(&root, mp4).await.unwrap(),
            parse_sidecar(content).unwrap()
        );
        assert_eq!(sidecar(&root, mkv).await.unwrap(), None);
    }

    #[test]
    fn only_explicit_timing_reports_share_a_per_account_budget() {
        let mut window = ReportWindow::default();
        let now = std::time::Instant::now();
        let user = uuid::Uuid::new_v4();
        for _ in 0..6 {
            assert!(window.allow(user, now));
        }
        assert!(!window.allow(user, now + Duration::from_secs(59)));
        assert!(
            window.allow(uuid::Uuid::new_v4(), now + Duration::from_secs(59))
        );
        assert!(window.allow(user, now + Duration::from_secs(60)));
        assert!(!format!("{window:?}").contains(&user.to_string()));
    }

    #[test]
    fn sidecar_omission_suppression_and_scene_are_distinct() {
        assert_eq!(parse_sidecar(br#"{"title":"A film"}"#).unwrap(), None);
        assert_eq!(
            parse_sidecar(br#"{"markers":[]}"#).unwrap(),
            Some(MarkerMap::default())
        );
        let json = br#"{"markers":[{"kind":"post_credits","start_ms":5000,"end_ms":6500}]}"#;
        let map = parse_sidecar(json).unwrap().unwrap();
        assert_eq!(map.segments[0].kind, SegmentKind::ExtraScene);
        assert_eq!(map.finish_at_ms, None);
        assert!(parse_sidecar(br#"{"markers":[{"kind":"ending"}]}"#).is_err());
    }
}
