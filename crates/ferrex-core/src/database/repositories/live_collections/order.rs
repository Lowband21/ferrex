//! Explicit saved order survives refresh; newly eligible members append.
use super::*;

pub(crate) async fn enabled_on(
    connection: &mut sqlx::PgConnection,
    collection: CollectionId,
) -> Result<bool> {
    Ok(sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM live_collection_order_versions WHERE collection_id=$1) AS \"enabled!\"", collection.0).fetch_one(connection).await?)
}

pub(super) async fn retain_on(
    tx: &mut Transaction<'_, Postgres>,
    collection: CollectionId,
    previous: &[MediaID],
    members: Vec<MediaID>,
) -> Result<Vec<MediaID>> {
    if !enabled_on(tx, collection).await? {
        return Ok(members);
    }
    let present: std::collections::HashSet<_> =
        members.iter().copied().collect();
    let mut ordered = previous
        .iter()
        .copied()
        .filter(|id| present.contains(id))
        .collect::<Vec<_>>();
    for id in members {
        if !ordered.contains(&id) {
            ordered.push(id);
        }
    }
    Ok(ordered)
}

pub(super) async fn save_on(
    tx: &mut Transaction<'_, Postgres>,
    collection: CollectionId,
    overlay: i64,
    members: &[MediaID],
) -> Result<()> {
    sqlx::query!("INSERT INTO live_collection_order_versions(collection_id,overlay_revision,ordered_members) VALUES($1,$2,$3)",collection.0,overlay,serde_json::to_value(members)?).execute(&mut **tx).await?;
    Ok(())
}
