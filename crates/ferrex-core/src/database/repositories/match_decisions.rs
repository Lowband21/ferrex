//! Why each film and each series has its title.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    domain::scan::actors::provider::decision::{Decision, MatchLog},
    error::{MediaError, Result},
    types::LibraryId,
};

#[derive(Clone, Debug)]
pub struct MatchDecisions {
    pool: PgPool,
}

/// A decision as it is kept.
#[derive(Clone, Debug, PartialEq)]
pub struct KeptDecision {
    pub id: Uuid,
    pub decided_at: DateTime<Utc>,
    pub decision: Decision,
}

impl MatchDecisions {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The decision about a film file or the folder of a series.
    pub async fn about(
        &self,
        library_id: LibraryId,
        path: &str,
    ) -> Result<Option<KeptDecision>> {
        let id = sqlx::query_scalar!(
            r#"SELECT ferrex.place_id($1, $2) AS "id!""#,
            library_id.to_uuid(),
            path,
        )
        .fetch_one(&self.pool)
        .await?;
        self.get(id).await
    }

    pub async fn get(&self, id: Uuid) -> Result<Option<KeptDecision>> {
        sqlx::query_as!(
            DecisionRow,
            r#"
            SELECT id AS "id!", library_id, subject, path, media_id, said,
                   candidates, chosen, how, grade, reasons, decided_at,
                   measured, compared
            FROM ferrex.match_decisions
            WHERE id = $1
            "#,
            id,
        )
        .fetch_optional(&self.pool)
        .await?
        .map(KeptDecision::try_from)
        .transpose()
    }
}

#[async_trait]
impl MatchLog for MatchDecisions {
    async fn keep(&self, decision: &Decision) -> Result<()> {
        sqlx::query!(
            r#"
            WITH file AS (
                SELECT id
                FROM media_files
                WHERE library_id = $1 AND file_path = $3 AND $2 = 'film'
            ),
            moved AS (
                -- The file was somewhere else the last time.
                DELETE FROM ferrex.match_decisions old
                USING file
                WHERE old.file_id = file.id AND old.path <> $3
            )
            INSERT INTO ferrex.match_decisions AS known (
                library_id, subject, path, file_id, media_id, said, candidates,
                chosen, how, grade, reasons, measured, compared, waits_since
            )
            VALUES (
                $1, $2, $3, (SELECT id FROM file), $4, $5, $6, $7, $8, $9, $10,
                $11, $12,
                CASE WHEN $9::text IN ('doubtful','unmatched') THEN now() END
            )
            ON CONFLICT (id) DO UPDATE
            SET subject = EXCLUDED.subject,
                file_id = EXCLUDED.file_id,
                media_id = EXCLUDED.media_id,
                said = EXCLUDED.said,
                candidates = EXCLUDED.candidates,
                chosen = EXCLUDED.chosen,
                how = EXCLUDED.how,
                grade = EXCLUDED.grade,
                reasons = EXCLUDED.reasons,
                measured = EXCLUDED.measured,
                compared = EXCLUDED.compared,
                decided_at = now(),
                waits_since = CASE WHEN EXCLUDED.waits_since IS NOT NULL
                              THEN COALESCE(known.waits_since, now()) END
            "#,
            decision.library_id.to_uuid(),
            word(&decision.subject)?,
            decision.path,
            decision.media_id,
            serde_json::to_value(&decision.said)?,
            serde_json::to_value(&decision.candidates)?,
            decision.chosen.map(number).transpose()?,
            word(&decision.how)?,
            word(&decision.grade)?,
            &words(&decision.reasons)?,
            decision.measured,
            decision.compared,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// Forgets what was decided about paths that are gone, with everything below
/// them. A file that the library still knows may come back.
pub(super) async fn forget(
    pool: &PgPool,
    library_id: LibraryId,
    paths: &[String],
) -> Result<()> {
    sqlx::query!(
        r#"
        DELETE FROM ferrex.match_decisions decision
        WHERE library_id = $1
          AND file_id IS NULL
          AND EXISTS (
              SELECT 1
              FROM unnest($2::text[]) AS gone(path)
              WHERE decision.path = gone.path
                 OR starts_with(decision.path, gone.path || '/')
          )
        "#,
        library_id.to_uuid(),
        paths,
    )
    .execute(pool)
    .await?;
    Ok(())
}

struct DecisionRow {
    id: Uuid,
    library_id: Uuid,
    subject: String,
    path: String,
    media_id: Option<Uuid>,
    said: Value,
    candidates: Value,
    chosen: Option<i64>,
    how: String,
    grade: String,
    reasons: Vec<String>,
    decided_at: DateTime<Utc>,
    measured: bool,
    compared: bool,
}

impl TryFrom<DecisionRow> for KeptDecision {
    type Error = MediaError;

    fn try_from(row: DecisionRow) -> Result<Self> {
        Ok(Self {
            id: row.id,
            decided_at: row.decided_at,
            decision: Decision {
                library_id: LibraryId(row.library_id),
                subject: meaning(row.subject)?,
                path: row.path,
                media_id: row.media_id,
                said: serde_json::from_value(row.said)?,
                candidates: serde_json::from_value(row.candidates)?,
                chosen: row.chosen.map(i64::unsigned_abs),
                how: meaning(row.how)?,
                grade: meaning(row.grade)?,
                reasons: row
                    .reasons
                    .into_iter()
                    .map(meaning)
                    .collect::<Result<_>>()?,
                measured: row.measured,
                compared: row.compared,
            },
        })
    }
}

/// The word that a value is kept as.
fn word<T: Serialize>(value: &T) -> Result<String> {
    match serde_json::to_value(value)? {
        Value::String(word) => Ok(word),
        other => Err(MediaError::Internal(format!("{other} is not a word"))),
    }
}

fn words<T: Serialize>(values: &[T]) -> Result<Vec<String>> {
    values.iter().map(word).collect()
}

fn meaning<T: DeserializeOwned>(word: String) -> Result<T> {
    Ok(serde_json::from_value(Value::String(word))?)
}

fn number(tmdb_id: u64) -> Result<i64> {
    i64::try_from(tmdb_id).map_err(|_| {
        MediaError::InvalidMedia(format!("{tmdb_id} is no number of TMDB"))
    })
}
