//! Titles that nobody can be sure about, and what is known about each.

use super::{catalogue::told, rules::Rule, taken::Offered};
use crate::{domain::scan::actors::provider::doubt::Evidence, error::Result};
use sqlx::PgPool;
use uuid::Uuid;

/// Those that belong in a library and that nobody has looked at more closely
/// yet, the newest first.
pub async fn open(
    pool: &PgPool,
    origin: Uuid,
    rules: &[Rule],
    limit: i64,
) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar!(
        r#"
        SELECT (seen.offer).id AS "id!"
        FROM ferrex.origin_standing($1, $2) seen
        WHERE (seen.offer).matched IN ('doubtful', 'none') AND seen.unclear
          AND (seen.offer).evidence IS NULL
        ORDER BY coalesce(
            (seen.offer).changed_at, (seen.offer).first_seen) DESC, 1
        LIMIT $3
        "#,
        origin,
        told(rules),
        limit,
    )
    .fetch_all(pool)
    .await?)
}

/// Keeps what somebody has found out about one. `false` if the origin means
/// something else by now, or somebody has said what it is.
pub async fn keep(
    pool: &PgPool,
    offer: &Offered,
    evidence: &Evidence,
) -> Result<bool> {
    let kept = sqlx::query!(
        "UPDATE ferrex.origin_offers SET evidence = $2
         WHERE id = $1 AND matched IN ('doubtful', 'none') AND name = $3",
        offer.id,
        serde_json::to_value(evidence)?,
        offer.name,
    );
    Ok(kept.execute(pool).await?.rows_affected() > 0)
}

/// Writes down which title one is after all. `false` as for [`keep`].
pub async fn settle(
    pool: &PgPool,
    offer: &Offered,
    tmdb_id: u64,
) -> Result<bool> {
    let Ok(tmdb_id) = i64::try_from(tmdb_id) else {
        return Ok(false);
    };
    let settled = sqlx::query!(
        "UPDATE ferrex.origin_offers
         SET matched = 'found', tmdb_id = $2, evidence = NULL
         WHERE id = $1 AND matched IN ('doubtful', 'none') AND name = $3",
        offer.id,
        tmdb_id,
        offer.name,
    );
    Ok(settled.execute(pool).await?.rows_affected() > 0)
}
