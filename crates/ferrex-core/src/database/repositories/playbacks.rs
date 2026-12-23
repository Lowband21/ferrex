//! How films that were started lately are played, kept so that a restart of
//! the server does not end them, and what each device said it can play.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use ferrex_model::playback::{device::Device, plan::PlaybackRequest};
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
    pub request: &'a PlaybackRequest,
    /// `None` when the original is only given a try.
    pub plan: Option<&'a Plan>,
    pub stream: Option<&'a Saved>,
}

/// A converted stream someone was watching.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredStream {
    pub user_id: Uuid,
    pub media_file_id: Uuid,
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
                stream
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            "#,
            playback.id,
            playback.user_id,
            playback.device_session_id,
            playback.media_file_id,
            serde_json::to_value(playback.request)?,
            serde_json::to_value(playback.plan)?,
            stream,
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
            SELECT p.user_id, p.media_file_id, p.stream AS "stream!",
                   mf.file_path
            FROM playbacks p
            JOIN media_files mf ON mf.id = p.media_file_id
            WHERE p.id = $1 AND p.stream IS NOT NULL AND mf.is_available
            "#,
            id
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(|row| {
            Some(StoredStream {
                user_id: row.user_id,
                media_file_id: row.media_file_id,
                path: PathBuf::from(row.file_path),
                stream: serde_json::from_value(row.stream).ok()?,
            })
        }))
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

    /// Whether there was such a playback of this user.
    pub async fn end(&self, id: Uuid, user_id: Uuid) -> Result<bool> {
        let ended = sqlx::query!(
            "DELETE FROM playbacks WHERE id = $1 AND user_id = $2",
            id,
            user_id
        )
        .execute(&self.pool)
        .await?;
        Ok(ended.rows_affected() > 0)
    }

    pub async fn forget_unused_since(&self, time: DateTime<Utc>) -> Result<()> {
        sqlx::query!("DELETE FROM playbacks WHERE used_at < $1", time)
            .execute(&self.pool)
            .await?;
        Ok(())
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
