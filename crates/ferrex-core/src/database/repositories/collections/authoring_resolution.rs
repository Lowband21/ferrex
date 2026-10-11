//! Explicit terminal resolution. Ordinary retry never records rejection.
use super::*;
use super::{
    authoring::{bounded, version},
    browse_query::{authority, normalize_on},
};
use crate::{
    api::types::collection_authoring::*,
    application::lab_selection::canonical_hash,
    domain::content_access::AuthorizedCorpus,
};
use sqlx::{PgConnection, Postgres, Transaction};

fn conflict(message: &str) -> MediaError {
    MediaError::Conflict(message.into())
}

/// Only these errors originate before any membership/definition mutation.
fn rejection_reason(
    error: &MediaError,
) -> Option<CollectionAuthoringRejectionReason> {
    let MediaError::Conflict(message) = error else {
        return None;
    };
    use CollectionAuthoringRejectionReason::*;
    match message.as_str() {
        "collection_query_source_changed" => Some(QuerySourceChanged),
        "collection_revision_changed" => Some(RevisionChanged),
        "collection_edit_observation_changed" => Some(EditObservationChanged),
        "collection_edit_version_changed" => Some(EditVersionChanged),
        _ => None,
    }
}

enum Original {
    Create(CreateBrowseCollectionRequest),
    Update(CollectionId, UpdateBrowseCollectionRequest),
    Edits(CollectionId, SaveCollectionEditsRequest),
}
impl Original {
    fn decode(input: OriginalCollectionAuthoringOperation) -> Result<Self> {
        fn decode<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T> {
            if raw.len() > 2 * 1024 * 1024 {
                return Err(MediaError::InvalidMedia(
                    "collection_retained_request_too_large".into(),
                ));
            }
            serde_json::from_str(raw).map_err(|_| {
                MediaError::InvalidMedia(
                    "collection_retained_request_invalid".into(),
                )
            })
        }
        let original = match input {
            OriginalCollectionAuthoringOperation::CreateBrowse {
                request_json,
            } => Self::Create(decode(&request_json)?),
            OriginalCollectionAuthoringOperation::UpdateBrowse {
                collection_id,
                request_json,
            } => Self::Update(collection_id, decode(&request_json)?),
            OriginalCollectionAuthoringOperation::SaveEdits {
                collection_id,
                request_json,
            } => Self::Edits(collection_id, decode(&request_json)?),
        };
        match &original {
            Self::Create(r) => {
                version(r.schema_version)?;
                Self::validate_browse(r.operation_id, &r.title)?;
            }
            Self::Update(_, r) => {
                version(r.schema_version)?;
                Self::validate_browse(r.operation_id, &r.title)?;
            }
            Self::Edits(_, r) => {
                PostgresCollectionRepository::validate_edits(r)?
            }
        }
        Ok(original)
    }
    fn validate_browse(operation: Uuid, title: &str) -> Result<()> {
        if operation.is_nil() || title.trim().is_empty() || title.len() > 512 {
            return Err(MediaError::InvalidMedia(
                "invalid collection operation or title".into(),
            ));
        }
        Ok(())
    }
    fn id(&self) -> Uuid {
        match self {
            Self::Create(r) => r.operation_id,
            Self::Update(_, r) => r.operation_id,
            Self::Edits(_, r) => r.operation_id,
        }
    }
    fn authority(&self) -> &CollectionAuthoringAuthority {
        match self {
            Self::Create(r) => &r.expected_observation.authority,
            Self::Update(_, r) => &r.expected_observation.authority,
            Self::Edits(_, r) => &r.expected_observation.authority,
        }
    }
    fn hash(&self) -> Result<String> {
        match self {
            Self::Create(r) => canonical_hash(&("create_browse", r)),
            Self::Update(id, r) => canonical_hash(&("update_browse", id, r)),
            Self::Edits(id, r) => {
                canonical_hash(&("collection_edits_v1", id, r))
            }
        }
    }
    async fn scope_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
    ) -> Result<()> {
        match self {
            Self::Create(r) => {
                normalize_on(tx, corpus, r.input.clone()).await?;
            }
            Self::Update(_, r) => {
                normalize_on(tx, corpus, r.input.clone()).await?;
            }
            Self::Edits(_, r) => {
                let ids = r
                    .edits
                    .iter()
                    .filter_map(|e| match e {
                        CollectionEdit::Add { media_id, .. } => Some(*media_id),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let keys =
                    ids.iter().map(|id| *id.as_uuid()).collect::<Vec<_>>();
                let available =
                    super::channel_source::media_on(tx, corpus, &keys).await?;
                if ids.iter().any(|id| {
                    !available.iter().any(|m| m.media_id == *id && m.available)
                }) {
                    return Err(MediaError::NotFound("Added media".into()));
                }
            }
        }
        Ok(())
    }
}

impl PostgresCollectionRepository {
    pub(super) async fn authoring_fence_on(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
    ) -> Result<()> {
        let lock_key =
            i64::from_be_bytes(owner.as_bytes()[..8].try_into().unwrap());
        sqlx::query!("SELECT pg_advisory_xact_lock($1)", lock_key)
            .execute(&mut **tx)
            .await?;
        // The lock statement may have captured a snapshot before the winner
        // committed. This actual row write forces 40001 (or a first-insert
        // conflict) in that case, and the entire caller transaction retries.
        sqlx::query!("INSERT INTO collection_authoring_owner_fences(owner_id,fence) VALUES($1,$2) ON CONFLICT(owner_id) DO UPDATE SET fence=EXCLUDED.fence",owner,Uuid::now_v7()).execute(&mut **tx).await?;
        Ok(())
    }

    async fn rejection_on(
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        operation: Uuid,
        payload: Option<&str>,
    ) -> Result<Option<CollectionAuthoringRejection>> {
        let row = sqlx::query!("SELECT payload_hash,reason,authority FROM collection_authoring_rejections WHERE owner_id=$1 AND server_id=$2 AND operation_id=$3",corpus.account_id(),corpus.server_id(),operation).fetch_optional(&mut *connection).await?;
        let Some(row) = row else { return Ok(None) };
        if payload.is_some_and(|p| p != row.payload_hash) {
            return Err(conflict("collection_operation_payload_changed"));
        }
        let saved: CollectionAuthoringAuthority =
            serde_json::from_value(row.authority)?;
        if saved.server_id != corpus.server_id()
            || saved.policy_revision != corpus.policy_revision()
        {
            return Err(conflict("collection_authority_changed"));
        }
        Ok(Some(CollectionAuthoringRejection {
            operation_id: operation,
            payload_hash: row.payload_hash,
            reason: serde_json::from_value(serde_json::Value::String(
                row.reason,
            ))?,
        }))
    }
    async fn terminal_on(
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        operation: Uuid,
        payload: Option<&str>,
    ) -> Result<Option<CollectionAuthoringOperationOutcome>> {
        if let Some(receipt) =
            Self::receipt_on(connection, corpus, operation, payload).await?
        {
            return Ok(Some(CollectionAuthoringOperationOutcome::Committed {
                receipt,
            }));
        }
        Ok(Self::rejection_on(connection, corpus, operation, payload)
            .await?
            .map(|rejection| CollectionAuthoringOperationOutcome::Rejected {
                rejection,
            }))
    }
    pub(super) async fn write_receipt_on(
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        operation: Uuid,
        payload: &str,
    ) -> Result<Option<CollectionAuthoringReceipt>> {
        match Self::terminal_on(connection, corpus, operation, Some(payload))
            .await?
        {
            Some(CollectionAuthoringOperationOutcome::Committed {
                receipt,
            }) => Ok(Some(receipt)),
            Some(CollectionAuthoringOperationOutcome::Rejected { .. }) => {
                Err(conflict("collection_operation_rejected"))
            }
            _ => Ok(None),
        }
    }
    fn outcome(
        corpus: &AuthorizedCorpus,
        outcome: CollectionAuthoringOperationOutcome,
    ) -> CollectionAuthoringOperationResult {
        CollectionAuthoringOperationResult {
            schema_version: 1,
            account_id: corpus.account_id(),
            server_id: corpus.server_id(),
            outcome,
        }
    }
    pub async fn collection_authoring_outcome(
        &self,
        owner: Uuid,
        operation: Uuid,
    ) -> Result<CollectionAuthoringOperationResult> {
        bounded(async {
            let mut tx = self.authoring_tx().await?;
            let corpus =
                super::channel_source::corpus_on(&mut tx, owner).await?;
            let outcome = Self::terminal_on(&mut tx, &corpus, operation, None)
                .await?
                .unwrap_or(CollectionAuthoringOperationOutcome::Unresolved {
                    operation_id: operation,
                });
            tx.commit().await?;
            Ok(Self::outcome(&corpus, outcome))
        })
        .await
    }
    pub async fn resolve_collection_authoring_operation(
        &self,
        owner: Uuid,
        operation: Uuid,
        request: ResolveCollectionAuthoringOperationRequest,
    ) -> Result<CollectionAuthoringOperationResult> {
        version(request.schema_version)?;
        let original = Original::decode(request.operation)?;
        if operation != original.id() {
            return Err(conflict("collection_operation_id_changed"));
        }
        let payload = original.hash()?;
        bounded(async {
            for attempt in 0..3 {
                let result = self.resolve_authoring_once(owner, request.expected_server_id, &original, &payload).await;
                let retry = matches!(&result, Err(MediaError::Database(sqlx::Error::Database(e))) if matches!(e.code().as_deref(),Some("40001"|"40P01"|"23505")));
                if !retry || attempt == 2 { return result; }
            }
            unreachable!()
        }).await
    }
    async fn resolve_authoring_once(
        &self,
        owner: Uuid,
        server: Uuid,
        original: &Original,
        payload: &str,
    ) -> Result<CollectionAuthoringOperationResult> {
        let mut tx = self.authoring_tx().await?;
        Self::authoring_fence_on(&mut tx, owner).await?;
        let corpus = super::channel_source::corpus_on(&mut tx, owner).await?;
        if server != corpus.server_id()
            || original.authority().server_id != corpus.server_id()
        {
            return Err(conflict("collection_server_changed"));
        }
        if original.authority().policy_revision != corpus.policy_revision() {
            return Err(conflict("collection_authority_changed"));
        }
        let operation = original.id();
        if let Some(outcome) =
            Self::terminal_on(&mut tx, &corpus, operation, Some(payload))
                .await?
        {
            tx.commit().await?;
            return Ok(Self::outcome(&corpus, outcome));
        }
        original.scope_on(&mut tx, &corpus).await?;
        let result = match original {
            Original::Create(r) => {
                Self::browse_write_on(
                    &mut tx,
                    &corpus,
                    None,
                    None,
                    operation,
                    r.title.clone(),
                    r.input.clone(),
                    r.expected_observation.clone(),
                    payload.into(),
                )
                .await
            }
            Original::Update(id, r) => {
                Self::browse_write_on(
                    &mut tx,
                    &corpus,
                    Some(*id),
                    Some(r.expected_revision),
                    operation,
                    r.title.clone(),
                    r.input.clone(),
                    r.expected_observation.clone(),
                    payload.into(),
                )
                .await
            }
            Original::Edits(id, r) => {
                self.edits_write_on(&mut tx, &corpus, *id, r, payload).await
            }
        };
        let outcome = match result {
            Ok(receipt) => {
                CollectionAuthoringOperationOutcome::Committed { receipt }
            }
            Err(error) => {
                let Some(reason) = rejection_reason(&error) else {
                    return Err(error);
                };
                let reason_text =
                    serde_json::to_value(reason)?.as_str().unwrap().to_owned();
                sqlx::query!("INSERT INTO collection_authoring_rejections(owner_id,server_id,operation_id,payload_hash,reason,authority) VALUES($1,$2,$3,$4,$5,$6)",owner,corpus.server_id(),operation,payload,reason_text,serde_json::to_value(authority(&corpus))?).execute(&mut *tx).await?;
                CollectionAuthoringOperationOutcome::Rejected {
                    rejection: CollectionAuthoringRejection {
                        operation_id: operation,
                        payload_hash: payload.into(),
                        reason,
                    },
                }
            }
        };
        tx.commit().await?;
        Ok(Self::outcome(&corpus, outcome))
    }
}
