//! Knows what is in every video file, from the stored inspection when the
//! file has not changed since, otherwise by looking.

use chrono::{Duration as Interval, Utc};
use ferrex_core::{
    database::repositories::{
        media_inspections::{
            Facts, InspectionProgress, MediaInspections, Waiting,
        },
        playback_markers::{PlaybackMarkers, source_stamp},
    },
    error::MediaError,
};
use ferrex_model::playback::facts::MediaFacts;
use ferrex_transcode::{
    input::Input,
    inspect::{
        Effort, InspectError, Inspection, Stamp, chapter_duration_ms, inspect,
        inspect_input, inspect_with_chapters,
    },
    tools::{ToolError, Tools},
};
use sqlx::PgPool;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::Semaphore, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug)]
pub struct Inspector {
    tools: Tools,
    store: MediaInspections,
    markers: PlaybackMarkers,
    /// A burst of requests must not start dozens of programs at once.
    slots: Semaphore,
    /// The same for films that are elsewhere. None of ours waits for them.
    elsewhere: Semaphore,
}

#[derive(Debug, thiserror::Error)]
pub enum InspectorError {
    #[error(transparent)]
    Inspect(#[from] InspectError),
    /// Looked at before, and nothing changed since.
    #[error("the file could not be understood: {0}")]
    KnownFailure(String),
    #[error("too many files are being inspected")]
    Busy,
    #[error(transparent)]
    Store(#[from] MediaError),
}

/// How many files to look up at a time.
const BATCH: i64 = 32;
/// Longest a viewer waits behind other inspections.
const QUEUE_TIME: Duration = Duration::from_secs(10);
/// Longest look into a film that somebody else has. Others wait for a place.
const ELSEWHERE_TIME: Duration = Duration::from_secs(120);

impl Inspector {
    pub(crate) fn marker_tools(&self) -> &Tools {
        &self.tools
    }

    pub fn new(tools: Tools, pool: PgPool) -> Self {
        Self {
            tools,
            markers: PlaybackMarkers::new(pool.clone()),
            store: MediaInspections::new(pool),
            slots: Semaphore::new(4),
            elsewhere: Semaphore::new(4),
        }
    }

    pub(super) fn store(&self) -> &MediaInspections {
        &self.store
    }

    pub async fn progress(&self) -> Result<InspectionProgress, MediaError> {
        self.store.progress().await
    }

    /// Read only a matching cached duration. A hint about earlier episodes
    /// must not start a probe or read the contents of an unconfirmed file.
    pub(crate) async fn cached_duration(
        &self,
        id: Uuid,
        stamp: Stamp,
    ) -> Option<f64> {
        let stored = self.store.get(id).await.ok()??;
        if stored.stamp != stamp {
            return None;
        }
        stored.outcome.ok()?.facts.duration
    }

    /// What is in a file someone wants to watch now.
    pub async fn facts(
        &self,
        media_file_id: Uuid,
        film: impl Into<Input>,
    ) -> Result<Facts, InspectorError> {
        let film = &film.into();
        let stamp = film.stamp().await?;
        if let Some(stored) = self.store.get(media_file_id).await?
            && stored.stamp == stamp
        {
            match stored.outcome {
                Ok(facts) => return Ok(facts),
                Err(failure) if !failure.temporary => {
                    return Err(InspectorError::KnownFailure(failure.reason));
                }
                Err(_) => {}
            }
        }
        let slots = match film.is_remote() {
            true => &self.elsewhere,
            false => &self.slots,
        };
        let _slot = tokio::time::timeout(QUEUE_TIME, slots.acquire())
            .await
            .map_err(|_| InspectorError::Busy)?
            .map_err(|_| InspectorError::Busy)?;
        let look = inspect_input(&self.tools, film);
        let inspection = match film.is_remote() {
            true => {
                let look = tokio::time::timeout(ELSEWHERE_TIME, look).await;
                look.map_err(|_| {
                    let late = std::io::ErrorKind::TimedOut;
                    InspectError::Unavailable(late.into())
                })??
            }
            false => look.await?,
        };
        let complete = inspection.complete_after_quick();
        if let Err(error) =
            self.store.store(media_file_id, &inspection, complete).await
        {
            tracing::warn!(%media_file_id, %error, "inspection was not stored");
        }
        let Inspection {
            facts, keyframes, ..
        } = inspection;
        Ok(Facts { facts, keyframes })
    }

    /// What is in a file that the library does not have, for the background.
    pub async fn look(&self, path: &Path) -> Result<MediaFacts, InspectError> {
        let inspection = inspect(&self.tools, path, Effort::Quick).await?;
        Ok(inspection.facts)
    }

    /// Inspects a waiting file and stores what came of it. False when the file
    /// could not be reached.
    async fn refresh(&self, file: &Waiting) -> Result<bool, MediaError> {
        let id = file.media_file_id;
        // Taken first: a file still being written then counts as changed.
        let before = tokio::fs::metadata(&file.path).await.ok();
        let stamp = before
            .as_ref()
            .and_then(|meta| Stamp::from_metadata(meta).ok())
            .unwrap_or_default();
        let error = match inspect_with_chapters(&self.tools, &file.path).await {
            Ok((inspection, chapters)) => {
                self.store.store(id, &inspection, true).await?;
                // This was already a scheduled background inspection. An
                // unknown chapter table is never grounds to run it again.
                if let Some(rows) = chapters
                    && let Some(duration) =
                        chapter_duration_ms(inspection.facts.duration, &rows)
                    && let Some(before) = before
                    && let Ok(after) = tokio::fs::metadata(&file.path).await
                {
                    let observed = source_stamp(&file.path, &before);
                    if observed == source_stamp(&file.path, &after)
                        && self
                            .markers
                            .stage_for_file(
                                file.library_id.0,
                                id,
                                &observed,
                                duration,
                                &rows,
                            )
                            .await
                            .is_err()
                    {
                        tracing::warn!(%id, "Could not store the chapter table");
                    }
                }
                return Ok(true);
            }
            Err(error) => error,
        };
        tracing::debug!(%id, %error, "video file could not be inspected");
        let retry = match &error {
            InspectError::NotVideo
            | InspectError::Tool(ToolError::Failed(_)) => None,
            InspectError::Changed => Some(Interval::minutes(10)),
            InspectError::Unavailable(_) => Some(Interval::hours(1)),
            InspectError::Tool(_) => Some(Interval::days(1)),
        };
        self.store
            .store_failure(
                id,
                stamp,
                reason(&error),
                retry.map(|after| Utc::now() + after),
            )
            .await?;
        Ok(!matches!(error, InspectError::Unavailable(_)))
    }
}

/// Kept in the database and shown to administrators, so without file names.
fn reason(error: &InspectError) -> &'static str {
    match error {
        InspectError::Unavailable(_) => "The file could not be opened",
        InspectError::NotVideo => "The file has no moving picture",
        InspectError::Changed => "The file was being written",
        InspectError::Tool(ToolError::Start(_)) => "FFprobe could not run",
        InspectError::Tool(ToolError::TimedOut) => {
            "Reading the file took too long"
        }
        InspectError::Tool(_) => "The file is damaged or not a video",
    }
}

/// Works through every file nobody has looked at, one at a time and at the
/// lowest priority, and then keeps up with the scanner.
pub fn spawn(
    inspector: Arc<Inspector>,
    shutdown: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        tokio::select! {
            () = shutdown.cancelled() => {}
            () = run(&inspector) => {}
        }
    })
}

async fn run(inspector: &Inspector) {
    /// The disk is probably gone; asking about every file will not help.
    const UNREACHABLE: u32 = 8;
    let mut working = false;
    let mut unreachable = 0;
    loop {
        let files = match inspector.store.waiting(BATCH).await {
            Ok(files) => files,
            Err(error) => {
                tracing::warn!(%error, "could not look for new video files");
                tokio::time::sleep(Duration::from_secs(60)).await;
                continue;
            }
        };
        if working == files.is_empty() {
            working = !working;
            let progress = inspector.progress().await.unwrap_or_default();
            tracing::info!(
                files = progress.files,
                inspected = progress.inspected,
                failed = progress.failed,
                working,
                "video file inspection"
            );
        }
        if files.is_empty() {
            tokio::time::sleep(Duration::from_secs(30)).await;
            continue;
        }
        for file in &files {
            let started = Instant::now();
            match inspector.refresh(file).await {
                Ok(true) => unreachable = 0,
                Ok(false) => unreachable += 1,
                Err(error) => {
                    tracing::warn!(%error, "inspection was not stored");
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    break;
                }
            }
            if unreachable >= UNREACHABLE {
                unreachable = 0;
                tokio::time::sleep(Duration::from_secs(300)).await;
                break;
            }
            // Leaves the disk idle for a third of the time.
            let pause = (started.elapsed() / 2)
                .clamp(Duration::from_millis(20), Duration::from_secs(2));
            tokio::time::sleep(pause).await;
        }
    }
}
