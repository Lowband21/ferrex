//! Atomic Browse definition writes and durable operation attribution.
use super::browse_query::{authority, normalize_on, observe_on};
use super::*;
use crate::{
    api::types::collection_authoring::*,
    application::lab_selection::canonical_hash,
};
use sqlx::{PgConnection, Postgres, Transaction};
use std::future::Future;
pub(super) fn version(version: u16) -> Result<()> {
    if version != COLLECTION_AUTHORING_VERSION {
        Err(MediaError::Conflict(
            "collection_authoring_upgrade_required".into(),
        ))
    } else {
        Ok(())
    }
}
pub(super) async fn bounded<T>(
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(std::time::Duration::from_secs(5), future)
        .await
        .map_err(|_| {
            MediaError::Conflict("collection_authoring_timeout".into())
        })?
        .map_err(|e| match &e {
            MediaError::Database(sqlx::Error::Database(db))
                if db.code().as_deref() == Some("57014") =>
            {
                MediaError::Conflict("collection_authoring_timeout".into())
            }
            MediaError::Database(sqlx::Error::Database(db))
                if matches!(db.code().as_deref(), Some("40001" | "40P01")) =>
            {
                MediaError::Conflict("collection_authoring_changed".into())
            }
            _ => e,
        })
}
impl PostgresCollectionRepository {
    pub(super) async fn authoring_tx(
        &self,
    ) -> Result<Transaction<'_, Postgres>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        sqlx::query!("SET LOCAL statement_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }
    pub async fn preview_browse_collection(
        &self,
        owner: Uuid,
        request: PreviewBrowseCollectionRequest,
    ) -> Result<BrowseCollectionPreview> {
        version(request.schema_version)?;
        bounded(async {
            let mut tx = self.authoring_tx().await?;
            let corpus =
                super::channel_source::corpus_on(&mut tx, owner).await?;
            let query = normalize_on(&mut tx, &corpus, request.input).await?;
            let (observation, ids) =
                observe_on(&mut tx, &corpus, &query).await?;
            tx.commit().await?;
            Ok(BrowseCollectionPreview {
                schema_version: 1,
                normalized_query: query,
                observation,
                complete: true,
                sample: ids.into_iter().take(24).collect(),
                warnings: vec![],
            })
        })
        .await
    }
    pub async fn create_browse_collection(
        &self,
        owner: Uuid,
        request: CreateBrowseCollectionRequest,
    ) -> Result<CollectionAuthoringReceipt> {
        version(request.schema_version)?;
        let payload_hash = canonical_hash(&("create_browse", &request))?;
        self.commit_browse(
            owner,
            None,
            request.operation_id,
            None,
            request.title,
            request.input,
            request.expected_observation,
            payload_hash,
        )
        .await
    }
    pub async fn update_browse_collection(
        &self,
        owner: Uuid,
        id: CollectionId,
        request: UpdateBrowseCollectionRequest,
    ) -> Result<CollectionAuthoringReceipt> {
        version(request.schema_version)?;
        let payload_hash = canonical_hash(&("update_browse", id, &request))?;
        self.commit_browse(
            owner,
            Some(id),
            request.operation_id,
            Some(request.expected_revision),
            request.title,
            request.input,
            request.expected_observation,
            payload_hash,
        )
        .await
    }
    async fn commit_browse(
        &self,
        owner: Uuid,
        target: Option<CollectionId>,
        operation: Uuid,
        expected: Option<u64>,
        title: String,
        input: BrowseCollectionInput,
        observation: BrowseCollectionObservation,
        payload_hash: String,
    ) -> Result<CollectionAuthoringReceipt> {
        bounded(async {
            for attempt in 0..3 {
                let result = self.commit_browse_once(owner, target, operation, expected, title.clone(), input.clone(), observation.clone(), payload_hash.clone()).await;
                let retry = matches!(&result, Err(MediaError::Database(sqlx::Error::Database(db))) if matches!(db.code().as_deref(), Some("40001"|"40P01"|"23505")));
                if !retry || attempt == 2 {
                    return result;
                }
            }
            unreachable!()
        })
        .await
    }
    async fn commit_browse_once(
        &self,
        owner: Uuid,
        target: Option<CollectionId>,
        operation: Uuid,
        expected: Option<u64>,
        title: String,
        input: BrowseCollectionInput,
        observation: BrowseCollectionObservation,
        payload_hash: String,
    ) -> Result<CollectionAuthoringReceipt> {
        if operation.is_nil() || title.trim().is_empty() || title.len() > 512 {
            return Err(MediaError::InvalidMedia(
                "invalid collection operation or title".into(),
            ));
        }
        let mut tx = self.authoring_tx().await?;
        Self::authoring_fence_on(&mut tx, owner).await?;
        let corpus = super::channel_source::corpus_on(&mut tx, owner).await?;
        if let Some(receipt) =
            Self::write_receipt_on(&mut tx, &corpus, operation, &payload_hash)
                .await?
        {
            tx.commit().await?;
            return Ok(receipt);
        }
        let receipt = Self::browse_write_on(
            &mut tx,
            &corpus,
            target,
            expected,
            operation,
            title,
            input,
            observation,
            payload_hash,
        )
        .await?;
        tx.commit().await?;
        Ok(receipt)
    }

    pub(super) async fn browse_write_on(
        tx: &mut Transaction<'_, Postgres>,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        target: Option<CollectionId>,
        expected: Option<u64>,
        operation: Uuid,
        title: String,
        input: BrowseCollectionInput,
        observation: BrowseCollectionObservation,
        payload_hash: String,
    ) -> Result<CollectionAuthoringReceipt> {
        let owner = corpus.account_id();
        let id = target.unwrap_or_else(CollectionId::new);
        let base = if target.is_some() {
            let row = sqlx::query!("SELECT revision,definition_engine FROM collection_definitions WHERE id=$1 AND owner_type='user' AND owner_user_id=$2 AND visibility<>'system' AND deleted_at IS NULL AND archived_at IS NULL FOR UPDATE", id.0, owner).fetch_optional(&mut **tx).await?.ok_or_else(|| MediaError::NotFound("Collection".into()))?;
            if row.definition_engine != "browse_query_v1" {
                return Err(MediaError::Conflict(
                    "collection_query_owner_mismatch".into(),
                ));
            }
            if Some(row.revision as u64) != expected {
                return Err(MediaError::Conflict(
                    "collection_revision_changed".into(),
                ));
            }
            Some(row.revision as u64)
        } else {
            None
        };
        let query = normalize_on(tx, corpus, input).await?;
        let (current, _) = observe_on(tx, corpus, &query).await?;
        if current != observation {
            return Err(MediaError::Conflict(
                "collection_query_source_changed".into(),
            ));
        }
        let result_revision = if let Some(base) = base {
            let next = base.checked_add(1).ok_or_else(|| {
                MediaError::Conflict("collection_revision_exhausted".into())
            })?;
            sqlx::query!("UPDATE collection_definitions SET title=$3,revision=revision+1,etag=concat('collection:',id::text,':v',revision+1),updated_at=now() WHERE id=$1 AND revision=$2", id.0, base as i64, title.trim()).execute(&mut **tx).await?;
            next
        } else {
            let definition: CreateCollectionRequest = serde_json::from_value(
                serde_json::json!({ "title":title.trim(), "kind":"dynamic_rule", "source":"manual", "visibility":"private", "owner":{ "owner_type":"user", "user_id":owner} } ),
            )?;
            Self::insert_collection_definition(tx, id, &definition).await?;
            sqlx::query!("UPDATE collection_definitions SET definition_engine='browse_query_v1',revision=1,etag=concat('collection:',id::text,':v1') WHERE id=$1", id.0).execute(&mut **tx).await?;
            1
        };
        sqlx::query!("INSERT INTO collection_browse_queries(collection_id,evaluator_version,query_json,query_hash) VALUES($1,1,$2,$3) ON CONFLICT(collection_id) DO UPDATE SET query_json=EXCLUDED.query_json,query_hash=EXCLUDED.query_hash", id.0, serde_json::to_value(&query)?, current.query_hash).execute(&mut **tx).await?;
        let receipt = CollectionAuthoringReceipt {
            schema_version: 1,
            operation_id: operation,
            payload_hash: payload_hash.clone(),
            collection_id: id,
            base_revision: base,
            result_revision,
            definition_hash: canonical_hash(&(title.trim(), &query))?,
            membership_hash: current.ordered_membership_hash,
            member_count: current.member_count,
            outcomes: vec![],
            live_version: None,
            available: true,
            replayed: false,
        };
        sqlx::query!("INSERT INTO collection_authoring_operations(owner_id,server_id,operation_id,payload_hash,receipt,authority) VALUES($1,$2,$3,$4,$5,$6)", owner, corpus.server_id(), operation, payload_hash, serde_json::to_value(&receipt)?, serde_json::to_value(authority(corpus))?).execute(&mut **tx).await?;
        Ok(receipt)
    }

    pub(super) async fn definition_engine(
        &self,
        id: CollectionId,
    ) -> Result<Option<String>> {
        Ok(sqlx::query_scalar!(
            "SELECT definition_engine FROM collection_definitions WHERE id=$1",
            id.0
        )
        .fetch_optional(&self.pool)
        .await?)
    }
    pub(super) async fn require_legacy_owner(
        &self,
        id: CollectionId,
    ) -> Result<()> {
        if self
            .definition_engine(id)
            .await?
            .is_some_and(|engine| engine != "legacy")
        {
            return Err(MediaError::Conflict(
                "collection_authoring_upgrade_required".into(),
            ));
        }
        Ok(())
    }
    pub(super) async fn receipt_on(
        connection: &mut PgConnection,
        corpus: &crate::domain::content_access::AuthorizedCorpus,
        operation: Uuid,
        payload: Option<&str>,
    ) -> Result<Option<CollectionAuthoringReceipt>> {
        let row = sqlx::query!("SELECT payload_hash,receipt,authority FROM collection_authoring_operations WHERE owner_id=$1 AND server_id=$2 AND operation_id=$3", corpus.account_id(), corpus.server_id(), operation).fetch_optional(&mut *connection).await?;
        let Some(row) = row else { return Ok(None) };
        if payload.is_some_and(|v| v != row.payload_hash) {
            return Err(MediaError::Conflict(
                "collection_operation_payload_changed".into(),
            ));
        }
        let saved: CollectionAuthoringAuthority =
            serde_json::from_value(row.authority)?;
        // Library insertion/deletion advances corpus_revision independently of
        // this account's grants. Receipt metadata contains no historical media
        // IDs or titles, so corpus-only drift must not erase outcome recovery.
        // A policy change remains a disclosure boundary.
        if saved.server_id != corpus.server_id()
            || saved.policy_revision != corpus.policy_revision()
        {
            return Err(MediaError::Conflict(
                "collection_authority_changed".into(),
            ));
        }
        let mut receipt: CollectionAuthoringReceipt =
            serde_json::from_value(row.receipt)?;
        receipt.available = sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM collection_definitions WHERE id=$1 AND owner_user_id=$2 AND owner_type='user' AND visibility<>'system' AND deleted_at IS NULL) AS \"available!\"", receipt.collection_id.0, corpus.account_id()).fetch_one(connection).await?;
        receipt.replayed = true;
        Ok(Some(receipt))
    }
}
