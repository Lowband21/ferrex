//! Optional, file-scoped playback landmarks. The scanner writes an observation
//! from an already open header. An independent queue compiles it into a small
//! answer. Nothing on the playback path launches a probe or reads a sidecar.

mod jobs;
mod reports;
mod resolve;
mod review;
mod status;

pub use jobs::*;
pub use status::MarkerActivity;

use super::watch_status::{OrdinaryEnding, PostgresWatchStatusRepository};
use crate::{
    api::types::playback::markers::{
        MarkerMap, MarkerPolicy, Segment, SegmentKind, Suggestion,
    },
    domain::{content_access::AuthorizedCorpus, watch::WatchResumePolicy},
    error::{MediaError, Result},
};
use ferrex_model::{MediaID, playback::cues::PlaybackCues};
use ferrex_transcode::inspect::Chapter;
use resolve::Projection;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{fs::Metadata, path::Path, time::Duration};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct PlaybackMarkers {
    pool: PgPool,
}

/// Includes filesystem identity and change time. Path and size alone can
/// survive a replacement with a cut that has a very different ending.
pub fn source_stamp(path: &Path, metadata: &Metadata) -> String {
    let mut h = Sha256::new();
    h.update(b"ferrex-marker-source-v1\0");
    h.update(metadata.len().to_be_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        h.update(metadata.dev().to_be_bytes());
        h.update(metadata.ino().to_be_bytes());
        h.update(metadata.mtime().to_be_bytes());
        h.update(metadata.mtime_nsec().to_be_bytes());
        h.update(metadata.ctime().to_be_bytes());
        h.update(metadata.ctime_nsec().to_be_bytes());
    }
    #[cfg(not(unix))]
    if let Some(modified) = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    {
        h.update(modified.as_nanos().to_be_bytes());
    }
    h.update(path.as_os_str().as_encoded_bytes());
    format!("{:x}", h.finalize())
}

fn changed() -> MediaError {
    MediaError::Conflict("playback_markers_changed".into())
}

fn missing() -> MediaError {
    MediaError::NotFound("playback_markers".into())
}

fn invalid() -> MediaError {
    MediaError::InvalidMedia("invalid_playback_markers".into())
}

fn policy(value: Option<Value>) -> serde_json::Result<MarkerPolicy> {
    Ok(value
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default())
}

fn threshold() -> f32 {
    WatchResumePolicy::from_env().completion_threshold
}

async fn current(path: &str, stamp: &str) -> bool {
    let path = Path::new(path);
    matches!(tokio::time::timeout(Duration::from_millis(300), tokio::fs::metadata(path)).await,
        Ok(Ok(m)) if m.is_file() && source_stamp(path, &m) == stamp)
}

struct Resolved {
    media: MediaID,
    source_revision: Uuid,
    completion: bool,
    prior_clock: bool,
    visible: bool,
    cues: PlaybackCues,
}

impl PlaybackMarkers {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Some([]) is valuable evidence too. It avoids an unnecessary second
    /// header probe on most libraries.
    pub async fn stage(
        &self,
        library: Uuid,
        stamp: &str,
        duration_ms: u64,
        chapters: &[Chapter],
    ) -> Result<()> {
        self.observe(library, None, stamp, duration_ms, chapters)
            .await
    }

    pub async fn stage_for_file(
        &self,
        library: Uuid,
        file: Uuid,
        stamp: &str,
        duration_ms: u64,
        chapters: &[Chapter],
    ) -> Result<()> {
        self.observe(library, Some(file), stamp, duration_ms, chapters)
            .await
    }

    async fn observe(
        &self,
        library: Uuid,
        file: Option<Uuid>,
        stamp: &str,
        duration_ms: u64,
        chapters: &[Chapter],
    ) -> Result<()> {
        let Some(labels) = resolve::normalize(chapters, duration_ms) else {
            return Ok(());
        };
        let payload = serde_json::to_value(labels)?;
        let duration = i64::try_from(duration_ms).map_err(|_| invalid())?;
        sqlx::query!(
            "WITH staged AS (
             INSERT INTO playback_marker_imports (library_id,stamp,duration_ms,chapters)
             VALUES ($1,$2,$3,$4)
             ON CONFLICT (library_id,stamp) DO UPDATE SET observed_at=now(),
                 duration_ms=excluded.duration_ms,chapters=excluded.chapters
             RETURNING library_id)
             INSERT INTO playback_marker_jobs (file_id,library_id)
             SELECT f.id,f.library_id FROM media_files f JOIN staged s USING(library_id)
             WHERE f.id=$5 AND f.is_available AND f.tombstoned_at IS NULL
             ON CONFLICT (file_id) DO UPDATE
                 SET available_at=now(),failure=NULL
                 WHERE playback_marker_jobs.failure='indexing'
                   AND playback_marker_jobs.library_id=excluded.library_id",
            library, stamp, duration, payload, file
        ).execute(&self.pool).await?;
        Ok(())
    }

    /// Recheck the viewer's live corpus, selected file, optional delivery
    /// session and physical file stamp before exposing *anything* about it.
    async fn resolve(
        &self,
        corpus: &AuthorizedCorpus,
        file: Uuid,
        session: Option<Uuid>,
        device: Option<Uuid>,
    ) -> Result<Option<Resolved>> {
        let libraries = corpus
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let Some(row) = sqlx::query_file!(
            "src/database/repositories/playback_markers/resolve.sql",
            corpus.account_id(),
            corpus.policy_revision(),
            corpus.server_id(),
            corpus.corpus_revision(),
            file,
            &libraries,
            session,
            device
        )
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };
        let policy = policy(row.policy)?;
        if !policy.offers && !policy.completion && !row.prior_clock {
            return Ok(None);
        }
        let projection: Projection = serde_json::from_value(row.published)?;
        let mut cues = projection.bind(
            file,
            row.revision,
            row.duration_ms as u64,
            &policy,
            threshold(),
            row.warning,
            row.approved,
        );
        // The original example can teach Watch once. It is still a manual
        // opening here. Only verified placements can count down elsewhere.
        if policy.use_templates
            && let (Some(id), Some(start), Some(end)) =
                (row.example, row.example_start, row.example_end)
            && let Some(offer) = cues.offers.iter_mut().find(|o| {
                use ferrex_model::playback::cues::{CUE_GUARD_MS, CueKind};
                o.kind == CueKind::Opening
                    && !o.automatic
                    && o.from_ms == (start as u64).saturating_add(CUE_GUARD_MS)
                    && o.to_ms == (end as u64).saturating_sub(CUE_GUARD_MS)
            })
        {
            offer.theme_id = Some(id);
        }
        cues.session = session;
        let visible = (policy.offers || policy.completion)
            && (!cues.offers.is_empty()
                || !cues.scenes.is_empty()
                || cues.finish_at_ms.is_some()
                || cues.first_credits_ms.is_some()
                || cues.scene_hint);
        if (!visible && !row.prior_clock)
            || !cues.valid_for(file, session)
            || !current(&row.file_path, &row.source_stamp).await
        {
            return Ok(None);
        }
        let media = if row.is_movie {
            MediaID::Movie(row.media_id.into())
        } else {
            MediaID::Episode(row.media_id.into())
        };
        Ok(Some(Resolved {
            media,
            source_revision: row.source_revision,
            completion: policy.completion,
            prior_clock: row.prior_clock,
            visible,
            cues,
        }))
    }

    pub async fn cues(
        &self,
        corpus: &AuthorizedCorpus,
        file: Uuid,
        session: Option<Uuid>,
        device: Option<Uuid>,
        scenes: bool,
    ) -> Result<Option<PlaybackCues>> {
        let Some(mut resolved) =
            self.resolve(corpus, file, session, device).await?
        else {
            return Ok(None);
        };
        if !scenes {
            resolved.cues.scenes.clear();
        }
        if session.is_none() && resolved.completion && resolved.prior_clock {
            resolved.cues.last_position_ms =
                PostgresWatchStatusRepository::new(self.pool.clone())
                    .last_ordinary_position(
                        corpus,
                        resolved.media,
                        file,
                        resolved.source_revision,
                    )
                    .await?
                    .filter(|t| *t < resolved.cues.duration_ms);
        }
        Ok(
            (resolved.visible || resolved.cues.last_position_ms.is_some())
                .then_some(resolved.cues),
        )
    }

    /// Only the server selects the decision used for ordinary progress. It
    /// stays pinned for that delivery even while the library is being edited.
    pub async fn ending(
        &self,
        corpus: &AuthorizedCorpus,
        media: MediaID,
        file: Uuid,
    ) -> Result<Option<OrdinaryEnding>> {
        let Some(Resolved {
            media: selected,
            source_revision,
            completion,
            prior_clock,
            cues,
            ..
        }) = self.resolve(corpus, file, None, None).await?
        else {
            return Ok(None);
        };
        // An edit can withdraw every cue while a viewer is stopped in
        // the last minute. Keep validating that cut for Resume, even when
        // a fresh viewing now falls back to the configured percentage.
        // Recovery of a live viewing still uses its pinned decision.
        let mapped = completion
            && (cues.finish_at_ms.is_some()
                || cues.first_credits_ms.is_some()
                || cues.scene_hint);
        if selected != media || !(mapped || prior_clock) {
            return Ok(None);
        }
        Ok(Some(OrdinaryEnding {
            file_id: file,
            revision: source_revision,
            duration_ms: cues.duration_ms,
            first_roll_ms: if completion {
                cues.first_credits_ms
            } else {
                None
            },
            finish_at_ms: cues.finish_at_ms.unwrap_or_else(|| {
                (cues.duration_ms as f64 * f64::from(threshold())).round()
                    as u64
            }),
        }))
    }
}

/// Private, short-lived input to a review audition. The caller also checks
/// stream permission before opening it and once more before delivery.
pub struct ReviewSource {
    pub duration_ms: u64,
    pub path: std::path::PathBuf,
    pub roots: Vec<String>,
    pub stamp: String,
}

impl std::fmt::Debug for ReviewSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewSource")
            .field("duration_ms", &self.duration_ms)
            .finish_non_exhaustive()
    }
}

impl PlaybackMarkers {
    pub async fn review_source(
        &self,
        account: Uuid,
        file: Uuid,
        revision: Uuid,
    ) -> Result<ReviewSource> {
        let row = sqlx::query!(
            r#"SELECT a.file_path AS "path!", a.paths AS "roots!",
                      a.duration_ms AS "duration!", a.source_stamp AS "stamp!"
               FROM playback_marker_active a
               JOIN users u ON u.id=$1 AND u.is_active
               WHERE a.file_id=$2 AND a.revision=$3
                 AND ferrex.content_account_can_read_library(u.id,a.library_id)"#,
            account, file, revision
        ).fetch_optional(&self.pool).await?.ok_or_else(missing)?;
        if !current(&row.path, &row.stamp).await {
            return Err(changed());
        }
        Ok(ReviewSource {
            duration_ms: row.duration as u64,
            path: row.path.into(),
            roots: row.roots,
            stamp: row.stamp,
        })
    }
}
