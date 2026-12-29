mod bulk;
pub(crate) mod carried;
pub(crate) mod ledger;
pub use ledger::{FileViewingStart, OrdinaryEnding};
mod progress;
pub(crate) use progress::programme_identities_on;

use crate::{
    database::repository_ports::watch_status::WatchStatusRepository,
    domain::watch::{
        ContinueWatchingActionHint, ContinueWatchingActionTarget,
        ContinueWatchingItem, InProgressItem, SeriesContinueWatchingItem,
        UpdateProgressRequest, UserWatchState, WatchResumePolicy,
    },
    error::{MediaError, Result},
    types::watch::{
        EpisodeKey, EpisodeStatus, NextEpisode, NextReason, SeasonKey,
        SeasonWatchStatus, SeriesWatchStatus,
    },
};

use async_trait::async_trait;
use chrono::Utc;
use ferrex_model::{LibraryId, VideoMediaType};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use tracing::info;
use uuid::Uuid;

#[derive(sqlx::FromRow)]
struct AuthorizedEpisodeStatusRow {
    tmdb_series_id: Option<i64>,
    included: bool,
    mapped: bool,
    displaced: bool,
    last_watched: i64,
    id: Uuid,
    season_number: i16,
    episode_number: i16,
    position: f32,
    duration: f32,
    is_completed: bool,
    finished_here: bool,
}

#[derive(Clone, Debug)]
pub struct PostgresWatchStatusRepository {
    pool: PgPool,
}

impl PostgresWatchStatusRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn ensure_current_corpus(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
    ) -> Result<()> {
        use crate::database::repository_ports::content_access::ContentAccessRepository;
        let current =
            super::content_access::PostgresContentAccessRepository::new(
                self.pool.clone(),
            )
            .resolve_corpus(corpus.account_id())
            .await?;
        let now = Utc::now();
        if !current.verifies_snapshot(&corpus.verification_snapshot(now), now) {
            return Err(MediaError::NotFound(
                "Content access has changed".into(),
            ));
        }
        Ok(())
    }

    /// Serialize this account before any watch-table tuple locks. The episode
    /// identity trigger and the older progress/completion triggers share this
    /// epoch, so opposite table orders must not hold it midway through a write.
    /// User FK authority precedes the watch fence, as on native indexed reads.
    pub(crate) async fn lock_watch_account(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        user_id: Uuid,
    ) -> Result<()> {
        sqlx::query!("SELECT id FROM users WHERE id=$1 FOR KEY SHARE", user_id)
            .fetch_optional(&mut **tx)
            .await?;
        let row = sqlx::query!("SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1 FOR UPDATE",user_id).fetch_optional(&mut **tx).await?;
        if row.is_none() {
            return Err(MediaError::NotFound(
                "watch_account_unavailable".into(),
            ));
        }
        Ok(())
    }

    fn pool(&self) -> &PgPool {
        &self.pool
    }

    fn watch_policy() -> WatchResumePolicy {
        WatchResumePolicy::from_env()
    }

    fn is_completed_progress(position: f32, duration: f32) -> bool {
        Self::watch_policy().is_completed_progress(position, duration)
    }

    pub(crate) fn is_resume_eligible(
        policy: &WatchResumePolicy,
        position: f32,
        duration: f32,
        mapped: bool,
    ) -> bool {
        if !mapped {
            return policy.is_resume_eligible(position, duration);
        }
        // A mapped row is still pending. Only the ending overrides the
        // percentage and remaining-runtime checks, never the start gates.
        position.is_finite()
            && duration.is_finite()
            && duration > 0.0
            && position >= policy.resume_min_position_seconds
            && position / duration >= policy.resume_min_progress_ratio
    }

    fn format_remaining_label(seconds: f32) -> Option<String> {
        if seconds <= 0.0 {
            return None;
        }

        let total_seconds = seconds.ceil() as i64;
        if total_seconds < 60 {
            return Some(format!("{total_seconds}s"));
        }

        // Round up to whole minutes before splitting off hours, so a
        // remainder such as 59m30s rolls into the next hour instead of
        // rendering as "60m".
        let total_minutes = (total_seconds + 59) / 60;
        let (hours, minutes) = (total_minutes / 60, total_minutes % 60);
        Some(match (hours, minutes) {
            (0, minutes) => format!("{minutes}m"),
            (hours, 0) => format!("{hours}h"),
            (hours, minutes) => format!("{hours}h {minutes}m"),
        })
    }

    fn movie_action(media_id: Uuid) -> ContinueWatchingActionTarget {
        ContinueWatchingActionTarget {
            media_id,
            media_type: VideoMediaType::Movie,
        }
    }

    fn episode_action(media_id: Uuid) -> ContinueWatchingActionTarget {
        ContinueWatchingActionTarget {
            media_id,
            media_type: VideoMediaType::Episode,
        }
    }

    async fn continue_for(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        limit: usize,
    ) -> Result<Vec<ContinueWatchingItem>> {
        self.ensure_current_corpus(corpus).await?;
        let policy = Self::watch_policy();
        // Resume is a direct-play projection. A channel can still update
        // library progress and watched counts for the very same title.
        let ids: Vec<Uuid> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        let rows = sqlx::query!(
            r#"SELECT mr.id, mr.title, mm.primary_poster_image_id AS "poster_iid?",
                      w.position, w.duration, w.last_watched, w.ending_file_id
               FROM user_resume_movies w
               JOIN movie_references mr ON (mr.id=w.media_uuid OR mr.id=(
                   SELECT f.media_id FROM media_files f WHERE f.id=w.media_uuid))
               JOIN media_files cf ON cf.id=mr.file_id AND cf.library_id=mr.library_id
                   AND cf.is_available AND cf.tombstoned_at IS NULL
               LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id AND mm.library_id=mr.library_id
                   AND mm.batch_id=mr.batch_id
               WHERE w.user_id=$1 AND mr.library_id=ANY($2)
                 AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision)
                 AND (w.ending_file_id IS NULL OR w.ending_file_id=cf.id)
               ORDER BY w.last_watched DESC"#, corpus.account_id(), &ids
        ).fetch_all(self.pool()).await?;
        let mut items = Vec::new();
        for row in rows {
            let position = row.position;
            let duration = row.duration;
            if !Self::is_resume_eligible(
                &policy,
                position,
                duration,
                row.ending_file_id.is_some(),
            ) {
                continue;
            }
            let media_id = row.id;
            items.push(ContinueWatchingItem {
                media_id,
                media_type: VideoMediaType::Movie,
                card_media_id: media_id,
                action_target: Self::movie_action(media_id),
                action_hint: ContinueWatchingActionHint::Resume,
                position,
                duration,
                last_watched: row.last_watched,
                title: row.title,
                subtitle: Self::format_remaining_label(duration - position)
                    .map(|r| format!("Resume • {r} left")),
                poster_iid: row.poster_iid,
            });
        }
        for row in self
            .series_for_libraries(corpus.account_id(), &ids, limit, &policy)
            .await?
        {
            let Some(media_id) = row.action_episode_id else {
                continue;
            };
            items.push(ContinueWatchingItem {
                media_id,
                media_type: VideoMediaType::Series,
                card_media_id: row.series_id,
                action_target: Self::episode_action(media_id),
                action_hint: row.action_hint,
                position: row.position,
                duration: row.duration,
                last_watched: row.last_watched,
                title: row.title.unwrap_or_default(),
                subtitle: row.subtitle,
                poster_iid: row.poster_iid,
            });
        }
        items.sort_by(|a, b| {
            b.last_watched
                .cmp(&a.last_watched)
                .then_with(|| a.card_media_id.cmp(&b.card_media_id))
        });
        items.truncate(limit);
        Ok(items)
    }

    fn sort_series_continue_watching_items(
        items: &mut [SeriesContinueWatchingItem],
    ) {
        items.sort_by(|a, b| {
            b.last_watched
                .cmp(&a.last_watched)
                .then_with(|| compare_series_continue_titles(a, b))
                .then_with(|| a.series_id.cmp(&b.series_id))
        });
    }

    /// One statement for every library, including both target choices and
    /// ties. A series with no playable target consumes no place in its row.
    async fn series_for_libraries(
        &self,
        user_id: Uuid,
        libraries: &[Uuid],
        limit: usize,
        policy: &WatchResumePolicy,
    ) -> Result<Vec<SeriesContinueWatchingItem>> {
        if limit == 0 || libraries.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query_file!(
            "src/database/repositories/watch_status/resume_series.sql",
            user_id,
            libraries,
            policy.resume_min_position_seconds,
            policy.resume_min_progress_ratio,
            policy.resume_min_remaining_seconds,
            policy.completion_threshold,
            i64::try_from(limit).unwrap_or(i64::MAX)
        )
        .fetch_all(self.pool())
        .await?;
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let label =
                format!("S{:02}E{:02}", row.season_number, row.episode_number);
            let (action_hint, subtitle) = if row.is_resume {
                let subtitle =
                    Self::format_remaining_label(row.duration - row.position)
                        .map_or_else(
                            || format!("Resume {label}"),
                            |remaining| {
                                format!("Resume {label} • {remaining} left")
                            },
                        );
                (ContinueWatchingActionHint::Resume, subtitle)
            } else {
                (
                    ContinueWatchingActionHint::NextEpisode,
                    format!("Next up: {label}"),
                )
            };
            items.push(SeriesContinueWatchingItem {
                series_id: row.series_id,
                library_id: LibraryId(row.library_id),
                action_episode_id: Some(row.episode_id),
                action_hint,
                position: row.position,
                duration: row.duration,
                last_watched: row.last_watched,
                title: Some(row.title),
                subtitle: Some(subtitle),
                poster_iid: row.poster_iid,
            });
        }
        Self::sort_series_continue_watching_items(&mut items);
        let mut counts = HashMap::new();
        items.retain(|item| {
            let count = counts.entry(item.library_id).or_insert(0usize);
            *count += 1;
            *count <= limit
        });
        Ok(items)
    }
}

fn compare_series_continue_titles(
    a: &SeriesContinueWatchingItem,
    b: &SeriesContinueWatchingItem,
) -> std::cmp::Ordering {
    let a_title = series_continue_title_key(a);
    let b_title = series_continue_title_key(b);

    a_title
        .to_lowercase()
        .cmp(&b_title.to_lowercase())
        .then_with(|| a_title.cmp(b_title))
}

fn series_continue_title_key(item: &SeriesContinueWatchingItem) -> &str {
    item.title.as_deref().unwrap_or("")
}

#[async_trait]
impl WatchStatusRepository for PostgresWatchStatusRepository {
    async fn get_user_watch_state_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
    ) -> Result<UserWatchState> {
        self.ensure_current_corpus(corpus).await?;
        let ids: Vec<Uuid> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        let rows = sqlx::query!(
            r#"SELECT w.media_uuid,w.position,w.duration,w.last_watched,w.ending_file_id
               FROM user_watch_progress w WHERE w.user_id=$1
                 AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision)
                 AND (EXISTS (SELECT FROM media_files f
                      WHERE (f.id=w.media_uuid OR f.media_id=w.media_uuid)
                        AND f.library_id=ANY($2)
                        AND (w.ending_file_id IS NULL OR
                             (w.ending_file_id=f.id AND f.is_available AND f.tombstoned_at IS NULL)))
                   OR EXISTS (SELECT FROM series s WHERE s.id=w.media_uuid AND s.library_id=ANY($2)))
               ORDER BY w.last_watched DESC"#,
            corpus.account_id(),
            &ids
        )
        .fetch_all(self.pool())
        .await?;
        let mut in_progress = HashMap::new();
        for row in rows {
            let media_id = row.media_uuid;
            in_progress.insert(
                media_id,
                InProgressItem {
                    ending_file_id: row.ending_file_id,
                    media_id,
                    position: row.position,
                    duration: row.duration,
                    last_watched: row.last_watched,
                },
            );
        }
        let completed = sqlx::query_scalar!(r#"SELECT w.media_uuid AS "media_uuid!" FROM ferrex.completed_watch_titles w WHERE w.user_id = $1 AND (EXISTS (SELECT 1 FROM media_files f WHERE (f.id = w.media_uuid OR f.media_id = w.media_uuid) AND f.library_id = ANY($2)) OR EXISTS (SELECT 1 FROM series s WHERE s.id = w.media_uuid AND s.library_id = ANY($2)))"#, corpus.account_id(), &ids).fetch_all(self.pool()).await?.into_iter().collect();
        Ok(UserWatchState {
            resume_policy: Self::watch_policy(),
            in_progress,
            completed,
        })
    }

    async fn get_continue_watching_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        limit: usize,
    ) -> Result<Vec<ContinueWatchingItem>> {
        self.ensure_current_corpus(corpus).await?;
        self.continue_for(corpus, limit.min(100)).await
    }

    async fn get_series_watch_status_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        tmdb_series_id: u64,
    ) -> Result<SeriesWatchStatus> {
        let id = i64::try_from(tmdb_series_id)
            .ok()
            .filter(|id| *id > 0)
            .ok_or_else(|| MediaError::NotFound("Series not found".into()))?;
        self.authorized_series_status(corpus, Some(id), None).await
    }

    async fn series_watch_by_id(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        series: Uuid,
    ) -> Result<SeriesWatchStatus> {
        self.authorized_series_status(corpus, None, Some(series))
            .await
    }

    async fn update_watch_progress_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        input: &crate::domain::watch::WatchProgressInput,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        self.update_authorized_progress_on(&mut tx, corpus, input)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn update_watch_progress(
        &self,
        user_id: Uuid,
        progress: &UpdateProgressRequest,
    ) -> Result<()> {
        let mut tx = self.pool().begin().await.map_err(|e| {
            MediaError::Internal(format!("Failed to start transaction: {}", e))
        })?;
        self.update_watch_progress_in_transaction(&mut tx, user_id, progress)
            .await?;
        tx.commit().await.map_err(|e| {
            MediaError::Internal(format!("Failed to commit transaction: {}", e))
        })?;
        Ok(())
    }

    async fn get_user_watch_state(
        &self,
        user_id: Uuid,
    ) -> Result<UserWatchState> {
        // Get in-progress items
        let progress_rows = sqlx::query!(
            r#"
            SELECT media_uuid, position, duration, last_watched, ending_file_id
            FROM user_watch_progress
            WHERE user_id = $1
              AND ferrex.watch_source_current(ending_file_id,ending_source_revision)
            ORDER BY last_watched DESC
            "#,
            user_id
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to get watch progress: {}", e))
        })?;

        let mut in_progress = HashMap::new();
        for row in progress_rows {
            in_progress.insert(
                row.media_uuid,
                InProgressItem {
                    ending_file_id: row.ending_file_id,
                    media_id: row.media_uuid,
                    position: row.position,
                    duration: row.duration,
                    last_watched: row.last_watched,
                },
            );
        }

        // Get completed items
        let completed_rows = sqlx::query!(
            r#"
            SELECT media_uuid AS "media_uuid!"
            FROM ferrex.completed_watch_titles
            WHERE user_id = $1
            "#,
            user_id
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to get completed media: {}",
                e
            ))
        })?;

        let mut completed = HashSet::new();
        for row in completed_rows {
            completed.insert(row.media_uuid);
        }

        info!(
            "User {} has {} in-progress and {} completed items",
            user_id,
            in_progress.len(),
            completed.len()
        );

        Ok(UserWatchState {
            resume_policy: Self::watch_policy(),
            in_progress,
            completed,
        })
    }

    async fn get_continue_watching(
        &self,
        user_id: Uuid,
        limit: usize,
    ) -> Result<Vec<ContinueWatchingItem>> {
        use crate::database::repository_ports::content_access::ContentAccessRepository;
        // Compatibility callers pass an account instead of a corpus. Resolve
        // it here, then use the same UUID-based projections as Home.
        let corpus =
            super::content_access::PostgresContentAccessRepository::new(
                self.pool.clone(),
            )
            .resolve_corpus(user_id)
            .await?;
        self.continue_for(&corpus, limit).await
    }

    async fn get_library_series_continue_watching(
        &self,
        user_id: Uuid,
        library_id: LibraryId,
        limit: usize,
    ) -> Result<Vec<SeriesContinueWatchingItem>> {
        self.series_for_libraries(
            user_id,
            &[library_id.to_uuid()],
            limit,
            &Self::watch_policy(),
        )
        .await
    }

    async fn list_library_series_ids_with_meaningful_watch_state(
        &self,
        user_id: Uuid,
        library_id: LibraryId,
    ) -> Result<Vec<Uuid>> {
        let policy = Self::watch_policy();
        let rows = sqlx::query!(
            r#"
            SELECT DISTINCT watched.series_id AS "series_id!"
            FROM (
                SELECT s.id AS series_id
                FROM series s
                JOIN episode_references er
                    ON er.series_id = s.id
                JOIN user_episode_state ues
                    ON ues.tmdb_series_id = er.tmdb_series_id
                   AND ues.season_number = er.season_number
                   AND ues.episode_number = er.episode_number
                WHERE ues.user_id = $1
                  AND s.library_id = $2
                  AND (ues.ending_file_id IS NULL OR ues.ending_file_id=er.file_id)
                  AND ferrex.watch_source_current(ues.ending_file_id,ues.ending_source_revision)
                  AND (
                        ues.is_completed
                     OR (ues.ending_file_id IS NULL AND ues.duration > 0 AND (ues.position / ues.duration) >= $3)
                     OR ferrex.can_resume_watch(ues.position,ues.duration,ues.ending_file_id IS NOT NULL,$4,$5,$6,$3)
                  )

                UNION

                SELECT s.id AS series_id
                FROM series s
                JOIN episode_references er
                    ON er.series_id = s.id
                JOIN user_watch_progress uwp
                    ON uwp.media_uuid = er.id
                WHERE uwp.user_id = $1
                  AND s.library_id = $2
                  AND uwp.media_type = $7
                  AND uwp.duration > 0
                  AND (uwp.ending_file_id IS NULL OR uwp.ending_file_id=er.file_id)
                  AND ferrex.watch_source_current(uwp.ending_file_id,uwp.ending_source_revision)
                  AND (
                        (uwp.ending_file_id IS NULL AND (uwp.position / uwp.duration) >= $3)
                     OR ferrex.can_resume_watch(uwp.position,uwp.duration,uwp.ending_file_id IS NOT NULL,$4,$5,$6,$3)
                  )

                UNION

                SELECT s.id AS series_id
                FROM series s
                JOIN episode_references er
                    ON er.series_id = s.id
                JOIN ferrex.completed_watch_titles ucm
                    ON ucm.media_uuid = er.id
                WHERE ucm.user_id = $1
                  AND s.library_id = $2
                  AND ucm.media_type = $7
            ) watched
            ORDER BY watched.series_id
            "#,
            user_id,
            library_id.to_uuid(),
            policy.completion_threshold,
            policy.resume_min_position_seconds,
            policy.resume_min_progress_ratio,
            policy.resume_min_remaining_seconds,
            VideoMediaType::Episode as i16
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to list library series watch-state ids: {}",
                e
            ))
        })?;

        Ok(rows.into_iter().map(|row| row.series_id).collect())
    }

    async fn clear_watch_progress(
        &self,
        user_id: Uuid,
        media_id: &Uuid,
    ) -> Result<()> {
        let episode_key =
            self.resolve_episode_key_for_media_id(*media_id).await?;
        let mut tx = self.pool().begin().await.map_err(|e| {
            MediaError::Internal(format!("Failed to start transaction: {}", e))
        })?;
        Self::lock_watch_account(&mut tx, user_id).await?;
        let corpus=crate::database::repositories::collections::channel_source::corpus_on(&mut tx,user_id).await?;
        ledger::legacy_raw_on(&mut tx, &corpus, *media_id, None, Some(false))
            .await?;

        // Remove progress rows for the logical media id and stale playback ids.
        let progress_result = sqlx::query!(
            r#"
            DELETE FROM user_watch_progress
            WHERE user_id = $1
              AND (
                  media_uuid = $2
                  OR media_uuid IN (
                      SELECT id FROM media_files WHERE media_id = $2
                  )
              )
            "#,
            user_id,
            *media_id,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear watch progress: {}",
                e
            ))
        })?;

        // Remove completed rows for the logical media id and stale playback ids.
        let completed_result = sqlx::query!(
            r#"
            DELETE FROM user_completed_media
            WHERE user_id = $1
              AND (
                  media_uuid = $2
                  OR media_uuid IN (
                      SELECT id FROM media_files WHERE media_id = $2
                  )
              )
            "#,
            user_id,
            *media_id,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear completed status: {}",
                e
            ))
        })?;

        if let Some(key) = episode_key {
            sqlx::query!(
                r#"
                DELETE FROM user_episode_state
                WHERE user_id = $1
                  AND tmdb_series_id = $2
                  AND season_number = $3
                  AND episode_number = $4
                "#,
                user_id,
                key.tmdb_series_id as i64,
                key.season_number as i16,
                key.episode_number as i16,
            )
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to clear episode identity state: {}",
                    e
                ))
            })?;
        }

        tx.commit().await.map_err(|e| {
            MediaError::Internal(format!("Failed to commit transaction: {}", e))
        })?;

        info!(
            "Cleared watch progress for user {} media {}: {} progress, {} completed removed",
            user_id,
            media_id,
            progress_result.rows_affected(),
            completed_result.rows_affected()
        );

        Ok(())
    }

    async fn is_media_completed(
        &self,
        user_id: Uuid,
        media_id: &Uuid,
    ) -> Result<bool> {
        let exists = sqlx::query!(
            r#"
            SELECT EXISTS(
                SELECT 1 FROM ferrex.completed_watch_titles
                WHERE user_id = $1 AND media_uuid = $2
            ) as "exists!"
            "#,
            user_id,
            media_id
        )
        .fetch_one(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to check completion status: {}",
                e
            ))
        })?;

        Ok(exists.exists)
    }

    async fn mark_media_watched(
        &self,
        user_id: Uuid,
        media_id: Uuid,
        media_type: VideoMediaType,
        last_media_uuid: Option<Uuid>,
    ) -> Result<()> {
        let episode_key = if matches!(media_type, VideoMediaType::Episode) {
            let key = self.resolve_episode_key_for_media_id(media_id).await?;
            if key.is_none() && !sqlx::query_scalar!(r#"SELECT EXISTS (
                SELECT FROM episode_references e JOIN series s ON s.id=e.series_id
                WHERE e.id=$1 AND e.tmdb_series_id IS NULL AND s.local_watch_id IS NOT NULL
            ) AS "local!""#,media_id).fetch_one(self.pool()).await? {
                return Err(MediaError::NotFound("Episode not found".into()));
            }
            key
        } else {
            None
        };
        let now = Utc::now().timestamp_millis();
        let mut tx = self.pool().begin().await.map_err(|e| {
            MediaError::Internal(format!("Failed to start transaction: {}", e))
        })?;
        Self::lock_watch_account(&mut tx, user_id).await?;
        let corpus=crate::database::repositories::collections::channel_source::corpus_on(&mut tx,user_id).await?;
        ledger::legacy_raw_on(
            &mut tx,
            &corpus,
            media_id,
            Some(media_type),
            Some(true),
        )
        .await?;

        sqlx::query!(
            r#"
            DELETE FROM user_watch_progress
            WHERE user_id = $1
              AND (
                  media_uuid = $2
                  OR media_uuid IN (
                      SELECT id FROM media_files WHERE media_id = $2
                  )
              )
            "#,
            user_id,
            media_id,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear in-progress state before mark watched: {}",
                e
            ))
        })?;

        sqlx::query!(
            r#"
            DELETE FROM user_completed_media
            WHERE user_id = $1
              AND media_uuid IN (
                  SELECT id FROM media_files WHERE media_id = $2
              )
            "#,
            user_id,
            media_id,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear stale playback completed state: {}",
                e
            ))
        })?;

        sqlx::query!(
            r#"
            INSERT INTO user_completed_media (user_id, media_uuid, media_type, completed_at)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (user_id, media_uuid)
            DO UPDATE SET
                media_type = EXCLUDED.media_type,
                completed_at = GREATEST(user_completed_media.completed_at, EXCLUDED.completed_at)
            "#,
            user_id,
            media_id,
            media_type as i16,
            now,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to persist completed state: {}",
                e
            ))
        })?;

        if let Some(key) = episode_key {
            sqlx::query!(
                r#"
                INSERT INTO user_episode_state (
                    user_id, tmdb_series_id, season_number, episode_number,
                    position, duration, last_watched, is_completed, last_media_uuid
                ) VALUES ($1,$2,$3,$4,1.0,1.0,$5,true,$6)
                ON CONFLICT (user_id, tmdb_series_id, season_number, episode_number)
                DO UPDATE SET
                    position = EXCLUDED.position,
                    duration = EXCLUDED.duration,
                    last_watched = GREATEST(user_episode_state.last_watched, EXCLUDED.last_watched),
                    is_completed = true,
                    ending_file_id = NULL, ending_source_revision = NULL, reached_credits = NULL,
                    last_media_uuid = COALESCE(EXCLUDED.last_media_uuid, user_episode_state.last_media_uuid)
                "#,
                user_id,
                key.tmdb_series_id as i64,
                key.season_number as i16,
                key.episode_number as i16,
                now,
                last_media_uuid.or(Some(media_id)),
            )
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to upsert explicit episode completed state: {}",
                    e
                ))
            })?;
        }

        tx.commit().await.map_err(|e| {
            MediaError::Internal(format!("Failed to commit transaction: {}", e))
        })?;

        Ok(())
    }

    async fn mark_media_unwatched(
        &self,
        user_id: Uuid,
        media_id: Uuid,
        media_type: VideoMediaType,
    ) -> Result<()> {
        let episode_key = if matches!(media_type, VideoMediaType::Episode) {
            self.resolve_episode_key_for_media_id(media_id).await?
        } else {
            None
        };
        let mut tx = self.pool().begin().await.map_err(|e| {
            MediaError::Internal(format!("Failed to start transaction: {}", e))
        })?;
        Self::lock_watch_account(&mut tx, user_id).await?;
        let corpus=crate::database::repositories::collections::channel_source::corpus_on(&mut tx,user_id).await?;
        ledger::legacy_raw_on(
            &mut tx,
            &corpus,
            media_id,
            Some(media_type),
            Some(false),
        )
        .await?;

        sqlx::query!(
            r#"
            DELETE FROM user_watch_progress
            WHERE user_id = $1
              AND (
                  media_uuid = $2
                  OR media_uuid IN (
                      SELECT id FROM media_files WHERE media_id = $2
                  )
              )
            "#,
            user_id,
            media_id,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear in-progress state: {}",
                e
            ))
        })?;

        sqlx::query!(
            r#"
            DELETE FROM user_completed_media
            WHERE user_id = $1
              AND (
                  media_uuid = $2
                  OR media_uuid IN (
                      SELECT id FROM media_files WHERE media_id = $2
                  )
              )
            "#,
            user_id,
            media_id,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear completed state: {}",
                e
            ))
        })?;

        if let Some(key) = episode_key {
            sqlx::query!(
                r#"
                DELETE FROM user_episode_state
                WHERE user_id = $1 AND tmdb_series_id = $2 AND season_number = $3 AND episode_number = $4
                "#,
                user_id,
                key.tmdb_series_id as i64,
                key.season_number as i16,
                key.episode_number as i16,
            )
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to clear explicit episode state: {}",
                    e
                ))
            })?;
        }

        tx.commit().await.map_err(|e| {
            MediaError::Internal(format!("Failed to commit transaction: {}", e))
        })?;

        Ok(())
    }

    async fn mark_series_watched(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<()> {
        let now = Utc::now().timestamp_millis();
        let mut tx = self.pool().begin().await.map_err(|e| {
            MediaError::Internal(format!("Failed to start transaction: {}", e))
        })?;
        Self::lock_watch_account(&mut tx, user_id).await?;
        let corpus=crate::database::repositories::collections::channel_source::corpus_on(&mut tx,user_id).await?;
        ledger::legacy_series_on(&mut tx, &corpus, tmdb_series_id, true)
            .await?;

        sqlx::query!(
            r#"
            DELETE FROM user_watch_progress
            WHERE user_id = $1
              AND (
                  media_uuid IN (
                      SELECT id FROM episode_references WHERE tmdb_series_id = $2
                  )
                  OR media_uuid IN (
                      SELECT mf.id
                      FROM media_files mf
                      JOIN episode_references er ON er.id = mf.media_id
                      WHERE er.tmdb_series_id = $2
                  )
              )
            "#,
            user_id,
            tmdb_series_id as i64,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear series in-progress state: {}",
                e
            ))
        })?;

        sqlx::query!(
            r#"
            DELETE FROM user_completed_media
            WHERE user_id = $1
              AND media_uuid IN (
                  SELECT mf.id
                  FROM media_files mf
                  JOIN episode_references er ON er.id = mf.media_id
                  WHERE er.tmdb_series_id = $2
              )
            "#,
            user_id,
            tmdb_series_id as i64,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear stale series playback completed rows: {}",
                e
            ))
        })?;

        sqlx::query!(
            r#"
            INSERT INTO user_completed_media (user_id, media_uuid, media_type, completed_at)
            SELECT $1, er.id, $3, $4
            FROM episode_references er
            WHERE er.tmdb_series_id = $2
            ON CONFLICT (user_id, media_uuid)
            DO UPDATE SET
                media_type = EXCLUDED.media_type,
                completed_at = GREATEST(user_completed_media.completed_at, EXCLUDED.completed_at)
            "#,
            user_id,
            tmdb_series_id as i64,
            VideoMediaType::Episode as i16,
            now,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to mark series episodes completed: {}",
                e
            ))
        })?;

        sqlx::query!(
            r#"
            INSERT INTO user_episode_state (
                user_id, tmdb_series_id, season_number, episode_number,
                position, duration, last_watched, is_completed, last_media_uuid
            )
            SELECT
                $1,
                er.tmdb_series_id,
                er.season_number,
                er.episode_number,
                1.0,
                1.0,
                $3,
                true,
                er.id
            FROM episode_references er
            WHERE er.tmdb_series_id = $2
            ON CONFLICT (user_id, tmdb_series_id, season_number, episode_number)
            DO UPDATE SET
                position = EXCLUDED.position,
                duration = EXCLUDED.duration,
                last_watched = GREATEST(user_episode_state.last_watched, EXCLUDED.last_watched),
                is_completed = true,
                ending_file_id = NULL, ending_source_revision = NULL, reached_credits = NULL,
                last_media_uuid = COALESCE(EXCLUDED.last_media_uuid, user_episode_state.last_media_uuid)
            "#,
            user_id,
            tmdb_series_id as i64,
            now,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to mark series identity state completed: {}",
                e
            ))
        })?;

        tx.commit().await.map_err(|e| {
            MediaError::Internal(format!("Failed to commit transaction: {}", e))
        })?;

        Ok(())
    }

    async fn mark_series_unwatched(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<()> {
        let mut tx = self.pool().begin().await.map_err(|e| {
            MediaError::Internal(format!("Failed to start transaction: {}", e))
        })?;
        Self::lock_watch_account(&mut tx, user_id).await?;
        let corpus=crate::database::repositories::collections::channel_source::corpus_on(&mut tx,user_id).await?;
        ledger::legacy_series_on(&mut tx, &corpus, tmdb_series_id, false)
            .await?;

        sqlx::query!(
            r#"
            DELETE FROM user_episode_state
            WHERE user_id = $1 AND tmdb_series_id = $2
            "#,
            user_id,
            tmdb_series_id as i64,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear series episode identity state: {}",
                e
            ))
        })?;

        sqlx::query!(
            r#"
            DELETE FROM user_watch_progress
            WHERE user_id = $1
              AND (
                  media_uuid IN (
                      SELECT id FROM episode_references WHERE tmdb_series_id = $2
                  )
                  OR media_uuid IN (
                      SELECT mf.id
                      FROM media_files mf
                      JOIN episode_references er ON er.id = mf.media_id
                      WHERE er.tmdb_series_id = $2
                  )
              )
            "#,
            user_id,
            tmdb_series_id as i64,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear series in-progress rows: {}",
                e
            ))
        })?;

        sqlx::query!(
            r#"
            DELETE FROM user_completed_media
            WHERE user_id = $1
              AND (
                  media_uuid IN (
                      SELECT id FROM episode_references WHERE tmdb_series_id = $2
                  )
                  OR media_uuid IN (
                      SELECT mf.id
                      FROM media_files mf
                      JOIN episode_references er ON er.id = mf.media_id
                      WHERE er.tmdb_series_id = $2
                  )
              )
            "#,
            user_id,
            tmdb_series_id as i64,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to clear series completed rows: {}",
                e
            ))
        })?;

        tx.commit().await.map_err(|e| {
            MediaError::Internal(format!("Failed to commit transaction: {}", e))
        })?;

        Ok(())
    }

    // ===== Identity-based Episode State =====

    async fn upsert_episode_identity_progress(
        &self,
        user_id: Uuid,
        key: &EpisodeKey,
        position: f32,
        duration: f32,
        last_media_uuid: Option<Uuid>,
    ) -> Result<()> {
        let now = Utc::now().timestamp_millis();
        let is_completed = Self::is_completed_progress(position, duration);
        let mut tx = self.pool().begin().await?;
        Self::lock_watch_account(&mut tx, user_id).await?;
        if Self::protect_bound_progress_on(
            &mut tx,
            user_id,
            ferrex_model::channels::CanonicalMediaKey::Episode {
                provider: ferrex_model::channels::CanonicalProvider::Tmdb,
                series_id: key.tmdb_series_id,
                season_number: key.season_number,
                episode_number: key.episode_number,
            },
            position,
            duration,
        )
        .await?
        {
            tx.commit().await?;
            return Ok(());
        }
        let corpus=crate::database::repositories::collections::channel_source::corpus_on(&mut tx,user_id).await?;
        ledger::legacy_episode_on(
            &mut tx,
            &corpus,
            key,
            is_completed.then_some(true),
        )
        .await?;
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
                ending_file_id = NULL, ending_source_revision = NULL, reached_credits = NULL,
                last_media_uuid = COALESCE(EXCLUDED.last_media_uuid, user_episode_state.last_media_uuid)
            "#,
            user_id,
            key.tmdb_series_id as i64,
            key.season_number as i16,
            key.episode_number as i16,
            position,
            duration,
            now,
            is_completed,
            last_media_uuid
        )
            .execute(&mut *tx)
            .await
            .map_err(|e| MediaError::Internal(format!("Failed to upsert episode identity: {}", e)))?;

        tx.commit().await?;
        Ok(())
    }

    async fn get_series_watch_status(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<SeriesWatchStatus> {
        use std::collections::HashMap;

        // Fetch catalog of episodes for this series
        let rows = sqlx::query!(
            r#"
            SELECT season_number, episode_number
            FROM episode_metadata
            WHERE series_tmdb_id = $1
            GROUP BY season_number, episode_number
            ORDER BY season_number, episode_number
            "#,
            tmdb_series_id as i64
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!("Failed to list episodes: {}", e))
        })?;

        // Fetch user state for this series
        let state = sqlx::query!(
            r#"
            SELECT v.season_number AS "season_number!",v.episode_number AS "episode_number!",
                   v.position AS "position!",v.duration AS "duration!",v.is_completed AS "is_completed!",
                   coalesce(w.last_watched,v.last_watched) AS "last_watched!",v.last_media_uuid,
                   coalesce(w.is_completed,false) AS "finished_here!",w.ending_file_id IS NOT NULL AS "mapped!",
                   EXISTS (SELECT FROM ferrex.displaced_episodes($1,ferrex.content_library_ids($1),$2) d
                        WHERE d.season_number=w.season_number AND d.episode_number=w.episode_number
                          AND d.stopped_at=w.last_watched) AS "displaced!"
            FROM ferrex.visible_episode_state v
            LEFT JOIN user_episode_state w USING(user_id,tmdb_series_id,season_number,episode_number)
            WHERE v.user_id = $1 AND v.tmdb_series_id = $2
              AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision)
            "#,
            user_id,
            tmdb_series_id as i64
        )
            .fetch_all(self.pool())
            .await
            .map_err(|e| MediaError::Internal(format!("Failed to fetch user episode state: {}", e)))?;

        let mut seasons: HashMap<u16, SeasonWatchStatus> = HashMap::new();
        let mut total = 0u32;
        let mut watched = 0u32;
        let mut in_progress = 0u32;

        // Index user state
        let state_map: HashMap<_, _> = state
            .into_iter()
            .map(|row| ((row.season_number, row.episode_number), row))
            .collect();

        // Determine next episode
        let mut best_in_progress: Option<(i64, EpisodeKey, Option<Uuid>)> =
            None;
        let mut first_unwatched: Option<EpisodeKey> = None;

        for r in rows.into_iter() {
            if let (Some(s), Some(e)) = (r.season_number, r.episode_number) {
                let s = s as u16;
                let e = e as u16;

                let key = EpisodeKey {
                    tmdb_series_id,
                    season_number: s,
                    episode_number: e,
                };
                total += 1;

                let entry =
                    seasons.entry(s).or_insert_with(|| SeasonWatchStatus {
                        key: SeasonKey {
                            tmdb_series_id,
                            season_number: s,
                        },
                        total: 0,
                        watched: 0,
                        in_progress: 0,
                        is_completed: false,
                        episodes: HashMap::new(),
                    });
                entry.total += 1;

                if let Some(row) = state_map.get(&(s as i16, e as i16)) {
                    let (pos, dur) = (row.position, row.duration);
                    let (last, last_media_uuid) =
                        (row.last_watched, row.last_media_uuid);
                    // A reviewed link can share the watched badge while the
                    // viewer still has a real stop on this particular file.
                    if !row.finished_here
                        && !row.displaced
                        && Self::is_resume_eligible(
                            &Self::watch_policy(),
                            pos,
                            dur,
                            row.mapped,
                        )
                        && best_in_progress
                            .map(|(best_last, _, _)| best_last)
                            .unwrap_or(0)
                            < last
                    {
                        best_in_progress = Some((last, key, last_media_uuid));
                    }
                    if row.is_completed
                        || (!row.finished_here
                            && !row.mapped
                            && Self::is_completed_progress(pos, dur))
                    {
                        entry.episodes.insert(e, EpisodeStatus::Completed);
                        watched += 1;
                        entry.watched += 1;
                    } else if !row.finished_here && pos > 0.0 && dur > 0.0 {
                        let prog = (pos / dur).clamp(0.0, 1.0);
                        entry.episodes.insert(
                            e,
                            EpisodeStatus::InProgress { progress: prog },
                        );
                        in_progress += 1;
                        entry.in_progress += 1;
                    } else {
                        entry.episodes.insert(e, EpisodeStatus::Unwatched);
                        if first_unwatched.is_none() {
                            first_unwatched = Some(key);
                        }
                    }
                } else {
                    entry.episodes.insert(e, EpisodeStatus::Unwatched);
                    if first_unwatched.is_none() {
                        first_unwatched = Some(key);
                    }
                }
            } else {
                continue;
            }
        }

        // mark season completions
        for season in seasons.values_mut() {
            season.is_completed =
                season.watched == season.total && season.total > 0;
        }

        // Decide next_episode
        let next_episode = if let Some((_, key, last_media)) = best_in_progress
        {
            let playable_media_id = if let Some(id) = last_media {
                Some(id)
            } else {
                self.lookup_playable_episode(&key).await?
            };
            Some(NextEpisode {
                key,
                playable_media_id,
                reason: NextReason::ResumeInProgress,
            })
        } else if let Some(key) = first_unwatched {
            let playable_media_id = self.lookup_playable_episode(&key).await?;
            Some(NextEpisode {
                key,
                playable_media_id,
                reason: NextReason::FirstUnwatched,
            })
        } else {
            None
        };

        Ok(SeriesWatchStatus {
            series_id: None,
            tmdb_series_id,
            total_episodes: total,
            watched,
            in_progress,
            seasons,
            next_episode,
        })
    }

    async fn get_season_watch_status(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
        season_number: u16,
    ) -> Result<SeasonWatchStatus> {
        use std::collections::HashMap;

        let rows = sqlx::query!(
            r#"
            SELECT episode_number
            FROM episode_metadata
            WHERE series_tmdb_id = $1 AND season_number = $2
            GROUP BY episode_number
            ORDER BY episode_number
            "#,
            tmdb_series_id as i64,
            season_number as i16
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to list episodes for season: {}",
                e
            ))
        })?;

        let state = sqlx::query!(
            r#"
            SELECT v.episode_number AS "episode_number!",v.position AS "position!",
                   v.duration AS "duration!",v.is_completed AS "is_completed!",
                   coalesce(w.is_completed,false) AS "finished_here!",w.ending_file_id
            FROM ferrex.visible_episode_state v
            LEFT JOIN user_episode_state w USING(user_id,tmdb_series_id,season_number,episode_number)
            WHERE v.user_id = $1 AND v.tmdb_series_id = $2 AND v.season_number = $3
              AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision)
            "#,
            user_id,
            tmdb_series_id as i64,
            season_number as i16
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to fetch season user state: {}",
                e
            ))
        })?;

        let mut episodes = HashMap::new();
        let mut total = 0u32;
        let mut watched = 0u32;
        let mut in_prog = 0u32;
        let state_map: HashMap<_, _> =
            state.into_iter().map(|r| (r.episode_number, r)).collect();

        for r in rows.into_iter() {
            total += 1;
            if let Some(ep_no) = r.episode_number {
                let ep_no = ep_no as i16;
                if let Some(row) = state_map.get(&ep_no) {
                    let (pos, dur) = (row.position, row.duration);
                    if row.is_completed
                        || (!row.finished_here
                            && row.ending_file_id.is_none()
                            && Self::is_completed_progress(pos, dur))
                    {
                        episodes.insert(ep_no as u16, EpisodeStatus::Completed);
                        watched += 1;
                    } else if !row.finished_here && pos > 0.0 && dur > 0.0 {
                        let prog = (pos / dur).clamp(0.0, 1.0);
                        episodes.insert(
                            ep_no as u16,
                            EpisodeStatus::InProgress { progress: prog },
                        );
                        in_prog += 1;
                    } else {
                        episodes.insert(ep_no as u16, EpisodeStatus::Unwatched);
                    }
                } else {
                    episodes.insert(ep_no as u16, EpisodeStatus::Unwatched);
                }
            } else {
                log::warn!("Missing episode number");
            }
        }

        Ok(SeasonWatchStatus {
            key: SeasonKey {
                tmdb_series_id,
                season_number,
            },
            total,
            watched,
            in_progress: in_prog,
            is_completed: watched == total && total > 0,
            episodes,
        })
    }

    async fn get_next_episode(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
    ) -> Result<Option<NextEpisode>> {
        let policy = Self::watch_policy();

        // Rank only the viewer's actual stops. A watched mark from
        // another edition can skip an episode in Next Up but can neither
        // supply a position nor suppress a stop on this one.
        if let Some(row) = sqlx::query!(
            r#"
            SELECT
                season_number AS "season_number!",
                episode_number AS "episode_number!",
                last_media_uuid
            FROM user_episode_state w
            WHERE user_id = $1
              AND tmdb_series_id = $2
              AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision)
              AND NOT is_completed
              AND ferrex.can_resume_watch(position,duration,ending_file_id IS NOT NULL,$3,$4,$5,$6)
              AND NOT EXISTS (SELECT FROM ferrex.displaced_episodes($1,ferrex.content_library_ids($1),$2) d
                   WHERE d.season_number=w.season_number AND d.episode_number=w.episode_number
                     AND d.stopped_at=w.last_watched)
            ORDER BY last_watched DESC
            LIMIT 1
            "#,
            user_id,
            tmdb_series_id as i64,
            policy.resume_min_position_seconds,
            policy.resume_min_progress_ratio,
            policy.resume_min_remaining_seconds,
            policy.completion_threshold
        )
        .fetch_optional(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to query in-progress next episode: {}",
                e
            ))
        })? {
            let key = EpisodeKey {
                tmdb_series_id,
                season_number: row.season_number as u16,
                episode_number: row.episode_number as u16,
            };
            let playable_media_id = if let Some(id) = row.last_media_uuid {
                Some(id)
            } else {
                self.lookup_playable_episode(&key).await?
            };
            return Ok(Some(NextEpisode {
                key,
                playable_media_id,
                reason: NextReason::ResumeInProgress,
            }));
        }

        // Else first unwatched from the known playable catalog.
        if let Some(row) = sqlx::query!(
            r#"
            SELECT
                er.season_number AS "season_number!",
                er.episode_number AS "episode_number!"
            FROM episode_references er
            LEFT JOIN ferrex.visible_episode_state ues
                ON ues.user_id = $1
               AND ues.tmdb_series_id = er.tmdb_series_id
               AND ues.season_number = er.season_number
               AND ues.episode_number = er.episode_number
            LEFT JOIN ferrex.profile_ranks($1) ranked ON ranked.id=er.id
            WHERE er.tmdb_series_id = $2
              AND coalesce(ranked.included,er.season_number>0)
              AND (ues.is_completed IS NULL OR ues.is_completed = false)
              AND NOT EXISTS (SELECT FROM ferrex.displaced_episodes($1,NULL,$2) d
                  WHERE d.series_id=er.series_id AND d.season_number=er.season_number
                    AND d.episode_number=er.episode_number)
            ORDER BY ranked.priority NULLS LAST, er.season_number ASC,
                     er.episode_number ASC,
                     er.discovered_at ASC,
                     er.id ASC
            LIMIT 1
            "#,
            user_id,
            tmdb_series_id as i64
        )
        .fetch_optional(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to query first unwatched episode: {}",
                e
            ))
        })? {
            let key = EpisodeKey {
                tmdb_series_id,
                season_number: row.season_number as u16,
                episode_number: row.episode_number as u16,
            };
            let playable_media_id = self.lookup_playable_episode(&key).await?;
            return Ok(Some(NextEpisode {
                key,
                playable_media_id,
                reason: NextReason::FirstUnwatched,
            }));
        }

        Ok(None)
    }

    async fn mark_episode_completed(
        &self,
        user_id: Uuid,
        key: &EpisodeKey,
    ) -> Result<()> {
        let now = Utc::now().timestamp_millis();
        let mut tx = self.pool().begin().await?;
        Self::lock_watch_account(&mut tx, user_id).await?;
        let corpus=crate::database::repositories::collections::channel_source::corpus_on(&mut tx,user_id).await?;
        ledger::legacy_episode_on(&mut tx, &corpus, key, Some(true)).await?;
        sqlx::query!(
            r#"
            INSERT INTO user_episode_state (
                user_id, tmdb_series_id, season_number, episode_number,
                position, duration, last_watched, is_completed
            ) VALUES ($1,$2,$3,$4,1.0,1.0,$5,true)
            ON CONFLICT (user_id, tmdb_series_id, season_number, episode_number)
            DO UPDATE SET is_completed = true, ending_file_id=NULL, ending_source_revision=NULL, reached_credits=NULL, last_watched = GREATEST(user_episode_state.last_watched, EXCLUDED.last_watched)
            "#,
            user_id,
            key.tmdb_series_id as i64,
            key.season_number as i16,
            key.episode_number as i16,
            now
        )
            .execute(&mut *tx)
            .await
            .map_err(|e| MediaError::Internal(format!("Failed to mark episode completed: {}", e)))?;
        tx.commit().await?;
        Ok(())
    }

    async fn clear_episode_state(
        &self,
        user_id: Uuid,
        key: &EpisodeKey,
    ) -> Result<()> {
        let mut tx = self.pool().begin().await?;
        Self::lock_watch_account(&mut tx, user_id).await?;
        let corpus=crate::database::repositories::collections::channel_source::corpus_on(&mut tx,user_id).await?;
        ledger::legacy_episode_on(&mut tx, &corpus, key, Some(false)).await?;
        sqlx::query!(
            r#"
            DELETE FROM user_episode_state
            WHERE user_id = $1 AND tmdb_series_id = $2 AND season_number = $3 AND episode_number = $4
            "#,
            user_id,
            key.tmdb_series_id as i64,
            key.season_number as i16,
            key.episode_number as i16
        )
            .execute(&mut *tx)
            .await
            .map_err(|e| MediaError::Internal(format!("Failed to clear episode state: {}", e)))?;
        tx.commit().await?;
        Ok(())
    }
}

impl PostgresWatchStatusRepository {
    async fn authorized_series_status(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        provider_id: Option<i64>,
        exact_series: Option<Uuid>,
    ) -> Result<SeriesWatchStatus> {
        use crate::domain::watch::{
            EpisodeStatus, NextEpisode, NextReason, SeasonKey,
        };
        self.ensure_current_corpus(corpus).await?;
        let ids: Vec<Uuid> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        // Only available episode references participate in counts and next-up;
        // hidden copies of the same TMDB identity cannot expand this catalog.
        let rows = sqlx::query_file_as!(
            AuthorizedEpisodeStatusRow,
            "src/database/repositories/watch_status/available_episodes.sql",
            corpus.account_id(),
            provider_id,
            &ids,
            exact_series
        )
        .fetch_all(self.pool())
        .await?;
        if rows.is_empty() {
            return Err(MediaError::NotFound("Series not found".into()));
        }
        // The response retains the legacy wire convention. The URL and
        // playable_media_id, never zero, identify the local series and target.
        let tmdb_series_id = rows[0].tmdb_series_id.unwrap_or_default() as u64;
        let mut result = SeriesWatchStatus {
            series_id: exact_series,
            tmdb_series_id,
            total_episodes: 0,
            watched: 0,
            in_progress: 0,
            seasons: HashMap::new(),
            next_episode: None,
        };
        let policy = Self::watch_policy();
        let mut latest_resume = None;
        for row in rows {
            let season_number = row.season_number as u16;
            let episode_number = row.episode_number as u16;
            let position: f32 = row.position;
            let duration: f32 = row.duration;
            let completed: bool = row.is_completed;
            let progress = if duration > 0.0 {
                (position / duration).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let resumable = !row.finished_here
                && Self::is_resume_eligible(
                    &policy, position, duration, row.mapped,
                );
            let status = if completed {
                EpisodeStatus::Completed
            } else if resumable {
                EpisodeStatus::InProgress { progress }
            } else {
                EpisodeStatus::Unwatched
            };
            let season =
                result.seasons.entry(season_number).or_insert_with(|| {
                    SeasonWatchStatus {
                        key: SeasonKey {
                            tmdb_series_id,
                            season_number,
                        },
                        total: 0,
                        watched: 0,
                        in_progress: 0,
                        is_completed: false,
                        episodes: HashMap::new(),
                    }
                });
            season.total += 1;
            if row.included {
                result.total_episodes += 1;
            }
            if completed {
                season.watched += 1;
                if row.included {
                    result.watched += 1;
                }
            } else if matches!(status, EpisodeStatus::InProgress { .. }) {
                season.in_progress += 1;
                if row.included {
                    result.in_progress += 1;
                }
            }
            season.episodes.insert(episode_number, status);
            season.is_completed = season.total == season.watched;
            if (!completed || resumable) && row.included && !row.displaced {
                let reason = if resumable {
                    NextReason::ResumeInProgress
                } else {
                    NextReason::FirstUnwatched
                };
                let replace = result.next_episode.is_none()
                    || (reason == NextReason::ResumeInProgress
                        && latest_resume
                            .is_none_or(|last| row.last_watched > last));
                if replace {
                    if reason == NextReason::ResumeInProgress {
                        latest_resume = Some(row.last_watched);
                    }
                    result.next_episode = Some(NextEpisode {
                        key: EpisodeKey {
                            tmdb_series_id,
                            season_number,
                            episode_number,
                        },
                        playable_media_id: Some(row.id),
                        reason,
                    });
                }
            }
        }
        Ok(result)
    }

    async fn resolve_episode_key_for_media_id(
        &self,
        media_id: Uuid,
    ) -> Result<Option<EpisodeKey>> {
        let row = sqlx::query!(
            r#"
            SELECT
                tmdb_series_id AS "tmdb_series_id!",
                season_number AS "season_number!",
                episode_number AS "episode_number!"
            FROM episode_references
            WHERE id = $1 AND tmdb_series_id IS NOT NULL
            "#,
            media_id
        )
        .fetch_optional(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to resolve episode identity for {}: {}",
                media_id, e
            ))
        })?;

        Ok(row.map(|row| EpisodeKey {
            tmdb_series_id: row.tmdb_series_id as u64,
            season_number: row.season_number as u16,
            episode_number: row.episode_number as u16,
        }))
    }

    async fn lookup_playable_episode(
        &self,
        key: &EpisodeKey,
    ) -> Result<Option<Uuid>> {
        let row = sqlx::query_scalar!(
            r#"
            SELECT id AS "id!" FROM episode_references
            WHERE tmdb_series_id = $1 AND season_number = $2 AND episode_number = $3
            ORDER BY discovered_at ASC, id ASC
            LIMIT 1
            "#,
            key.tmdb_series_id as i64,
            key.season_number as i16,
            key.episode_number as i16
        )
        .fetch_optional(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to resolve playable episode: {}",
                e
            ))
        })?;

        Ok(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series_continue_item(
        series_id: Uuid,
        title: &str,
        last_watched: i64,
    ) -> SeriesContinueWatchingItem {
        SeriesContinueWatchingItem {
            series_id,
            library_id: LibraryId(Uuid::from_u128(1)),
            action_episode_id: Some(Uuid::from_u128(100)),
            action_hint: ContinueWatchingActionHint::Resume,
            position: 120.0,
            duration: 1_200.0,
            last_watched,
            title: Some(title.to_string()),
            subtitle: Some("Resume S01E01".to_string()),
            poster_iid: None,
        }
    }

    #[test]
    fn library_series_continue_items_sort_by_activity_title_and_series_id() {
        let alpha_late = Uuid::from_u128(30);
        let beta = Uuid::from_u128(20);
        let alpha_tie_low_id = Uuid::from_u128(10);
        let mut items = vec![
            series_continue_item(beta, "Beta", 100),
            series_continue_item(alpha_late, "Alpha", 200),
            series_continue_item(alpha_tie_low_id, "Alpha", 200),
        ];

        PostgresWatchStatusRepository::sort_series_continue_watching_items(
            &mut items,
        );

        assert_eq!(
            items.iter().map(|item| item.series_id).collect::<Vec<_>>(),
            vec![alpha_tie_low_id, alpha_late, beta]
        );
    }

    #[test]
    fn remaining_label_rolls_sixty_minutes_into_hours() {
        let label = PostgresWatchStatusRepository::format_remaining_label;

        assert_eq!(label(7_170.0).as_deref(), Some("2h"));
        assert_eq!(label(3_599.0).as_deref(), Some("1h"));
        assert_eq!(label(3_661.0).as_deref(), Some("1h 2m"));
        assert_eq!(label(59.0).as_deref(), Some("59s"));
        assert_eq!(label(600.0).as_deref(), Some("10m"));
    }
}
