//! Which title a folder holds, as the programs know that filled it.
//!
//! Somebody chose the title in such a program, and then it was downloaded. No
//! name of a file is better evidence. [`MatchHints::hint`] takes in what a
//! program says, and [`hinted`] tells whoever has to match a file.

use crate::error::Result;
use sqlx::PgPool;
use std::path::{Path, PathBuf};

/// The numbers that a title has in the usual databases.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TitleIds {
    pub tmdb: Option<i64>,
    pub tvdb: Option<i64>,
    /// With `tt` in front.
    pub imdb: Option<String>,
}

impl TitleIds {
    pub fn is_empty(&self) -> bool {
        self.tmdb.is_none() && self.tvdb.is_none() && self.imdb.is_none()
    }
}

/// What one program says.
#[derive(Debug, Clone)]
pub struct MatchHints {
    pool: PgPool,
    program: String,
}

impl MatchHints {
    /// `program` is the id of the connection.
    pub fn new(pool: PgPool, program: &str) -> Self {
        Self {
            pool,
            program: program.to_owned(),
        }
    }

    /// Remembers which title lies at `path`. That is the folder of a film or
    /// a series, or the file of a film without a folder of its own, written
    /// as the scanner writes it down.
    pub async fn hint(&self, path: &Path, ids: &TitleIds) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let path = path.to_string_lossy().into_owned();
        sqlx::query!(
            "INSERT INTO match_hints (path, program, tmdb_id, tvdb_id, imdb_id)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (path) DO UPDATE SET
                 program = EXCLUDED.program, tmdb_id = EXCLUDED.tmdb_id,
                 tvdb_id = EXCLUDED.tvdb_id, imdb_id = EXCLUDED.imdb_id,
                 told_at = now()",
            path,
            self.program,
            ids.tmdb,
            ids.tvdb,
            ids.imdb
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Takes all that the program knows in place of what it said before.
    pub async fn hint_all(&self, all: &[(PathBuf, TitleIds)]) -> Result<()> {
        let known = all.iter().filter(|(_, ids)| !ids.is_empty());
        let (mut paths, mut tmdb, mut tvdb, mut imdb) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (path, ids) in known {
            paths.push(path.to_string_lossy().into_owned());
            tmdb.push(ids.tmdb);
            tvdb.push(ids.tvdb);
            imdb.push(ids.imdb.clone());
        }
        let mut transaction = self.pool.begin().await?;
        sqlx::query!(
            "DELETE FROM match_hints WHERE program = $1",
            self.program
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "INSERT INTO match_hints (path, program, tmdb_id, tvdb_id, imdb_id)
             SELECT DISTINCT ON (path) path, $1, tmdb, tvdb, imdb
             FROM unnest($2::text[], $3::bigint[], $4::bigint[], $5::text[])
                 AS told (path, tmdb, tvdb, imdb)
             ON CONFLICT (path) DO UPDATE SET
                 program = EXCLUDED.program, tmdb_id = EXCLUDED.tmdb_id,
                 tvdb_id = EXCLUDED.tvdb_id, imdb_id = EXCLUDED.imdb_id,
                 told_at = now()",
            self.program,
            &paths,
            &tmdb as &[Option<i64>],
            &tvdb as &[Option<i64>],
            &imdb as &[Option<String>]
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Forgets what the program said.
    pub async fn forget(&self) -> Result<()> {
        sqlx::query!(
            "DELETE FROM match_hints WHERE program = $1",
            self.program
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// What a program said, and which one it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    /// The id of the connection.
    pub program: String,
    pub ids: TitleIds,
}

/// What a program said about a file, or about the nearest folder around it.
pub async fn hinted(pool: &PgPool, path: &Path) -> Result<Option<Hint>> {
    let around = path.ancestors();
    let around: Vec<String> = around
        .map(|one| one.to_string_lossy().into_owned())
        .collect();
    let found = sqlx::query!(
        "SELECT program, tmdb_id, tvdb_id, imdb_id FROM match_hints
         WHERE path = ANY($1)
         ORDER BY length(path) DESC
         LIMIT 1",
        &around
    )
    .fetch_optional(pool)
    .await?;
    Ok(found.map(|one| Hint {
        program: one.program,
        ids: TitleIds {
            tmdb: one.tmdb_id,
            tvdb: one.tvdb_id,
            imdb: one.imdb_id,
        },
    }))
}
