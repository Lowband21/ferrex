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

/// Only order known surviving identities. Admission, filtering and capacity
/// have already been decided by the live owner; unknown replacements append.
pub(super) fn apply_intent(
    intent: &crate::api::types::collection_authoring::LiveOrderIntent,
    original: &std::collections::HashMap<
        crate::api::types::collections::CollectionMemberKey,
        MediaID,
    >,
    added: &std::collections::HashMap<String, MediaID>,
    members: Vec<MediaID>,
) -> Result<Vec<MediaID>> {
    use crate::api::types::collection_authoring::{
        CollectionEditKey, LiveOrderIntent,
    };
    use std::collections::HashSet;
    let LiveOrderIntent::SurvivorsThenAppendV1 { keys } = intent;
    let error = super::super::collections::atomic_edits::edit_error;
    let mut seen = HashSet::new();
    let mut ranked = Vec::with_capacity(keys.len());
    // Validate references and alias identity BEFORE pruning absent titles.
    for key in keys {
        let media = match key {
            CollectionEditKey::Existing { item_key } => original.get(item_key),
            CollectionEditKey::Added { client_key } => added.get(client_key),
        }
        .copied()
        .ok_or_else(|| error("collection_live_order_intent_unknown_key"))?;
        if !seen.insert(media) {
            return Err(error("collection_live_order_intent_duplicate"));
        }
        ranked.push(media);
    }
    let known = original
        .values()
        .chain(added.values())
        .copied()
        .collect::<HashSet<_>>();
    if members
        .iter()
        .any(|media| known.contains(media) && !seen.contains(media))
    {
        return Err(error("collection_live_order_intent_missing_survivor"));
    }
    let present = members.iter().copied().collect::<HashSet<_>>();
    ranked.retain(|media| present.contains(media));
    for media in members {
        if !seen.contains(&media) {
            ranked.push(media);
        }
    }
    Ok(ranked)
}
