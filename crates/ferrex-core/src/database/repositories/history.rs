//! Durable portable history with account/server serialization and deletion fences.
use crate::{
    api::types::{
        history::*,
        semantic_discovery::{
            DiscoveryComparisonContext, DiscoveryProposal, DiscoveryRequest,
            DiscoveryRule,
        },
    },
    application::{
        discovery_refinement::proposal_revision, lab_selection::canonical_hash,
    },
    domain::content_access::AuthorizedCorpus,
    error::MediaError,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Conflict(&'static str),
    #[error("history_not_found")]
    NotFound,
    #[error("history_entry_deleted")]
    Deleted,
    #[error("history_storage_unavailable")]
    Database(#[from] sqlx::Error),
    #[error("history_storage_invalid")]
    Json(#[from] serde_json::Error),
    #[error("history_reference_unavailable")]
    Reference(#[from] MediaError),
}
pub type Result<T> = std::result::Result<T, HistoryError>;
#[derive(Debug, Clone)]
pub struct HistoryRepository {
    pool: PgPool,
}
struct Scope {
    epoch: i64,
    revision: i64,
    legacy: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    server: Uuid,
    account: Uuid,
    epoch: i64,
    revision: i64,
    last_revision: i64,
    last_id: Uuid,
}

fn version(v: u32) -> Result<()> {
    if v != 1 {
        return Err(HistoryError::Invalid("history_unsupported_version"));
    }
    Ok(())
}
fn hash(value: &impl Serialize) -> Result<String> {
    Ok(canonical_hash(value)?)
}
fn next(n: i64) -> Result<i64> {
    n.checked_add(1)
        .ok_or(HistoryError::Conflict("history_revision_exhausted"))
}
fn check_epoch(scope: &Scope, epoch: i64) -> Result<()> {
    if scope.epoch != epoch {
        return Err(HistoryError::Conflict("history_epoch_conflict"));
    }
    Ok(())
}
fn validate(record: &HistoryRecord, corpus: &AuthorizedCorpus) -> Result<()> {
    version(record.schema_version)?;
    if record.search.query.len() > 4096
        || serde_json::to_vec(record)?.len() > 65536
        || record.search.fields.len() > 6
        || record.search.filters.library_ids.len() > 1024
        || record.search.filters.genres.len() > 100
    {
        return Err(HistoryError::Invalid("history_record_too_large"));
    }
    if (record.kind == HistoryKind::Discovery) != record.discovery.is_some() {
        return Err(HistoryError::Invalid("history_kind_mismatch"));
    }
    if !libraries_allowed(record, corpus) {
        return Err(HistoryError::NotFound);
    }
    Ok(())
}
fn libraries_allowed(
    record: &HistoryRecord,
    corpus: &AuthorizedCorpus,
) -> bool {
    record
        .search
        .library
        .is_none_or(|id| corpus.permits_library(id))
        && record
            .search
            .filters
            .library_ids
            .iter()
            .all(|id| corpus.permits_library(ferrex_model::LibraryId(*id)))
}

impl HistoryRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn begin(
        &self,
        c: &AuthorizedCorpus,
    ) -> Result<Transaction<'_, Postgres>> {
        let mut tx = self.pool.begin().await?;
        // Hold authority stable through the transaction; a middleware snapshot is
        // not enough if a policy changes while waiting for the history lock.
        let row = sqlx::query!("SELECT p.revision, s.corpus_revision, s.server_id FROM account_content_policies p JOIN users u ON u.id=p.account_id CROSS JOIN content_access_server s WHERE p.account_id=$1 AND u.is_active FOR SHARE OF p,u,s", c.account_id()).fetch_optional(&mut *tx).await?.ok_or(HistoryError::NotFound)?;
        if row.server_id != c.server_id()
            || row.revision != c.policy_revision()
            || row.corpus_revision != c.corpus_revision()
        {
            return Err(HistoryError::Conflict("history_authority_changed"));
        }
        Ok(tx)
    }
    async fn scope(
        tx: &mut PgConnection,
        c: &AuthorizedCorpus,
    ) -> Result<Scope> {
        sqlx::query!("INSERT INTO native_history_scopes(server_id,account_id) VALUES($1,$2) ON CONFLICT DO NOTHING", c.server_id(), c.account_id()).execute(&mut *tx).await?;
        let row=sqlx::query!("SELECT epoch,revision,legacy_import_allowed FROM native_history_scopes WHERE server_id=$1 AND account_id=$2 FOR UPDATE",c.server_id(),c.account_id()).fetch_one(&mut *tx).await?;
        Ok(Scope {
            epoch: row.epoch,
            revision: row.revision,
            legacy: row.legacy_import_allowed,
        })
    }
    async fn entry(
        tx: &mut PgConnection,
        c: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<Option<HistoryEntry>> {
        sqlx::query!("SELECT record,revision,updated_at FROM native_history_entries WHERE server_id=$1 AND account_id=$2 AND id=$3",c.server_id(),c.account_id(),id).fetch_optional(tx).await?.map(|r| Ok(HistoryEntry { record: serde_json::from_value(r.record)?, revision:r.revision, updated_at:r.updated_at })).transpose()
    }
    async fn tombstoned(
        tx: &mut PgConnection,
        c: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM native_history_tombstones WHERE server_id=$1 AND account_id=$2 AND id=$3) AS "exists!""#,c.server_id(),c.account_id(),id).fetch_one(tx).await?)
    }
    async fn replay(
        tx: &mut PgConnection,
        c: &AuthorizedCorpus,
        scope: &Scope,
        mutation: Uuid,
        digest: &str,
    ) -> Result<Option<HistoryMutationResponse>> {
        let Some(row) = sqlx::query!("SELECT payload_hash,receipt FROM native_history_mutations WHERE server_id=$1 AND account_id=$2 AND mutation_id=$3",c.server_id(),c.account_id(),mutation).fetch_optional(&mut *tx).await? else { return Ok(None) };
        if row.payload_hash != digest {
            return Err(HistoryError::Conflict("history_mutation_conflict"));
        }
        let mut receipt: HistoryReceipt = serde_json::from_value(row.receipt)?;
        let mut entry = None;
        if receipt.epoch != scope.epoch {
            receipt.outcome = HistoryOutcome::Superseded;
            for imported in &mut receipt.imports {
                imported.outcome = HistoryOutcome::Superseded;
            }
        } else if receipt.outcome == HistoryOutcome::Saved {
            if let Some(id) = receipt.entry_id {
                entry = Self::entry(tx, c, id).await?;
                if entry.as_ref().is_none_or(|e| {
                    e.revision != receipt.revision
                        || !libraries_allowed(&e.record, c)
                }) {
                    entry = None;
                    receipt.outcome = HistoryOutcome::Superseded;
                } else if let Some(e) = &entry {
                    if Self::availability(tx, c, &e.record).await?
                        != HistoryAvailability::Ready
                    {
                        entry = None;
                        receipt.outcome = HistoryOutcome::Superseded;
                    }
                }
            }
        }
        for imported in &mut receipt.imports {
            if matches!(
                imported.outcome,
                HistoryOutcome::Imported | HistoryOutcome::AlreadyImported
            ) && Self::tombstoned(tx, c, imported.source_entry_id).await?
            {
                imported.outcome = HistoryOutcome::Superseded;
            }
        }
        Ok(Some(HistoryMutationResponse { receipt, entry }))
    }
    async fn finish(
        tx: &mut PgConnection,
        c: &AuthorizedCorpus,
        digest: &str,
        receipt: &HistoryReceipt,
    ) -> Result<()> {
        sqlx::query!("UPDATE native_history_scopes SET epoch=$3,revision=$4 WHERE server_id=$1 AND account_id=$2",c.server_id(),c.account_id(),receipt.epoch,receipt.revision).execute(&mut *tx).await?;
        let payload = serde_json::to_value(receipt)?;
        sqlx::query!("INSERT INTO native_history_mutations(server_id,account_id,mutation_id,payload_hash,receipt) VALUES($1,$2,$3,$4,$5)",c.server_id(),c.account_id(),receipt.mutation_id,digest,payload).execute(tx).await?;
        Ok(())
    }
    fn receipt(
        scope: &Scope,
        mutation_id: Uuid,
        outcome: HistoryOutcome,
        entry_id: Option<Uuid>,
    ) -> Result<HistoryReceipt> {
        Ok(HistoryReceipt {
            schema_version: 1,
            mutation_id,
            epoch: scope.epoch,
            revision: next(scope.revision)?,
            outcome,
            entry_id,
            imports: vec![],
        })
    }

    /// Pure reference verification: do not call discovery read(), which may
    /// finalize interrupted evaluation. No runtime/model or hydrated results here.
    async fn availability(
        tx: &mut PgConnection,
        c: &AuthorizedCorpus,
        record: &HistoryRecord,
    ) -> Result<HistoryAvailability> {
        if !libraries_allowed(record, c) {
            return Ok(HistoryAvailability::AuthorityChanged);
        }
        let Some(d) = &record.discovery else {
            return Ok(HistoryAvailability::Ready);
        };
        let Some(row)=sqlx::query!("SELECT run_id,request_id,policy_revision,corpus_revision,request,proposal,refinement,comparison FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2 AND server_id=$3 AND NOT background",d.proposal_id,c.account_id(),c.server_id()).fetch_optional(tx).await? else { return Ok(HistoryAvailability::Unavailable) };
        if row.run_id != d.run_id || row.request_id != d.request_id {
            return Ok(HistoryAvailability::Unavailable);
        }
        if row.policy_revision != c.policy_revision()
            || row.corpus_revision != c.corpus_revision()
        {
            return Ok(HistoryAvailability::AuthorityChanged);
        }
        let decoded =
            (|| -> std::result::Result<Option<String>, MediaError> {
                super::semantic_discovery::require_pipeline(&row.request)?;
                super::semantic_discovery::require_context_pipelines(
                    row.refinement.as_ref(),
                    row.comparison.as_ref(),
                )?;
                if let Some(proposal) = &row.proposal {
                    super::semantic_discovery::require_pipeline(
                        &proposal["request"],
                    )?;
                }
                let request: DiscoveryRequest =
                    serde_json::from_value(row.request)?;
                let refinement: Option<crate::application::discovery_plan_edit::DiscoveryStoredRefinementContext> =
                    row.refinement.map(serde_json::from_value).transpose()?;
                let comparison: Option<DiscoveryComparisonContext> =
                    row.comparison.map(serde_json::from_value).transpose()?;
                let rule = refinement
                    .map(|r| r.rule().clone())
                    .or_else(|| comparison.map(|r| r.rule))
                    .unwrap_or_else(|| DiscoveryRule::from_request(&request));
                let proposal: Option<DiscoveryProposal> =
                    row.proposal.map(serde_json::from_value).transpose()?;
                let revision = proposal
                    .as_ref()
                    .map(|p| {
                        proposal_revision(p, &rule.clone().with_eligibility(p))
                    })
                    .transpose()?;
                Ok(revision)
            })();
        let Ok(revision) = decoded else {
            return Ok(HistoryAvailability::Unavailable);
        };
        // An unpinned reference follows this exact run as it publishes a result.
        // A pinned reference must still match the immutable recorded revision.
        if d.proposal_revision
            .as_ref()
            .is_some_and(|pinned| revision.as_ref() != Some(pinned))
        {
            return Ok(HistoryAvailability::Unavailable);
        }
        Ok(HistoryAvailability::Ready)
    }

    pub async fn list(
        &self,
        c: &AuthorizedCorpus,
        q: HistoryListQuery,
    ) -> Result<HistoryPage> {
        let limit = q.limit.unwrap_or(30);
        if !(1..=100).contains(&limit) {
            return Err(HistoryError::Invalid("history_invalid_limit"));
        }
        let cursor: Option<Cursor> = q
            .cursor
            .map(|s| {
                if s.len() > 1024 {
                    return Err(HistoryError::Invalid(
                        "history_invalid_cursor",
                    ));
                }
                let bytes = URL_SAFE_NO_PAD.decode(s).map_err(|_| {
                    HistoryError::Invalid("history_invalid_cursor")
                })?;
                serde_json::from_slice(&bytes).map_err(|_| {
                    HistoryError::Invalid("history_invalid_cursor")
                })
            })
            .transpose()?;
        let mut tx = self.begin(c).await?;
        let scope = Self::scope(&mut tx, c).await?;
        if let Some(cur) = &cursor {
            if cur.server != c.server_id() || cur.account != c.account_id() {
                return Err(HistoryError::NotFound);
            }
            if cur.epoch != scope.epoch || cur.revision != scope.revision {
                return Err(HistoryError::Conflict("history_cursor_stale"));
            }
        }
        let after_revision = cursor.as_ref().map(|c| c.last_revision);
        let after_id = cursor.as_ref().map(|c| c.last_id);
        let rows=sqlx::query!("SELECT id,revision,record,updated_at FROM native_history_entries WHERE server_id=$1 AND account_id=$2 AND ($3::bigint IS NULL OR (revision,id)<($3,$4::uuid)) ORDER BY revision DESC,id DESC LIMIT $5",c.server_id(),c.account_id(),after_revision,after_id,i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let more = rows.len() > limit as usize;
        let mut entries = vec![];
        for r in rows.into_iter().take(limit as usize) {
            let record: HistoryRecord = serde_json::from_value(r.record)?;
            entries.push(HistorySummary {
                id: r.id,
                revision: r.revision,
                kind: record.kind,
                query: record.search.query,
                recorded_at: record.recorded_at,
                updated_at: r.updated_at,
            });
        }
        let next_cursor = if more {
            entries
                .last()
                .map(|last| {
                    serde_json::to_vec(&Cursor {
                        server: c.server_id(),
                        account: c.account_id(),
                        epoch: scope.epoch,
                        revision: scope.revision,
                        last_revision: last.revision,
                        last_id: last.id,
                    })
                    .map(|bytes| URL_SAFE_NO_PAD.encode(bytes))
                })
                .transpose()?
        } else {
            None
        };
        tx.commit().await?;
        Ok(HistoryPage {
            schema_version: 1,
            server_id: c.server_id(),
            epoch: scope.epoch,
            revision: scope.revision,
            legacy_import_allowed: scope.legacy,
            entries,
            next_cursor,
        })
    }
    pub async fn reopen(
        &self,
        c: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<HistoryReopen> {
        let mut tx = self.begin(c).await?;
        let entry = Self::entry(&mut tx, c, id)
            .await?
            .ok_or(HistoryError::NotFound)?;
        let availability =
            Self::availability(&mut tx, c, &entry.record).await?;
        // A revoked explicit library filter is not returned as an exposed ID.
        if !libraries_allowed(&entry.record, c) {
            return Err(HistoryError::NotFound);
        }
        tx.commit().await?;
        Ok(HistoryReopen {
            schema_version: 1,
            entry,
            discovery_availability: availability,
        })
    }
    pub async fn put(
        &self,
        c: &AuthorizedCorpus,
        id: Uuid,
        r: HistoryPut,
    ) -> Result<HistoryMutationResponse> {
        version(r.schema_version)?;
        if id != r.record.id {
            return Err(HistoryError::Invalid("history_id_mismatch"));
        }
        // Validate portable shape before hashing, references after replay fencing.
        version(r.record.schema_version)?;
        if serde_json::to_vec(&r.record)?.len() > 65536 {
            return Err(HistoryError::Invalid("history_record_too_large"));
        }
        let digest = hash(&("put", id, &r))?;
        let mut tx = self.begin(c).await?;
        let scope = Self::scope(&mut tx, c).await?;
        if let Some(replay) =
            Self::replay(&mut tx, c, &scope, r.mutation_id, &digest).await?
        {
            return Ok(replay);
        }
        check_epoch(&scope, r.epoch)?;
        if Self::tombstoned(&mut tx, c, id).await? {
            return Err(HistoryError::Deleted);
        }
        validate(&r.record, c)?;
        match Self::availability(&mut tx, c, &r.record).await? {
            HistoryAvailability::Ready => {}
            HistoryAvailability::Unavailable => {
                return Err(HistoryError::NotFound);
            }
            HistoryAvailability::AuthorityChanged => {
                return Err(HistoryError::Conflict(
                    "history_authority_changed",
                ));
            }
        }
        let existing = Self::entry(&mut tx, c, id).await?;
        if existing.as_ref().map(|e| e.revision) != r.expected_revision {
            return Err(HistoryError::Conflict("history_revision_conflict"));
        }
        let receipt = Self::receipt(
            &scope,
            r.mutation_id,
            HistoryOutcome::Saved,
            Some(id),
        )?;
        let value = serde_json::to_value(&r.record)?;
        sqlx::query!("INSERT INTO native_history_entries(server_id,account_id,id,revision,record) VALUES($1,$2,$3,$4,$5) ON CONFLICT(server_id,account_id,id) DO UPDATE SET revision=EXCLUDED.revision,record=EXCLUDED.record,updated_at=now()",c.server_id(),c.account_id(),id,receipt.revision,value).execute(&mut *tx).await?;
        Self::finish(&mut tx, c, &digest, &receipt).await?;
        let entry = Self::entry(&mut tx, c, id).await?;
        tx.commit().await?;
        Ok(HistoryMutationResponse { receipt, entry })
    }
    pub async fn delete(
        &self,
        c: &AuthorizedCorpus,
        id: Uuid,
        r: HistoryDelete,
    ) -> Result<HistoryMutationResponse> {
        version(r.schema_version)?;
        let digest = hash(&("delete", id, &r))?;
        let mut tx = self.begin(c).await?;
        let scope = Self::scope(&mut tx, c).await?;
        if let Some(replay) =
            Self::replay(&mut tx, c, &scope, r.mutation_id, &digest).await?
        {
            return Ok(replay);
        }
        check_epoch(&scope, r.epoch)?;
        let receipt = Self::receipt(
            &scope,
            r.mutation_id,
            HistoryOutcome::Deleted,
            Some(id),
        )?;
        sqlx::query!("DELETE FROM native_history_entries WHERE server_id=$1 AND account_id=$2 AND id=$3",c.server_id(),c.account_id(),id).execute(&mut *tx).await?;
        sqlx::query!("INSERT INTO native_history_tombstones(server_id,account_id,id,revision) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING",c.server_id(),c.account_id(),id,receipt.revision).execute(&mut *tx).await?;
        // Retained receipts have never contained record/query payloads.
        Self::finish(&mut tx, c, &digest, &receipt).await?;
        tx.commit().await?;
        Ok(HistoryMutationResponse {
            receipt,
            entry: None,
        })
    }
    pub async fn clear(
        &self,
        c: &AuthorizedCorpus,
        r: HistoryClear,
    ) -> Result<HistoryMutationResponse> {
        version(r.schema_version)?;
        if !r.confirmed {
            return Err(HistoryError::Invalid(
                "history_clear_confirmation_required",
            ));
        }
        let digest = hash(&("clear", &r))?;
        let mut tx = self.begin(c).await?;
        let scope = Self::scope(&mut tx, c).await?;
        if let Some(replay) =
            Self::replay(&mut tx, c, &scope, r.mutation_id, &digest).await?
        {
            return Ok(replay);
        }
        check_epoch(&scope, r.expected_epoch)?;
        if scope.revision != r.expected_revision {
            return Err(HistoryError::Conflict("history_revision_conflict"));
        }
        let mut receipt = Self::receipt(
            &scope,
            r.mutation_id,
            HistoryOutcome::Cleared,
            None,
        )?;
        receipt.epoch = next(scope.epoch)?;
        sqlx::query!("INSERT INTO native_history_tombstones(server_id,account_id,id,revision) SELECT server_id,account_id,id,$3 FROM native_history_entries WHERE server_id=$1 AND account_id=$2 ON CONFLICT DO NOTHING",c.server_id(),c.account_id(),receipt.revision).execute(&mut *tx).await?;
        sqlx::query!("DELETE FROM native_history_entries WHERE server_id=$1 AND account_id=$2",c.server_id(),c.account_id()).execute(&mut *tx).await?;
        sqlx::query!("UPDATE native_history_scopes SET legacy_import_allowed=false WHERE server_id=$1 AND account_id=$2",c.server_id(),c.account_id()).execute(&mut *tx).await?;
        Self::finish(&mut tx, c, &digest, &receipt).await?;
        tx.commit().await?;
        Ok(HistoryMutationResponse {
            receipt,
            entry: None,
        })
    }
    pub async fn import(
        &self,
        c: &AuthorizedCorpus,
        r: HistoryImport,
    ) -> Result<HistoryMutationResponse> {
        version(r.schema_version)?;
        if r.entries.is_empty()
            || r.entries.len() > 50
            || serde_json::to_vec(&r)?.len() > 1024 * 1024
        {
            return Err(HistoryError::Invalid("history_import_size"));
        }
        let mut seen = std::collections::HashSet::new();
        for e in &r.entries {
            if !seen.insert(e.source_entry_id)
                || e.record.as_ref().is_some_and(|v| v.id != e.source_entry_id)
            {
                return Err(HistoryError::Invalid("history_import_identity"));
            }
        }
        let digest = hash(&("import", &r))?;
        let mut tx = self.begin(c).await?;
        let scope = Self::scope(&mut tx, c).await?;
        if let Some(replay) =
            Self::replay(&mut tx, c, &scope, r.mutation_id, &digest).await?
        {
            return Ok(replay);
        }
        check_epoch(&scope, r.epoch)?;
        if !scope.legacy {
            return Err(HistoryError::Conflict(
                "history_legacy_import_disabled",
            ));
        }
        let mut receipt = Self::receipt(
            &scope,
            r.mutation_id,
            HistoryOutcome::Imported,
            None,
        )?;
        for e in &r.entries {
            let payload_hash = hash(&e.record)?;
            let previous=sqlx::query_scalar!("SELECT payload_hash FROM native_history_imports WHERE server_id=$1 AND account_id=$2 AND source_id=$3 AND source_entry_id=$4",c.server_id(),c.account_id(),r.source_id,e.source_entry_id).fetch_optional(&mut *tx).await?;
            let deleted =
                Self::tombstoned(&mut tx, c, e.source_entry_id).await?;
            let outcome = if deleted {
                HistoryOutcome::Deleted
            } else if let Some(old) = previous {
                if old != payload_hash {
                    return Err(HistoryError::Conflict(
                        "history_import_conflict",
                    ));
                }
                if e.record.is_none() {
                    HistoryOutcome::LocalOnly
                } else {
                    HistoryOutcome::AlreadyImported
                }
            } else if let Some(record) = &e.record {
                validate(record, c)?;
                match Self::availability(&mut tx, c, record).await? {
                    HistoryAvailability::Ready => {}
                    HistoryAvailability::Unavailable => {
                        return Err(HistoryError::NotFound);
                    }
                    HistoryAvailability::AuthorityChanged => {
                        return Err(HistoryError::Conflict(
                            "history_authority_changed",
                        ));
                    }
                }
                if let Some(existing) =
                    Self::entry(&mut tx, c, record.id).await?
                {
                    if hash(&existing.record)? != payload_hash {
                        return Err(HistoryError::Conflict(
                            "history_import_conflict",
                        ));
                    }
                    HistoryOutcome::AlreadyImported
                } else {
                    let value = serde_json::to_value(record)?;
                    sqlx::query!("INSERT INTO native_history_entries(server_id,account_id,id,revision,record) VALUES($1,$2,$3,$4,$5)",c.server_id(),c.account_id(),record.id,receipt.revision,value).execute(&mut *tx).await?;
                    HistoryOutcome::Imported
                }
            } else {
                HistoryOutcome::LocalOnly
            };
            sqlx::query!("INSERT INTO native_history_imports(server_id,account_id,source_id,source_entry_id,payload_hash) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",c.server_id(),c.account_id(),r.source_id,e.source_entry_id,payload_hash).execute(&mut *tx).await?;
            receipt.imports.push(HistoryImportOutcome {
                source_entry_id: e.source_entry_id,
                outcome,
            });
        }
        Self::finish(&mut tx, c, &digest, &receipt).await?;
        tx.commit().await?;
        Ok(HistoryMutationResponse {
            receipt,
            entry: None,
        })
    }
}
