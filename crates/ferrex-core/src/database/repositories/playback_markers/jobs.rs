//! The lease is separate from the result. A cancelled scan, changed file
//! or expired lease cannot overwrite an editor's corrections.

use super::*;
use crate::api::types::playback::markers::{Evidence, MarkerFailure};
use sqlx::{Postgres, Transaction};
use std::path::PathBuf;

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum MarkerWork {
    Import,
    Chapters,
    Analyze,
    Match,
}

pub struct MarkerJob {
    token: Uuid,
    opening_retry_stamp: Option<String>,
    pub file: Uuid,
    pub library: Uuid,
    media: Uuid,
    series: Option<Uuid>,
    season: Option<i16>,
    episode: Option<i16>,
    pub roots: Vec<String>,
    pub path: PathBuf,
    pub size: u64,
    pub duration_ms: Option<u64>,
    pub inspection: Option<(i64, u64)>,
    pub work: MarkerWork,
    pub policy: MarkerPolicy,
}

impl std::fmt::Debug for MarkerJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarkerJob")
            .field("file", &self.file)
            .field("work", &self.work)
            .finish_non_exhaustive()
    }
}

impl MarkerJob {
    /// Correlate local stage observations with a live claim. This changes
    /// whenever a job is cancelled, re-enqueued or taken by another worker.
    pub fn token(&self) -> Uuid {
        self.token
    }

    pub fn opening_only(&self, stamp: &str) -> bool {
        self.work == MarkerWork::Analyze
            && self.opening_retry_stamp.as_deref() == Some(stamp)
    }

    pub fn episodic(&self) -> bool {
        self.series.is_some()
    }

    /// Use the same bounded vocabulary and clock checks as publication.
    /// Only named credits can extend interruption checks before lettering.
    pub fn credit_windows(
        &self,
        chapters: &[Chapter],
        duration_ms: u64,
    ) -> Vec<std::ops::Range<u64>> {
        let Some(labels) = resolve::normalize(chapters, duration_ms) else {
            return Vec::new();
        };
        resolve::recognize(&labels, self.episodic(), duration_ms)
            .into_iter()
            .filter(|s| s.kind == SegmentKind::Credits)
            .map(|s| s.start_ms..s.end_ms)
            .collect()
    }

    /// Specials lack a stable cohort. Their unique tail can still be analyzed.
    pub fn recurring(&self) -> bool {
        self.episode_key().is_some()
    }

    fn episode_key(&self) -> Option<(Uuid, i16, i16)> {
        let n = (self.series?, self.season?, self.episode?);
        (n.1 > 0 && n.2 > 0).then_some(n)
    }
}

#[derive(Debug)]
pub struct Observation {
    pub duration_ms: u64,
    pub chapters: Vec<Chapter>,
}

#[derive(Default)]
pub struct MarkerFeatures {
    pub opening: Option<Vec<u8>>,
    pub ending: Option<Vec<u8>>,
}

impl std::fmt::Debug for MarkerFeatures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarkerFeatures")
            .field("opening_bytes", &self.opening.as_ref().map(Vec::len))
            .field("ending_bytes", &self.ending.as_ref().map(Vec::len))
            .finish()
    }
}

#[derive(Debug, Default)]
pub struct MarkerAnalysis {
    /// This attempt did not assess the tail. Keep prior evidence on this clock.
    pub preserve_tail: bool,
    /// The opening read failed transiently. Keep its previous evidence
    /// only on this source, and queue a retry of that read.
    pub preserve_opening: bool,
    pub suggestions: Vec<Suggestion>,
    pub features: MarkerFeatures,
}

#[derive(Debug)]
pub struct MarkerResult {
    pub stamp: String,
    pub duration_ms: u64,
    pub chapters: Option<Vec<Chapter>>,
    pub sidecar: Option<MarkerMap>,
    pub analysis: Option<MarkerAnalysis>,
}

pub struct Example {
    pub id: Uuid,
    pub range: std::ops::Range<u64>,
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for Example {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Example")
            .field("id", &self.id)
            .field("size", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
pub struct Comparison {
    pub peers: Vec<MarkerFeatures>,
    pub examples: Vec<Example>,
}

fn millis(seconds: f64) -> Option<u64> {
    let ms = (seconds * 1000.0).round();
    (ms.is_finite() && ms >= 1.0 && ms < i64::MAX as f64).then_some(ms as u64)
}

pub(super) async fn trim(
    tx: &mut Transaction<'_, Postgres>,
    library: Uuid,
    mib: u32,
) -> Result<()> {
    sqlx::query!(
        "SELECT ferrex.trim_marker_cache($1,$2) AS trimmed",
        library,
        i64::from(mib) * 1_048_576
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

impl PlaybackMarkers {
    pub async fn claim(&self) -> Result<Option<MarkerJob>> {
        let Some(row) = sqlx::query_file!(
            "src/database/repositories/playback_markers/claim.sql"
        )
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };
        Ok(Some(MarkerJob {
            file: row.file,
            library: row.library,
            media: row.media,
            token: row.token,
            opening_retry_stamp: row.opening_retry_stamp,
            series: row.series,
            season: row.season,
            episode: row.episode,
            path: row.path.into(),
            roots: row.roots,
            size: row.size.max(0) as u64,
            duration_ms: row.duration.and_then(millis),
            inspection: row
                .inspected_at
                .zip(row.inspected_duration.and_then(millis)),
            policy: policy(row.policy)?,
            work: match row.kind.as_str() {
                "import" => MarkerWork::Import,
                "chapters" => MarkerWork::Chapters,
                "analyze" => MarkerWork::Analyze,
                "match" => MarkerWork::Match,
                _ => return Err(invalid()),
            },
        }))
    }

    /// Check the token and maintenance window while doing expensive work.
    pub async fn keep(&self, job: &MarkerJob) -> Result<bool> {
        let count = sqlx::query!(
            "UPDATE playback_marker_jobs j SET available_at=now()+interval '2 minutes'
              FROM playback_marker_sources s
              LEFT JOIN playback_marker_settings p ON p.library_id=s.library_id
             WHERE j.file_id=$1 AND j.token=$2 AND s.file_id=j.file_id
               AND j.available_at>now() AND ferrex.marker_work_allowed(p.policy)",
            job.file, job.token
        ).execute(&self.pool).await?.rows_affected();
        Ok(count == 1)
    }

    /// Contention and shutdown do not count against a file's retry budget.
    pub async fn release(&self, job: &MarkerJob, failed: bool) -> Result<()> {
        self.release_with(job, failed.then_some(MarkerFailure::Unavailable))
            .await
    }

    pub async fn release_with(
        &self,
        job: &MarkerJob,
        failed: Option<MarkerFailure>,
    ) -> Result<()> {
        Self::release_on(&self.pool, job, failed).await
    }

    async fn release_on<'c>(
        handle: impl sqlx::Executor<'c, Database = Postgres>,
        job: &MarkerJob,
        failed: Option<MarkerFailure>,
    ) -> Result<()> {
        let issue = failed.map(serde_json::to_value).transpose()?;
        let reason = issue.as_ref().and_then(|v| v.as_str());
        sqlx::query!(
            "UPDATE playback_marker_jobs
                SET token=gen_random_uuid(),
                    attempts=CASE WHEN $3::text IS NOT NULL THEN attempts ELSE greatest(attempts-1,0) END,
                    available_at=now()+CASE WHEN $3 IS NOT NULL THEN interval '1 minute' * attempts * attempts
                                            ELSE interval '15 seconds' END,
                    failure=coalesce($3,'yielded')
              WHERE file_id=$1 AND token=$2",
            job.file, job.token, reason
        ).execute(handle).await?;
        Ok(())
    }

    pub async fn discard_old_imports(&self) -> Result<()> {
        sqlx::query!("DELETE FROM playback_marker_imports WHERE (library_id,stamp) IN
            (SELECT library_id,stamp FROM playback_marker_imports
             WHERE observed_at<now()-interval '48 hours' ORDER BY observed_at LIMIT 1000)")
            .execute(&self.pool).await?;
        Ok(())
    }

    pub async fn observation(
        &self,
        job: &MarkerJob,
        stamp: &str,
    ) -> Result<Option<Observation>> {
        let row = sqlx::query!(
            r#"SELECT duration_ms AS "duration!", chapters AS "labels!" FROM (
                  SELECT duration_ms,chapters,0 AS priority FROM playback_marker_imports
                   WHERE library_id=$1 AND stamp=$2
                  UNION ALL
                  SELECT duration_ms,chapters,1 FROM playback_markers
                   WHERE file_id=$3 AND source_stamp=$2 AND chapters IS NOT NULL
                ) src ORDER BY priority LIMIT 1"#,
            job.library, stamp, job.file
        ).fetch_optional(&self.pool).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let labels: Vec<resolve::Label> = serde_json::from_value(row.labels)?;
        let chapters = labels
            .into_iter()
            .map(|l| Chapter {
                start_ms: l.start,
                end_ms: l.end,
                title: l.name,
            })
            .collect();
        Ok(Some(Observation {
            duration_ms: row.duration as u64,
            chapters,
        }))
    }

    pub async fn cached(
        &self,
        job: &MarkerJob,
        stamp: &str,
    ) -> Result<Option<MarkerFeatures>> {
        let row = sqlx::query!(
            "SELECT opening,ending FROM playback_marker_features
             WHERE file_id=$1 AND source_stamp=$2 AND library_id=$3
               AND (series_id,season,episode)=($4,$5,$6)",
            job.file,
            stamp,
            job.library,
            job.series,
            job.season,
            job.episode
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| MarkerFeatures {
            opening: r.opening,
            ending: r.ending,
        }))
    }

    pub async fn comparison(&self, job: &MarkerJob) -> Result<Comparison> {
        let Some((series, season, episode)) = job.episode_key() else {
            return Ok(Comparison::default());
        };
        let peers = sqlx::query_file!(
            "src/database/repositories/playback_markers/peers.sql",
            job.file,
            job.library,
            series,
            season,
            episode
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|r| MarkerFeatures {
            opening: r.opening,
            ending: r.ending,
        })
        .collect();
        let examples = sqlx::query!(
            r#"SELECT id AS "id!", start_ms AS "start_ms!", end_ms AS "end_ms!",
                      signature AS "signature!" FROM playback_marker_live_themes
              WHERE library_id=$1 AND series_id=$2 AND season=$3
                AND original IS DISTINCT FROM $4
              ORDER BY id LIMIT 2"#,
            job.library,
            series,
            season,
            job.file
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|r| Example {
            id: r.id,
            range: r.start_ms as u64..r.end_ms as u64,
            bytes: r.signature,
        })
        .collect();
        Ok(Comparison { peers, examples })
    }

    /// Idempotent publication and budget enforcement in one short transaction.
    /// Reading raw media and matching have already finished here.
    pub async fn publish(
        &self,
        job: &MarkerJob,
        result: MarkerResult,
    ) -> Result<bool> {
        let MarkerResult {
            stamp,
            duration_ms,
            chapters,
            sidecar,
            analysis,
        } = result;
        if duration_ms == 0 || duration_ms > i64::MAX as u64 {
            return Err(invalid());
        }
        let labels = chapters
            .as_deref()
            .and_then(|c| resolve::normalize(c, duration_ms));
        let recognized = resolve::recognize(
            labels.as_deref().unwrap_or_default(),
            job.episodic(),
            duration_ms,
        );
        let mut tx = self.pool.begin().await?;
        let live = sqlx::query!(
            "SELECT p.policy AS \"policy?\" FROM playback_marker_jobs j
             JOIN playback_marker_sources s ON s.file_id=j.file_id
             LEFT JOIN playback_marker_settings p ON p.library_id=s.library_id
             WHERE j.file_id=$1 AND j.token=$2 AND j.available_at>now()
               AND s.library_id=$3 AND s.media_id=$4
               AND (s.series_id,s.season,s.episode) IS NOT DISTINCT FROM ($5::uuid,$6::smallint,$7::smallint)
               AND ferrex.marker_work_allowed(p.policy) FOR UPDATE OF j",
            job.file, job.token, job.library, job.media, job.series, job.season, job.episode
        ).fetch_optional(&mut *tx).await?;
        let Some(live) = live else {
            return Ok(false);
        };
        let settings = policy(live.policy)?;
        let prior = sqlx::query!(
            "SELECT media_id,source_stamp,duration_ms,edited,edit_stamp,suggestions,analyzed,
                    sidecar,sidecar_pending
             FROM playback_markers WHERE file_id=$1 FOR UPDATE", job.file
        ).fetch_optional(&mut *tx).await?;
        let same = prior.as_ref().filter(|row| {
            row.media_id == job.media
                && row.source_stamp == stamp
                && row.duration_ms == duration_ms as i64
        });
        let sidecar_json =
            sidecar.as_ref().map(serde_json::to_value).transpose()?;
        // Remember the unbound payload across rescans. Retaining it allows
        // an old timestamp beyond the new EOF to be corrected in Review.
        let sidecar_pending = sidecar.as_ref().is_some_and(|map| {
            !map.segments.is_empty()
                && prior.as_ref().is_some_and(|p| {
                    (p.sidecar_pending || same.is_none())
                        && p.sidecar == sidecar_json
                })
        });
        let sidecar = if sidecar_pending {
            Some(MarkerMap::default())
        } else {
            sidecar
        };
        if sidecar
            .as_ref()
            .is_some_and(|s| !resolve::valid(s, duration_ms))
        {
            return Err(invalid());
        }
        if prior.is_some() && same.is_none() {
            sqlx::query!(
                "DELETE FROM playback_marker_features WHERE file_id=$1",
                job.file
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!(
                "DELETE FROM playback_marker_themes WHERE original=$1",
                job.file
            )
            .execute(&mut *tx)
            .await?;
        }
        let saved: Option<MarkerMap> = same
            .filter(|r| r.edit_stamp.as_ref() == Some(&stamp))
            .and_then(|r| r.edited.clone())
            .map(serde_json::from_value)
            .transpose()?;
        let mut suggestions: Vec<Suggestion> = same
            .map(|r| serde_json::from_value(r.suggestions.clone()))
            .transpose()?
            .unwrap_or_default();
        let opening_failed =
            analysis.as_ref().is_some_and(|a| a.preserve_opening);
        let tail_failed = analysis.as_ref().is_some_and(|a| a.preserve_tail);
        let partial =
            job.work == MarkerWork::Analyze && (opening_failed || tail_failed);
        let analyzed = if job.work == MarkerWork::Analyze && analysis.is_some()
        {
            !partial
        } else {
            same.is_some_and(|r| r.analyzed)
        };
        if let Some(a) = &analysis {
            let reuse_tail = tail_failed
                || job.opening_only(&stamp)
                || job.work == MarkerWork::Match;
            // Replace just the measurements this attempt could actually
            // compute. A cached rematch need not have both signatures.
            suggestions.retain(|s| match s.evidence {
                Evidence::Recurrence | Evidence::Template
                    if s.segment.kind == SegmentKind::Opening =>
                {
                    opening_failed
                        || (job.work == MarkerWork::Match
                            && a.features.opening.is_none())
                }
                Evidence::Recurrence | Evidence::Template => {
                    reuse_tail && a.features.ending.is_none()
                }
                _ => reuse_tail,
            });
            suggestions.extend(a.suggestions.iter().cloned());
            let limit = ferrex_model::playback::cues::MAX_CUES;
            if suggestions.len() > limit {
                // A partial retry cannot push out a protected interval
                // to make room for a possible opening.
                suggestions.sort_by_key(|s| {
                    !matches!(
                        s.evidence,
                        Evidence::Uncertain | Evidence::Interruption
                    )
                });
                suggestions.truncate(limit);
            }
            suggestions.sort_by_key(|s| s.segment.start_ms);
        }
        let published = resolve::compile(
            job.file,
            duration_ms,
            &recognized,
            saved.as_ref().or(sidecar.as_ref()),
            &suggestions,
        );
        let labels = labels.map(serde_json::to_value).transpose()?;
        let sidecar = sidecar_json;
        let recognized = serde_json::to_value(recognized)?;
        let suggestions = serde_json::to_value(suggestions)?;
        let published = serde_json::to_value(published)?;
        sqlx::query_file!(
            "src/database/repositories/playback_markers/publish.sql",
            job.file,
            job.media,
            stamp,
            duration_ms as i64,
            labels,
            recognized,
            sidecar,
            suggestions,
            published,
            analyzed,
            sidecar_pending
        )
        .execute(&mut *tx)
        .await?;
        if settings.cache_mib > 0
            && job.work == MarkerWork::Analyze
            && let Some(analysis) = analysis
            && let Some(key) = job.episode_key()
        {
            cache(
                &mut tx,
                job,
                &stamp,
                key,
                analysis.features,
                settings.cache_mib,
            )
            .await?;
        }
        sqlx::query!("DELETE FROM playback_marker_imports WHERE library_id=$1 AND stamp=$2",
            job.library, stamp).execute(&mut *tx).await?;
        if partial {
            if opening_failed && !tail_failed {
                sqlx::query!(
                    "UPDATE playback_marker_jobs SET opening_retry_stamp=$2 WHERE file_id=$1",
                    job.file, stamp
                ).execute(&mut *tx).await?;
            }
            // Publish partial evidence without hiding a truncated or
            // failed pass. A retry reuses completed work. After four
            // attempts the library shows the same failure as a missing file.
            let issue = match (opening_failed, tail_failed) {
                (true, false) => MarkerFailure::Opening,
                (false, true) => MarkerFailure::Credits,
                _ => MarkerFailure::Decode,
            };
            Self::release_on(&mut *tx, job, Some(issue)).await?;
            tx.commit().await?;
            return Ok(true);
        }
        sqlx::query!(
            "WITH done AS (
                DELETE FROM playback_marker_jobs WHERE file_id=$1 AND token=$2
                RETURNING library_id,priority,requested_at,kind
             )
             UPDATE playback_marker_scans b SET completed=b.completed+1
             FROM done d WHERE b.library_id=d.library_id AND b.priority=d.priority
               AND b.kind=d.kind AND b.requested_at=d.requested_at",
            job.file,
            job.token
        )
        .execute(&mut *tx)
        .await?;
        // A saved or sidecar map already owns the complete file, even
        // when empty. Only regular episodes can still teach their peers.
        // Preserve explicit analysis and review of pending, unbound sidecars.
        let learn = job.recurring()
            || (saved.is_none() && (sidecar.is_none() || sidecar_pending));
        if job.work == MarkerWork::Import
            && settings.analyze
            && !analyzed
            && learn
        {
            sqlx::query!("INSERT INTO playback_marker_jobs (file_id,library_id,kind) VALUES ($1,$2,'analyze')
                ON CONFLICT (file_id) DO NOTHING", job.file, job.library).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(true)
    }
}

async fn cache(
    tx: &mut Transaction<'_, Postgres>,
    job: &MarkerJob,
    stamp: &str,
    (series, season, episode): (Uuid, i16, i16),
    features: MarkerFeatures,
    mib: u32,
) -> Result<()> {
    if features.opening.is_none() && features.ending.is_none() {
        return Ok(());
    }
    let inserted = sqlx::query!(
        "INSERT INTO playback_marker_features AS f
         (file_id,library_id,series_id,season,episode,source_stamp,opening,ending)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
         ON CONFLICT (file_id) DO UPDATE SET used_at=now(),source_stamp=excluded.source_stamp,
           series_id=excluded.series_id,season=excluded.season,episode=excluded.episode,
           opening=excluded.opening,ending=excluded.ending
         WHERE (f.source_stamp,f.series_id,f.season,f.episode,f.opening,f.ending)
           IS DISTINCT FROM (excluded.source_stamp,excluded.series_id,excluded.season,
                excluded.episode,excluded.opening,excluded.ending)",
        job.file, job.library, series, season, episode, stamp,
        features.opening.as_deref(), features.ending.as_deref()
    ).execute(&mut **tx).await?.rows_affected();
    trim(tx, job.library, mib).await?;
    if inserted > 0 {
        // Only a new feature wakes its neighbors. A cached rematch never
        // wakes another job, so a season converges even without a match.
        sqlx::query!(
            "INSERT INTO playback_marker_jobs (file_id,library_id,kind)
             SELECT f.file_id,f.library_id,'match' FROM playback_marker_features f
              JOIN playback_markers m USING (file_id)
              WHERE f.library_id=$1 AND f.series_id=$2 AND f.season=$3 AND f.episode<>$4
                AND m.edited IS NULL AND m.sidecar IS NULL
                AND NOT (m.suggestions @> '[{\"evidence\":\"template\"}]')
              ORDER BY abs(f.episode::int-$4), f.episode, f.file_id LIMIT 8
             ON CONFLICT (file_id) DO NOTHING",
            job.library, series, season, episode
        ).execute(&mut **tx).await?;
    }
    Ok(())
}
