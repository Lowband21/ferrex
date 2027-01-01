//! Current-authority disclosure for editor definitions and operation recovery.
use super::*;
use super::{
    authoring::bounded,
    browse_query::{authority, check_scope, stored_on},
};
use crate::api::types::collections::{
    CollectionRuleField, CollectionRulePredicate, CollectionRuleValue,
    MAX_COLLECTION_PAGE_LIMIT,
};
use crate::{
    api::types::{collection_authoring::*, live_collections::*},
    domain::content_access::AuthorizedCorpus,
};
use ferrex_model::LibraryId;
use sqlx::PgConnection;
impl PostgresCollectionRepository {
    pub async fn collection_authoring_operation(
        &self,
        owner: Uuid,
        operation: Uuid,
    ) -> Result<CollectionAuthoringReceipt> {
        bounded(async {
            let mut tx = self.authoring_tx().await?;
            let corpus =
                super::channel_source::corpus_on(&mut tx, owner).await?;
            let receipt = Self::receipt_on(&mut tx, &corpus, operation, None)
                .await?
                .ok_or_else(|| {
                    MediaError::NotFound("Collection operation".into())
                })?;
            tx.commit().await?;
            Ok(receipt)
        })
        .await
    }
    pub async fn collection_authoring_state(
        &self,
        owner: Uuid,
        id: CollectionId,
    ) -> Result<CollectionAuthoringState> {
        bounded(async {
            let mut tx = self.authoring_tx().await?;
            let corpus =
                super::channel_source::corpus_on(&mut tx, owner).await?;
            let state = Self::authoring_state_on(&mut tx, &corpus, id).await?;
            tx.commit().await?;
            Ok(state)
        })
        .await
    }
    pub(super) async fn authoring_state_on(
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
    ) -> Result<CollectionAuthoringState> {
        let row = sqlx::query!("SELECT title,revision,kind::text AS \"kind!\",library_id,duplicate_policy::text AS \"duplicate_policy!\" FROM collection_definitions WHERE id=$1 AND owner_type='user' AND owner_user_id=$2 AND visibility<>'system' AND deleted_at IS NULL FOR SHARE", id.0, corpus.account_id()).fetch_optional(&mut *connection).await?.ok_or_else(|| MediaError::NotFound("Collection".into()))?;
        let definition = if let Some(query) =
            stored_on(&mut *connection, id).await?
        {
            check_scope(&query, corpus)?;
            CollectionAuthoringDefinition::BrowseQuery {
                query_hash: crate::application::lab_selection::canonical_hash(
                    &query,
                )?,
                query,
            }
        } else if let Some(live) =
            Self::live_authoring_on(&mut *connection, corpus, id).await?
        {
            live
        } else if row.kind == "dynamic_rule" {
            let rule = sqlx::query_scalar!("SELECT rule_json FROM collection_dynamic_rules WHERE collection_id=$1", id.0).fetch_optional(&mut *connection).await?.ok_or_else(|| MediaError::NotFound("Collection rule".into()))?;
            let rule: DynamicCollectionRule = serde_json::from_value(rule)?;
            Self::legacy_rule_disclosure(&rule, corpus)?;
            CollectionAuthoringDefinition::LegacyDynamic { rule }
        } else if row.kind == "manual" {
            CollectionAuthoringDefinition::Manual
        } else {
            CollectionAuthoringDefinition::ReadOnly {
                collection_kind: Self::decode_kind(&row.kind)?,
                reason:
                    "This collection is maintained by its existing provider"
                        .into(),
            }
        };
        let state = CollectionAuthoringState {
            schema_version: 1,
            collection_id: id,
            definition_revision: row.revision as u64,
            title: row.title,
            duplicate_policy: Self::decode_duplicate_policy(
                &row.duplicate_policy,
            )?,
            definition,
            authority: authority(corpus),
        };
        Ok(state)
    }
    fn legacy_rule_disclosure(
        rule: &DynamicCollectionRule,
        corpus: &AuthorizedCorpus,
    ) -> Result<()> {
        fn visible(p: &CollectionRulePredicate, c: &AuthorizedCorpus) -> bool {
            match p {
                CollectionRulePredicate::All { clauses }
                | CollectionRulePredicate::Any { clauses } => {
                    clauses.iter().all(|p| visible(p, c))
                }
                CollectionRulePredicate::Not { clause } => visible(clause, c),
                CollectionRulePredicate::Field {
                    field: CollectionRuleField::LibraryId,
                    value: CollectionRuleValue::Uuid(id),
                    ..
                } => c.permits_library(LibraryId(*id)),
                CollectionRulePredicate::Field {
                    field: CollectionRuleField::LibraryId,
                    value: CollectionRuleValue::Uuids(ids),
                    ..
                } => ids.iter().all(|id| c.permits_library(LibraryId(*id))),
                _ => true,
            }
        }
        if rule
            .watch_user_ids()
            .iter()
            .any(|id| *id != corpus.account_id())
            || !visible(&rule.predicate, corpus)
        {
            return Err(MediaError::NotFound("Collection rule".into()));
        }
        Ok(())
    }
    async fn live_authoring_on(
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
    ) -> Result<Option<CollectionAuthoringDefinition>> {
        let row = sqlx::query!("SELECT policy_revision,membership_revision,overlay_revision,policy,pinned,excluded,members FROM live_collection_heads WHERE collection_id=$1 AND owner_id=$2", id.0, corpus.account_id()).fetch_optional(&mut *connection).await?;
        let Some(row) = row else { return Ok(None) };
        let pinned: Vec<MediaID> = serde_json::from_value(row.pinned)?;
        let excluded: Vec<MediaID> = serde_json::from_value(row.excluded)?;
        let members: Vec<MediaID> = serde_json::from_value(row.members)?;
        let mut references = pinned
            .iter()
            .chain(&excluded)
            .chain(&members)
            .copied()
            .collect::<Vec<_>>();
        // Inspect stored reference identities even for an obsolete pipeline.
        let discovery = &row.policy["discovery"];
        for key in ["reference_media_ids", "pinned_media_ids"] {
            if let Some(value) = discovery.get(key) {
                references.extend(serde_json::from_value::<Vec<MediaID>>(
                    value.clone(),
                )?);
            }
        }
        if let Some(value) = discovery
            .get("filters")
            .and_then(|v| v.get("exclude_media_ids"))
        {
            references
                .extend(serde_json::from_value::<Vec<MediaID>>(value.clone())?);
        }
        if let Some(value) = discovery.get("library_ids") {
            let libraries: Vec<LibraryId> =
                serde_json::from_value(value.clone())?;
            if libraries.iter().any(|v| !corpus.permits_library(*v)) {
                return Ok(Some(
                    CollectionAuthoringDefinition::LiveRestricted {
                        version: LiveCollectionVersion {
                            policy: row.policy_revision,
                            membership: row.membership_revision,
                            overlay: row.overlay_revision,
                        },
                    },
                ));
            }
        }
        let ids = references.iter().map(|v| *v.as_uuid()).collect::<Vec<_>>();
        let visible =
            super::channel_source::media_on(connection, corpus, &ids).await?;
        if references
            .iter()
            .any(|id| !visible.iter().any(|v| v.media_id == *id))
        {
            return Ok(Some(CollectionAuthoringDefinition::LiveRestricted {
                version: LiveCollectionVersion {
                    policy: row.policy_revision,
                    membership: row.membership_revision,
                    overlay: row.overlay_revision,
                },
            }));
        }
        let policy = if discovery
            .get("pipeline")
            .is_none_or(serde_json::Value::is_null)
        {
            LiveCollectionPolicyState::ReconfigurationRequired
        } else {
            LiveCollectionPolicyState::Configured {
                policy: serde_json::from_value(row.policy)?,
            }
        };
        Ok(Some(CollectionAuthoringDefinition::Live {
            version: LiveCollectionVersion {
                policy: row.policy_revision,
                membership: row.membership_revision,
                overlay: row.overlay_revision,
            },
            policy,
            pinned,
            excluded,
            order: if super::super::live_collections::order::enabled_on(
                connection, id,
            )
            .await?
            {
                members
            } else {
                vec![]
            },
        }))
    }
}
impl PostgresCollectionRepository {
    pub(super) async fn is_browse(&self, id: CollectionId) -> Result<bool> {
        Ok(sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM collection_browse_queries WHERE collection_id=$1) AS \"present!\"", id.0).fetch_one(&self.pool).await?)
    }
    pub(super) async fn browse_items(
        &self,
        id: CollectionId,
        request: ListCollectionItemsRequest,
    ) -> Result<ListCollectionItemsResponse> {
        let corpus = self.corpus.as_ref().ok_or_else(|| {
            MediaError::NotFound("Collection authority".into())
        })?;
        bounded(async {
            let mut tx = self.authoring_tx().await?;
            let current = super::channel_source::corpus_on(&mut tx, corpus.account_id()).await?;
            if authority(corpus) != authority(&current) {
                return Err(MediaError::Conflict("collection_authority_changed".into()));
            }
            let header = sqlx::query!("SELECT revision,etag,contract_version FROM collection_definitions WHERE id=$1 AND owner_type='user' AND collection_visible_to(collection_definitions,$2) AND deleted_at IS NULL FOR SHARE", id.0, corpus.account_id()).fetch_optional(&mut *tx).await?.ok_or_else(|| MediaError::NotFound("Collection".into()))?;
            let query = stored_on(&mut tx, id).await?.ok_or_else(|| MediaError::NotFound("Collection query".into()))?;
            let mut members = super::browse_query::members_on(&mut tx, &current, &query).await?;
            if request.availability.is_some_and(|v| v != CollectionMemberAvailabilityStatus::Available) {
                members.clear();
            }
            let total = members.len();
            let offset = parse_collection_cursor(request.page.cursor.as_deref())?;
            let limit = clamp_collection_page_limit(request.page.limit);
            let materialization = CollectionMaterializationStatus {
                state: CollectionMaterializationState::Ready,
                item_count: total as u32,
                total_count: total as u32,
                visible_count: total as u32,
                rule_hash: Some(crate::application::lab_selection::canonical_hash(&query)?),
                generated_at: Some(Utc::now()),
                ..Default::default()
            };
            let version = Self::version_from_parts(header.contract_version, header.revision, header.etag)?;
            tx.commit().await?;
            Ok(ListCollectionItemsResponse { collection_id: id, items: members.into_iter().skip(offset).take(limit as usize).collect(), page: page_info_for_slice(offset, limit, total), materialization, version })
        })
        .await
    }
    pub(super) async fn browse_home(
        &self,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
        limit: Option<u16>,
    ) -> Result<Option<CollectionSourceSnapshot>> {
        if limit.is_some_and(|v| v == 0 || v > MAX_COLLECTION_PAGE_LIMIT) {
            return Err(MediaError::InvalidMedia(
                "invalid Home source window limit".into(),
            ));
        }
        bounded(async {
            let mut tx = self.authoring_tx().await?;
            let current = super::channel_source::corpus_on(&mut tx, corpus.account_id()).await?;
            if authority(corpus) != authority(&current) {
                return Err(MediaError::Conflict("home_authority_changed".into()));
            }
            let row = sqlx::query!("SELECT title,revision FROM collection_definitions WHERE id=$1 AND owner_type='user' AND collection_visible_to(collection_definitions,$2) AND archived_at IS NULL AND deleted_at IS NULL FOR SHARE", id.0, corpus.account_id()).fetch_optional(&mut *tx).await?;
            let Some(row) = row else { return Ok(None) };
            let query = stored_on(&mut tx, id).await?.ok_or_else(|| MediaError::NotFound("Collection query".into()))?;
            check_scope(&query, &current)?;
            let items = if let Some(limit) = limit { super::browse_query::members_on(&mut tx, &current, &query).await?.into_iter().take(limit as usize).collect::<Vec<_>>() } else { vec![] };
            let snapshot = CollectionSourceSnapshot {
                requires_ordered_window: false,
                collection_id: id,
                title: row.title,
                definition_revision: row.revision as u64,
                rule_hash: Some(crate::application::lab_selection::canonical_hash(&query)?),
                window_limit: limit,
                membership_fingerprint: limit.map(|_| crate::application::lab_selection::canonical_hash(&items)).transpose()?,
                evaluated_at: Utc::now(),
                items,
            };
            tx.commit().await?;
            Ok(Some(snapshot))
        })
        .await
    }
}
impl PostgresCollectionRepository {
    pub async fn collection_editable_snapshot(
        &self,
        owner: Uuid,
        id: CollectionId,
    ) -> Result<CollectionEditableSnapshot> {
        bounded(async {
            let mut tx = self.authoring_tx().await?;
            let corpus =
                super::channel_source::corpus_on(&mut tx, owner).await?;
            let result =
                Self::editable_snapshot_on(&mut tx, &corpus, id).await?;
            tx.commit().await?;
            Ok(result)
        })
        .await
    }
    pub(super) async fn editable_snapshot_on(
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
    ) -> Result<CollectionEditableSnapshot> {
        let state =
            Self::authoring_state_on(&mut *connection, &corpus, id).await?;
        Self::require_unique_members(connection, id).await?;
        let (items, live_version) = match &state.definition {
            CollectionAuthoringDefinition::BrowseQuery { query, .. } => {
                let members = super::browse_query::members_on(
                    &mut *connection,
                    &corpus,
                    query,
                )
                .await?;
                let items = members
                    .into_iter()
                    .map(|v| {
                        Ok(CollectionEditableMember {
                            item_key: Self::opaque_edit_key(id, &v.item_key)?,
                            position: v.position,
                            media_id: Some(v.media_id),
                            title: Some(v.title),
                            availability:
                                CollectionEditableAvailability::Available,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                (items, None)
            }
            CollectionAuthoringDefinition::Manual => (
                Self::published_edit_members_on(&mut *connection, &corpus, id)
                    .await?,
                None,
            ),
            CollectionAuthoringDefinition::Live { version, .. }
            | CollectionAuthoringDefinition::LiveRestricted { version } => {
                let items = Self::published_edit_members_on(
                    &mut *connection,
                    &corpus,
                    id,
                )
                .await?;
                let head = sqlx::query_scalar!("SELECT members FROM live_collection_heads WHERE collection_id=$1 AND owner_id=$2", id.0, corpus.account_id()).fetch_one(&mut *connection).await?;
                let head: Vec<MediaID> = serde_json::from_value(head)?;
                let expected = head
                    .iter()
                    .map(|media| {
                        Self::opaque_edit_key(
                            id,
                            &CollectionMemberKey::for_media(media),
                        )
                    })
                    .collect::<Result<Vec<_>>>()?;
                if items.iter().map(|v| &v.item_key).collect::<Vec<_>>()
                    != expected.iter().collect::<Vec<_>>()
                {
                    return Err(MediaError::Conflict(
                        "collection_live_publication_changed".into(),
                    ));
                }
                (items, Some(*version))
            }
            _ => {
                return Err(MediaError::Conflict(
                    "collection_complete_edit_snapshot_unsupported".into(),
                ));
            }
        };
        let observation = CollectionEditObservation {
            definition_revision: state.definition_revision,
            authority: state.authority.clone(),
            live_version,
            ordered_membership_hash:
                crate::application::lab_selection::canonical_hash(
                    &items
                        .iter()
                        .map(|v| (&v.item_key, v.position))
                        .collect::<Vec<_>>(),
                )?,
            member_count: items.len(),
        };
        Ok(CollectionEditableSnapshot {
            schema_version: 1,
            state,
            observation,
            items,
            complete: true,
        })
    }
    pub(crate) fn opaque_edit_key(
        id: CollectionId,
        key: &CollectionMemberKey,
    ) -> Result<CollectionMemberKey> {
        Ok(CollectionMemberKey::new(
            crate::application::lab_selection::canonical_hash(&(
                "collection-edit-key-v1",
                id,
                key,
            ))?,
        ))
    }
    pub(super) async fn published_edit_members_on(
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
    ) -> Result<Vec<CollectionEditableMember>> {
        let bound = BROWSE_MEMBER_LIMIT as i64 + 1;
        let rows = sqlx::query!("SELECT item_key,media_id,CASE WHEN EXISTS(
            SELECT FROM ferrex.catalog_video_keys k WHERE k.id=collection_manual_memberships.media_id
        ) THEN NULL ELSE title_snapshot END AS title_snapshot,media_type::text AS \"media_type!\" FROM collection_manual_memberships WHERE collection_id=$1 ORDER BY position_key,id LIMIT $2", id.0, bound).fetch_all(&mut *connection).await?;
        if rows.len() > BROWSE_MEMBER_LIMIT {
            return Err(MediaError::Conflict(
                "collection_edit_snapshot_too_large".into(),
            ));
        }
        let ids = rows.iter().map(|v| v.media_id).collect::<Vec<_>>();
        let visible = super::channel_source::media_on(connection, corpus, &ids)
            .await?
            .into_iter()
            .map(|v| (v.media_id, v))
            .collect::<HashMap<_, _>>();
        rows.into_iter()
            .enumerate()
            .map(|(position, row)| {
                let media = super::channel_source::media_id(
                    &row.media_type,
                    row.media_id,
                )?;
                let current = visible.get(&media);
                Ok(CollectionEditableMember {
                    item_key: Self::opaque_edit_key(
                        id,
                        &CollectionMemberKey::new(row.item_key),
                    )?,
                    position: position as u32,
                    media_id: current.map(|v| v.media_id),
                    title: current.map(|v| {
                        row.title_snapshot
                            .clone()
                            .unwrap_or_else(|| v.title.clone())
                    }),
                    availability: match current {
                        Some(v) if v.available => {
                            CollectionEditableAvailability::Available
                        }
                        Some(_) => CollectionEditableAvailability::Unavailable,
                        None => CollectionEditableAvailability::Restricted,
                    },
                })
            })
            .collect()
    }
}
