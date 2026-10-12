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
use ferrex_model::VideoMediaType;
use sqlx::{Postgres, Transaction};
use tracing::info;
use uuid::Uuid;

struct PreparedProgress {
    progress: UpdateProgressRequest,
    cleanup_ids: Vec<Uuid>,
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
    season_number: Option<i16>,
    episode_number: Option<i16>,
}

// Every source-derived field, including the complete alias set and episode
// locator, comes from this ONE statement snapshot. UNION ALL avoids an
// unbounded deduplication aggregate: media_files.id is unique and the canonical
// UUID is excluded from its branch. Each lateral set has at most limit+1 rows.
// Only the main target returns an array, and only when it fits the limit;
// denied or overflowing inputs never return an array to SQLx.
const PREPARE_PROGRESS: &str = r#"
WITH target AS MATERIALIZED (
    SELECT $1::uuid AS raw_id, COALESCE(f.media_id,$1) AS logical_id,
        COALESCE(f.media_type::text,$2::text,
            CASE WHEN EXISTS(SELECT 1 FROM movie_references WHERE id=$1) THEN 'movie'
                 WHEN EXISTS(SELECT 1 FROM episode_references WHERE id=$1) THEN 'episode' END) AS kind,
        f.id IS NOT NULL AS is_alias, f.is_available AS input_available
    FROM (VALUES(1)) v(n) LEFT JOIN media_files f ON f.id=$1
), inputs AS MATERIALIZED (
    SELECT 0::integer AS slot,t.* FROM target t
    UNION ALL
    SELECT 1,$3::uuid,COALESCE(f.media_id,$3),COALESCE(f.media_type::text,t.kind),
        f.id IS NOT NULL,f.is_available
    FROM target t LEFT JOIN media_files f ON f.id=$3
    WHERE $3::uuid IS NOT NULL AND $3<>t.raw_id AND $3<>t.logical_id
), ownership AS MATERIALIZED (
    SELECT i.*, er.tmdb_series_id,er.season_number,er.episode_number,
        COALESCE((NOT i.is_alias OR i.input_available) AND CASE i.kind
            WHEN 'movie' THEN mr.id IS NOT NULL AND mr.library_id=ANY($4::uuid[])
                AND cf.id=mr.file_id AND cf.media_id=mr.id AND cf.media_type='movie'
                AND cf.library_id=mr.library_id AND cf.is_available
                AND (NOT i.is_alias OR cf.id=i.raw_id)
            WHEN 'episode' THEN er.id IS NOT NULL AND es.library_id=ANY($4::uuid[])
                AND cf.id=er.file_id AND cf.media_id=er.id AND cf.media_type='episode'
                AND cf.library_id=es.library_id AND cf.is_available
                AND (NOT i.is_alias OR cf.id=i.raw_id)
            WHEN 'series' THEN sr.id IS NOT NULL AND sr.library_id=ANY($4::uuid[])
            WHEN 'season' THEN se.id IS NOT NULL AND se.library_id=ANY($4::uuid[])
                AND se.library_id=ss.library_id
            ELSE false END,false) AS owned
    FROM inputs i
    LEFT JOIN movie_references mr ON i.kind='movie' AND mr.id=i.logical_id
    LEFT JOIN episode_references er ON i.kind='episode' AND er.id=i.logical_id
    LEFT JOIN series es ON es.id=er.series_id
    LEFT JOIN series sr ON i.kind='series' AND sr.id=i.logical_id
    LEFT JOIN season_references se ON i.kind='season' AND se.id=i.logical_id
    LEFT JOIN series ss ON ss.id=se.series_id
    LEFT JOIN media_files cf ON cf.id=COALESCE(mr.file_id,er.file_id)
), cleanup AS MATERIALIZED (
    SELECT i.slot,c.id FROM ownership i CROSS JOIN LATERAL (
        SELECT i.logical_id AS id
        UNION ALL
        SELECT f.id FROM media_files f WHERE f.media_id=i.logical_id AND f.id<>i.logical_id
        LIMIT $6::bigint
    ) c WHERE i.owned
)
SELECT i.slot,i.logical_id,i.kind,i.is_alias,i.owned,
    EXISTS(SELECT 1 FROM media_files f WHERE f.id=i.logical_id
        AND (f.media_id<>i.logical_id OR f.media_type::text<>i.kind))
    OR EXISTS(
        SELECT 1 FROM cleanup c JOIN movie_references r ON r.id=c.id
            WHERE c.slot=i.slot AND (c.id<>i.logical_id OR i.kind<>'movie')
        UNION ALL SELECT 1 FROM cleanup c JOIN episode_references r ON r.id=c.id
            WHERE c.slot=i.slot AND (c.id<>i.logical_id OR i.kind<>'episode')
        UNION ALL SELECT 1 FROM cleanup c JOIN series r ON r.id=c.id
            WHERE c.slot=i.slot AND (c.id<>i.logical_id OR i.kind<>'series')
        UNION ALL SELECT 1 FROM cleanup c JOIN season_references r ON r.id=c.id
            WHERE c.slot=i.slot AND (c.id<>i.logical_id OR i.kind<>'season')
    ) AS ambiguous,
    (SELECT count(*) FROM cleanup c WHERE c.slot=i.slot)>$5::bigint AS overflow,
    CASE WHEN i.slot=0 AND i.owned
        AND (SELECT count(*) FROM cleanup c WHERE c.slot=i.slot)<=$5::bigint
        THEN ARRAY(SELECT c.id FROM cleanup c WHERE c.slot=i.slot)
        ELSE NULL::uuid[] END AS cleanup_ids,
    i.tmdb_series_id,i.season_number,i.episode_number
FROM ownership i ORDER BY i.slot
"#;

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

async fn prepare_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    input: &WatchProgressInput,
) -> Result<PreparedProgress> {
    let libraries: Vec<Uuid> =
        corpus.library_ids().iter().map(|id| id.0).collect();
    // The query emits at most TWO fixed-shape rows, and at most ONE array of
    // 4096 UUIDs. The limit+1 probe and CASE occur before SQLx array decoding.
    let rows = sqlx::query_as::<_, PreparedTargetRow>(PREPARE_PROGRESS)
        .bind(input.media_id)
        .bind(input.media_type.map(|t| t.to_string().to_ascii_lowercase()))
        .bind(input.last_media_uuid)
        .bind(&libraries)
        .bind(MAX_WATCH_PROGRESS_CLEANUP_UUIDS as i64)
        .bind((MAX_WATCH_PROGRESS_CLEANUP_UUIDS + 1) as i64)
        .fetch_all(&mut **tx)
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
    let episode = if media_type == VideoMediaType::Episode {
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
    pub(super) async fn update_authorized_progress_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        input: &WatchProgressInput,
    ) -> Result<()> {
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

    /// Retain caller-owned channel transactions and owner/mode -> authority ->
    /// watch lock order. No nested transaction or independent commit occurs.
    pub async fn update_watch_progress_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        user_id: Uuid,
        progress: &UpdateProgressRequest,
    ) -> Result<()> {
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
        self.apply_prepared_on(tx, corpus.account_id(), &prepared)
            .await
    }

    async fn apply_prepared_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        user_id: Uuid,
        prepared: &PreparedProgress,
    ) -> Result<()> {
        let progress = &prepared.progress;
        let episode_key = progress.episode;
        let now = Utc::now().timestamp_millis();

        if progress.position <= 0.0 {
            sqlx::query("DELETE FROM user_watch_progress WHERE user_id=$1 AND media_uuid=ANY($2)")
            .bind(user_id)
            .bind(&prepared.cleanup_ids)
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
            sqlx::query("DELETE FROM user_watch_progress WHERE user_id=$1 AND media_uuid=ANY($2)")
            .bind(user_id)
            .bind(&prepared.cleanup_ids)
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
            sqlx::query("DELETE FROM user_completed_media WHERE user_id=$1 AND media_uuid=ANY($2)")
            .bind(user_id)
            .bind(&prepared.cleanup_ids)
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
