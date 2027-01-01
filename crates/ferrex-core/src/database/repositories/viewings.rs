//! What was watched, for the server's history and statistics.
//!
//! What counts as watched, and where somebody goes on, is not decided here:
//! that is the watch ledger, which apps write to. This is what the server
//! itself has sent, and to whom.

use super::playbacks::Viewer;
use crate::error::Result;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// Somebody who comes back to a film within this time goes on with the same
/// viewing.
const SAME_VIEWING_MINUTES: i32 = 20;

/// What somebody watches at this moment.
#[derive(Debug, Clone)]
pub struct Seen {
    /// Who, what and where.
    pub viewer: Viewer,
    /// The file that plays. It can be another one than their app asked for.
    pub file: Uuid,
    /// Where they are in it, in seconds, as their app last told.
    pub position: Option<f64>,
    /// How long it is.
    pub duration: Option<f64>,
    /// `Original`, `1080p HDR`, `Sound converted`.
    pub plays: String,
    /// Whether the picture is converted.
    pub converted: bool,
    /// Why it is not the original.
    pub why: Option<String>,
    /// Bits a second.
    pub bit_rate: Option<i64>,
}

/// One time that somebody watched something.
#[derive(Debug, Clone, PartialEq)]
pub struct Viewing {
    pub id: Uuid,
    pub person: String,
    pub device: Option<String>,
    pub platform: Option<String>,
    pub title: String,
    pub season: Option<i16>,
    pub episode: Option<i16>,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub seconds: f64,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    pub plays: String,
    pub converted: bool,
    pub why: Option<String>,
}

/// Which of them somebody wants to see.
#[derive(Debug, Clone, Default)]
pub struct Wanted {
    /// Only those before this one.
    pub before: Option<Uuid>,
    /// Only those of this person.
    pub person: Option<String>,
    /// Only those whose title has these words.
    pub title: Option<String>,
}

/// Something that was counted: its name, how long, and how many times.
#[derive(Debug, Clone, PartialEq)]
pub struct Counted {
    pub name: String,
    pub seconds: f64,
    pub times: i64,
}

/// How much was watched at one hour of one day of the week.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hour {
    /// From 1 for Monday to 7 for Sunday.
    pub weekday: i32,
    pub hour: i32,
    pub seconds: f64,
}

/// All viewings.
#[derive(Debug, Clone)]
pub struct Viewings {
    pool: PgPool,
}

impl Viewings {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Goes on with a viewing, or begins one. `elapsed` is the time since it
    /// was called last.
    pub async fn record(&self, seen: &Seen, elapsed: f64) -> Result<()> {
        let Viewer {
            user_id,
            device_session_id,
            media_file_id,
        } = seen.viewer;
        // An app tells where it is. If it stands still, the film is paused.
        // Without that, whoever loads a film is taken to watch it.
        let goes_on = sqlx::query!(
            r#"
            UPDATE playback_history v
            SET ended_at = now(),
                seconds = LEAST(
                    v.seconds + CASE
                        WHEN $4::float8 IS NULL OR v.position IS NULL
                            THEN $5::float8
                        -- Apps tell it every few seconds, so that one step
                        -- may be shorter and the next one longer.
                        WHEN $4 BETWEEN v.position AND v.position + 3 * $5
                            THEN $4 - v.position
                        -- They jumped, and it goes on from there.
                        WHEN $4 <> v.position THEN $5
                        ELSE 0
                    END,
                    -- Nobody has watched for longer than they were there.
                    $5 + extract(epoch FROM now() - v.started_at)
                ),
                position = COALESCE($4, v.position),
                duration = COALESCE($6, v.duration),
                plays = $7, converted = v.converted OR $8,
                why = COALESCE($9, v.why), bit_rate = $10,
                origin_id = COALESCE((
                    SELECT origin_id FROM ferrex.media_files WHERE id = $12
                ), v.origin_id)
            WHERE v.id = (
                SELECT id FROM playback_history
                WHERE user_id = $1 AND media_file_id = $2
                  AND device_session_id IS NOT DISTINCT FROM $3
                  AND ended_at > now() - make_interval(mins => $11)
                ORDER BY ended_at DESC
                LIMIT 1
            )
            "#,
            user_id,
            media_file_id,
            device_session_id,
            seen.position,
            elapsed,
            seen.duration,
            seen.plays,
            seen.converted,
            seen.why,
            seen.bit_rate,
            SAME_VIEWING_MINUTES,
            seen.file,
        )
        .execute(&self.pool)
        .await?;
        if goes_on.rows_affected() > 0 {
            return Ok(());
        }
        sqlx::query!(
            r#"
            INSERT INTO playback_history (
                user_id, device_session_id, device, platform, library_id,
                media_file_id, title_id, title, season, episode,
                position, duration, plays, converted, why, bit_rate,
                origin_id
            )
            SELECT $1, $3, d.device_name, d.platform, mf.library_id, mf.id,
                   COALESCE(m.id, s.id),
                   COALESCE(m.title, s.title, mf.filename),
                   e.season_number, e.episode_number,
                   $4, $5, $6, $7, $8, $9,
                   (SELECT origin_id FROM ferrex.media_files WHERE id = $10)
            FROM media_files mf
            LEFT JOIN auth_device_sessions d ON d.id = $3
            LEFT JOIN movie_references m ON m.id = mf.media_id
            LEFT JOIN episode_references e ON e.id = mf.media_id
            LEFT JOIN series s ON s.id = e.series_id
            WHERE mf.id = $2
              -- Nobody has watched a film after its trailer.
              AND NOT EXISTS (
                  SELECT FROM ferrex.trailers kept WHERE kept.file_id = mf.id
              )
            "#,
            user_id,
            media_file_id,
            device_session_id,
            seen.position,
            seen.duration,
            seen.plays,
            seen.converted,
            seen.why,
            seen.bit_rate,
            seen.file,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Viewings that `reader` may know of, the latest first.
    pub async fn list(
        &self,
        reader: Uuid,
        wanted: &Wanted,
        count: i64,
    ) -> Result<Vec<Viewing>> {
        let title = wanted.title.as_ref().map(|title| {
            let plain = title.replace(['\\', '%', '_'], " ");
            format!("%{}%", plain.trim())
        });
        let rows = sqlx::query_as!(
            Viewing,
            r#"
            SELECT v.id, u.display_name AS person, v.device, v.platform,
                   v.title, v.season, v.episode, v.started_at, v.ended_at,
                   v.seconds, v.position, v.duration, v.plays, v.converted,
                   v.why
            FROM playback_history v
            JOIN users u ON u.id = v.user_id
            WHERE ferrex.content_account_can_read_library($1, v.library_id)
              AND ($2::uuid IS NULL OR (v.ended_at, v.id) < (
                  SELECT b.ended_at, b.id FROM playback_history b
                  WHERE b.id = $2
              ))
              AND ($3::text IS NULL OR u.display_name = $3)
              AND ($4::text IS NULL OR v.title ILIKE $4)
            ORDER BY v.ended_at DESC, v.id DESC
            LIMIT $5
            "#,
            reader,
            wanted.before,
            wanted.person,
            title,
            count,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Seconds watched on each day since then, in a place that is some minutes
    /// ahead of UTC. Days without any are missing.
    pub async fn by_day(
        &self,
        reader: Uuid,
        since: DateTime<Utc>,
        ahead: i32,
    ) -> Result<Vec<(chrono::NaiveDate, f64, bool)>> {
        let rows = sqlx::query!(
            r#"
            SELECT (v.started_at AT TIME ZONE 'UTC'
                       + make_interval(mins => $3))::date AS "day!",
                   v.converted, sum(v.seconds) AS "seconds!"
            FROM playback_history v
            WHERE v.started_at >= $2
              AND ferrex.content_account_can_read_library($1, v.library_id)
            GROUP BY 1, 2
            ORDER BY 1, 2
            "#,
            reader,
            since,
            ahead,
        )
        .fetch_all(&self.pool)
        .await?;
        let days = rows.into_iter();
        Ok(days
            .map(|row| (row.day, row.seconds, row.converted))
            .collect())
    }

    /// Seconds watched at each hour of the week.
    pub async fn by_hour(
        &self,
        reader: Uuid,
        since: DateTime<Utc>,
        ahead: i32,
    ) -> Result<Vec<Hour>> {
        let rows = sqlx::query_as!(
            Hour,
            r#"
            SELECT extract(isodow FROM t.at)::int AS "weekday!",
                   extract(hour FROM t.at)::int AS "hour!",
                   sum(t.seconds) AS "seconds!"
            FROM (
                SELECT v.seconds,
                       v.started_at AT TIME ZONE 'UTC'
                           + make_interval(mins => $3) AS at
                FROM playback_history v
                WHERE v.started_at >= $2
                  AND ferrex.content_account_can_read_library(
                      $1, v.library_id
                  )
            ) t
            GROUP BY 1, 2
            ORDER BY 1, 2
            "#,
            reader,
            since,
            ahead,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Who, what or where was watched the most.
    pub async fn most(
        &self,
        reader: Uuid,
        since: DateTime<Utc>,
        what: What,
        count: i64,
    ) -> Result<Vec<Counted>> {
        let rows = sqlx::query_as!(
            Counted,
            r#"
            SELECT CASE $3::text
                       WHEN 'person' THEN u.display_name
                       WHEN 'title' THEN v.title
                       WHEN 'device' THEN COALESCE(v.device, 'Unknown device')
                       ELSE COALESCE(v.why, v.plays)
                   END AS "name!",
                   sum(v.seconds) AS "seconds!", count(*) AS "times!"
            FROM playback_history v
            JOIN users u ON u.id = v.user_id
            WHERE v.started_at >= $2
              AND ferrex.content_account_can_read_library($1, v.library_id)
            GROUP BY 1
            ORDER BY 2 DESC, 1
            LIMIT $4
            "#,
            reader,
            since,
            what.name(),
            count,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }
}

/// What to count by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Person,
    Title,
    Device,
    /// Why it was not the original, or that it was.
    Reason,
}

impl What {
    fn name(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Title => "title",
            Self::Device => "device",
            Self::Reason => "reason",
        }
    }
}
