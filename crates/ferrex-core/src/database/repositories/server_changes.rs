//! The record of changes. Rows are added and never touched again; the
//! database refuses anything else.

use ferrex_model::LibraryId;
use ipnetwork::IpNetwork;
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::{
    domain::server_changes::{Author, Change, Target},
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
