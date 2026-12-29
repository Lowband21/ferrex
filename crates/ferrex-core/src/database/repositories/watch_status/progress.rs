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
        Self::apply_prepared_on(tx, corpus.account_id(), &prepared).await?;
        if let Some(key) = prepared.canonical_key {
            let media = super::ledger::prepared_media(&prepared)?;
            super::ledger::bump_ordinary_on(
                tx,
                corpus.account_id(),
                key,
                None,
                None,
            )
            .await?;
            if Self::is_completed_progress(input.position, input.duration) {
                super::ledger::legacy_status_on(
                    tx,
                    corpus.account_id(),
                    media,
                    key,
                    true,
                )
                .await?;
            }
        }
        Ok(())
    }

    pub(super) async fn apply_prepared_on(
        tx: &mut Transaction<'_, Postgres>,
        user_id: Uuid,
        prepared: &PreparedProgress,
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

        // Update or insert watch progress
        sqlx::query!(
            r#"
            INSERT INTO user_watch_progress (
                user_id, media_uuid, media_type, position, duration, last_watched, updated_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $6)
            ON CONFLICT (user_id, media_uuid) DO UPDATE SET
                media_type = EXCLUDED.media_type,
                position = EXCLUDED.position,
                duration = EXCLUDED.duration,
                last_watched = EXCLUDED.last_watched,
                updated_at = EXCLUDED.updated_at
            "#,
            user_id,
            progress.media_id,
            progress.media_type as i16,
            progress.position,
            progress.duration,
            now
        )
            .execute(&mut **tx)
            .await
            .map_err(|e| MediaError::Internal(format!("Failed to update watch progress: {}", e)))?;

        // Check if we should mark as completed (default >=95% watched)
        let completion_ratio = progress.position / progress.duration;
        if Self::is_completed_progress(progress.position, progress.duration) {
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
                ON CONFLICT (user_id, media_uuid) DO NOTHING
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
                let is_completed = Self::is_completed_progress(
                    progress.position,
                    progress.duration,
                );
                sqlx::query!(
                    r#"
                    INSERT INTO user_episode_state (
                        user_id, tmdb_series_id, season_number, episode_number,
                        position, duration, last_watched, is_completed, last_media_uuid
                    ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
                    ON CONFLICT (user_id, tmdb_series_id, season_number, episode_number)
                    DO UPDATE SET
                        position = EXCLUDED.position,
                        duration = EXCLUDED.duration,
                        last_watched = EXCLUDED.last_watched,
                        is_completed = EXCLUDED.is_completed,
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
                    progress.last_media_uuid.unwrap_or(progress.media_id)
                )
                    .execute(&mut **tx)
                    .await
                    .map_err(|e| MediaError::Internal(format!("Failed to upsert episode identity state: {}", e)))?;
            }
        }

        Ok(())
    }
}
