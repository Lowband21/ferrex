//! One transaction for a complete staged manual/live Save and its receipt.
use super::*;
use super::{
    authoring::{bounded, version},
    browse_query::authority,
};
use crate::{
    api::types::collection_authoring::*,
    application::lab_selection::canonical_hash,
    domain::content_access::AuthorizedCorpus,
};
use sqlx::{Postgres, Transaction};

pub(crate) fn edit_error(message: &str) -> MediaError {
    MediaError::Conflict(message.into())
}

/// Resolve aliases only against the final complete set; prefixes are invalid.
pub(crate) fn resolve_edit_order(
    requested: &[CollectionEditKey],
    current: &[CollectionMemberKey],
    added: &HashMap<String, CollectionMemberKey>,
) -> Result<Vec<CollectionMemberKey>> {
    let mut result = Vec::with_capacity(requested.len());
    let mut seen = HashSet::new();
    for key in requested {
        let key = match key {
            CollectionEditKey::Existing { item_key } => item_key.clone(),
            CollectionEditKey::Added { client_key } => {
                added.get(client_key).cloned().ok_or_else(|| {
                    edit_error("collection_edit_unknown_client_key")
                })?
            }
        };
        if !current.contains(&key) || !seen.insert(key.clone()) {
            return Err(edit_error("collection_edit_order_not_complete"));
        }
        result.push(key);
    }
    if result.len() != current.len() {
        return Err(edit_error("collection_edit_order_not_complete"));
    }
    Ok(result)
}

impl PostgresCollectionRepository {
    pub async fn save_collection_edits(
        &self,
        owner: Uuid,
        id: CollectionId,
        request: SaveCollectionEditsRequest,
    ) -> Result<CollectionAuthoringReceipt> {
        Self::validate_edits(&request)?;
        let payload = canonical_hash(&("collection_edits_v1", id, &request))?;
        bounded(async {
            for attempt in 0..3 {
                let result = self.save_edits_once(owner, id, &request, &payload).await;
                let retry = matches!(&result, Err(MediaError::Database(sqlx::Error::Database(e))) if matches!(e.code().as_deref(), Some("40001"|"40P01"|"23505")));
                if !retry || attempt == 2 { return result; }
            }
            unreachable!()
        }).await
    }

    pub(super) fn validate_edits(
        request: &SaveCollectionEditsRequest,
    ) -> Result<()> {
        version(request.schema_version)?;
        if request.order.is_some() && request.live_order_intent.is_some() {
            return Err(edit_error("collection_edit_order_modes_conflict"));
        }

        if request.operation_id.is_nil()
            || request.edits.len() > COLLECTION_EDIT_LIMIT
            || request
                .order
                .as_ref()
                .is_some_and(|v| v.len() > BROWSE_MEMBER_LIMIT)
            || request.live_order_intent.as_ref().is_some_and(|intent| {
                let LiveOrderIntent::SurvivorsThenAppendV1 { keys } = intent;
                keys.len() > BROWSE_MEMBER_LIMIT
            })
            || request
                .title
                .as_ref()
                .is_some_and(|v| v.trim().is_empty() || v.len() > 512)
        {
            return Err(edit_error("collection_edit_invalid_request"));
        }
        let mut clients = HashSet::new();
        for edit in &request.edits {
            if let CollectionEdit::Add {
                client_key,
                title_override,
                ..
            } = edit
            {
                if client_key.trim().is_empty()
                    || client_key.len() > 128
                    || !clients.insert(client_key)
                    || title_override
                        .as_ref()
                        .is_some_and(|v| v.trim().is_empty() || v.len() > 1000)
                {
                    return Err(edit_error("collection_edit_invalid_add"));
                }
            }
        }
        Ok(())
    }

    async fn save_edits_once(
        &self,
        owner: Uuid,
        id: CollectionId,
        request: &SaveCollectionEditsRequest,
        payload: &str,
    ) -> Result<CollectionAuthoringReceipt> {
        let mut tx = self.authoring_tx().await?;
        Self::authoring_fence_on(&mut tx, owner).await?;
        let corpus = super::channel_source::corpus_on(&mut tx, owner).await?;
        if let Some(receipt) = Self::write_receipt_on(
            &mut tx,
            &corpus,
            request.operation_id,
            payload,
        )
        .await?
        {
            tx.commit().await?;
            return Ok(receipt);
        }
        let receipt = self
            .edits_write_on(&mut tx, &corpus, id, request, payload)
            .await?;
        tx.commit().await?;
        Ok(receipt)
    }

    pub(super) async fn edits_write_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
        request: &SaveCollectionEditsRequest,
        payload: &str,
    ) -> Result<CollectionAuthoringReceipt> {
        let owner = corpus.account_id();
        sqlx::query!("SELECT id FROM collection_definitions WHERE id=$1 AND owner_type='user' AND owner_user_id=$2 AND visibility<>'system' AND kind='manual' AND deleted_at IS NULL AND archived_at IS NULL FOR UPDATE", id.0, owner)
            .fetch_optional(&mut **tx).await?.ok_or_else(|| MediaError::NotFound("Editable collection".into()))?;
        let snapshot = Self::editable_snapshot_on(tx, corpus, id).await?;
        if request.live_order_intent.is_some()
            && !matches!(
                &snapshot.state.definition,
                CollectionAuthoringDefinition::Live {
                    policy:
                        crate::api::types::live_collections::LiveCollectionPolicyState::Configured { .. },
                    ..
                }
            )
        {
            return Err(edit_error("collection_live_order_intent_unsupported"));
        }

        if snapshot.observation != request.expected_observation {
            return Err(edit_error("collection_edit_observation_changed"));
        }
        let expected_matches =
            match (&request.expected, snapshot.observation.live_version) {
                (
                    CollectionEditVersion::Manual {
                        definition_revision,
                    },
                    None,
                ) => *definition_revision == snapshot.state.definition_revision,
                (
                    CollectionEditVersion::Live {
                        definition_revision,
                        version,
                    },
                    Some(current),
                ) => {
                    *definition_revision == snapshot.state.definition_revision
                        && *version == current
                }
                _ => false,
            };
        if !expected_matches {
            return Err(edit_error("collection_edit_version_changed"));
        }
        let (outcomes, live_version) =
            if snapshot.observation.live_version.is_some() {
                let result =
                super::super::live_collections::LiveCollectionRepository::new(
                    self.pool.clone(),
                )
                .atomic_edits_on(tx, corpus, id, request)
                .await?;
                (result.0, Some(result.1))
            } else {
                (
                    Self::manual_edits_on(
                        tx,
                        corpus,
                        id,
                        request,
                        snapshot.state.duplicate_policy,
                    )
                    .await?,
                    None,
                )
            };
        if let Some(title) = &request.title {
            sqlx::query!(
                "UPDATE collection_definitions SET title=$2 WHERE id=$1",
                id.0,
                title.trim()
            )
            .execute(&mut **tx)
            .await?;
        }
        let final_state = Self::editable_snapshot_on(tx, corpus, id).await?;
        let receipt = CollectionAuthoringReceipt {
            schema_version: 1,
            operation_id: request.operation_id,
            payload_hash: payload.into(),
            collection_id: id,
            base_revision: Some(snapshot.state.definition_revision),
            result_revision: final_state.state.definition_revision,
            definition_hash: canonical_hash(&(
                final_state.state.title,
                final_state.state.duplicate_policy,
                final_state.state.definition,
            ))?,
            membership_hash: final_state.observation.ordered_membership_hash,
            member_count: final_state.observation.member_count,
            outcomes,
            live_version,
            available: true,
            replayed: false,
        };
        sqlx::query!("INSERT INTO collection_authoring_operations(owner_id,server_id,operation_id,payload_hash,receipt,authority) VALUES($1,$2,$3,$4,$5,$6)",owner,corpus.server_id(),request.operation_id,payload,serde_json::to_value(&receipt)?,serde_json::to_value(authority(corpus))?).execute(&mut **tx).await?;
        Ok(receipt)
    }

    async fn manual_edits_on(
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
        request: &SaveCollectionEditsRequest,
        current_policy: CollectionDuplicatePolicy,
    ) -> Result<Vec<CollectionAuthoringOutcome>> {
        let rows = sqlx::query!("SELECT item_key,media_type::text AS \"kind!\",media_id,title_snapshot FROM collection_manual_memberships WHERE collection_id=$1 ORDER BY position_key,id",id.0).fetch_all(&mut **tx).await?;
        struct Entry {
            raw: String,
            key: CollectionMemberKey,
            media: MediaID,
            title: Option<String>,
            new: bool,
        }
        let mut entries = rows
            .into_iter()
            .map(|row| {
                Ok(Entry {
                    key: Self::opaque_edit_key(
                        id,
                        &CollectionMemberKey::new(&row.item_key),
                    )?,
                    raw: row.item_key,
                    media: super::channel_source::media_id(
                        &row.kind,
                        row.media_id,
                    )?,
                    title: row.title_snapshot,
                    new: false,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let originals = entries
            .iter()
            .map(|v| (v.key.clone(), v.raw.clone()))
            .collect::<HashMap<_, _>>();
        let add_ids = request
            .edits
            .iter()
            .filter_map(|e| match e {
                CollectionEdit::Add { media_id, .. } => {
                    Some(*media_id.as_uuid())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let available = super::channel_source::media_on(tx, corpus, &add_ids)
            .await?
            .into_iter()
            .filter(|v| v.available)
            .map(|v| (v.media_id, v.title))
            .collect::<HashMap<_, _>>();
        let policy = request.duplicate_policy.unwrap_or(current_policy);
        let mut added = HashMap::new();
        let mut outcomes = vec![];
        for (edit_index, edit) in request.edits.iter().enumerate() {
            let (client_key, member_key, status) = match edit {
                CollectionEdit::Add {
                    client_key,
                    media_id,
                    title_override,
                } => {
                    let title = available.get(media_id).ok_or_else(|| {
                        MediaError::NotFound("Added media".into())
                    })?;
                    let (key, status) = if let Some(existing) =
                        entries.iter_mut().find(|v| v.media == *media_id)
                    {
                        if policy == CollectionDuplicatePolicy::RejectDuplicates
                        {
                            return Err(edit_error(
                                "collection_edit_duplicate_rejected",
                            ));
                        }
                        // Existing manual storage is unique-work, including its legacy
                        // KeepAll policy. Report its exact no-op rather than inventing
                        // a second occurrence or dropping a supplied title edit.
                        if title_override.is_some() {
                            return Err(edit_error(
                                "collection_edit_duplicate_title_override",
                            ));
                        }
                        (existing.key.clone(), "already_present")
                    } else {
                        let raw = CollectionMemberKey::for_media(media_id);
                        let key = Self::opaque_edit_key(id, &raw)?;
                        entries.push(Entry {
                            raw: raw.into_string(),
                            key: key.clone(),
                            media: *media_id,
                            title: Some(
                                title_override
                                    .clone()
                                    .unwrap_or_else(|| title.clone()),
                            ),
                            new: true,
                        });
                        (key, "added")
                    };
                    added.insert(client_key.clone(), key.clone());
                    (Some(client_key.clone()), Some(key), status)
                }
                CollectionEdit::Remove { item_key } => {
                    if !originals.contains_key(item_key) {
                        return Err(edit_error(
                            "collection_edit_unknown_member",
                        ));
                    }
                    let before = entries.len();
                    entries.retain(|v| &v.key != item_key);
                    (
                        None,
                        Some(item_key.clone()),
                        if entries.len() == before {
                            "already_absent"
                        } else {
                            "removed"
                        },
                    )
                }
                CollectionEdit::ClearOverlay { .. } => {
                    return Err(edit_error("collection_edit_not_live"));
                }
            };
            outcomes.push(CollectionAuthoringOutcome {
                edit_index,
                client_key,
                member_key,
                status: status.into(),
            });
        }
        if entries.len() > BROWSE_MEMBER_LIMIT {
            return Err(edit_error("collection_edit_too_large"));
        }
        if let Some(order) = &request.order {
            let keys =
                entries.iter().map(|v| v.key.clone()).collect::<Vec<_>>();
            let ordered = resolve_edit_order(order, &keys, &added)?;
            let ranks = ordered
                .into_iter()
                .enumerate()
                .map(|(i, key)| (key, i))
                .collect::<HashMap<_, _>>();
            entries.sort_by_key(|v| ranks[&v.key]);
        }
        let remaining = entries
            .iter()
            .filter(|v| !v.new)
            .map(|v| v.raw.clone())
            .collect::<Vec<_>>();
        sqlx::query!("DELETE FROM collection_manual_memberships WHERE collection_id=$1 AND NOT(item_key=ANY($2))",id.0,&remaining).execute(&mut **tx).await?;
        // Move existing positions out of the destination range inside this tx.
        sqlx::query!("WITH shifted AS (SELECT id,GREATEST(MAX(position_key) OVER(),100000::numeric)+ROW_NUMBER() OVER(ORDER BY position_key,id) AS position FROM collection_manual_memberships WHERE collection_id=$1) UPDATE collection_manual_memberships m SET position_key=s.position FROM shifted s WHERE m.id=s.id",id.0).execute(&mut **tx).await?;
        for (position, entry) in entries.iter().enumerate() {
            let position = position as i64;
            if entry.new {
                let kind = Self::encode_media_kind(Self::media_kind_from_id(
                    entry.media,
                ));
                sqlx::query!("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,title_snapshot,position_key,added_by) VALUES($1,$2,$3::text::media_type,$4,$5,$6::bigint::numeric,$7)",id.0,entry.raw,kind,*entry.media.as_uuid(),entry.title,position,corpus.account_id()).execute(&mut **tx).await?;
            } else {
                sqlx::query!("UPDATE collection_manual_memberships SET position_key=$3::bigint::numeric,updated_at=now() WHERE collection_id=$1 AND item_key=$2",id.0,entry.raw,position).execute(&mut **tx).await?;
            }
        }
        let policy = Self::encode_duplicate_policy(policy);
        sqlx::query!("UPDATE collection_definitions SET duplicate_policy=$2,revision=revision+1,etag=concat('collection:',id::text,':v',revision+1),updated_at=now() WHERE id=$1",id.0,policy).execute(&mut **tx).await?;
        Ok(outcomes)
    }
}

impl PostgresCollectionRepository {
    /// Compatibility for older MoveItem callers: partial position assignments,
    /// optional legacy CAS, no invented client operation/receipt identity.
    pub(super) async fn legacy_manual_reorder_atomic(
        &self,
        id: CollectionId,
        request: ManualReorderCollectionItemsRequest,
    ) -> Result<ManualReorderCollectionItemsResponse> {
        bounded(async {
            // READ COMMITTED lets a waiter check the winning writer's revision
            // after taking the definition lock, including callers without CAS.
            let mut tx = self.pool.begin().await?;
            sqlx::query!("SET TRANSACTION ISOLATION LEVEL READ COMMITTED").execute(&mut *tx).await?;
            sqlx::query!("SET LOCAL statement_timeout = '5s'").execute(&mut *tx).await?;
            if let Some(expected) = &self.corpus {
                let current = super::channel_source::corpus_on(&mut tx, expected.account_id()).await?;
                if authority(expected) != authority(&current) { return Err(edit_error("collection_authority_changed")); }
            }
            let scope_account = self.corpus.as_ref().map(|v| v.account_id());
            let scope_libraries = self.authorized_libraries();
            let row = sqlx::query!("SELECT kind::text AS \"kind!\",definition_engine,contract_version,revision,etag FROM collection_definitions WHERE id=$1 AND deleted_at IS NULL AND ($2::uuid IS NULL OR owner_user_id=$2) AND ($3::uuid[] IS NULL OR library_id IS NULL OR library_id=ANY($3)) FOR UPDATE",id.0,scope_account,scope_libraries.as_deref())
                .fetch_optional(&mut *tx).await?.ok_or_else(|| MediaError::NotFound("Collection".into()))?;
            Self::require_unique_members(&mut tx, id).await?;
            if row.kind != "manual" || row.definition_engine != "legacy" {
                return Err(edit_error("collection_owner_aware_edit_required"));
            }
            // Read after acquiring the definition lock. Live creation and all
            // publication writers use that same lock, so ownership cannot race.
            let live=sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM live_collection_heads WHERE collection_id=$1) AS \"live!\"",id.0).fetch_one(&mut *tx).await?;
            if live { return Err(edit_error("collection_live_overlay_edit_required")); }
            let current=Self::version_from_parts(row.contract_version,row.revision,row.etag)?;
            if request.expected_revision.is_some_and(|v| v!=current.revision) {
                return Err(edit_error("collection_revision_changed"));
            }
            if request.ordering.is_empty() {
                tx.commit().await?;
                return Ok(ManualReorderCollectionItemsResponse { collection_id:id,version:current });
            }
            let mut planned=HashMap::new();
            let mut requested_positions=HashSet::new();
            for entry in &request.ordering {
                if planned.insert(entry.item_key.as_str().to_string(),entry.position.to_string()).is_some()
                    || !requested_positions.insert(entry.position) {
                    return Err(MediaError::InvalidMedia("collection_reorder_duplicate_key_or_position".into()));
                }
            }
            let rows=sqlx::query!("SELECT item_key,position_key::text AS \"position!\" FROM collection_manual_memberships WHERE collection_id=$1 ORDER BY position_key,id",id.0).fetch_all(&mut *tx).await?;
            let found=rows.iter().map(|v|v.item_key.as_str()).collect::<HashSet<_>>();
            if planned.keys().any(|v| !found.contains(v.as_str())) {
                return Err(MediaError::InvalidMedia("collection_reorder_unknown_member".into()));
            }
            let final_positions=rows.iter().map(|v| planned.get(&v.item_key).cloned().unwrap_or_else(||v.position.clone())).collect::<Vec<_>>();
            let duplicate=sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM unnest($1::text[]) AS planned(position) GROUP BY position::numeric HAVING count(*)>1) AS \"duplicate!\"",&final_positions).fetch_one(&mut *tx).await?;
            if duplicate { return Err(edit_error("collection_reorder_position_collision")); }
            let max_requested=i64::from(*requested_positions.iter().max().unwrap());
            sqlx::query!("WITH shifted AS (SELECT id,GREATEST(MAX(position_key) OVER(),$2::bigint::numeric)+ROW_NUMBER() OVER(ORDER BY position_key,id) AS position FROM collection_manual_memberships WHERE collection_id=$1) UPDATE collection_manual_memberships m SET position_key=s.position FROM shifted s WHERE m.id=s.id",id.0,max_requested).execute(&mut *tx).await?;
            for (entry,position) in rows.iter().zip(final_positions) {
                sqlx::query!("UPDATE collection_manual_memberships SET position_key=$3::text::numeric,updated_at=now() WHERE collection_id=$1 AND item_key=$2",id.0,entry.item_key,position).execute(&mut *tx).await?;
            }
            let updated=sqlx::query!("UPDATE collection_definitions SET revision=revision+1,etag=concat('collection:',id::text,':v',revision+1),updated_at=now() WHERE id=$1 RETURNING contract_version,revision,etag",id.0).fetch_one(&mut *tx).await?;
            let version=Self::version_from_parts(updated.contract_version,updated.revision,updated.etag)?;
            tx.commit().await?;
            Ok(ManualReorderCollectionItemsResponse { collection_id:id,version })
        }).await
    }
}
