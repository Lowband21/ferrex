//! Copies every row of the database out, and back in.
//!
//! The copy does not know any table by name, so a new one is part of it from
//! the day its migration lands. Rows go back into the schema they came from,
//! which the migrations build first. Those that came later run afterwards, as
//! they would have in an update.
//!
//! Only the record of administrative changes does not go back in time. It has
//! what was done since the backup, and who had it restored.

use super::waiting;
use crate::infra::keep;
use anyhow::{Context, ensure};
use ferrex_console::backup::Holds;
use ferrex_core::MIGRATOR;
use futures::TryStreamExt;
use serde::{Deserialize, Serialize};
use sqlx::{
    Connection, PgConnection, PgPool, PgTransaction, migrate::Migrator,
};
use std::{borrow::Cow, path::Path};
use tracing::warn;

/// Tables whose rows the server finds out again by itself.
/// Keep the reviewed templates, published markers, edits and library
/// settings. Header staging and the budgeted cache can be rebuilt together.
const LEFT_OUT: [(&str, &str); 6] = [
    ("ferrex", "media_inspections"),
    ("ferrex", "playbacks"),
    ("ferrex", "watch_parties"),
    ("ferrex", "playback_marker_imports"),
    ("ferrex", "playback_marker_features"),
    ("ferrex", "playback_marker_storage"),
];

/// A table and the columns that were copied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    pub schema: String,
    pub name: String,
    pub columns: Vec<String>,
    /// How many rows were copied.
    #[serde(default)]
    pub rows: u64,
}

/// A counter that gives out numbers for new rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counter {
    pub schema: String,
    pub name: String,
    pub last: i64,
}

impl Table {
    fn place(&self) -> String {
        let columns: Vec<_> = self.columns.iter().map(|c| quote(c)).collect();
        let (schema, name) = (quote(&self.schema), quote(&self.name));
        format!("{schema}.{name} ({})", columns.join(", "))
    }
}

/// The same as `quote_ident`, so that names from a file cannot be anything
/// but names.
fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The number of the last migration that this database has had, if any.
pub async fn version(pool: &PgPool) -> anyhow::Result<Option<i64>> {
    let ledger = sqlx::query_scalar!(
        r#"SELECT to_regclass('_sqlx_migrations') IS NOT NULL AS "any!""#
    )
    .fetch_one(pool)
    .await?;
    if !ledger {
        return Ok(None);
    }
    let last = sqlx::query_scalar!("SELECT max(version) FROM _sqlx_migrations")
        .fetch_one(pool)
        .await?;
    Ok(last)
}

/// What people would recognise a backup by.
pub async fn holds(pool: &PgPool) -> anyhow::Result<Holds> {
    let row = sqlx::query!(
        r#"SELECT (SELECT count(*) FROM users) AS "people!",
                  (SELECT count(*) FROM libraries) AS "libraries!",
                  (SELECT count(*) FROM movie_references) AS "films!",
                  (SELECT count(*) FROM series) AS "series!",
                  (SELECT count(*) FROM user_watch_progress)
                      + (SELECT count(*) FROM user_completed_media)
                      + (SELECT count(*) FROM user_episode_state)
                      AS "watched!",
                  (SELECT count(*) FROM collection_definitions
                   WHERE kind <> 'system' AND deleted_at IS NULL)
                      AS "collections!",
                  (SELECT count(*) FROM channels) AS "channels!""#
    )
    .fetch_one(pool)
    .await?;
    let count = |number: i64| u64::try_from(number).unwrap_or(0);
    Ok(Holds {
        people: count(row.people),
        libraries: count(row.libraries),
        films: count(row.films),
        series: count(row.series),
        watched: count(row.watched),
        collections: count(row.collections),
        channels: count(row.channels),
    })
}

/// Ends what a restore has left that was interrupted. Nothing may use the
/// database before.
pub async fn settle(pool: &PgPool, home: &Path) -> anyhow::Result<()> {
    let interrupted = sqlx::query_scalar!(
        r#"SELECT to_regclass('ferrex.restoring') IS NOT NULL
                  OR to_regnamespace('ferrex_replaced') IS NOT NULL
                  AS "interrupted!""#
    )
    .fetch_one(pool)
    .await?;
    if interrupted || waiting::is_there(home) {
        warn!("a restore was interrupted. Putting everything in order");
        let mut all = Restore::begin(pool).await?;
        all.settle(home).await?;
        all.close().await?;
    }
    Ok(())
}

/// The newest migration that this server knows.
pub fn latest() -> i64 {
    MIGRATOR.iter().map(|one| one.version).max().unwrap_or(0)
}

/// A moment of the database from which all tables can be copied.
pub struct Moment(PgTransaction<'static>);

impl Moment {
    /// Whatever others write from now on is not part of it.
    pub async fn now(pool: &PgPool) -> anyhow::Result<Self> {
        let begin = "BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY";
        Ok(Self(pool.begin_with(begin).await?))
    }

    /// Every table there is, except for those that are left out.
    pub async fn tables(&mut self) -> anyhow::Result<Vec<Table>> {
        let all = sqlx::query_file!("src/infra/backup/sql/tables.sql")
            .fetch_all(&mut *self.0)
            .await?;
        let all = all.into_iter().map(|row| Table {
            schema: row.schema,
            name: row.name,
            columns: row.columns,
            rows: 0,
        });
        let kept = |table: &Table| {
            !LEFT_OUT.contains(&(table.schema.as_str(), table.name.as_str()))
        };
        Ok(all.filter(kept).collect())
    }

    /// Every counter that was used.
    pub async fn counters(&mut self) -> anyhow::Result<Vec<Counter>> {
        let used = sqlx::query!(
            r#"SELECT schemaname::text AS "schema!", sequencename::text AS "name!",
                      last_value AS "last!"
               FROM pg_sequences
               WHERE schemaname = 'ferrex' AND last_value IS NOT NULL
               ORDER BY 1, 2"#
        )
        .fetch_all(&mut *self.0)
        .await?;
        let counters = used.into_iter().map(|row| Counter {
            schema: row.schema,
            name: row.name,
            last: row.last,
        });
        Ok(counters.collect())
    }

    /// Hands over a table's rows piece by piece and counts them.
    pub async fn copy(
        &mut self,
        table: &Table,
        mut take: impl AsyncFnMut(&[u8]) -> anyhow::Result<()>,
    ) -> anyhow::Result<u64> {
        let statement = format!("COPY {} TO STDOUT", table.place());
        let mut rows = 0;
        let mut pieces = self.0.copy_out_raw(&statement).await?;
        while let Some(piece) = pieces.try_next().await? {
            // Every row is one line. A line break inside a value is escaped.
            rows += piece.iter().filter(|byte| **byte == b'\n').count() as u64;
            take(&piece).await?;
        }
        Ok(rows)
    }
}

/// Puts a backup in the place of everything the database has, or changes
/// nothing at all.
///
/// In one transaction this would need a lock for every table, index and key,
/// which is more than an ordinary PostgreSQL has. So what was there is only
/// moved aside, and the backup goes into a new schema in many small steps. As
/// long as that is not complete it has a mark. Whatever interrupts a restore,
/// even a power cut, leaves the mark, by which the next start knows that it
/// has to bring back what was there before.
pub struct Restore(PgConnection);

impl Restore {
    /// Takes the database for itself. Nothing in it changes yet.
    pub async fn begin(pool: &PgPool) -> anyhow::Result<Self> {
        // It is closed at the end, which gives back its locks.
        let mut all = pool.acquire().await?.detach();
        // Another server on this database would write into what is restored.
        for key in [764835091234, 764835091235] {
            let alone = sqlx::query_scalar!(
                r#"SELECT pg_try_advisory_lock($1) AS "alone!""#,
                key
            )
            .fetch_one(&mut all)
            .await?;
            ensure!(alone, "another server is using this database");
        }
        sqlx::query!("SET search_path = ferrex, public")
            .execute(&mut all)
            .await?;
        // It would name everything that goes together with a table.
        sqlx::query!("SET client_min_messages = warning")
            .execute(&mut all)
            .await?;
        Ok(Self(all))
    }

    /// Moves what is there aside and builds the schema that the backup has.
    pub async fn build(&mut self, version: i64) -> anyhow::Result<()> {
        ensure!(
            version <= latest(),
            "this backup comes from a newer version of Ferrex"
        );
        ensure!(
            MIGRATOR.iter().any(|one| one.version == version),
            "this backup comes from a version of Ferrex that never existed"
        );
        sqlx::query_file!("src/infra/backup/sql/aside.sql")
            .execute(&mut self.0)
            .await
            .context("cannot move the database aside")?;
        up_to(version).run_direct(&mut self.0).await?;
        sqlx::query_file!("src/infra/backup/sql/open.sql")
            .execute(&mut self.0)
            .await?;
        Ok(())
    }

    /// Brings back what was there before a restore that is not complete. A
    /// complete one gets its files, and what it has replaced goes.
    pub async fn settle(&mut self, home: &Path) -> anyhow::Result<()> {
        let left = sqlx::query!(
            r#"SELECT to_regclass('ferrex.restoring') IS NOT NULL AS "half!",
                      to_regnamespace('ferrex_replaced') IS NOT NULL
                          AS "replaced!""#
        )
        .fetch_one(&mut self.0)
        .await?;
        if left.half {
            waiting::forget(home)?;
            self.clear("ferrex").await?;
            sqlx::query_file!("src/infra/backup/sql/undo.sql")
                .execute(&mut self.0)
                .await?;
            return Ok(());
        }
        waiting::move_in(home)?;
        if left.replaced {
            self.clear("ferrex_replaced").await?;
            sqlx::query!("DROP SCHEMA ferrex_replaced CASCADE")
                .execute(&mut self.0)
                .await?;
        }
        Ok(())
    }

    async fn clear(&mut self, schema: &str) -> anyhow::Result<()> {
        sqlx::query!("SELECT set_config('ferrex.clearing', $1, false)", schema)
            .fetch_one(&mut self.0)
            .await?;
        sqlx::query_file!("src/infra/backup/sql/clear.sql")
            .execute(&mut self.0)
            .await?;
        Ok(())
    }

    /// Gives the database free for others.
    pub async fn close(self) -> anyhow::Result<()> {
        Ok(self.0.close().await?)
    }

    /// Puts rows back that `next` hands out piece by piece.
    pub async fn copy(
        &mut self,
        table: &Table,
        mut next: impl AsyncFnMut() -> anyhow::Result<Option<Vec<u8>>>,
    ) -> anyhow::Result<()> {
        let name = &table.name;
        let statement = format!("COPY {} FROM STDIN", table.place());
        let mut into = self.0.copy_in_raw(&statement).await?;
        loop {
            match next().await {
                Ok(Some(piece)) => {
                    into.send(piece).await?;
                }
                Ok(None) => break,
                Err(error) => {
                    into.abort("the backup cannot be read").await?;
                    return Err(error);
                }
            }
        }
        let rows = into
            .finish()
            .await
            .with_context(|| format!("cannot restore the table {name}"))?;
        ensure!(
            rows == table.rows,
            "the table {name} has {rows} instead of {} rows",
            table.rows
        );
        Ok(())
    }

    /// Accounts and libraries take the values of the files beside the
    /// database once the server starts.
    pub async fn files_are_newer(&mut self) -> anyhow::Result<()> {
        Ok(keep::files_are_newer(&mut self.0).await?)
    }

    /// Checks that everything fits together and makes it count.
    pub async fn finish(&mut self, counters: &[Counter]) -> anyhow::Result<()> {
        for counter in counters {
            let name =
                format!("{}.{}", quote(&counter.schema), quote(&counter.name));
            sqlx::query!(
                "SELECT setval(($1::text)::regclass, $2)",
                name,
                counter.last
            )
            .fetch_one(&mut self.0)
            .await?;
        }
        sqlx::query_file!("src/infra/backup/sql/return_changes.sql")
            .execute(&mut self.0)
            .await?;
        sqlx::query_file!("src/infra/backup/sql/close.sql")
            .execute(&mut self.0)
            .await
            .context("the backup does not fit together")?;
        Ok(())
    }
}

/// The migrations up to one of them.
fn up_to(version: i64) -> Migrator {
    let some = MIGRATOR.iter().filter(|one| one.version <= version);
    Migrator {
        migrations: Cow::Owned(some.cloned().collect()),
        ..Migrator::DEFAULT
    }
}
