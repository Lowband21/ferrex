//! Authorized progress preparation and application share one caller-owned
//! transaction. Only the private prepared tuple reaches the policy writer.
use super::PostgresWatchStatusRepository;
use crate::{
    domain::{
        content_access::AuthorizedCorpus,
        watch::{
            MAX_WATCH_PROGRESS_CLEANUP_UUIDS, UpdateProgressRequest,
            WatchProgressInput, WatchProgressValidation,
        },
    },
    error::{MediaError, Result},
    types::watch::EpisodeKey,
};
use chrono::Utc;
use ferrex_model::{
    MediaID, VideoMediaType,
    channels::{CanonicalMediaKey, CanonicalProvider},
};
use sqlx::{Postgres, Transaction};
use std::collections::HashMap;
use tracing::info;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) struct PendingEnding {
    pub(super) file_id: Uuid,
    pub(super) source_revision: Uuid,
    pub(super) reached_credits: bool,
}

pub(super) struct PreparedProgress {
    pub(super) progress: UpdateProgressRequest,
    pub(super) cleanup_ids: Vec<Uuid>,
    pub(super) canonical_key: Option<ferrex_model::channels::CanonicalMediaKey>,
}

#[derive(sqlx::FromRow)]
struct PreparedTargetRow {
    slot: i32,
    logical_id: Uuid,
    kind: Option<String>,
    is_alias: bool,
    owned: bool,
    ambiguous: bool,
    overflow: bool,
    cleanup_ids: Option<Vec<Uuid>>,
    tmdb_series_id: Option<i64>,
    tmdb_movie_id: Option<i64>,
    local_watch_id: Option<i64>,
    resolved_series_id: Option<i64>,
    season_number: Option<i16>,
    episode_number: Option<i16>,
    episode_identity_consistent: bool,
    title: Option<String>,
}

// Every source-derived field, including the complete alias set and episode
// locator, comes from this ONE statement snapshot. UNION ALL avoids an
// unbounded deduplication aggregate: media_files.id is unique and the canonical
// UUID is excluded from its branch. Each lateral set has at most limit+1 rows.
// Only the main target returns an array, and only when it fits the limit;
// denied or overflowing inputs never return an array to SQLx.

fn missing() -> MediaError {
    MediaError::NotFound("Media not found".into())
}

fn check_owned(row: &PreparedTargetRow) -> Result<VideoMediaType> {
    if !row.owned {
        return Err(missing());
    }
    match row.kind.as_deref() {
        Some("movie") => Ok(VideoMediaType::Movie),
        Some("episode") => Ok(VideoMediaType::Episode),
        Some("series") => Ok(VideoMediaType::Series),
        Some("season") => Ok(VideoMediaType::Season),
        _ => Err(missing()),
    }
}

fn check_footprint(row: &PreparedTargetRow) -> Result<()> {
    if row.ambiguous {
        return Err(missing());
    }
    if row.overflow {
        return Err(MediaError::Conflict(
            "watch_cleanup_alias_limit_exceeded".into(),
        ));
    }
    Ok(())
}

fn check_type(requested: VideoMediaType, actual: VideoMediaType) -> Result<()> {
    if requested != actual {
        return Err(MediaError::InvalidMedia(format!(
            "media_type {:?} did not match resolved playback target {:?}",
            requested, actual
        )));
    }
    Ok(())
}

fn canonical_key(
    row: &PreparedTargetRow,
    media_type: VideoMediaType,
) -> Option<CanonicalMediaKey> {
    match media_type {
        VideoMediaType::Movie => {
            let (provider, movie_id) = CanonicalProvider::resolve(
                row.tmdb_movie_id,
                row.local_watch_id,
            )?;
            Some(CanonicalMediaKey::Movie { provider, movie_id })
        }
        VideoMediaType::Episode
            if row.tmdb_series_id == row.resolved_series_id
                && row.episode_identity_consistent =>
        {
            let (provider, series_id) = CanonicalProvider::resolve(
                row.tmdb_series_id,
                row.local_watch_id,
            )?;
            Some(CanonicalMediaKey::Episode {
                provider,
                series_id,
                season_number: u16::try_from(row.season_number?).ok()?,
                episode_number: u16::try_from(row.episode_number?).ok()?,
            })
        }
        _ => None,
    }
}

async fn targets_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    ids: &[Uuid],
    kinds: &[String],
    hint: Option<Uuid>,
    summary: bool,
) -> Result<Vec<PreparedTargetRow>> {
    debug_assert_eq!(ids.len(), kinds.len());
    debug_assert!(if summary {
        hint.is_none()
    } else {
        ids.len() == 1
    });
    let libraries: Vec<Uuid> =
        corpus.library_ids().iter().map(|id| id.0).collect();
    // Only a write can return the one bounded cleanup array and a second
    // hint row. A read has exactly one fixed-shape result per input.
    Ok(sqlx::query_file_as!(
        PreparedTargetRow,
        "src/database/repositories/watch_status/prepare_progress.sql",
        ids,
        kinds,
        hint,
        &libraries,
        MAX_WATCH_PROGRESS_CLEANUP_UUIDS as i64,
        (MAX_WATCH_PROGRESS_CLEANUP_UUIDS + 1) as i64,
        summary
    )
    .fetch_all(&mut **tx)
    .await?)
}

/// Use the writer's ownership, alias ambiguity and canonical-key checks for
/// the two visible programmes per channel. No writer or cleanup is invoked.
pub(crate) async fn programme_identities_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    media: &[MediaID],
) -> Result<HashMap<MediaID, (CanonicalMediaKey, String)>> {
    if media.is_empty() {
        return Ok(HashMap::new());
    }
    let mut ids = Vec::with_capacity(media.len());
    let mut kinds = Vec::with_capacity(media.len());
    for target in media {
        let kind = match target {
            MediaID::Movie(_) => "movie",
            MediaID::Episode(_) => "episode",
            _ => {
                return Err(MediaError::InvalidMedia(
                    "watch_concrete_target_required".into(),
                ));
            }
        };
        ids.push(*target.as_uuid());
        kinds.push(kind.to_owned());
    }
    let rows = targets_on(tx, corpus, &ids, &kinds, None, true).await?;
    let mut result = HashMap::new();
    for row in rows {
        let Ok(kind) = check_owned(&row) else {
            continue;
        };
        if check_footprint(&row).is_err() {
            continue;
        }
        let id = media[row.slot as usize];
        let expected = match id {
            MediaID::Movie(_) => VideoMediaType::Movie,
            MediaID::Episode(_) => VideoMediaType::Episode,
            _ => continue,
        };
        check_type(expected, kind)?;
        if let (Some(key), Some(title)) = (canonical_key(&row, kind), row.title)
        {
            result.insert(id, (key, title));
        }
    }
    Ok(result)
}

pub(super) async fn prepare_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    input: &WatchProgressInput,
) -> Result<PreparedProgress> {
    if !input.position.is_finite() || !input.duration.is_finite() {
        return Err(MediaError::InvalidMedia(
            "invalid watch observation".into(),
        ));
    }
    let kind = input
        .media_type
        .map(|t| t.to_string().to_ascii_lowercase())
        .unwrap_or_default();
    let rows = targets_on(
        tx,
        corpus,
        &[input.media_id],
        &[kind],
        input.last_media_uuid,
        false,
    )
    .await?;
    let mut rows = rows.into_iter();
    let row = rows.next().ok_or_else(missing)?;
    let media_type = check_owned(&row)?;
    if let Some(requested) = input.media_type {
        check_type(requested, media_type)?;
    }
    check_footprint(&row)?;
    if let Some(hint) = rows.next() {
        debug_assert_eq!(hint.slot, 1);
        let hint_type = check_owned(&hint)?;
        check_type(media_type, hint_type)?;
        check_footprint(&hint)?;
        if hint.logical_id != row.logical_id {
            return Err(MediaError::InvalidMedia(
                "last_media_uuid does not belong to the watch target".into(),
            ));
        }
    }
    if input.validation == WatchProgressValidation::JsonBounds {
        if input.position < 0.0 || input.duration <= 0.0 {
            return Err(MediaError::InvalidMedia(
                "Invalid position or duration".into(),
            ));
        }
        if input.position > input.duration {
            return Err(MediaError::InvalidMedia(
                "Position cannot exceed duration".into(),
            ));
        }
    }
    // EpisodeKey is specifically the TMDB projection. Local episodes use
    // the ordinary UUID progress and completion rows plus the same ledger.
    let key = canonical_key(&row, media_type);
    let episode = if media_type == VideoMediaType::Episode
        && row.tmdb_series_id.is_none()
    {
        key.ok_or_else(missing)?;
        None
    } else if media_type == VideoMediaType::Episode {
        Some(EpisodeKey {
            tmdb_series_id: row.tmdb_series_id.ok_or_else(missing)? as u64,
            season_number: row.season_number.ok_or_else(missing)? as u16,
            episode_number: row.episode_number.ok_or_else(missing)? as u16,
        })
    } else {
        None
    };
    let last_media_uuid = input.last_media_uuid.or_else(|| {
        (row.is_alias
            || input.validation == WatchProgressValidation::ExistingStreaming)
            .then_some(input.media_id)
    });
    Ok(PreparedProgress {
        canonical_key: key,
        progress: UpdateProgressRequest {
            media_id: row.logical_id,
            media_type,
            position: input.position,
            duration: input.duration,
            episode,
            last_media_uuid,
        },
        cleanup_ids: row.cleanup_ids.ok_or_else(missing)?,
    })
}

impl PostgresWatchStatusRepository {
    pub(in crate::database::repositories) async fn update_authorized_progress_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        input: &WatchProgressInput,
    ) -> Result<()> {
        Self::lock_watch_account(tx, corpus.account_id()).await?;
        crate::database::repositories::indices::catalog::lock_authority_on(
            tx, corpus,
        )
        .await
        .map_err(|e| match e {
            MediaError::Conflict(_) | MediaError::NotFound(_) => missing(),
            other => other,
        })?;
        self.prepare_and_apply_on(tx, corpus, input).await
    }

    /// Retain caller-owned channel transactions and user -> watch -> mode ->
    /// authority lock order. No nested transaction or independent commit occurs.
    pub async fn update_watch_progress_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        user_id: Uuid,
        progress: &UpdateProgressRequest,
    ) -> Result<()> {
        Self::lock_watch_account(tx, user_id).await?;
        let corpus=crate::database::repositories::collections::channel_source::corpus_on(tx,user_id).await?;
        self.prepare_and_apply_on(
            tx,
            &corpus,
            &WatchProgressInput {
                media_id: progress.media_id,
                media_type: Some(progress.media_type),
                position: progress.position,
                duration: progress.duration,
                last_media_uuid: progress.last_media_uuid,
                validation: WatchProgressValidation::ExistingStreaming,
            },
        )
        .await
    }

    async fn prepare_and_apply_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        input: &WatchProgressInput,
    ) -> Result<()> {
        Self::lock_watch_account(tx, corpus.account_id()).await?;
        let prepared = prepare_on(tx, corpus, input).await?;
        Self::apply_ordinary_on(tx, corpus.account_id(), prepared).await?;
        Ok(())
    }

    /// Accept a position from a screen opened before the file was published.
    /// The first report can seed an untouched edition. Later reports must
    /// follow our previous write. An ordinary play, clear or manual edit on
    /// any device permanently takes precedence over that older screen.
    pub async fn continue_recording(
        &self,
        corpus: &AuthorizedCorpus,
        file: Uuid,
        position_ms: u64,
        duration_ms: u64,
        expected: u64,
    ) -> Result<Option<u64>> {
        let owner = corpus.account_id();
        let mut tx = self.pool.begin().await?;
        Self::lock_watch_account(&mut tx, owner).await?;
        crate::database::repositories::indices::catalog::lock_authority_on(
            &mut tx, corpus,
        )
        .await?;
        let prepared = prepare_on(
            &mut tx,
            corpus,
            &WatchProgressInput {
                media_id: file,
                media_type: None,
                last_media_uuid: None,
                position: position_ms as f32 / 1000.,
                duration: duration_ms as f32 / 1000.,
                validation: WatchProgressValidation::JsonBounds,
            },
        )
        .await?;
        let Some(key) = prepared.canonical_key else {
            return Ok(None);
        };
        let current = sqlx::query!("SELECT revision,last_action_id FROM watch_ordinary_mutations WHERE owner_id=$1 AND canonical_media_key=$2",owner,key.storage_key())
            .fetch_optional(&mut *tx).await?;
        if current.map_or(0, |entry| entry.revision as u64) != expected {
            return Ok(None);
        }
        let written = Self::apply_ordinary_on(&mut tx, owner, prepared).await?;
        tx.commit().await?;
        Ok(written)
    }

    async fn apply_ordinary_on(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        prepared: PreparedProgress,
    ) -> Result<Option<u64>> {
        let input = &prepared.progress;
        if let Some(key) = prepared.canonical_key
            && Self::protect_bound_progress_on(
                tx,
                owner,
                key,
                input.position,
                input.duration,
            )
            .await?
        {
            return Ok(None);
        }
        Self::apply_prepared_on(tx, owner, &prepared, None).await?;
        if let Some(key) = prepared.canonical_key {
            let media = super::ledger::prepared_media(&prepared)?;
            let revision =
                super::ledger::bump_ordinary_on(tx, owner, key, None, None)
                    .await?;
            if Self::is_completed_progress(input.position, input.duration) {
                super::ledger::legacy_status_on(tx, owner, media, key, true)
                    .await?;
            }
            return Ok(Some(revision));
        }
        Ok(None)
    }

    /// A duplicate, unkeyed progress path cannot retire a current delivery
    /// or promote a pending point just because it crossed the old percentage.
    /// Explicit manual edits and newly issued viewings use their own fences.
    pub(super) async fn protect_bound_progress_on(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        key: CanonicalMediaKey,
        position: f32,
        duration: f32,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!(
            r#"WITH mutation AS MATERIALIZED (
                SELECT revision,last_viewing_id,last_action_id
                FROM watch_ordinary_mutations
                WHERE owner_id=$1 AND canonical_media_key=$2
            ), bound AS (
                -- Begin captures the current revision before there is a first
                -- sample. A new title may have no mutation row at all yet.
                SELECT ending_file_id,ending_revision,ending_duration_ms
                FROM watch_viewings
                WHERE owner_id=$1 AND canonical_media_key=$2 AND NOT playback_closed
                  AND channel_id IS NULL AND device_id IS NOT NULL AND ending_file_id IS NOT NULL
                  AND ending_watch_revision=coalesce((SELECT revision FROM mutation),0)
                  AND last_report_at >= statement_timestamp()-interval '10 minutes'
                UNION ALL
                -- A closed viewing owns only its last committed bookmark.
                SELECT v.ending_file_id,v.ending_revision,v.ending_duration_ms
                FROM mutation m
                JOIN watch_viewings v ON v.owner_id=$1 AND v.viewing_id=m.last_viewing_id
                WHERE m.revision=v.ending_watch_revision AND v.ending_file_id IS NOT NULL
                  AND abs(v.duration_ms/1000.0-$3::real)<=1 AND (
                      abs(v.position_ms/1000.0-$4::real)<0.01
                      OR ($5 AND v.position_ms<v.finish_at_ms AND NOT v.completion_recorded)
                  )
            )
            SELECT current_setting('ferrex.channel_progress',true) IS DISTINCT FROM 'on'
              AND (EXISTS (
                SELECT FROM bound v
                JOIN playback_markers p ON p.file_id=v.ending_file_id AND p.source_revision=v.ending_revision
                    AND NOT p.stale AND p.duration_ms=v.ending_duration_ms
                JOIN ferrex.playback_marker_sources s ON s.file_id=p.file_id AND s.media_id=p.media_id
              ) OR EXISTS (
                -- Undo owns the mutation in place of a viewing. Match only a
                -- duplicate of the restored point on its still-current cut.
                SELECT FROM mutation m
                JOIN watch_events a ON a.owner_id=$1 AND a.event_id=m.last_action_id
                    AND a.kind='undo' AND a.canonical_media_key=$2
                -- Channel playback can leave the restored direct bookmark
                -- different from (or without) shared progress.
                JOIN (
                    SELECT user_id,media_uuid,position,duration,ending_file_id,ending_source_revision
                    FROM user_watch_progress
                    UNION ALL
                    SELECT user_id,media_uuid,position,duration,ending_file_id,ending_source_revision
                    FROM user_resume_movies
                    UNION ALL
                    SELECT user_id,episode_id,position,duration,ending_file_id,ending_source_revision
                    FROM episode_resume_history WHERE NOT is_completed
                ) w ON w.user_id=$1
                  AND w.media_uuid=coalesce(a.media_id->>'Movie',a.media_id->>'Episode')::uuid
                WHERE w.ending_file_id IS NOT NULL
                  AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision)
                  AND abs(w.duration-$3::real)<=1 AND abs(w.position-$4::real)<0.01
              )) AS "protected!""#,
            owner,
            key.storage_key(),
            duration,
            position,
            Self::is_completed_progress(position, duration)
        )
        .fetch_one(&mut **tx)
        .await?)
    }

    pub(super) async fn apply_prepared_on(
        tx: &mut Transaction<'_, Postgres>,
        user_id: Uuid,
        prepared: &PreparedProgress,
        pending_ending: Option<PendingEnding>,
    ) -> Result<()> {
        let progress = &prepared.progress;
        let episode_key = progress.episode;
        let now = Utc::now().timestamp_millis();

        if progress.position <= 0.0 {
            sqlx::query!("DELETE FROM user_watch_progress WHERE user_id=$1 AND media_uuid=ANY($2)", user_id, &prepared.cleanup_ids)
            .execute(&mut **tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to clear zero-position progress: {}",
                    e
                ))
            })?;

            return Ok(());
        }

        // A bound pending sample has already passed the millisecond check.
        let is_completed = pending_ending.is_none()
            && Self::is_completed_progress(
                progress.position,
                progress.duration,
            );
        let completion_ratio = progress.position / progress.duration;
        if is_completed {
            info!(
                "Media {} ({}) is {}% complete, marking as completed",
                progress.media_id,
                progress.media_type,
                (completion_ratio * 100.0) as i32
            );

            sqlx::query!(
                r#"
                INSERT INTO user_completed_media (user_id, media_uuid, media_type, completed_at)
                VALUES ($1, $2, $3, $4)
                ON CONFLICT (user_id, media_uuid) DO UPDATE
                SET completed_at = EXCLUDED.completed_at
                "#,
                user_id,
                progress.media_id,
                progress.media_type as i16,
                now
            )
                .execute(&mut **tx)
                .await
                .map_err(|e| MediaError::Internal(format!("Failed to mark as completed: {}", e)))?;

            // Remove from in-progress, including stale legacy playback-id rows.
            sqlx::query!("DELETE FROM user_watch_progress WHERE user_id=$1 AND media_uuid=ANY($2)", user_id, &prepared.cleanup_ids)
            .execute(&mut **tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to remove from in-progress: {}",
                    e
                ))
            })?;
        } else {
            // Write progress only for pending samples. A completed update
            // must never pass through Resume or the alias cleanup twice.
            sqlx::query!(
                r#"
                INSERT INTO user_watch_progress (
                    user_id, media_uuid, media_type, position, duration, last_watched, updated_at,
                    ending_file_id, ending_source_revision, reached_credits
                )
                VALUES ($1, $2, $3, $4, $5, $6, $6, $7, $8, $9)
                ON CONFLICT (user_id, media_uuid) DO UPDATE SET
                    media_type = EXCLUDED.media_type,
                    position = EXCLUDED.position,
                    duration = EXCLUDED.duration,
                    last_watched = EXCLUDED.last_watched,
                    updated_at = EXCLUDED.updated_at,
                    ending_source_revision = EXCLUDED.ending_source_revision,
                    ending_file_id = EXCLUDED.ending_file_id,
                    reached_credits = EXCLUDED.reached_credits
                "#,
                user_id,
                progress.media_id,
                progress.media_type as i16,
                progress.position,
                progress.duration,
                now,
                pending_ending.map(|end| end.file_id),
                pending_ending.map(|end| end.source_revision),
                pending_ending.map(|end| end.reached_credits)
            )
                .execute(&mut **tx)
                .await
                .map_err(|e| MediaError::Internal(format!("Failed to update watch progress: {}", e)))?;

            // A below-threshold update represents active progress, so remove any
            // completed state for the same logical media or stale playback ids.
            sqlx::query!("DELETE FROM user_completed_media WHERE user_id=$1 AND media_uuid=ANY($2)", user_id, &prepared.cleanup_ids)
            .execute(&mut **tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to clear completed state for active progress: {}",
                    e
                ))
            })?;
        }

        // For episodes, also upsert identity-based state.
        if matches!(progress.media_type, VideoMediaType::Episode) {
            if let Some(key) = episode_key {
                sqlx::query!(
                    r#"
                    INSERT INTO user_episode_state (
                        user_id, tmdb_series_id, season_number, episode_number,
                        position, duration, last_watched, is_completed, last_media_uuid,
                        ending_file_id, ending_source_revision, reached_credits
                    ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
                    ON CONFLICT (user_id, tmdb_series_id, season_number, episode_number)
                    DO UPDATE SET
                        position = EXCLUDED.position,
                        duration = EXCLUDED.duration,
                        last_watched = EXCLUDED.last_watched,
                        is_completed = EXCLUDED.is_completed,
                        ending_source_revision = EXCLUDED.ending_source_revision,
                        ending_file_id = EXCLUDED.ending_file_id,
                        reached_credits = EXCLUDED.reached_credits,
                        last_media_uuid = COALESCE(EXCLUDED.last_media_uuid, user_episode_state.last_media_uuid)
                    "#,
                    user_id,
                    key.tmdb_series_id as i64,
                    key.season_number as i16,
                    key.episode_number as i16,
                    progress.position,
                    progress.duration,
                    now,
                    is_completed,
                    progress.last_media_uuid.unwrap_or(progress.media_id),
                    pending_ending.map(|end| end.file_id),
                    pending_ending.map(|end| end.source_revision),
                    pending_ending.map(|end| end.reached_credits)
                )
                    .execute(&mut **tx)
                    .await
                    .map_err(|e| MediaError::Internal(format!("Failed to upsert episode identity state: {}", e)))?;
            }
        }

        Ok(())
    }
}
