//! Looks through the catalogues of origins, and how they went.

use crate::error::Result;
use chrono::{DateTime, Utc};
use ferrex_sources::SourceError;
use sqlx::PgPool;
use uuid::Uuid;

/// A look through a catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refresh {
    pub id: Uuid,
    pub began_at: DateTime<Utc>,
    /// Absent while it goes on.
    pub ended_at: Option<DateTime<Utc>>,
    pub result: Option<Ended>,
    pub counts: Counts,
}

/// How one came to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    Completed,
    /// With the code of a [`SourceError`].
    Failed(String),
    /// By somebody, or because the server stopped.
    Stopped,
}

/// What one has seen so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub listed: i32,
    /// Entries that made no sense.
    pub unreadable: i32,
    pub added: i32,
    pub withdrawn: i32,
    /// Titles that are missing in the list and stay, because so many at once
    /// are hard to believe.
    pub held_back: i32,
}

/// Begins one. One that a stop of the server cut off is over with that.
pub async fn begin(pool: &PgPool, origin: Uuid) -> Result<Uuid> {
    let mut transaction = pool.begin().await?;
    sqlx::query!(
        "UPDATE ferrex.origin_refreshes
         SET ended_at = now(), result = 'stopped'
         WHERE origin_id = $1 AND ended_at IS NULL",
        origin,
    )
    .execute(&mut *transaction)
    .await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO ferrex.origin_refreshes (origin_id) VALUES ($1)
         RETURNING id",
        origin,
    )
    .fetch_one(&mut *transaction)
    .await?;
    // A year of days is more than anybody reads.
    sqlx::query!(
        "DELETE FROM ferrex.origin_refreshes
         WHERE origin_id = $1 AND began_at < now() - interval '1 year'",
        origin,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(id)
}

/// Ends one.
pub async fn end(
    pool: &PgPool,
    id: Uuid,
    result: std::result::Result<bool, &SourceError>,
    counts: Counts,
) -> Result<()> {
    let (word, trouble) = match result {
        Ok(true) => ("completed", None),
        Ok(false) => ("stopped", None),
        Err(error) => ("failed", Some(error.code())),
    };
    sqlx::query!(
        "UPDATE ferrex.origin_refreshes SET
             ended_at = now(), result = $2, trouble = $3, listed = $4,
             unreadable = $5, added = $6, withdrawn = $7, held_back = $8
         WHERE id = $1 AND ended_at IS NULL",
        id,
        word,
        trouble,
        counts.listed,
        counts.unreadable,
        counts.added,
        counts.withdrawn,
        counts.held_back,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The newest ones of an origin.
pub async fn newest(
    pool: &PgPool,
    origin: Uuid,
    limit: i64,
) -> Result<Vec<Refresh>> {
    let rows = sqlx::query!(
        "SELECT id, began_at, ended_at, result, trouble, listed, unreadable,
                added, withdrawn, held_back
         FROM ferrex.origin_refreshes WHERE origin_id = $1
         ORDER BY began_at DESC, id DESC LIMIT $2",
        origin,
        limit,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| Refresh {
            id: row.id,
            began_at: row.began_at,
            ended_at: row.ended_at,
            result: row.result.map(|word| match word.as_str() {
                "completed" => Ended::Completed,
                "failed" => Ended::Failed(row.trouble.unwrap_or_default()),
                _ => Ended::Stopped,
            }),
            counts: Counts {
                listed: row.listed,
                unreadable: row.unreadable,
                added: row.added,
                withdrawn: row.withdrawn,
                held_back: row.held_back,
            },
        })
        .collect())
}

/// How many titles there were the last time that somebody saw all of them.
pub async fn last_listed(pool: &PgPool, origin: Uuid) -> Result<Option<i32>> {
    let listed = sqlx::query_scalar!(
        "SELECT listed FROM ferrex.origin_refreshes
         WHERE origin_id = $1 AND result = 'completed'
         ORDER BY began_at DESC LIMIT 1",
        origin,
    );
    Ok(listed.fetch_optional(pool).await?)
}

/// Whether to believe a list that is so much shorter than before. After three
/// of them on different days, it is no longer a fault.
pub async fn is_believable(pool: &PgPool, origin: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        r#"
        SELECT count(DISTINCT began_at::date) >= 2 AS "sure!"
        FROM (
            SELECT began_at, held_back FROM ferrex.origin_refreshes
            WHERE origin_id = $1 AND result = 'completed'
            ORDER BY began_at DESC LIMIT 2
        ) last
        WHERE held_back > 0
        "#,
        origin,
    )
    .fetch_one(pool)
    .await?)
}
