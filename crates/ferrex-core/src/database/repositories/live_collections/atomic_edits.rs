//! Live-owned batch overlays and publication, inside the caller's transaction.
use super::*;
use crate::{
    api::types::{collection_authoring::*, collections::CollectionMemberKey},
    database::repositories::collections::{
        PostgresCollectionRepository,
        atomic_edits::{edit_error, resolve_edit_order},
    },
};
use std::collections::HashMap;

impl LiveCollectionRepository {
    pub(crate) async fn atomic_edits_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        collection: CollectionId,
        request: &SaveCollectionEditsRequest,
    ) -> Result<(Vec<CollectionAuthoringOutcome>, LiveCollectionVersion)> {
        if request.duplicate_policy.is_some() {
            return Err(edit_error(
                "collection_live_duplicate_policy_unsupported",
            ));
        }
        let row=sqlx::query!("SELECT policy_revision,membership_revision,overlay_revision,policy,pinned,excluded,members,generated_members FROM live_collection_heads WHERE collection_id=$1 AND owner_id=$2 FOR UPDATE",collection.0,corpus.account_id()).fetch_optional(&mut **tx).await?.ok_or_else(absent)?;
        let mut version = LiveCollectionVersion {
            policy: row.policy_revision,
            membership: row.membership_revision,
            overlay: row.overlay_revision,
        };
        if !matches!(request.expected, CollectionEditVersion::Live{version:expected,..} if expected==version)
        {
            return Err(conflict());
        }
        require_pipeline(&row.policy["discovery"])?;
        let policy: LiveCollectionPolicy = serde_json::from_value(row.policy)?;
        let mut pinned: Vec<MediaID> = serde_json::from_value(row.pinned)?;
        let mut excluded: Vec<MediaID> = serde_json::from_value(row.excluded)?;
        let previous: Vec<MediaID> = serde_json::from_value(row.members)?;
        let generated: Vec<MediaID> =
            serde_json::from_value(row.generated_members)?;
        let key_for = |media: &MediaID| {
            PostgresCollectionRepository::opaque_edit_key(
                collection,
                &CollectionMemberKey::for_media(media),
            )
        };
        let original_keys = previous
            .iter()
            .map(|id| Ok((key_for(id)?, *id)))
            .collect::<Result<HashMap<_, _>>>()?;
        let mut additions = HashMap::new();
        let mut added_media = HashMap::new();
        let mut outcomes = vec![];
        let mut has_pin = false;
        for (edit_index, edit) in request.edits.iter().enumerate() {
            let (media, action, client_key) = match edit {
                CollectionEdit::Add {
                    client_key,
                    media_id,
                    title_override,
                } => {
                    if title_override.is_some() {
                        return Err(edit_error(
                            "collection_live_title_override_unsupported",
                        ));
                    }
                    kind_id(*media_id)?;
                    if Self::eligible(tx, corpus, &[*media_id])
                        .await?
                        .is_empty()
                    {
                        return Err(absent());
                    }
                    has_pin = true;
                    (
                        *media_id,
                        LiveOverlayAction::Pin,
                        Some(client_key.clone()),
                    )
                }
                CollectionEdit::Remove { item_key } => (
                    *original_keys.get(item_key).ok_or_else(|| {
                        edit_error("collection_edit_unknown_member")
                    })?,
                    LiveOverlayAction::Exclude,
                    None,
                ),
                CollectionEdit::ClearOverlay { media_id } => {
                    kind_id(*media_id)?;
                    (*media_id, LiveOverlayAction::Clear, None)
                }
            };
            pinned.retain(|v| *v != media);
            excluded.retain(|v| *v != media);
            let status = match action {
                LiveOverlayAction::Pin => {
                    pinned.push(media);
                    "pinned"
                }
                LiveOverlayAction::Exclude => {
                    excluded.push(media);
                    "excluded"
                }
                LiveOverlayAction::Clear => "cleared",
            };
            let key = key_for(&media)?;
            if let Some(client) = &client_key {
                additions.insert(client.clone(), key.clone());
                added_media.insert(client.clone(), media);
            }
            outcomes.push(CollectionAuthoringOutcome {
                edit_index,
                client_key,
                member_key: Some(key),
                status: status.into(),
            });
        }
        let mut effective = policy.discovery.clone();
        effective.pinned_media_ids = pinned.clone();
        for id in &excluded {
            if !effective.filters.exclude_media_ids.contains(id) {
                effective.filters.exclude_media_ids.push(*id);
            }
        }
        validate_discovery_request(&effective)?;
        if has_pin {
            self.validate_pins(tx, corpus, &effective).await?;
        }
        let mut members = pinned.clone();
        for id in generated {
            if !members.contains(&id) && !excluded.contains(&id) {
                members.push(id);
            }
        }
        members = self
            .filter_member_ids(tx, corpus, &effective, &members)
            .await?;
        members.truncate(policy.discovery.target_count);
        members = order::retain_on(tx, collection, &previous, members).await?;
        if let Some(requested) = &request.order {
            let keyed = members
                .iter()
                .map(|id| Ok((key_for(id)?, *id)))
                .collect::<Result<HashMap<_, _>>>()?;
            let keys =
                members.iter().map(&key_for).collect::<Result<Vec<_>>>()?;
            members = resolve_edit_order(requested, &keys, &additions)?
                .into_iter()
                .map(|key| keyed[&key])
                .collect();
        }
        if let Some(intent) = &request.live_order_intent {
            members = order::apply_intent(
                intent,
                &original_keys,
                &added_media,
                members,
            )?;
        }
        version.overlay =
            version.overlay.checked_add(1).ok_or_else(conflict)?;
        version.membership =
            version.membership.checked_add(1).ok_or_else(conflict)?;
        sqlx::query!("UPDATE live_collection_heads SET overlay_revision=$2,membership_revision=$3,pinned=$4,excluded=$5,members=$6,lease_id=NULL,lease_until=NULL,updated_at=now() WHERE collection_id=$1",collection.0,version.overlay,version.membership,serde_json::to_value(&pinned)?,serde_json::to_value(&excluded)?,serde_json::to_value(&members)?).execute(&mut **tx).await?;
        sqlx::query!("INSERT INTO live_collection_overlay_versions(collection_id,revision,pinned,excluded) VALUES($1,$2,$3,$4)",collection.0,version.overlay,serde_json::to_value(&pinned)?,serde_json::to_value(&excluded)?).execute(&mut **tx).await?;
        if request.order.is_some() || request.live_order_intent.is_some() {
            order::save_on(tx, collection, version.overlay, &members).await?;
        }
        Self::publish_members(tx, corpus, collection, version, &members, None)
            .await?;
        Ok((outcomes, version))
    }
}
