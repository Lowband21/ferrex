//! Systems of other people that titles can play from.
//!
//! What such an origin lists is in [`offers`], what is taken from it by itself
//! in [`rules`], and what administrators see of both in [`catalogue`]. A file
//! that an origin has is a row of `media_files` like any other, with a made-up
//! path. Everything here that ends keeps the titles and what people watched.

pub mod catalogue;
pub mod doubts;
pub mod offers;
pub mod overview;
pub mod refreshes;
pub mod rules;
pub mod taken;
pub mod titles;
pub mod viewers;

use super::media::go_by_other_files;
use crate::{
    database::repositories::transaction_retry::{
        TransactionIsolation, retry_transaction,
    },
    error::{MediaError, Result},
};
use chrono::{DateTime, Utc};
use ferrex_sources::{SourceError, offer::Account};
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

/// What the path of every file begins with that an origin has.
pub const REMOTE: &str = "ferrex-source:";

/// What kind of system it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Another Ferrex server.
    Peer,
    /// A provider that speaks the protocol of Xtream Codes.
    Xtream,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Self::Peer => "peer",
            Self::Xtream => "xtream",
        }
    }

    pub(super) fn of(word: &str) -> Result<Self> {
        match word {
            "peer" => Ok(Self::Peer),
            "xtream" => Ok(Self::Xtream),
            _ => Err(MediaError::Internal("an unknown kind of origin".into())),
        }
    }
}

/// An origin, without its login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub id: Uuid,
    pub kind: Kind,
    pub name: String,
    /// Where it is, without the login.
    pub address: String,
    /// It was in this house when somebody connected it.
    pub home: bool,
    pub has_login: bool,
    /// Whether live television comes from it as well.
    pub live: bool,
    pub enabled: bool,
    /// The lowest comes first.
    pub position: i32,
    /// Streams at once, as the origin says.
    pub allowed_streams: Option<i32>,
    /// Streams at once, as an administrator says.
    pub stream_limit: Option<i32>,
    pub access_ends: Option<DateTime<Utc>>,
    /// The code of a [`SourceError`], and since when it is so.
    pub trouble: Option<(String, DateTime<Utc>)>,
    pub answered_at: Option<DateTime<Utc>>,
    /// The digits that both owners compare before a friend agrees.
    pub code: Option<String>,
    /// Goes up when a connection in use has to be made anew.
    pub revision: i64,
}

impl Origin {
    /// Streams that may run at once: the smaller of both limits.
    pub fn streams(&self) -> Option<u32> {
        let limits = [self.allowed_streams, self.stream_limit];
        let limits = limits.into_iter().flatten();
        limits.min().and_then(|limit| u32::try_from(limit).ok())
    }
}

/// What somebody enters to connect an origin.
#[derive(Debug, Clone)]
pub struct Wanted<'a> {
    pub name: &'a str,
    pub address: &'a str,
    /// Whether that is in this house.
    pub home: bool,
    /// Sealed. Without it, the one that is there stays.
    pub login: Option<&'a [u8]>,
    pub stream_limit: Option<i32>,
}

macro_rules! origins {
    ($tail:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"SELECT id, kind, name, address, home,
                      login IS NOT NULL AS "has_login!",
                      'live' = ANY(uses) AS "live!", enabled, position,
                      allowed_streams, stream_limit, access_ends, trouble,
                      trouble_since, answered_at, code, revision
               FROM ferrex.origins WHERE removed_at IS NULL "# + $tail
            $(, $arg)*
        )
    };
}

macro_rules! origin {
    ($row:expr) => {{
        let row = $row;
        Ok::<_, MediaError>(Origin {
            id: row.id,
            kind: Kind::of(&row.kind)?,
            name: row.name,
            address: row.address,
            home: row.home,
            has_login: row.has_login,
            live: row.live,
            enabled: row.enabled,
            position: row.position,
            allowed_streams: row.allowed_streams,
            stream_limit: row.stream_limit,
            access_ends: row.access_ends,
            trouble: row.trouble.zip(row.trouble_since),
            answered_at: row.answered_at,
            code: row.code,
            revision: row.revision,
        })
    }};
}

/// Every origin, in the administrator's order.
pub async fn all(pool: &PgPool) -> Result<Vec<Origin>> {
    let rows = origins!("ORDER BY position, lower(name), id");
    let rows = rows.fetch_all(pool).await?;
    rows.into_iter().map(|row| origin!(row)).collect()
}

/// One of them.
pub async fn find(
    store: impl PgExecutor<'_>,
    id: Uuid,
) -> Result<Option<Origin>> {
    let row = origins!("AND id = $1", id).fetch_optional(store).await?;
    row.map(|row| origin!(row)).transpose()
}

/// The sealed login of an origin.
pub async fn login(pool: &PgPool, id: Uuid) -> Result<Option<Vec<u8>>> {
    let login = sqlx::query_scalar!(
        "SELECT login FROM ferrex.origins
         WHERE id = $1 AND removed_at IS NULL",
        id,
    );
    Ok(login.fetch_optional(pool).await?.flatten())
}

/// Connects an origin under an id that its login was sealed for. It comes
/// after all others.
pub async fn add(
    connection: &mut PgConnection,
    id: Uuid,
    kind: Kind,
    wanted: &Wanted<'_>,
) -> Result<()> {
    let added = sqlx::query!(
        "INSERT INTO ferrex.origins
             (id, kind, name, address, login, stream_limit, home, position)
         SELECT $1, $2, btrim($3), $4, $5, $6, $7,
                coalesce(max(position) + 1, 0)
         FROM ferrex.origins WHERE removed_at IS NULL",
        id,
        kind.word(),
        wanted.name,
        wanted.address,
        wanted.login,
        wanted.stream_limit,
        wanted.home,
    );
    added.execute(connection).await.map_err(name_taken)?;
    Ok(())
}

/// Changes one. `false` if it is gone.
pub async fn change(
    connection: &mut PgConnection,
    id: Uuid,
    wanted: &Wanted<'_>,
) -> Result<bool> {
    let changed = sqlx::query!(
        "UPDATE ferrex.origins SET
             name = btrim($2), address = $3, login = coalesce($4, login),
             stream_limit = $5, home = $6,
             -- Another limit does not end what runs.
             revision = revision + CASE
                 WHEN address <> $3 OR $4::bytea IS NOT NULL THEN 1 ELSE 0 END
         WHERE id = $1 AND removed_at IS NULL",
        id,
        wanted.name,
        wanted.address,
        wanted.login,
        wanted.stream_limit,
        wanted.home,
    );
    let changed = changed.execute(connection).await.map_err(name_taken)?;
    Ok(changed.rows_affected() > 0)
}

/// Keeps the digits that both owners compare, or forgets them.
pub async fn compare(
    connection: &mut PgConnection,
    id: Uuid,
    code: Option<&str>,
) -> Result<()> {
    sqlx::query!(
        "UPDATE ferrex.origins SET code = $2 WHERE id = $1",
        id,
        code,
    )
    .execute(connection)
    .await?;
    Ok(())
}

fn name_taken(error: sqlx::Error) -> MediaError {
    let database = error.as_database_error();
    if database.is_some_and(|one| one.constraint() == Some("origins_by_name")) {
        return MediaError::Conflict("Something else has this name".into());
    }
    error.into()
}

/// Lets titles play from an origin, or not. They stay in the library either
/// way.
pub async fn enable(
    connection: &mut PgConnection,
    id: Uuid,
    enabled: bool,
) -> Result<bool> {
    let changed = sqlx::query!(
        "UPDATE ferrex.origins SET enabled = $2, revision = revision + 1
         WHERE id = $1 AND removed_at IS NULL AND enabled <> $2",
        id,
        enabled,
    );
    Ok(changed.execute(connection).await?.rows_affected() > 0)
}

/// Reconcile only the TV capability when a reviewed lineup activates.
/// Switching off live channels leaves the on-demand login and active
/// connections in place. The recorder retires its own previous tunes.
pub async fn set_live(
    connection: &mut PgConnection,
    ids: &[Uuid],
) -> Result<()> {
    sqlx::query!(
        "UPDATE ferrex.origins
         SET uses = CASE WHEN id = ANY($1::uuid[])
             THEN array_append(uses, 'live')
             ELSE array_remove(uses, 'live') END
         WHERE kind = 'xtream' AND removed_at IS NULL
           AND ('live' = ANY(uses)) IS DISTINCT FROM (id = ANY($1::uuid[]))",
        ids,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Remembers that an origin has answered, and what its login may do.
pub async fn answered(
    pool: &PgPool,
    id: Uuid,
    account: &Account,
) -> Result<()> {
    let streams = account.streams.and_then(|one| i32::try_from(one).ok());
    sqlx::query!(
        "UPDATE ferrex.origins SET
             answered_at = now(), trouble = NULL, trouble_since = NULL,
             code = NULL, allowed_streams = $2, access_ends = $3
         WHERE id = $1",
        id,
        streams,
        account.ends,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Remembers why an origin did not do what was asked. The same reason again
/// keeps its time.
pub async fn failed(
    pool: &PgPool,
    id: Uuid,
    error: &SourceError,
) -> Result<()> {
    sqlx::query!(
        "UPDATE ferrex.origins SET
             trouble = $2,
             trouble_since = CASE WHEN trouble = $2 THEN trouble_since
                                  ELSE now() END
         WHERE id = $1 AND removed_at IS NULL",
        id,
        error.code(),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Takes back what [`failed`] said, because an origin has sent a film after
/// all. Whether its catalogue makes sense is seen with the next look.
pub async fn sends(pool: &PgPool, id: Uuid) -> Result<()> {
    sqlx::query!(
        "UPDATE ferrex.origins SET
             answered_at = now(), trouble = NULL, trouble_since = NULL
         WHERE id = $1 AND trouble <> 'source-unexpected'",
        id,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Disconnects an origin and forgets its login at once. [`clear`] takes its
/// titles out. The name comes back, for the record of the change.
pub async fn remove(
    connection: &mut PgConnection,
    id: Uuid,
) -> Result<Option<String>> {
    let name = sqlx::query_scalar!(
        "UPDATE ferrex.origins SET
             removed_at = now(), login = NULL, enabled = false,
             revision = revision + 1
         WHERE id = $1 AND removed_at IS NULL
         RETURNING name",
        id,
    );
    Ok(name.fetch_optional(connection).await?)
}

/// Origins that were disconnected and still have titles or offers, such as
/// after a restart.
pub async fn left_behind(pool: &PgPool) -> Result<Vec<Uuid>> {
    let left = sqlx::query_scalar!(
        "SELECT id FROM ferrex.origins origin
         WHERE removed_at IS NOT NULL AND (
             EXISTS (SELECT FROM ferrex.media_files file
                     WHERE file.origin_id = origin.id AND file.is_available)
             OR EXISTS (SELECT FROM ferrex.origin_offers offer
                        WHERE offer.origin_id = origin.id))
         ORDER BY removed_at",
    );
    Ok(left.fetch_all(pool).await?)
}

/// Takes what an origin had out of the library, a little at a time so that
/// nobody waits for it, and forgets its catalogue.
pub async fn clear(pool: &PgPool, id: Uuid) -> Result<u64> {
    let mut gone = 0;
    loop {
        let some = retry_transaction(
            pool,
            TransactionIsolation::ReadCommitted,
            "clear_origin",
            |tx| {
                Box::pin(async move {
                    let files = sqlx::query_scalar!(
                        "SELECT id FROM ferrex.media_files
                         WHERE origin_id = $1 AND is_available
                         ORDER BY id LIMIT 256 FOR NO KEY UPDATE",
                        id,
                    );
                    let files = files.fetch_all(&mut **tx).await?;
                    withdraw(tx, &files, "origin_removed").await?;
                    Ok(files.len())
                })
            },
        )
        .await?;
        if some == 0 {
            break;
        }
        gone += some as u64;
    }
    // Episodes point at their series, so they go first. All of them at once
    // would keep everybody waiting who looks for a title.
    loop {
        let some = sqlx::query!(
            "DELETE FROM ferrex.origin_offers WHERE id IN (
                 SELECT id FROM ferrex.origin_offers WHERE origin_id = $1
                 ORDER BY series_id IS NULL, id LIMIT 1000)",
            id,
        );
        if some.execute(pool).await?.rows_affected() == 0 {
            break;
        }
    }
    sqlx::query!(
        "WITH rules AS (DELETE FROM ferrex.origin_rules WHERE origin_id = $1)
         DELETE FROM ferrex.origin_sections WHERE origin_id = $1",
        id,
    )
    .execute(pool)
    .await?;
    Ok(gone)
}

/// Files that nobody can play any more. A title that is somewhere else as well
/// goes by that from now on. Otherwise it leaves the lists, and comes back
/// with what people watched if it ever gets another file.
pub(crate) async fn withdraw(
    connection: &mut PgConnection,
    files: &[Uuid],
    reason: &str,
) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        "UPDATE ferrex.media_files SET
             is_available = false, tombstoned_at = now(),
             tombstone_reason = $2, missing_since = NULL, updated_at = now()
         WHERE id = ANY($1) AND origin_id IS NOT NULL",
        files,
        reason,
    )
    .execute(&mut *connection)
    .await?;
    go_by_other_files(connection, files).await
}
