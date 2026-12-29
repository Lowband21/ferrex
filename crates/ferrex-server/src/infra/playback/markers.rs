//! One low-priority, cancellable worker. It shares inspection facts and
//! yields to real viewers. Expiring a dormant viewing remains independent of
//! the time a particular decoder or disk needs.
use crate::infra::app_state::AppState;
use ferrex_core::{
    api::types::{
        catalog::{Marker, MarkerKind},
        playback::markers::{MarkerMap, Segment, SegmentKind},
    },
    database::repositories::{
        playback_markers::{
            MarkerJob, MarkerResult, MarkerWork, PlaybackMarkers, source_stamp,
        },
        watch_status::PostgresWatchStatusRepository,
    },
    error::{MediaError, Result},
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
    let busy = || state.playbacks().busy_for_markers();
    while !shutdown.is_cancelled() {
        let wait = if busy() {
            Duration::from_secs(10)
        } else {
            match store.claim().await {
                Ok(Some(job)) => {
                    work_one(state, store, &job, shutdown).await;
                    continue;
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%error, "could not request a playback marker job");
                }
            }
            Duration::from_secs(5)
        };
        tokio::select! {
            () = shutdown.cancelled() => return,
            () = time::sleep(wait) => {}
        }
    }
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
    let renew = async {
        loop {
            time::sleep(Duration::from_secs(10)).await;
            // Leave ample headroom inside the two-minute lease.
            let renewal =
                time::timeout(Duration::from_secs(30), store.keep(job)).await;
            if !matches!(renewal, Ok(Ok(true))) {
                return;
            }
        }
    };
    let outcome = while_leased(
        shutdown,
        || state.playbacks().busy_for_markers(),
        renew,
        process(store, job, state.inspector().marker_tools()),
    )
    .await;
    let failed = match outcome {
        Some(Ok(true)) => return,
        // No paths, local titles, subprocess output or markers in logs.
        Some(Err(_)) => {
            tracing::debug!(file = %job.file, "playback marker job deferred");
            true
        }
        // Publication checks the live window once more inside the transaction.
        // A replaced or explicitly cancelled token makes release a no-op.
        Some(Ok(false)) | None => false,
    };
    if let Err(error) = store.release(job, failed).await {
        tracing::warn!(%error, "could not release a playback marker job");
    }
}

fn unavailable() -> MediaError {
    MediaError::InvalidMedia("marker_source_unavailable".into())
}

async fn address(job: &MarkerJob) -> Result<(PathBuf, PathBuf)> {
    for root in &job.roots {
        let Ok(root) = tokio::fs::canonicalize(root).await else {
            continue;
        };
        if let Ok(relative) = job.path.strip_prefix(&root)
            && catalog_file::safe_relative(relative)
        {
            return Ok((root, relative.to_owned()));
        }
    }
    Err(unavailable())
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

async fn sidecar(root: &Path, relative: &Path) -> Result<Option<MarkerMap>> {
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

async fn process(
    store: &PlaybackMarkers,
    job: &MarkerJob,
    tools: &Tools,
) -> Result<bool> {
    let (root, relative) = address(job).await?;
    let observed = catalog_file::observe(&root, &relative).await?;
    let metadata = tokio::fs::metadata(&job.path).await?;
    let fingerprint =
        Stamp::from_metadata(&metadata).map_err(|_| unavailable())?;
    if fingerprint.size != job.size
        || observed.byte_len as u64 != fingerprint.size
    {
        return Err(unavailable());
    }
    let stamp = source_stamp(&job.path, &metadata);
    let observation = store.observation(job, &stamp).await?;
    let mut duration = observation
        .as_ref()
        .map(|o| o.duration_ms)
        .or_else(|| {
            job.inspection
                .filter(|i| i.0 == fingerprint.modified_ms)
                .map(|i| i.1)
        })
        .or(job.duration_ms);
    let mut chapters = observation.map(|o| o.chapters);
    let mut analysis = None;
    #[cfg(target_os = "linux")]
    {
        let needs_header = chapters.is_none() || duration.is_none();
        let file = if needs_header || job.work == MarkerWork::Analyze {
            Some(
                catalog_file::open_checked(&root, &relative, &observed)
                    .await?
                    .into_std()
                    .await,
            )
        } else {
            None
        };
        if let Some(handle) = &file {
            if duration.is_none() {
                duration = inspect::from_handle(tools, handle)
                    .await
                    .ok()
                    .and_then(|f| f.duration)
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .map(|s| (s * 1000.0).round() as u64);
            }
            if chapters.is_none() {
                chapters =
                    inspect::chapters_from_handle(tools, handle).await.ok();
            }
        }
        if matches!(job.work, MarkerWork::Analyze | MarkerWork::Match) {
            analysis = analysis::analyze(
                store,
                job,
                tools,
                file.as_ref(),
                duration.ok_or_else(unavailable)?,
                &stamp,
                chapters.as_deref().unwrap_or_default(),
            )
            .await?;
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = tools;
        if matches!(job.work, MarkerWork::Analyze | MarkerWork::Match) {
            return Err(unavailable());
        }
    }
    // Read the latest editorial changes after the potentially long analysis.
    let sidecar = sidecar(&root, &relative).await?;
    if observed != catalog_file::observe(&root, &relative).await?
        || stamp
            != source_stamp(&job.path, &tokio::fs::metadata(&job.path).await?)
    {
        return Err(unavailable());
    }
    store
        .publish(
            job,
            MarkerResult {
                stamp,
                duration_ms: duration.ok_or_else(unavailable)?,
                chapters,
                sidecar,
                analysis,
            },
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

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
