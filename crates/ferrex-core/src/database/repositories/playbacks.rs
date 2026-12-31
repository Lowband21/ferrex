//! How films that were started lately are played, kept so that a restart of
//! the server does not end them, and what each device said it can play.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use ferrex_model::{
    LibraryId,
    playback::{
        conversion::ConversionLimits, device::Device, facts::MediaFacts,
        plan::PlaybackRequest,
    },
};
use ferrex_transcode::{engine::Saved, plan::Plan};
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::Result;

#[derive(Clone, Debug)]
pub struct Playbacks {
    pool: PgPool,
}

#[derive(Debug, Clone, Copy)]
pub struct NewPlayback<'a> {
    pub id: Uuid,
    pub user_id: Uuid,
    pub device_session_id: Option<Uuid>,
    pub media_file_id: Uuid,
    /// The file that plays, if it is not that one.
    pub plays: Option<Uuid>,
    pub request: &'a PlaybackRequest,
    /// `None` when the original is only given a try.
    pub plan: Option<&'a Plan>,
    pub stream: Option<&'a Saved>,
}

/// A converted stream someone was watching.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredStream {
    pub user_id: Uuid,
    pub device_session_id: Option<Uuid>,
    pub media_file_id: Uuid,
    /// The file that it is made from.
    pub plays: Uuid,
    pub path: PathBuf,
    pub stream: Saved,
}

/// A device that has played something.
#[derive(Debug, Clone, PartialEq)]
pub struct KnownDevice {
    pub id: Uuid,
    pub name: String,
    pub platform: Option<String>,
    pub seen_at: DateTime<Utc>,
    pub device: Device,
}

/// Someone who loads a film now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Viewer {
    pub user_id: Uuid,
    pub device_session_id: Option<Uuid>,
    pub media_file_id: Uuid,
}

/// The same in words, with what the server decided for them.
#[derive(Debug, Clone, PartialEq)]
pub struct Watched {
    pub library: LibraryId,
    /// The film or episode, unless the file belongs to nothing yet.
    pub media: Option<Uuid>,
    /// The image behind its title.
    pub backdrop: Option<Uuid>,
    pub user: String,
    pub device: Option<String>,
    pub platform: Option<String>,
    pub title: String,
    /// Where they were in the film when their app last told, in seconds.
    pub position: Option<f64>,
    pub plan: Option<Plan>,
    pub facts: Option<MediaFacts>,
}

impl Playbacks {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn add(&self, playback: NewPlayback<'_>) -> Result<()> {
        let stream = playback.stream.map(serde_json::to_value).transpose()?;
        sqlx::query!(
            r#"
            INSERT INTO playbacks (
                id, user_id, device_session_id, media_file_id, request, plan,
                stream, plays_file_id, marker_source_revision
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8::uuid,
                    (SELECT source_revision FROM playback_markers
                     WHERE file_id=$4 AND $8::uuid IS NULL AND NOT stale))
            "#,
            playback.id,
            playback.user_id,
            playback.device_session_id,
            playback.media_file_id,
            serde_json::to_value(playback.request)?,
            serde_json::to_value(playback.plan)?,
            stream,
            playback.plays,
        )
        .execute(&self.pool)
        .await?;
        if let Some(id) = playback.device_session_id {
            sqlx::query!(
                r#"
                UPDATE auth_device_sessions
                SET playback = $2
                WHERE id = $1 AND playback IS DISTINCT FROM $2
                "#,
                id,
                serde_json::to_value(&playback.request.device)?,
            )
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// A stream that can go on. `None` when it has ended, its file is gone or
    /// an older server wrote something this one does not understand.
    pub async fn stream(&self, id: Uuid) -> Result<Option<StoredStream>> {
        let row = sqlx::query!(
            r#"
            SELECT p.user_id, p.device_session_id, p.media_file_id,
                   p.stream AS "stream!", mf.id AS plays, mf.file_path
            FROM playbacks p
            JOIN media_files mf
                ON mf.id = COALESCE(p.plays_file_id, p.media_file_id)
            WHERE p.id = $1 AND p.stream IS NOT NULL AND mf.is_available
            "#,
            id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(|row| {
            Some(StoredStream {
                user_id: row.user_id,
                device_session_id: row.device_session_id,
                media_file_id: row.media_file_id,
                plays: row.plays,
                path: PathBuf::from(row.file_path),
                stream: serde_json::from_value(row.stream).ok()?,
            })
        }))
    }

    /// The file that this viewer got the last time in the place of the one
    /// that their app asks for. `None` if that one plays.
    pub async fn stands_in(&self, viewer: &Viewer) -> Result<Option<Uuid>> {
        let last = sqlx::query_scalar!(
            "SELECT plays_file_id FROM playbacks
             WHERE user_id = $1 AND media_file_id = $3
               AND device_session_id IS NOT DISTINCT FROM $2
             ORDER BY opened_at DESC, id DESC LIMIT 1",
            viewer.user_id,
            viewer.device_session_id,
            viewer.media_file_id,
        );
        Ok(last.fetch_optional(&self.pool).await?.flatten())
    }

    pub async fn save_stream(&self, id: Uuid, stream: &Saved) -> Result<()> {
        sqlx::query!(
            "UPDATE playbacks SET stream = $2, used_at = now() WHERE id = $1",
            id,
            serde_json::to_value(stream)?,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Notes that these are still being watched.
    pub async fn used(&self, ids: &[Uuid]) -> Result<()> {
        sqlx::query!(
            "UPDATE playbacks SET used_at = now() WHERE id = ANY($1)",
            ids
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Who was watching, if there was such a playback of this user.
    pub async fn end(&self, id: Uuid, user_id: Uuid) -> Result<Option<Viewer>> {
        let ended = sqlx::query_as!(
            Viewer,
            r#"
            DELETE FROM playbacks
            WHERE id = $1 AND user_id = $2
            RETURNING user_id, device_session_id, media_file_id
            "#,
            id,
            user_id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(ended)
    }

    pub async fn forget_unused_since(&self, time: DateTime<Utc>) -> Result<()> {
        sqlx::query!("DELETE FROM playbacks WHERE used_at < $1", time)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// What each of these watches, by its place in the list. A stream is
    /// known by its playback, and the original by who plays it where. What
    /// `reader` cannot see in the library is left out. Without one it is all.
    pub async fn watched(
        &self,
        viewers: &[(Viewer, Option<Uuid>)],
        reader: Option<Uuid>,
    ) -> Result<Vec<(usize, Watched)>> {
        let users = viewers.iter().map(|(one, _)| one.user_id);
        let users = users.collect::<Vec<_>>();
        let devices = viewers.iter().map(|(one, _)| one.device_session_id);
        let devices = devices.collect::<Vec<_>>();
        let files = viewers.iter().map(|(one, _)| one.media_file_id);
        let files = files.collect::<Vec<_>>();
        let streams = viewers.iter().map(|(_, id)| *id).collect::<Vec<_>>();
        let rows = sqlx::query!(
            r#"
            SELECT w.n AS "n!", u.display_name,
                   d.device_name AS "device_name?", d.platform,
                   COALESCE(
                       m.title, s.title,
                       (
                           SELECT COALESCE(
                                      film.title,
                                      regexp_replace(kept.beside, '^.*/', ''),
                                      mf.filename
                                  ) || ' · Trailer'
                           FROM ferrex.trailers kept
                           LEFT JOIN movie_references film
                             ON film.library_id = kept.library_id
                            AND film.tmdb_id = kept.tmdb_id
                           WHERE kept.file_id = mf.id
                       ),
                       mf.filename
                   ) AS "title!",
                   mf.library_id, mf.media_id AS "media?",
                   COALESCE(
                       mm.primary_backdrop_image_id,
                       sm.primary_backdrop_image_id
                   ) AS backdrop,
                   e.season_number AS "season?",
                   e.episode_number AS "episode?",
                   (
                       SELECT position::float8
                       FROM user_watch_progress
                       WHERE user_id = w.user_id
                         AND media_uuid IN (mf.id, mf.media_id)
                       ORDER BY updated_at DESC
                       LIMIT 1
                   ) AS position,
                   (
                       SELECT plan
                       FROM playbacks p
                       WHERE p.id = w.stream_id
                          OR w.stream_id IS NULL
                         AND p.stream IS NULL
                         AND p.user_id = w.user_id
                         AND p.media_file_id = w.file_id
                         AND p.device_session_id IS NOT DISTINCT FROM w.device_id
                       ORDER BY p.opened_at DESC
                       LIMIT 1
                   ) AS plan,
                   i.facts
            FROM UNNEST($1::uuid[], $2::uuid[], $3::uuid[], $4::uuid[])
                WITH ORDINALITY AS w(user_id, device_id, file_id, stream_id, n)
            JOIN users u ON u.id = w.user_id
            JOIN media_files mf ON mf.id = w.file_id
            LEFT JOIN auth_device_sessions d ON d.id = w.device_id
            LEFT JOIN movie_references m ON m.id = mf.media_id
            LEFT JOIN episode_references e ON e.id = mf.media_id
            LEFT JOIN series s ON s.id = e.series_id
            LEFT JOIN movie_metadata mm ON mm.movie_id = m.id
            LEFT JOIN series_metadata sm ON sm.series_id = s.id
            LEFT JOIN media_inspections i ON i.media_file_id = mf.id
            WHERE $5::uuid IS NULL
               OR ferrex.content_account_can_read_library($5, mf.library_id)
            ORDER BY w.n
            "#,
            &users,
            &devices as &[Option<Uuid>],
            &files,
            &streams as &[Option<Uuid>],
            reader,
        )
        .fetch_all(&self.pool)
        .await?;
        let watched = rows.into_iter().map(|row| {
            let plan = row.plan.map(serde_json::from_value::<Option<Plan>>);
            let facts = row.facts.map(serde_json::from_value);
            let title = match (row.season, row.episode) {
                (Some(season), Some(episode)) => {
                    format!("{} S{season:02}E{episode:02}", row.title)
                }
                _ => row.title,
            };
            let watched = Watched {
                library: LibraryId(row.library_id),
                media: row.media,
                backdrop: row.backdrop,
                user: row.display_name,
                device: row.device_name,
                platform: row.platform,
                title,
                position: row.position,
                plan: plan.and_then(|plan| plan.ok().flatten()),
                facts: facts.and_then(|facts| facts.ok()),
            };
            (row.n as usize - 1, watched)
        });
        Ok(watched.collect())
    }

    /// The limits that earlier versions kept here, or the defaults. They are
    /// among the server's settings now.
    pub async fn limits(&self) -> Result<ConversionLimits> {
        let row = sqlx::query_scalar!("SELECT limits FROM conversion_limits")
            .fetch_optional(&self.pool)
            .await?;
        let limits = row.map(serde_json::from_value).transpose()?;
        Ok(limits.unwrap_or_default())
    }

    /// Devices that told what they can play, the last seen first.
    pub async fn devices(&self) -> Result<Vec<KnownDevice>> {
        let rows = sqlx::query!(
            r#"
            SELECT id, device_name, platform, last_seen_at,
                   playback AS "playback!"
            FROM auth_device_sessions
            WHERE playback IS NOT NULL AND revoked_at IS NULL
            ORDER BY last_seen_at DESC, id
            "#
        )
        .fetch_all(&self.pool)
        .await?;
        let devices = rows.into_iter().filter_map(|row| {
            Some(KnownDevice {
                id: row.id,
                name: row.device_name,
                platform: row.platform,
                seen_at: row.last_seen_at,
                device: serde_json::from_value(row.playback).ok()?,
            })
        });
        Ok(devices.collect())
    }
}
