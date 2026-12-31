//! Who may watch from an origin.

use crate::error::Result;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// The accounts that may, or `None` for everybody.
pub async fn of(pool: &PgPool, origin: Uuid) -> Result<Option<Vec<Uuid>>> {
    let row = sqlx::query!(
        r#"
        SELECT for_everybody, ARRAY(
            SELECT user_id FROM ferrex.origin_viewers
            WHERE origin_id = $1 ORDER BY user_id) AS "viewers!"
        FROM ferrex.origins WHERE id = $1
        "#,
        origin,
    );
    let row = row.fetch_optional(pool).await?;
    Ok(row.filter(|row| !row.for_everybody).map(|row| row.viewers))
}

/// Keeps an origin to these accounts, or lets everybody watch from it. Leaves
/// out accounts that are gone. `false` if the origin is.
pub async fn keep_to(
    connection: &mut PgConnection,
    origin: Uuid,
    viewers: Option<&[Uuid]>,
) -> Result<bool> {
    let changed = sqlx::query!(
        "UPDATE ferrex.origins SET for_everybody = $2
         WHERE id = $1 AND removed_at IS NULL",
        origin,
        viewers.is_none(),
    );
    if changed.execute(&mut *connection).await?.rows_affected() == 0 {
        return Ok(false);
    }
    let viewers = viewers.unwrap_or_default();
    sqlx::query!(
        "DELETE FROM ferrex.origin_viewers
         WHERE origin_id = $1 AND user_id <> ALL($2)",
        origin,
        viewers,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "INSERT INTO ferrex.origin_viewers (origin_id, user_id)
         SELECT $1, id FROM ferrex.users WHERE id = ANY($2)
         ON CONFLICT DO NOTHING",
        origin,
        viewers,
    )
    .execute(connection)
    .await?;
    Ok(true)
}

/// Whether one account may.
pub async fn may_watch(
    pool: &PgPool,
    user: Uuid,
    origin: Uuid,
) -> Result<bool> {
    let may = sqlx::query_scalar!(
        r#"SELECT ferrex.may_watch_from($1, $2) AS "may!""#,
        user,
        origin,
    );
    Ok(may.fetch_one(pool).await?)
}
