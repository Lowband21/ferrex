mod bulk;
pub(crate) mod ledger;
mod progress;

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
    id: Uuid,
    season_number: i16,
    episode_number: i16,
    position: f32,
    duration: f32,
    is_completed: bool,
}

#[derive(Clone, Debug)]
pub struct PostgresWatchStatusRepository {
    pool: PgPool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LibrarySeriesContinueRow {
    series_id: Uuid,
    tmdb_series_id: u64,
    last_watched: i64,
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

    fn is_resume_eligible(position: f32, duration: f32) -> bool {
        Self::watch_policy().is_resume_eligible(position, duration)
    }

    fn format_episode_label(key: &EpisodeKey) -> String {
        format!("S{:02}E{:02}", key.season_number, key.episode_number)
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

    async fn load_movie_continue_watching_metadata(
        &self,
        media_id: Uuid,
    ) -> Result<Option<(Uuid, String, Option<Uuid>)>> {
        let row = sqlx::query!(
            r#"
            SELECT
                mr.id AS "logical_media_id!",
                mr.title AS "title!",
                mm.primary_poster_image_id AS "poster_iid?"
            FROM movie_references mr
            LEFT JOIN movie_metadata mm
                ON mm.movie_id = mr.id
            WHERE mr.id = $1

            UNION ALL

            SELECT
                mr.id AS "logical_media_id!",
                mr.title AS "title!",
                mm.primary_poster_image_id AS "poster_iid?"
            FROM media_files mf
            JOIN movie_references mr
                ON mr.id = mf.media_id
            LEFT JOIN movie_metadata mm
                ON mm.movie_id = mr.id
            WHERE mf.id = $1 AND mf.media_type = 'movie'
            LIMIT 1
            "#,
            media_id
        )
        .fetch_optional(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to load movie continue-watching metadata: {}",
                e
            ))
        })?;

        Ok(row.map(|row| (row.logical_media_id, row.title, row.poster_iid)))
    }

    async fn build_series_continue_watching_item(
        &self,
        user_id: Uuid,
        tmdb_series_id: u64,
        last_watched: i64,
    ) -> Result<Option<ContinueWatchingItem>> {
        let policy = Self::watch_policy();
        if let Some(row) = sqlx::query!(
            r#"
            SELECT
                er.id AS "media_id!",
                er.series_id AS "card_media_id!",
                ues.season_number AS "season_number!",
                ues.episode_number AS "episode_number!",
                ues.position AS "position!",
                ues.duration AS "duration!",
                COALESCE(sm.name, s.title) AS "title!",
                sm.primary_poster_image_id AS "poster_iid?"
            FROM user_episode_state ues
            JOIN episode_references er
                ON er.tmdb_series_id = ues.tmdb_series_id
               AND er.season_number = ues.season_number
               AND er.episode_number = ues.episode_number
            JOIN series s
                ON s.id = er.series_id
            LEFT JOIN series_metadata sm
                ON sm.series_id = er.series_id
            WHERE ues.user_id = $1
              AND ues.tmdb_series_id = $2
              AND ues.position >= $3
              AND ues.duration > 0
              AND (ues.position / ues.duration) >= $4
              AND (ues.duration - ues.position) >= $5
              AND ues.is_completed = false
              AND (ues.position / ues.duration) < $6
            ORDER BY ues.last_watched DESC, er.discovered_at ASC, er.id ASC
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
                "Failed to resolve series resume target: {}",
                e
            ))
        })? {
            let media_id = row.media_id;
            let card_media_id = row.card_media_id;
            let season_number = row.season_number as u16;
            let episode_number = row.episode_number as u16;
            let position = row.position;
            let duration = row.duration;
            let title = row.title;
            let poster_iid = row.poster_iid;
            let key = EpisodeKey {
                tmdb_series_id,
                season_number,
                episode_number,
            };
            let label = Self::format_episode_label(&key);
            let subtitle = Self::format_remaining_label(duration - position)
                .map(|remaining| format!("Resume {label} • {remaining} left"))
                .or_else(|| Some(format!("Resume {label}")));

            return Ok(Some(ContinueWatchingItem {
                media_id,
                media_type: VideoMediaType::Series,
                card_media_id,
                action_target: Self::episode_action(media_id),
                action_hint: ContinueWatchingActionHint::Resume,
                position,
                duration,
                last_watched,
                title,
                subtitle,
                poster_iid,
            }));
        }

        let has_completed = sqlx::query_scalar!(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM user_episode_state
                WHERE user_id = $1
                  AND tmdb_series_id = $2
                  AND is_completed = true
            ) AS "has_completed!"
            "#,
            user_id,
            tmdb_series_id as i64
        )
        .fetch_one(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to inspect completed series history: {}",
                e
            ))
        })?;

        if !has_completed {
            return Ok(None);
        }

        let next_row = sqlx::query!(
            r#"
            SELECT
                er.id AS "media_id!",
                er.series_id AS "card_media_id!",
                er.season_number AS "season_number!",
                er.episode_number AS "episode_number!",
                COALESCE(sm.name, s.title) AS "title!",
                sm.primary_poster_image_id AS "poster_iid?"
            FROM episode_references er
            JOIN series s
                ON s.id = er.series_id
            LEFT JOIN series_metadata sm
                ON sm.series_id = er.series_id
            LEFT JOIN user_episode_state ues
                ON ues.user_id = $1
               AND ues.tmdb_series_id = er.tmdb_series_id
               AND ues.season_number = er.season_number
               AND ues.episode_number = er.episode_number
            WHERE er.tmdb_series_id = $2
              AND er.season_number > 0
              AND (ues.is_completed IS NULL OR ues.is_completed = false)
            ORDER BY er.season_number ASC,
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
                "Failed to resolve series next-episode target: {}",
                e
            ))
        })?;

        let Some(row) = next_row else {
            return Ok(None);
        };

        let media_id = row.media_id;
        let card_media_id = row.card_media_id;
        let season_number = row.season_number as u16;
        let episode_number = row.episode_number as u16;
        let title = row.title;
        let poster_iid = row.poster_iid;
        let key = EpisodeKey {
            tmdb_series_id,
            season_number,
            episode_number,
        };

        Ok(Some(ContinueWatchingItem {
            media_id,
            media_type: VideoMediaType::Series,
            card_media_id,
            action_target: Self::episode_action(media_id),
            action_hint: ContinueWatchingActionHint::NextEpisode,
            position: 0.0,
            duration: 0.0,
            last_watched,
            title,
            subtitle: Some(format!(
                "Next up: {}",
                Self::format_episode_label(&key)
            )),
            poster_iid,
        }))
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

    async fn load_library_series_continue_rows(
        &self,
        user_id: Uuid,
        library_id: LibraryId,
        policy: &WatchResumePolicy,
    ) -> Result<Vec<LibrarySeriesContinueRow>> {
        let rows = sqlx::query!(
            r#"
            SELECT
                s.id AS "series_id!",
                er.tmdb_series_id AS "tmdb_series_id!",
                MAX(ues.last_watched) FILTER (
                    WHERE ues.is_completed = true
                       OR (ues.duration > 0 AND (ues.position / ues.duration) >= $6)
                       OR (
                              ues.position >= $3
                          AND ues.duration > 0
                          AND (ues.position / ues.duration) >= $4
                          AND (ues.duration - ues.position) >= $5
                          AND (ues.position / ues.duration) < $6
                       )
                ) AS "last_watched!",
                COALESCE(sm.name, s.title) AS "title!"
            FROM user_episode_state ues
            JOIN episode_references er
                ON er.tmdb_series_id = ues.tmdb_series_id
               AND er.season_number = ues.season_number
               AND er.episode_number = ues.episode_number
            JOIN series s
                ON s.id = er.series_id
            LEFT JOIN series_metadata sm
                ON sm.series_id = s.id
            WHERE ues.user_id = $1
              AND s.library_id = $2
            GROUP BY s.id, er.tmdb_series_id, COALESCE(sm.name, s.title)
            HAVING MAX(ues.last_watched) FILTER (
                    WHERE ues.is_completed = true
                       OR (ues.duration > 0 AND (ues.position / ues.duration) >= $6)
                       OR (
                              ues.position >= $3
                          AND ues.duration > 0
                          AND (ues.position / ues.duration) >= $4
                          AND (ues.duration - ues.position) >= $5
                          AND (ues.position / ues.duration) < $6
                       )
                ) IS NOT NULL
            ORDER BY "last_watched!" DESC,
                     LOWER(COALESCE(sm.name, s.title)) ASC,
                     s.id ASC
            "#,
            user_id,
            library_id.to_uuid(),
            policy.resume_min_position_seconds,
            policy.resume_min_progress_ratio,
            policy.resume_min_remaining_seconds,
            policy.completion_threshold
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to get library series continue rows: {}",
                e
            ))
        })?;

        Ok(rows
            .into_iter()
            .map(|row| LibrarySeriesContinueRow {
                series_id: row.series_id,
                tmdb_series_id: row.tmdb_series_id as u64,
                last_watched: row.last_watched,
            })
            .collect())
    }

    async fn build_library_series_continue_watching_item(
        &self,
        user_id: Uuid,
        library_id: LibraryId,
        candidate: LibrarySeriesContinueRow,
        policy: &WatchResumePolicy,
    ) -> Result<Option<SeriesContinueWatchingItem>> {
        if let Some(row) = sqlx::query!(
            r#"
            SELECT
                er.id AS "media_id!",
                er.season_number AS "season_number!",
                er.episode_number AS "episode_number!",
                ues.position AS "position!",
                ues.duration AS "duration!",
                COALESCE(sm.name, s.title) AS "title!",
                sm.primary_poster_image_id AS "poster_iid?"
            FROM user_episode_state ues
            JOIN episode_references er
                ON er.tmdb_series_id = ues.tmdb_series_id
               AND er.season_number = ues.season_number
               AND er.episode_number = ues.episode_number
            JOIN series s
                ON s.id = er.series_id
            JOIN media_files f
                ON f.id = er.file_id
               AND f.library_id = s.library_id
               AND f.is_available
               AND f.tombstoned_at IS NULL
            LEFT JOIN series_metadata sm
                ON sm.series_id = s.id
            WHERE ues.user_id = $1
              AND s.library_id = $2
              AND er.series_id = $3
              AND ues.tmdb_series_id = $4
              AND ues.position >= $5
              AND ues.duration > 0
              AND (ues.position / ues.duration) >= $6
              AND (ues.duration - ues.position) >= $7
              AND ues.is_completed = false
              AND (ues.position / ues.duration) < $8
            ORDER BY ues.last_watched DESC, er.discovered_at ASC, er.id ASC
            LIMIT 1
            "#,
            user_id,
            library_id.to_uuid(),
            candidate.series_id,
            candidate.tmdb_series_id as i64,
            policy.resume_min_position_seconds,
            policy.resume_min_progress_ratio,
            policy.resume_min_remaining_seconds,
            policy.completion_threshold
        )
        .fetch_optional(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to resolve library series resume target: {}",
                e
            ))
        })? {
            let media_id = row.media_id;
            let season_number = row.season_number as u16;
            let episode_number = row.episode_number as u16;
            let position = row.position;
            let duration = row.duration;
            let title = row.title;
            let poster_iid = row.poster_iid;
            let key = EpisodeKey {
                tmdb_series_id: candidate.tmdb_series_id,
                season_number,
                episode_number,
            };
            let label = Self::format_episode_label(&key);
            let subtitle = Self::format_remaining_label(duration - position)
                .map(|remaining| format!("Resume {label} • {remaining} left"))
                .or_else(|| Some(format!("Resume {label}")));

            return Ok(Some(SeriesContinueWatchingItem {
                series_id: candidate.series_id,
                library_id,
                action_episode_id: Some(media_id),
                action_hint: ContinueWatchingActionHint::Resume,
                position,
                duration,
                last_watched: candidate.last_watched,
                title: Some(title),
                subtitle,
                poster_iid,
            }));
        }

        let has_completed = sqlx::query_scalar!(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM user_episode_state ues
                JOIN episode_references er
                    ON er.tmdb_series_id = ues.tmdb_series_id
                   AND er.season_number = ues.season_number
                   AND er.episode_number = ues.episode_number
                JOIN series s
                    ON s.id = er.series_id
                WHERE ues.user_id = $1
                  AND s.library_id = $2
                  AND er.series_id = $3
                  AND ues.tmdb_series_id = $4
                  AND ues.is_completed = true
            ) AS "has_completed!"
            "#,
            user_id,
            library_id.to_uuid(),
            candidate.series_id,
            candidate.tmdb_series_id as i64
        )
        .fetch_one(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to inspect library completed series history: {}",
                e
            ))
        })?;

        if !has_completed {
            return Ok(None);
        }

        let next_row = sqlx::query!(
            r#"
            SELECT
                er.id AS "media_id!",
                er.season_number AS "season_number!",
                er.episode_number AS "episode_number!",
                COALESCE(sm.name, s.title) AS "title!",
                sm.primary_poster_image_id AS "poster_iid?"
            FROM episode_references er
            JOIN series s
                ON s.id = er.series_id
            JOIN media_files f
                ON f.id = er.file_id
               AND f.library_id = s.library_id
               AND f.is_available
               AND f.tombstoned_at IS NULL
            LEFT JOIN series_metadata sm
                ON sm.series_id = s.id
            LEFT JOIN user_episode_state ues
                ON ues.user_id = $1
               AND ues.tmdb_series_id = er.tmdb_series_id
               AND ues.season_number = er.season_number
               AND ues.episode_number = er.episode_number
            WHERE s.library_id = $2
              AND er.series_id = $3
              AND er.tmdb_series_id = $4
              AND er.season_number > 0
              AND (ues.is_completed IS NULL OR ues.is_completed = false)
            ORDER BY er.season_number ASC,
                     er.episode_number ASC,
                     er.discovered_at ASC,
                     er.id ASC
            LIMIT 1
            "#,
            user_id,
            library_id.to_uuid(),
            candidate.series_id,
            candidate.tmdb_series_id as i64
        )
        .fetch_optional(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to resolve library series next-episode target: {}",
                e
            ))
        })?;

        let Some(row) = next_row else {
            return Ok(None);
        };

        let media_id = row.media_id;
        let season_number = row.season_number as u16;
        let episode_number = row.episode_number as u16;
        let title = row.title;
        let poster_iid = row.poster_iid;
        let key = EpisodeKey {
            tmdb_series_id: candidate.tmdb_series_id,
            season_number,
            episode_number,
        };

        Ok(Some(SeriesContinueWatchingItem {
            series_id: candidate.series_id,
            library_id,
            action_episode_id: Some(media_id),
            action_hint: ContinueWatchingActionHint::NextEpisode,
            position: 0.0,
            duration: 0.0,
            last_watched: candidate.last_watched,
            title: Some(title),
            subtitle: Some(format!(
                "Next up: {}",
                Self::format_episode_label(&key)
            )),
            poster_iid,
        }))
    }

    /// Builds the library's series continue row, newest activity first.
    ///
    /// Candidates arrive ordered `last_watched DESC` and every built item
    /// carries its candidate's `last_watched`, so build order is already
    /// non-increasing in activity. Once `limit` items exist, any later
    /// candidate with strictly older activity sorts after all of them and
    /// cannot enter the truncated result; candidates tied with the
    /// `limit`-th item are still built because the title/id tie-break below
    /// decides which of them survive.
    async fn library_series_continue_watching(
        &self,
        user_id: Uuid,
        library_id: LibraryId,
        limit: usize,
        policy: &WatchResumePolicy,
        ordinary_series_ids: Option<&HashSet<u64>>,
    ) -> Result<Vec<SeriesContinueWatchingItem>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let candidates = self
            .load_library_series_continue_rows(user_id, library_id, policy)
            .await?;
        let mut items: Vec<SeriesContinueWatchingItem> = Vec::new();

        for candidate in candidates {
            if ordinary_series_ids
                .is_some_and(|ids| !ids.contains(&candidate.tmdb_series_id))
            {
                continue;
            }
            if items.len() >= limit
                && candidate.last_watched < items[limit - 1].last_watched
            {
                break;
            }
            if let Some(item) = self
                .build_library_series_continue_watching_item(
                    user_id, library_id, candidate, policy,
                )
                .await?
            {
                items.push(item);
            }
        }

        Self::sort_series_continue_watching_items(&mut items);
        items.truncate(limit);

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
        let rows = sqlx::query!(r#"SELECT w.media_uuid, w.position, w.duration, w.last_watched FROM user_watch_progress w WHERE w.user_id = $1 AND (EXISTS (SELECT 1 FROM media_files f WHERE (f.id = w.media_uuid OR f.media_id = w.media_uuid) AND f.library_id = ANY($2)) OR EXISTS (SELECT 1 FROM series s WHERE s.id = w.media_uuid AND s.library_id = ANY($2))) ORDER BY w.last_watched DESC"#, corpus.account_id(), &ids).fetch_all(self.pool()).await?;
        let mut in_progress = HashMap::new();
        for row in rows {
            let media_id = row.media_uuid;
            in_progress.insert(
                media_id,
                InProgressItem {
                    media_id,
                    position: row.position,
                    duration: row.duration,
                    last_watched: row.last_watched,
                },
            );
        }
        let completed = sqlx::query_scalar!(r#"SELECT w.media_uuid FROM user_completed_media w WHERE w.user_id = $1 AND (EXISTS (SELECT 1 FROM media_files f WHERE (f.id = w.media_uuid OR f.media_id = w.media_uuid) AND f.library_id = ANY($2)) OR EXISTS (SELECT 1 FROM series s WHERE s.id = w.media_uuid AND s.library_id = ANY($2)))"#, corpus.account_id(), &ids).fetch_all(self.pool()).await?.into_iter().collect();
        Ok(UserWatchState {
            in_progress,
            completed,
        })
    }

    async fn get_continue_watching_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        limit: usize,
        separate_channel_resume: bool,
    ) -> Result<Vec<ContinueWatchingItem>> {
        self.ensure_current_corpus(corpus).await?;
        let policy = Self::watch_policy();
        // Positive acknowledged position/completion survive delivery rebind even
        // with unknown duration and cleared engine counters. Issuance/revision alone
        // cannot prove observation: fresh Begin rows keep position 0 and completion false.
        // Only negotiated Home reads replace channel-only ordinary cards with
        // typed channel resume cards. Legacy/ordinary-only consumers retain the
        // complete listing. Shared completion and
        // Next Up keep their existing projections and selection queries.
        // A series participates when any historical episode has direct or
        // legacy progress, even if its unseen next episode has no viewing yet.
        let ordinary_series_ids: HashSet<u64> = sqlx::query!(
            r#"
            WITH observed_origins AS (
                SELECT canonical_media_key, bool_or(channel_id IS NULL) direct
                FROM watch_viewings
                WHERE owner_id = $1 AND progress_policy = 'ordinary'
                  AND (event_sequence IS NOT NULL OR duration_ms IS NOT NULL OR position_ms > 0 OR completion_recorded)
                GROUP BY canonical_media_key
            )
            SELECT history.tmdb_series_id AS "tmdb_series_id!"
            FROM user_episode_state history
            LEFT JOIN observed_origins o ON o.canonical_media_key = concat(
                'v1:tmdb:episode:', history.tmdb_series_id, ':',
                history.season_number, ':', history.episode_number)
            WHERE history.user_id = $1
            GROUP BY history.tmdb_series_id
            HAVING NOT $2::boolean OR bool_or(coalesce(o.direct, true))
            "#,
            corpus.account_id(),
            separate_channel_resume
        )
        .fetch_all(self.pool())
        .await?
        .into_iter()
        .map(|row| row.tmdb_series_id as u64)
        .collect();
        let ids: Vec<Uuid> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        let rows = sqlx::query!(r#"SELECT mr.id, mr.title, mm.primary_poster_image_id AS "poster_iid?", w.position, w.duration, w.last_watched FROM user_watch_progress w JOIN movie_references mr ON (mr.id = w.media_uuid OR mr.id = (SELECT f.media_id FROM media_files f WHERE f.id = w.media_uuid)) JOIN media_files cf ON cf.id = mr.file_id AND cf.library_id = mr.library_id AND cf.is_available AND cf.tombstoned_at IS NULL LEFT JOIN movie_metadata mm ON mm.movie_id = mr.id AND mm.library_id = mr.library_id AND mm.batch_id = mr.batch_id WHERE w.user_id = $1 AND mr.library_id = ANY($2) AND (
            NOT $3::boolean OR NOT EXISTS (SELECT 1 FROM watch_viewings v WHERE v.owner_id=$1 AND v.channel_id IS NOT NULL AND v.progress_policy = 'ordinary'
                AND (v.event_sequence IS NOT NULL OR v.duration_ms IS NOT NULL OR v.position_ms > 0 OR v.completion_recorded)
                AND v.canonical_media_key=concat('v1:tmdb:movie:',mr.tmdb_id))
            OR EXISTS (SELECT 1 FROM watch_viewings v WHERE v.owner_id=$1 AND v.channel_id IS NULL
                AND (v.event_sequence IS NOT NULL OR v.duration_ms IS NOT NULL OR v.position_ms > 0 OR v.completion_recorded)
                AND v.canonical_media_key=concat('v1:tmdb:movie:',mr.tmdb_id))
        ) ORDER BY w.last_watched DESC"#, corpus.account_id(), &ids, separate_channel_resume).fetch_all(self.pool()).await?;
        let mut items = Vec::new();
        for row in rows {
            let position = row.position;
            let duration = row.duration;
            if !policy.is_resume_eligible(position, duration) {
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
        for library_id in corpus.library_ids() {
            for row in self
                .library_series_continue_watching(
                    corpus.account_id(),
                    *library_id,
                    limit,
                    &policy,
                    separate_channel_resume.then_some(&ordinary_series_ids),
                )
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
        }
        items.sort_by(|a, b| {
            b.last_watched
                .cmp(&a.last_watched)
                .then_with(|| a.card_media_id.cmp(&b.card_media_id))
        });
        items.truncate(limit.min(100));
        Ok(items)
    }

    async fn get_series_watch_status_authorized(
        &self,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        tmdb_series_id: u64,
    ) -> Result<SeriesWatchStatus> {
        use crate::domain::watch::{
            EpisodeStatus, NextEpisode, NextReason, SeasonKey,
        };
        self.ensure_current_corpus(corpus).await?;
        let ids: Vec<Uuid> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        // Only available episode references participate in counts and next-up;
        // hidden copies of the same TMDB identity cannot expand this catalog.
        let rows = sqlx::query_as!(AuthorizedEpisodeStatusRow,r#"SELECT DISTINCT ON (er.season_number, er.episode_number) er.id, er.season_number, er.episode_number, COALESCE(w.position, 0)::real AS "position!", COALESCE(w.duration, 0)::real AS "duration!", COALESCE(w.is_completed, false) AS "is_completed!" FROM episode_references er JOIN series s ON s.id = er.series_id JOIN media_files f ON f.id = er.file_id LEFT JOIN user_episode_state w ON w.user_id = $1 AND w.tmdb_series_id = er.tmdb_series_id AND w.season_number = er.season_number AND w.episode_number = er.episode_number WHERE er.tmdb_series_id = $2 AND s.library_id = ANY($3) AND f.library_id = s.library_id AND (f.media_id=er.id OR EXISTS (SELECT 1 FROM episode_file_memberships m WHERE m.file_id=f.id AND m.episode_id=er.id)) AND f.media_type='episode' AND f.is_available AND er.tmdb_series_id=s.tmdb_id AND er.tmdb_series_id>0 AND er.season_number>=0 AND er.episode_number>=0 ORDER BY er.season_number, er.episode_number, er.id"#,corpus.account_id(),tmdb_series_id as i64,&ids).fetch_all(self.pool()).await?;
        if rows.is_empty() {
            return Err(MediaError::NotFound("Series not found".into()));
        }
        let mut result = SeriesWatchStatus {
            tmdb_series_id,
            total_episodes: 0,
            watched: 0,
            in_progress: 0,
            seasons: HashMap::new(),
            next_episode: None,
        };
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
            let status = if completed {
                EpisodeStatus::Completed
            } else if Self::is_resume_eligible(position, duration) {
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
            if season_number > 0 {
                result.total_episodes += 1;
            }
            if completed {
                season.watched += 1;
                if season_number > 0 {
                    result.watched += 1;
                }
            } else if matches!(status, EpisodeStatus::InProgress { .. }) {
                season.in_progress += 1;
                if season_number > 0 {
                    result.in_progress += 1;
                }
            }
            season.episodes.insert(episode_number, status);
            season.is_completed = season.total == season.watched;
            if !completed && season_number > 0 {
                let reason =
                    if matches!(status, EpisodeStatus::InProgress { .. }) {
                        NextReason::ResumeInProgress
                    } else {
                        NextReason::FirstUnwatched
                    };
                let replace =
                    result.next_episode.as_ref().is_none_or(|current| {
                        current.reason == NextReason::FirstUnwatched
                            && reason == NextReason::ResumeInProgress
                    });
                if replace {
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
            SELECT media_uuid, position, duration, last_watched
            FROM user_watch_progress
            WHERE user_id = $1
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
            SELECT media_uuid
            FROM user_completed_media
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
            in_progress,
            completed,
        })
    }

    async fn get_continue_watching(
        &self,
        user_id: Uuid,
        limit: usize,
    ) -> Result<Vec<ContinueWatchingItem>> {
        let movie_rows = sqlx::query!(
            r#"
            SELECT
                media_uuid AS "media_uuid!",
                position AS "position!",
                duration AS "duration!",
                last_watched AS "last_watched!"
            FROM user_watch_progress
            WHERE user_id = $1 AND media_type = $2
            ORDER BY last_watched DESC
            "#,
            user_id,
            VideoMediaType::Movie as i16
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to get movie continue watching rows: {}",
                e
            ))
        })?;

        let mut items = Vec::new();
        for row in movie_rows {
            let media_id = row.media_uuid;
            let position = row.position;
            let duration = row.duration;
            let last_watched = row.last_watched;

            if !Self::is_resume_eligible(position, duration) {
                continue;
            }

            let Some((logical_media_id, title, poster_iid)) =
                self.load_movie_continue_watching_metadata(media_id).await?
            else {
                continue;
            };

            let subtitle = Self::format_remaining_label(duration - position)
                .map(|remaining| format!("Resume • {remaining} left"));

            items.push(ContinueWatchingItem {
                media_id: logical_media_id,
                media_type: VideoMediaType::Movie,
                card_media_id: logical_media_id,
                action_target: Self::movie_action(logical_media_id),
                action_hint: ContinueWatchingActionHint::Resume,
                position,
                duration,
                last_watched,
                title,
                subtitle,
                poster_iid,
            });
        }

        let series_rows = sqlx::query!(
            r#"
            SELECT
                tmdb_series_id AS "tmdb_series_id!",
                MAX(last_watched) AS "last_watched!"
            FROM user_episode_state
            WHERE user_id = $1
            GROUP BY tmdb_series_id
            ORDER BY MAX(last_watched) DESC
            "#,
            user_id
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| {
            MediaError::Internal(format!(
                "Failed to get series continue watching rows: {}",
                e
            ))
        })?;

        for row in series_rows {
            let tmdb_series_id = row.tmdb_series_id as u64;
            let last_watched = row.last_watched;

            if let Some(item) = self
                .build_series_continue_watching_item(
                    user_id,
                    tmdb_series_id,
                    last_watched,
                )
                .await?
            {
                items.push(item);
            }
        }

        items.sort_by(|a, b| b.last_watched.cmp(&a.last_watched));
        items.truncate(limit);

        Ok(items)
    }

    async fn get_library_series_continue_watching(
        &self,
        user_id: Uuid,
        library_id: LibraryId,
        limit: usize,
    ) -> Result<Vec<SeriesContinueWatchingItem>> {
        self.library_series_continue_watching(
            user_id,
            library_id,
            limit,
            &Self::watch_policy(),
            None,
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
                  AND (
                        ues.is_completed = true
                     OR (ues.duration > 0 AND (ues.position / ues.duration) >= $3)
                     OR (
                            ues.position >= $4
                        AND ues.duration > 0
                        AND (ues.position / ues.duration) >= $5
                        AND (ues.duration - ues.position) >= $6
                        AND (ues.position / ues.duration) < $3
                     )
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
                  AND (
                        (uwp.position / uwp.duration) >= $3
                     OR (
                            uwp.position >= $4
                        AND (uwp.position / uwp.duration) >= $5
                        AND (uwp.duration - uwp.position) >= $6
                        AND (uwp.position / uwp.duration) < $3
                     )
                  )

                UNION

                SELECT s.id AS series_id
                FROM series s
                JOIN episode_references er
                    ON er.series_id = s.id
                JOIN user_completed_media ucm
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
                SELECT 1 FROM user_completed_media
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
            Some(
                self.resolve_episode_key_for_media_id(media_id)
                    .await?
                    .ok_or_else(|| {
                        MediaError::Internal(format!(
                            "Failed to resolve episode identity for {}",
                            media_id
                        ))
                    })?,
            )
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
            SELECT season_number, episode_number, position, duration, is_completed, last_watched, last_media_uuid
            FROM user_episode_state
            WHERE user_id = $1 AND tmdb_series_id = $2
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
        let mut state_map: HashMap<
            (i16, i16),
            (f32, f32, bool, i64, Option<Uuid>),
        > = HashMap::new();
        for r in state.into_iter() {
            state_map.insert(
                (r.season_number, r.episode_number),
                (
                    r.position,
                    r.duration,
                    r.is_completed,
                    r.last_watched,
                    r.last_media_uuid,
                ),
            );
        }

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

                if let Some((pos, dur, done, last, last_media_uuid)) =
                    state_map.get(&(s as i16, e as i16)).copied()
                {
                    if done || Self::is_completed_progress(pos, dur) {
                        entry.episodes.insert(e, EpisodeStatus::Completed);
                        watched += 1;
                        entry.watched += 1;
                    } else if pos > 0.0 && dur > 0.0 {
                        let prog = (pos / dur).clamp(0.0, 1.0);
                        entry.episodes.insert(
                            e,
                            EpisodeStatus::InProgress { progress: prog },
                        );
                        in_progress += 1;
                        entry.in_progress += 1;
                        if Self::is_resume_eligible(pos, dur)
                            && best_in_progress
                                .map(|(best_last, _, _)| best_last)
                                .unwrap_or(0)
                                < last
                        {
                            best_in_progress =
                                Some((last, key, last_media_uuid));
                        }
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
            SELECT episode_number, position, duration, is_completed
            FROM user_episode_state
            WHERE user_id = $1 AND tmdb_series_id = $2 AND season_number = $3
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
        let state_map: HashMap<i16, (f32, f32, bool)> = state
            .into_iter()
            .map(|r| {
                (r.episode_number, (r.position, r.duration, r.is_completed))
            })
            .collect();

        for r in rows.into_iter() {
            total += 1;
            if let Some(ep_no) = r.episode_number {
                let ep_no = ep_no as i16;
                if let Some((pos, dur, done)) = state_map.get(&ep_no).copied() {
                    if done || Self::is_completed_progress(pos, dur) {
                        episodes.insert(ep_no as u16, EpisodeStatus::Completed);
                        watched += 1;
                    } else if pos > 0.0 && dur > 0.0 {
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

        // Prefer latest resume-eligible in-progress episode.
        if let Some(row) = sqlx::query!(
            r#"
            SELECT
                season_number AS "season_number!",
                episode_number AS "episode_number!",
                last_media_uuid
            FROM user_episode_state
            WHERE user_id = $1
              AND tmdb_series_id = $2
              AND position >= $3
              AND duration > 0
              AND (position / duration) >= $4
              AND (duration - position) >= $5
              AND is_completed = false
              AND (position / duration) < $6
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
            LEFT JOIN user_episode_state ues
                ON ues.user_id = $1
               AND ues.tmdb_series_id = er.tmdb_series_id
               AND ues.season_number = er.season_number
               AND ues.episode_number = er.episode_number
            WHERE er.tmdb_series_id = $2
              AND (ues.is_completed IS NULL OR ues.is_completed = false)
            ORDER BY er.season_number ASC,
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
            DO UPDATE SET is_completed = true, last_watched = GREATEST(user_episode_state.last_watched, EXCLUDED.last_watched)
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
            WHERE id = $1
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
