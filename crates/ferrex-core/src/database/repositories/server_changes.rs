//! The record of changes. Rows are added and never touched again; the
//! database refuses anything else.

use chrono::{DateTime, Utc};
use ferrex_model::LibraryId;
use ipnetwork::IpNetwork;
use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

use crate::{
    api::types::server_changes::{
        ChangeActor, ChangeTarget, ServerChange, ServerChangesPage,
        ServerChangesQuery,
    },
    domain::server_changes::{Author, Change, LIBRARY, Target},
    error::{MediaError, Result},
};

impl Target {
    /// An account by the name it has now.
    pub async fn find_user<'e>(
        store: impl PgExecutor<'e>,
        id: Uuid,
    ) -> Result<Self> {
        let name = sqlx::query_scalar!(
            r#"SELECT username::text AS "name!" FROM ferrex.users WHERE id = $1"#,
            id
        );
        let name = name.fetch_optional(store).await?;
        let name = name
            .ok_or_else(|| MediaError::NotFound("Account not found".into()))?;
        Ok(Self::user(id, &name))
    }

    /// A library by the name it has now.
    pub async fn find_library<'e>(
        store: impl PgExecutor<'e>,
        id: LibraryId,
    ) -> Result<Self> {
        let name = sqlx::query_scalar!(
            "SELECT name FROM ferrex.libraries WHERE id = $1",
            id.0
        );
        let name = name.fetch_optional(store).await?;
        let name = name
            .ok_or_else(|| MediaError::NotFound("Library not found".into()))?;
        Ok(Self::library(id, &name))
    }
}

impl Author {
    /// Adds a change to the record. Pass the transaction that makes the
    /// change: then both are kept, or neither. An edit that changed nothing
    /// is not recorded.
    pub async fn record<'e>(
        &self,
        store: impl PgExecutor<'e>,
        change: impl Into<Option<Change>>,
    ) -> Result<()> {
        let Some(change) = change.into() else {
            return Ok(());
        };
        let action = change.action;
        let added = sqlx::query!(
            r#"
            INSERT INTO ferrex.server_changes (
                actor_id, actor_name, address, device, action, target_kind,
                target_id, target_name, summary, before, after, library_ids,
                private, operation_id
            )
            VALUES (
                $1,
                COALESCE(
                    (SELECT username::text FROM ferrex.users WHERE id = $1),
                    $14
                ),
                $2,
                COALESCE(
                    (SELECT device_name FROM ferrex.auth_device_sessions
                     WHERE id = $3),
                    $4
                ),
                $5, $6, $7, $8, $9, $10, $11, $12,
                EXISTS (
                    SELECT 1 FROM ferrex.libraries
                    WHERE id = ANY($12) AND private_owner_id IS NOT NULL
                ),
                $13
            )
            ON CONFLICT (action, operation_id) WHERE operation_id IS NOT NULL
                DO NOTHING
            "#,
            self.account,
            self.address.map(IpNetwork::from),
            self.device,
            self.agent,
            action,
            change.target.kind,
            change.target.id,
            change.target.name,
            change.summary,
            change.before,
            change.after,
            &change.libraries,
            change.operation,
            self.name,
        )
        .execute(store)
        .await;
        if let Err(error) = added {
            tracing::error!(action, %error, "a change was not recorded");
            return Err(error.into());
        }
        Ok(())
    }
}

/// Reads the record.
#[derive(Debug, Clone)]
pub struct ServerChanges {
    pool: PgPool,
}

const PAGE: u32 = 50;
const LARGEST_PAGE: u32 = 200;

impl ServerChanges {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The changes that match, the newest first. `reader` learns nothing
    /// about libraries they may not see.
    pub async fn page(
        &self,
        reader: Uuid,
        query: &ServerChangesQuery,
    ) -> Result<ServerChangesPage> {
        let person = query.person.as_deref().map(str::trim);
        let account = person.and_then(|person| person.parse::<Uuid>().ok());
        let name = person.filter(|_| account.is_none()).map(str::to_lowercase);
        let after = query.cursor.as_deref().map(read_cursor).transpose()?;
        let (after_time, after_id) = after.unzip();
        let limit = query.limit.unwrap_or(PAGE).clamp(1, LARGEST_PAGE);
        // One more tells whether another page follows.
        let mut rows = sqlx::query!(
            r#"
            SELECT c.id, c.changed_at, c.actor_id, c.actor_name,
                   host(c.address) AS address, c.device, c.action,
                   c.target_kind, c.target_id, c.target_name, c.summary,
                   c.before, c.after,
                   NOT EXISTS (
                       SELECT 1 FROM unnest(c.library_ids) AS named(id)
                       LEFT JOIN ferrex.libraries l ON l.id = named.id
                       -- Nobody has access to a library that is gone. People
                       -- with access to all may know about ordinary ones.
                       WHERE CASE WHEN l.id IS NULL
                           THEN c.private OR NOT EXISTS (
                               SELECT 1 FROM ferrex.account_content_policies
                               WHERE account_id = $1 AND all_libraries
                           )
                           ELSE NOT ferrex.content_account_can_read_library(
                               $1, l.id
                           )
                       END
                   ) AS "visible!"
            FROM ferrex.server_changes c
            WHERE ($2::uuid IS NULL OR c.actor_id = $2)
              AND ($3::text IS NULL OR c.actor_name = $3)
              AND ($4::text IS NULL OR starts_with(c.action, $4))
              AND ($5::text IS NULL OR c.target_kind = $5)
              AND ($6::text IS NULL OR c.target_id = $6)
              AND ($7::timestamptz IS NULL OR c.changed_at >= $7)
              AND ($8::timestamptz IS NULL OR c.changed_at < $8)
              AND ($9::timestamptz IS NULL OR (c.changed_at, c.id) < ($9, $10::uuid))
            ORDER BY c.changed_at DESC, c.id DESC
            LIMIT $11
            "#,
            reader,
            account,
            name,
            query.action,
            query.target_kind,
            query.target_id,
            query.since,
            query.until,
            after_time,
            after_id,
            i64::from(limit) + 1,
        )
        .fetch_all(&self.pool)
        .await?;
        let more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let next_cursor = rows
            .last()
            .filter(|_| more)
            .map(|row| write_cursor(row.changed_at, row.id));
        let changes = rows.into_iter().map(|row| {
            let nameless = !row.visible && row.target_kind == LIBRARY;
            ServerChange {
                id: row.id,
                changed_at: row.changed_at,
                actor: row.actor_name.map(|name| ChangeActor {
                    id: row.actor_id,
                    name,
                }),
                address: row.address,
                device: row.device,
                action: row.action,
                target: ChangeTarget {
                    kind: row.target_kind,
                    id: row.target_id.filter(|_| !nameless),
                    name: row.target_name.filter(|_| !nameless),
                },
                summary: if nameless {
                    "Concerned a library that you may not see".into()
                } else {
                    row.summary
                },
                before: row.before.filter(|_| row.visible),
                after: row.after.filter(|_| row.visible),
                withheld: !row.visible,
            }
        });
        Ok(ServerChangesPage {
            changes: changes.collect(),
            next_cursor,
        })
    }
}

/// Two changes can have the same time, so the id counts too.
fn write_cursor(time: DateTime<Utc>, id: Uuid) -> String {
    format!("{}_{id}", time.timestamp_micros())
}

fn read_cursor(cursor: &str) -> Result<(DateTime<Utc>, Uuid)> {
    let parts = cursor.split_once('_').and_then(|(time, id)| {
        let time = DateTime::from_timestamp_micros(time.parse().ok()?)?;
        Some((time, id.parse().ok()?))
    });
    parts.ok_or_else(|| {
        MediaError::InvalidMedia(
            "This cursor is not one of ours. Start again without it.".into(),
        )
    })
}
