//! What inspecting each video file found, kept so that starting playback does
//! not have to open the file first.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use ferrex_model::{LibraryId, playback::facts::MediaFacts};
use ferrex_transcode::{
    inspect::{FACTS_VERSION, Inspection, Stamp},
    keyframes::KeyframeIndex,
};
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::{MediaError, Result};

#[derive(Clone, Debug)]
pub struct MediaInspections {
    pool: PgPool,
}

/// A stored inspection. It describes the file only while `stamp` matches it.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredInspection {
    pub stamp: Stamp,
    pub complete: bool,
    pub outcome: std::result::Result<Facts, Failure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub reason: String,
    /// Trying again may help although the file is the same.
    pub temporary: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub facts: MediaFacts,
    pub keyframes: Option<KeyframeIndex>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Film {
    pub media_file_id: Uuid,
    pub library_id: LibraryId,
    pub filename: String,
    pub facts: MediaFacts,
    pub keyframes: Option<KeyframeIndex>,
}

/// A file the background inspection has to look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub library_id: LibraryId,
    pub media_file_id: Uuid,
    pub path: PathBuf,
}

/// How far the background inspection has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InspectionProgress {
    pub files: u64,
    pub inspected: u64,
    pub failed: u64,
}

impl MediaInspections {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn get(
        &self,
        media_file_id: Uuid,
    ) -> Result<Option<StoredInspection>> {
        let row = sqlx::query!(
            r#"
            SELECT source_size, source_modified_ms, facts_version, complete,
                   facts, keyframes, failure,
                   retry_at IS NOT NULL AS "temporary!"
            FROM media_inspections
            WHERE media_file_id = $1
            "#,
            media_file_id
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row.filter(|row| row.facts_version == FACTS_VERSION)
        else {
            return Ok(None);
        };
        let outcome = match (row.facts, row.failure) {
            (Some(facts), _) => {
                let Ok(facts) = serde_json::from_value(facts) else {
                    return Ok(None);
                };
                Ok(Facts {
                    facts,
                    keyframes: row
                        .keyframes
                        .and_then(|bytes| KeyframeIndex::decode(&bytes)),
                })
            }
            (None, failure) => Err(Failure {
                reason: failure.unwrap_or_default(),
                temporary: row.temporary,
            }),
        };
        Ok(Some(StoredInspection {
            stamp: stamp(row.source_size, row.source_modified_ms)?,
            complete: row.complete,
            outcome,
        }))
    }

    /// Some of the films that are understood, in the order of their ids.
    pub async fn films(
        &self,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<Film>> {
        let rows = sqlx::query!(
            r#"
            SELECT mf.id, mf.library_id, mf.filename, i.facts AS "facts!",
                   i.keyframes
            FROM media_inspections i
            JOIN media_files mf ON mf.id = i.media_file_id
            WHERE i.facts IS NOT NULL
              AND i.facts_version = $1
              AND mf.is_available
              AND mf.tombstoned_at IS NULL
              -- Of what others have, only a few were ever inspected.
              AND mf.origin_id IS NULL
              AND ($2::uuid IS NULL OR mf.id > $2)
            ORDER BY mf.id
            LIMIT $3
            "#,
            FACTS_VERSION,
            after,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(Film {
                    media_file_id: row.id,
                    library_id: LibraryId(row.library_id),
                    filename: row.filename,
                    facts: serde_json::from_value(row.facts)?,
                    keyframes: row
                        .keyframes
                        .and_then(|bytes| KeyframeIndex::decode(&bytes)),
                })
            })
            .collect()
    }

    /// `complete` when reading the file to the end cannot add anything.
    pub async fn store(
        &self,
        media_file_id: Uuid,
        inspection: &Inspection,
        complete: bool,
    ) -> Result<()> {
        let facts = serde_json::to_value(&inspection.facts)?;
        sqlx::query!(
            r#"
            INSERT INTO media_inspections (
                media_file_id, source_size, source_modified_ms, facts_version,
                complete, facts, keyframes
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            ON CONFLICT (media_file_id) DO UPDATE SET
                source_size = EXCLUDED.source_size,
                source_modified_ms = EXCLUDED.source_modified_ms,
                facts_version = EXCLUDED.facts_version,
                complete = EXCLUDED.complete,
                facts = EXCLUDED.facts,
                keyframes = EXCLUDED.keyframes,
                failure = NULL,
                retry_at = NULL,
                inspected_at = now()
            "#,
            media_file_id,
            size(inspection.stamp)?,
            inspection.stamp.modified_ms,
            FACTS_VERSION,
            complete,
            facts,
            inspection.keyframes.as_ref().map(KeyframeIndex::encode),
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Remembers that this version of a file could not be understood, and when
    /// it is worth trying again: `None` for not until something changes.
    pub async fn store_failure(
        &self,
        media_file_id: Uuid,
        stamp: Stamp,
        failure: &str,
        retry_at: Option<DateTime<Utc>>,
    ) -> Result<()> {
        sqlx::query!(
            r#"
            INSERT INTO media_inspections (
                media_file_id, source_size, source_modified_ms, facts_version,
                complete, failure, retry_at
            )
            VALUES ($1, $2, $3, $4, true, $5, $6)
            ON CONFLICT (media_file_id) DO UPDATE SET
                source_size = EXCLUDED.source_size,
                source_modified_ms = EXCLUDED.source_modified_ms,
                facts_version = EXCLUDED.facts_version,
                complete = true,
                facts = NULL,
                keyframes = NULL,
                failure = EXCLUDED.failure,
                retry_at = EXCLUDED.retry_at,
                inspected_at = now()
            "#,
            media_file_id,
            size(stamp)?,
            stamp.modified_ms,
            FACTS_VERSION,
            failure,
            retry_at,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Files to inspect next: new ones first, then those from an older
    /// inspector, changed ones and ones worth another try.
    pub async fn waiting(&self, limit: i64) -> Result<Vec<Waiting>> {
        let rows = sqlx::query!(
            r#"
            SELECT mf.id, mf.library_id, mf.file_path
            FROM media_files mf
            LEFT JOIN media_inspections i ON i.media_file_id = mf.id
            WHERE mf.is_available
              AND mf.tombstoned_at IS NULL
              AND mf.missing_since IS NULL
              -- Reading what another system has takes one of its streams.
              AND mf.origin_id IS NULL
              AND mf.file_size > 0
              AND (
                i.media_file_id IS NULL
                OR i.facts_version <> $1
                OR NOT i.complete
                OR i.retry_at <= now()
                -- Only what a scan noticed after the inspection: otherwise a
                -- file the scanner has not caught up with is inspected again
                -- and again.
                OR (
                    mf.updated_at > i.inspected_at
                    AND (
                        mf.file_size <> i.source_size
                        OR mf.fingerprint_mtime_ms <> i.source_modified_ms
                    )
                )
              )
            ORDER BY (i.media_file_id IS NULL) DESC, mf.discovered_at DESC, mf.id
            LIMIT $2
            "#,
            FACTS_VERSION,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| Waiting {
                library_id: LibraryId(row.library_id),
                media_file_id: row.id,
                path: PathBuf::from(row.file_path),
            })
            .collect())
    }

    pub async fn progress(&self) -> Result<InspectionProgress> {
        let row = sqlx::query!(
            r#"
            SELECT count(*) AS "files!",
                   count(i.facts) FILTER (WHERE i.facts_version = $1)
                       AS "inspected!",
                   count(i.failure) FILTER (WHERE i.facts_version = $1)
                       AS "failed!"
            FROM media_files mf
            LEFT JOIN media_inspections i ON i.media_file_id = mf.id
            WHERE mf.is_available AND mf.tombstoned_at IS NULL
              AND mf.origin_id IS NULL
            "#,
            FACTS_VERSION
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(InspectionProgress {
            files: row.files.unsigned_abs(),
            inspected: row.inspected.unsigned_abs(),
            failed: row.failed.unsigned_abs(),
        })
    }
}

fn size(stamp: Stamp) -> Result<i64> {
    i64::try_from(stamp.size).map_err(|_| {
        MediaError::InvalidMedia("file size is out of range".into())
    })
}

fn stamp(size: i64, modified_ms: i64) -> Result<Stamp> {
    Ok(Stamp {
        size: u64::try_from(size).map_err(|_| {
            MediaError::InvalidMedia("stored file size is negative".into())
        })?,
        modified_ms,
    })
}
