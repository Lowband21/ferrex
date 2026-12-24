//! Portable History v1 transport. Persistence, retry scheduling and UI policy
//! belong to the later synchronization owner; this module never auto-uploads.
use crate::{
    ApiClient,
    api_client::NativeLineage,
    native_capabilities::{HistoryScope, same_lineage},
};
use ferrex_core::api::routes::v1;
pub use ferrex_core::api::types::history::*;
pub use ferrex_core::api::types::semantic_discovery::DiscoveryOperation;
use reqwest::Method;
use std::collections::HashSet;
use uuid::Uuid;

/// Delivery certainty is independent of the failure category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    NotDispatched,
    ReadOnly,
    Rejected,
    Uncertain,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryFailure {
    CatalogIndexPreparing,
    Unsupported,
    Unavailable,
    Reauthentication,
    AccessDenied,
    IdentityChanged,
    Conflict,
    Missing,
    Gone,
    InvalidRequest,
    Protocol,
}
/// Bounded server-owned categories, never arbitrary response text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryConflict {
    Epoch,
    Revision,
    Cursor,
    Authority,
    Mutation,
    Import,
    ImportDisabled,
    RevisionExhausted,
    MediaCardIndexChanged,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryError {
    pub failure: HistoryFailure,
    pub delivery: Delivery,
    pub status: Option<u16>,
    pub conflict: Option<HistoryConflict>,
}
impl HistoryError {
    pub(crate) fn new(failure: HistoryFailure, delivery: Delivery) -> Self {
        Self {
            failure,
            delivery,
            status: None,
            conflict: None,
        }
    }
    pub(crate) fn local(f: HistoryFailure) -> Self {
        Self::new(f, Delivery::NotDispatched)
    }
    pub(crate) fn read(f: HistoryFailure) -> Self {
        Self::new(f, Delivery::ReadOnly)
    }
    pub(crate) fn http(status: u16, mutation: bool, body: &[u8]) -> Self {
        let preparing = status == 409 && serde_json::from_slice::<serde_json::Value>(body).ok().is_some_and(|v| v.pointer("/error/code").and_then(|v| v.as_str()) == Some(ferrex_core::api::types::catalog_indices::CATALOG_INDEX_PREPARING) && v.pointer("/error/status").and_then(|v| v.as_u64()) == Some(409) && v.pointer("/error/retry_after_seconds").and_then(|v| v.as_u64()) == Some(ferrex_core::api::types::catalog_indices::CATALOG_INDEX_RETRY_AFTER_SECONDS));
        let failure = if preparing {
            HistoryFailure::CatalogIndexPreparing
        } else {
            match status {
                401 => HistoryFailure::Reauthentication,
                403 => HistoryFailure::AccessDenied,
                404 => HistoryFailure::Missing,
                409 => HistoryFailure::Conflict,
                410 => HistoryFailure::Gone,
                400 | 422 => HistoryFailure::InvalidRequest,
                300..=399 => HistoryFailure::Protocol,
                _ => HistoryFailure::Unavailable,
            }
        };
        let delivery = if !mutation {
            Delivery::ReadOnly
        } else if matches!(status, 400 | 401 | 403 | 404 | 409 | 410 | 422) {
            Delivery::Rejected
        } else {
            Delivery::Uncertain
        };
        let conflict = (status == 409).then(|| {
            let value = serde_json::from_slice::<serde_json::Value>(body).ok();
            match value
                .as_ref()
                .and_then(|v| v.pointer("/error/message"))
                .and_then(|v| v.as_str())
            {
                Some(crate::media_cards::INDEX_CHANGED)
                    if !mutation
                        && value.as_ref().is_some_and(|v| {
                            v.pointer("/error/status").and_then(|s| s.as_u64())
                                == Some(409)
                                && v.pointer("/error/code").is_none()
                        }) =>
                {
                    HistoryConflict::MediaCardIndexChanged
                }
                Some("history_epoch_conflict") => HistoryConflict::Epoch,
                Some("history_revision_conflict") => HistoryConflict::Revision,
                Some("history_cursor_stale") => HistoryConflict::Cursor,
                Some("history_authority_changed") => HistoryConflict::Authority,
                Some("history_mutation_conflict") => HistoryConflict::Mutation,
                Some("history_import_conflict") => HistoryConflict::Import,
                Some("history_legacy_import_disabled") => {
                    HistoryConflict::ImportDisabled
                }
                Some("history_revision_exhausted") => {
                    HistoryConflict::RevisionExhausted
                }
                _ => HistoryConflict::Unknown,
            }
        });
        Self {
            failure,
            delivery,
            status: Some(status),
            conflict,
        }
    }
}
impl std::fmt::Display for HistoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "History {:?} ({:?})", self.failure, self.delivery)
    }
}
impl std::error::Error for HistoryError {}

#[derive(Clone)]
pub struct HistorySession {
    pub(crate) client: ApiClient,
    pub(crate) lineage: NativeLineage,
    pub(crate) scope: HistoryScope,
    pub(crate) import_supported: bool,
}
impl std::fmt::Debug for HistorySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistorySession")
            .field("scope", &self.scope)
            .field("import_supported", &self.import_supported)
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Clone)]
enum MutationKind {
    Put(serde_json::Value),
    Delete,
    Clear,
    Import(Vec<(Uuid, bool)>),
}
/// Immutable body and scope. Replay this value; never create a new ID to retry.
/// Debug deliberately omits portable query payloads.
#[derive(Clone)]
pub struct PreparedHistoryMutation {
    lineage: NativeLineage,
    method: Method,
    path: String,
    body: Vec<u8>,
    id: Uuid,
    epoch: i64,
    minimum_revision: i64,
    entry_id: Option<Uuid>,
    kind: MutationKind,
}
impl std::fmt::Debug for PreparedHistoryMutation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedHistoryMutation")
            .field("mutation_id", &self.id)
            .finish_non_exhaustive()
    }
}
impl PreparedHistoryMutation {
    pub fn mutation_id(&self) -> Uuid {
        self.id
    }
}
/// Versioned private persistence envelope. Deserialization never grants authority.
/// Restore validates scope, DTOs and exact bytes against a newly verified session.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DurableHistoryCommand {
    version: u32,
    origin: String,
    server_id: Uuid,
    account_id: Uuid,
    kind: HistoryCommandKind,
    entry_id: Option<Uuid>,
    body: String,
}
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum HistoryCommandKind {
    Put,
    Delete,
    Clear,
    Import,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryCommandMetadata {
    pub source_id: Option<Uuid>,
    pub mutation_id: Uuid,
    pub epoch: i64,
    pub kind: HistoryCommandKind,
    pub entry_ids: Vec<Uuid>,
}
impl std::fmt::Debug for DurableHistoryCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DurableHistoryCommand")
            .field("version", &self.version)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}
struct CommandShape {
    id: Uuid,
    epoch: i64,
    minimum_revision: i64,
    kind: MutationKind,
}
impl DurableHistoryCommand {
    pub fn scope(&self) -> HistoryScope {
        HistoryScope {
            origin: self.origin.clone(),
            server_id: self.server_id,
            account_id: self.account_id,
        }
    }
    pub fn byte_len(&self) -> usize {
        self.body.len()
    }
    pub fn metadata(&self) -> Result<HistoryCommandMetadata, HistoryError> {
        let shape = self.shape()?;
        let entry_ids = match &shape.kind {
            MutationKind::Import(ids) => {
                ids.iter().map(|(id, _)| *id).collect()
            }
            _ => self.entry_id.into_iter().collect(),
        };
        let source_id = if self.kind == HistoryCommandKind::Import {
            Some(
                serde_json::from_str::<HistoryImport>(&self.body)
                    .map_err(|_| invalid())?
                    .source_id,
            )
        } else {
            None
        };
        Ok(HistoryCommandMetadata {
            source_id,
            mutation_id: shape.id,
            epoch: shape.epoch,
            kind: self.kind,
            entry_ids,
        })
    }
    pub fn validate_response(
        &self,
        response: &HistoryMutationResponse,
    ) -> Result<(), HistoryError> {
        let shape = self.shape()?;
        validate_receipt(
            shape.id,
            shape.epoch,
            shape.minimum_revision,
            self.entry_id,
            &shape.kind,
            response,
        )
    }
    fn decode<T: serde::de::DeserializeOwned + serde::Serialize>(
        &self,
    ) -> Result<T, HistoryError> {
        let value: T =
            serde_json::from_str(&self.body).map_err(|_| invalid())?;
        if serde_json::to_vec(&value).map_err(|_| invalid())?
            != self.body.as_bytes()
        {
            return Err(invalid());
        }
        Ok(value)
    }
    fn shape(&self) -> Result<CommandShape, HistoryError> {
        if self.version != 1
            || self.origin.is_empty()
            || self.origin.len() > 4096
            || self.server_id.is_nil()
            || self.account_id.is_nil()
            || self.body.len() > 1024 * 1024
        {
            return Err(invalid());
        }
        let shape = match self.kind {
            HistoryCommandKind::Put => {
                let r: HistoryPut = self.decode()?;
                if r.schema_version != 1
                    || !valid_record(&r.record)
                    || self.entry_id != Some(r.record.id)
                    || r.expected_revision.is_some_and(|n| n <= 0)
                {
                    return Err(invalid());
                }
                CommandShape {
                    id: r.mutation_id,
                    epoch: r.epoch,
                    minimum_revision: r.expected_revision.unwrap_or(0),
                    kind: MutationKind::Put(
                        serde_json::to_value(r.record)
                            .map_err(|_| invalid())?,
                    ),
                }
            }
            HistoryCommandKind::Delete => {
                let r: HistoryDelete = self.decode()?;
                if r.schema_version != 1
                    || self.entry_id.is_none_or(|id| id.is_nil())
                {
                    return Err(invalid());
                }
                CommandShape {
                    id: r.mutation_id,
                    epoch: r.epoch,
                    minimum_revision: 0,
                    kind: MutationKind::Delete,
                }
            }
            HistoryCommandKind::Clear => {
                let r: HistoryClear = self.decode()?;
                if r.schema_version != 1
                    || !r.confirmed
                    || self.entry_id.is_some()
                    || r.expected_revision < 0
                    || r.expected_epoch == i64::MAX
                {
                    return Err(invalid());
                }
                CommandShape {
                    id: r.mutation_id,
                    epoch: r.expected_epoch,
                    minimum_revision: r.expected_revision,
                    kind: MutationKind::Clear,
                }
            }
            HistoryCommandKind::Import => {
                let r: HistoryImport = self.decode()?;
                let mut ids = HashSet::new();
                if r.schema_version != 1
                    || self.entry_id.is_some()
                    || r.source_id.is_nil()
                    || r.entries.is_empty()
                    || r.entries.len() > 50
                    || r.entries.iter().any(|e| {
                        e.source_entry_id.is_nil()
                            || !ids.insert(e.source_entry_id)
                            || e.record.as_ref().is_some_and(|record| {
                                record.id != e.source_entry_id
                                    || !valid_record(record)
                            })
                    })
                {
                    return Err(invalid());
                }
                CommandShape {
                    id: r.mutation_id,
                    epoch: r.epoch,
                    minimum_revision: 0,
                    kind: MutationKind::Import(
                        r.entries
                            .iter()
                            .map(|e| (e.source_entry_id, e.record.is_some()))
                            .collect(),
                    ),
                }
            }
        };
        if shape.id.is_nil() || shape.epoch <= 0 {
            return Err(invalid());
        }
        Ok(shape)
    }
}

fn invalid() -> HistoryError {
    HistoryError::local(HistoryFailure::InvalidRequest)
}
fn protocol(mutation: bool) -> HistoryError {
    HistoryError::new(
        HistoryFailure::Protocol,
        if mutation {
            Delivery::Uncertain
        } else {
            Delivery::ReadOnly
        },
    )
}
fn valid_record(r: &HistoryRecord) -> bool {
    r.schema_version == 1
        && !r.id.is_nil()
        && r.search.query.len() <= 4096
        && r.search.fields.len() <= 6
        && r.search.filters.library_ids.len() <= 1024
        && r.search.filters.genres.len() <= 100
        && (r.kind == HistoryKind::Discovery) == r.discovery.is_some()
        && r.discovery.as_ref().is_none_or(|d| {
            !d.request_id.is_nil()
                && !d.proposal_id.is_nil()
                && !d.run_id.is_nil()
        })
        && serde_json::to_vec(r).is_ok_and(|v| v.len() <= 65536)
}
impl HistorySession {
    pub fn scope(&self) -> &HistoryScope {
        &self.scope
    }
    pub fn import_supported(&self) -> bool {
        self.import_supported
    }
    /// Reducer application still needs its own current content-authority check.
    pub fn check_current(&self) -> Result<(), HistoryError> {
        self.client
            .check_native_lineage(&self.lineage, Delivery::NotDispatched)
    }
    pub async fn list(
        &self,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<HistoryPage, HistoryError> {
        if limit.is_some_and(|n| !(1..=100).contains(&n))
            || cursor.is_some_and(|s| s.len() > 1024)
        {
            return Err(invalid());
        }
        let mut query = vec![];
        if let Some(n) = limit {
            query.push(("limit", n.to_string()));
        }
        if let Some(c) = cursor {
            query.push(("cursor", c.to_owned()));
        }
        let page: HistoryPage = self
            .client
            .native_request(
                &self.lineage,
                Method::GET,
                v1::native::HISTORY,
                &query,
                None,
                false,
            )
            .await?;
        let mut seen = HashSet::new();
        if page.schema_version != 1
            || page.server_id != self.scope.server_id
            || page.epoch <= 0
            || page.revision < 0
            || page.entries.len() > limit.unwrap_or(30) as usize
            || page.next_cursor.as_ref().is_some_and(|c| c.len() > 1024)
            || page.entries.iter().any(|e| {
                e.id.is_nil()
                    || !seen.insert(e.id)
                    || e.revision <= 0
                    || e.revision > page.revision
                    || e.query.len() > 4096
            })
        {
            return Err(protocol(false));
        }
        Ok(page)
    }
    /// Read-only lookup pinned to this verified login, even if polled later.
    /// The caller must additionally check current content revisions and recorded selection.
    pub async fn read_discovery_operation(
        &self,
        request_id: Uuid,
    ) -> Result<DiscoveryOperation, HistoryError> {
        if request_id.is_nil() {
            return Err(invalid());
        }
        let operation: DiscoveryOperation = self
            .client
            .native_request(
                &self.lineage,
                Method::GET,
                &v1::discovery::REQUEST
                    .replace("{request_id}", &request_id.to_string()),
                &[],
                None,
                false,
            )
            .await?;
        if operation.request_id != request_id
            || operation.record.proposal_id.is_nil()
            || operation.record.run_id.is_nil()
            || operation.authority.owner_id != self.scope.account_id
            || operation.authority.server_id != self.scope.server_id
            || operation.authority.policy_revision < 0
            || operation.authority.corpus_revision < 0
        {
            return Err(protocol(false));
        }
        Ok(operation)
    }
    pub async fn reopen(
        &self,
        id: Uuid,
    ) -> Result<HistoryReopen, HistoryError> {
        if id.is_nil() {
            return Err(invalid());
        }
        let response: HistoryReopen = self
            .client
            .native_request(
                &self.lineage,
                Method::GET,
                &item_path(id),
                &[],
                None,
                false,
            )
            .await?;
        if response.schema_version != 1
            || response.entry.record.id != id
            || response.entry.revision <= 0
            || !valid_record(&response.entry.record)
        {
            return Err(protocol(false));
        }
        Ok(response)
    }
    pub fn prepare_put(
        &self,
        request: HistoryPut,
    ) -> Result<PreparedHistoryMutation, HistoryError> {
        if request.schema_version != 1
            || !valid_record(&request.record)
            || request.expected_revision.is_some_and(|r| r <= 0)
        {
            return Err(invalid());
        }
        self.prepare(
            Method::PUT,
            item_path(request.record.id),
            &request,
            request.mutation_id,
            request.epoch,
            request.expected_revision.unwrap_or(0),
            Some(request.record.id),
            MutationKind::Put(
                serde_json::to_value(&request.record).map_err(|_| invalid())?,
            ),
        )
    }
    pub fn prepare_delete(
        &self,
        id: Uuid,
        request: HistoryDelete,
    ) -> Result<PreparedHistoryMutation, HistoryError> {
        if request.schema_version != 1 || id.is_nil() {
            return Err(invalid());
        }
        self.prepare(
            Method::DELETE,
            item_path(id),
            &request,
            request.mutation_id,
            request.epoch,
            0,
            Some(id),
            MutationKind::Delete,
        )
    }
    pub fn prepare_clear(
        &self,
        request: HistoryClear,
    ) -> Result<PreparedHistoryMutation, HistoryError> {
        if request.schema_version != 1
            || !request.confirmed
            || request.expected_revision < 0
            || request.expected_epoch == i64::MAX
        {
            return Err(invalid());
        }
        self.prepare(
            Method::POST,
            v1::native::HISTORY_CLEAR.into(),
            &request,
            request.mutation_id,
            request.expected_epoch,
            request.expected_revision,
            None,
            MutationKind::Clear,
        )
    }
    pub fn prepare_import(
        &self,
        request: HistoryImport,
    ) -> Result<PreparedHistoryMutation, HistoryError> {
        if !self.import_supported {
            return Err(HistoryError::local(HistoryFailure::Unsupported));
        }
        let mut ids = HashSet::new();
        if request.schema_version != 1
            || request.source_id.is_nil()
            || request.entries.is_empty()
            || request.entries.len() > 50
            || request.entries.iter().any(|e| {
                e.source_entry_id.is_nil()
                    || !ids.insert(e.source_entry_id)
                    || e.record.as_ref().is_some_and(|r| {
                        r.id != e.source_entry_id || !valid_record(r)
                    })
            })
        {
            return Err(invalid());
        }
        let entries = request
            .entries
            .iter()
            .map(|e| (e.source_entry_id, e.record.is_some()))
            .collect();
        self.prepare(
            Method::POST,
            v1::native::HISTORY_IMPORT.into(),
            &request,
            request.mutation_id,
            request.epoch,
            0,
            None,
            MutationKind::Import(entries),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn prepare(
        &self,
        method: Method,
        path: String,
        request: &impl serde::Serialize,
        id: Uuid,
        epoch: i64,
        minimum_revision: i64,
        entry_id: Option<Uuid>,
        kind: MutationKind,
    ) -> Result<PreparedHistoryMutation, HistoryError> {
        self.check_current()?;
        if id.is_nil() || epoch <= 0 {
            return Err(invalid());
        }
        let body = serde_json::to_vec(request).map_err(|_| invalid())?;
        if body.len() > 1024 * 1024 {
            return Err(invalid());
        }
        Ok(PreparedHistoryMutation {
            lineage: self.lineage.clone(),
            method,
            path,
            body,
            id,
            epoch,
            minimum_revision,
            entry_id,
            kind,
        })
    }
    pub fn durable_command(
        &self,
        command: &PreparedHistoryMutation,
    ) -> Result<DurableHistoryCommand, HistoryError> {
        self.check_current()?;
        if !same_lineage(&self.lineage, &command.lineage) {
            return Err(HistoryError::local(HistoryFailure::IdentityChanged));
        }
        let durable = DurableHistoryCommand {
            version: 1,
            origin: self.scope.origin.clone(),
            server_id: self.scope.server_id,
            account_id: self.scope.account_id,
            kind: match command.kind {
                MutationKind::Put(_) => HistoryCommandKind::Put,
                MutationKind::Delete => HistoryCommandKind::Delete,
                MutationKind::Clear => HistoryCommandKind::Clear,
                MutationKind::Import(_) => HistoryCommandKind::Import,
            },
            entry_id: command.entry_id,
            body: String::from_utf8(command.body.clone())
                .map_err(|_| invalid())?,
        };
        durable.metadata()?;
        Ok(durable)
    }
    /// Explicit reconciliation only; does not dispatch or silently update CAS.
    pub fn restore_command(
        &self,
        durable: &DurableHistoryCommand,
    ) -> Result<PreparedHistoryMutation, HistoryError> {
        self.check_current()?;
        if durable.scope() != self.scope {
            return Err(HistoryError::local(HistoryFailure::IdentityChanged));
        }
        let shape = durable.shape()?;
        if durable.kind == HistoryCommandKind::Import && !self.import_supported
        {
            return Err(HistoryError::local(HistoryFailure::Unsupported));
        }
        let (method, path) = match durable.kind {
            HistoryCommandKind::Put => (
                Method::PUT,
                item_path(durable.entry_id.ok_or_else(invalid)?),
            ),
            HistoryCommandKind::Delete => (
                Method::DELETE,
                item_path(durable.entry_id.ok_or_else(invalid)?),
            ),
            HistoryCommandKind::Clear => {
                (Method::POST, v1::native::HISTORY_CLEAR.into())
            }
            HistoryCommandKind::Import => {
                (Method::POST, v1::native::HISTORY_IMPORT.into())
            }
        };
        Ok(PreparedHistoryMutation {
            lineage: self.lineage.clone(),
            method,
            path,
            body: durable.body.as_bytes().to_vec(),
            id: shape.id,
            epoch: shape.epoch,
            minimum_revision: shape.minimum_revision,
            entry_id: durable.entry_id,
            kind: shape.kind,
        })
    }
    pub async fn execute(
        &self,
        command: &PreparedHistoryMutation,
    ) -> Result<HistoryMutationResponse, HistoryError> {
        if !same_lineage(&self.lineage, &command.lineage) {
            return Err(HistoryError::local(HistoryFailure::IdentityChanged));
        }
        let response: HistoryMutationResponse = self
            .client
            .native_request(
                &self.lineage,
                command.method.clone(),
                &command.path,
                &[],
                Some(&command.body),
                true,
            )
            .await?;
        validate_receipt(
            command.id,
            command.epoch,
            command.minimum_revision,
            command.entry_id,
            &command.kind,
            &response,
        )?;
        Ok(response)
    }
}
fn validate_receipt(
    id: Uuid,
    epoch: i64,
    minimum_revision: i64,
    entry_id: Option<Uuid>,
    kind: &MutationKind,
    response: &HistoryMutationResponse,
) -> Result<(), HistoryError> {
    let receipt = &response.receipt;
    if receipt.schema_version != 1
        || receipt.mutation_id != id
        || receipt.entry_id != entry_id
        || receipt.revision <= minimum_revision
    {
        return Err(protocol(true));
    }
    let superseded = receipt.outcome == HistoryOutcome::Superseded;
    let expected_epoch = epoch + i64::from(matches!(kind, MutationKind::Clear));
    if receipt.epoch != expected_epoch {
        return Err(protocol(true));
    }
    let valid_outcome = superseded
        || match kind {
            MutationKind::Put(_) => receipt.outcome == HistoryOutcome::Saved,
            MutationKind::Delete => receipt.outcome == HistoryOutcome::Deleted,
            MutationKind::Clear => receipt.outcome == HistoryOutcome::Cleared,
            MutationKind::Import(_) => {
                receipt.outcome == HistoryOutcome::Imported
            }
        };
    if !valid_outcome {
        return Err(protocol(true));
    }
    if let MutationKind::Import(ids) = kind {
        let mut seen = HashSet::new();
        if receipt.imports.len() != ids.len()
            || receipt.imports.iter().any(|i| {
                let has_record = ids
                    .iter()
                    .find(|(id, _)| *id == i.source_entry_id)
                    .is_some_and(|(_, portable)| *portable);
                let incompatible = match i.outcome {
                    HistoryOutcome::Imported
                    | HistoryOutcome::AlreadyImported => !has_record,
                    HistoryOutcome::LocalOnly => has_record,
                    _ => false,
                };
                incompatible
                    || !ids.iter().any(|(id, _)| *id == i.source_entry_id)
                    || !seen.insert(i.source_entry_id)
                    || if superseded {
                        i.outcome != HistoryOutcome::Superseded
                    } else {
                        !matches!(
                            i.outcome,
                            HistoryOutcome::Imported
                                | HistoryOutcome::AlreadyImported
                                | HistoryOutcome::LocalOnly
                                | HistoryOutcome::Deleted
                                | HistoryOutcome::Superseded
                        )
                    }
            })
        {
            return Err(protocol(true));
        }
    } else if !receipt.imports.is_empty() {
        return Err(protocol(true));
    }
    match &response.entry {
        Some(e)
            if !superseded
                && matches!(kind, MutationKind::Put(_))
                && Some(e.record.id) == entry_id
                && e.revision == receipt.revision
                && valid_record(&e.record)
                && matches!(kind, MutationKind::Put(expected) if serde_json::to_value(&e.record).ok().as_ref() == Some(expected)) =>
            {}
        None if superseded || !matches!(kind, MutationKind::Put(_)) => {}
        _ => return Err(protocol(true)),
    }
    Ok(())
}

fn item_path(id: Uuid) -> String {
    v1::native::HISTORY_ITEM.replace("{entry_id}", &id.to_string())
}
#[cfg(test)]
mod tests;
