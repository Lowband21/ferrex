//! H2 checkpoint A: bounded durable state and an IO-owned writer.
//!
//! Foundation owns admission, current ContentTaskAuthority, module registration,
//! migration source reads and UI application. This is not a running sync service.
#[path = "history_sync/store.rs"]
pub mod store;
use chrono::{DateTime, Utc};
use ferrex_player_api::{
    history::{
        DurableHistoryCommand, HistoryCommandKind, HistoryDiscovery,
        HistoryEntry, HistoryMutationResponse, HistoryReceipt, HistorySearch,
    },
    native_capabilities::HistoryScope,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub const MAX_STATE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_COMMAND_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_COMMANDS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub origin: String,
    pub server_id: Uuid,
    pub account_id: Uuid,
}
impl From<&HistoryScope> for Scope {
    fn from(s: &HistoryScope) -> Self {
        Self {
            origin: s.origin.clone(),
            server_id: s.server_id,
            account_id: s.account_id,
        }
    }
}
impl Scope {
    fn valid(&self) -> bool {
        !self.origin.is_empty()
            && self.origin.len() <= 4096
            && !self.server_id.is_nil()
            && !self.account_id.is_nil()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Qualification {
    AwaitingCapability,
    AwaitingEpoch,
    AwaitingPortableReference,
    ReadyAtEpoch,
    ClearSuppressed,
    UnsupportedPayload,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Submitted,
    Legacy {
        source_id: Uuid,
        source_entry_id: Uuid,
        source_sequence: u64,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub observed_epoch: Option<i64>,
    pub source: Source,
}
/// Portable Discovery can be unresolved without resubmitting its original command.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DiscoveryReference {
    Awaiting { request_id: Uuid },
    Verified { reference: HistoryDiscovery },
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Admission {
    pub id: Uuid,
    pub recorded_at: DateTime<Utc>,
    pub search: HistorySearch,
    pub discovery: Option<DiscoveryReference>,
    pub provenance: Provenance,
    pub qualification: Qualification,
    /// Assigned by the IO owner, not a UI timestamp/order guess.
    pub local_sequence: u64,
}
impl std::fmt::Debug for Admission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Admission")
            .field("id", &self.id)
            .field("qualification", &self.qualification)
            .finish_non_exhaustive()
    }
}
impl Admission {
    fn validate(&self) -> bool {
        !self.id.is_nil()
            && self.search.query.len() <= 4096
            && self.search.fields.len() <= 6
            && self.search.filters.library_ids.len() <= 1024
            && self.search.filters.genres.len() <= 100
            && self.provenance.policy_revision >= 0
            && self.provenance.corpus_revision >= 0
            && self.provenance.observed_epoch.is_none_or(|e| e > 0)
            && (self.qualification != Qualification::ReadyAtEpoch
                || (self.provenance.observed_epoch.is_some()
                    && !matches!(
                        self.discovery,
                        Some(DiscoveryReference::Awaiting { .. })
                    )))
            && match &self.discovery {
                None => true,
                Some(DiscoveryReference::Awaiting { request_id }) => {
                    !request_id.is_nil()
                }
                Some(DiscoveryReference::Verified { reference: r }) => {
                    !r.request_id.is_nil()
                        && !r.proposal_id.is_nil()
                        && !r.run_id.is_nil()
                }
            }
            && match self.provenance.source {
                Source::Submitted => true,
                Source::Legacy {
                    source_id,
                    source_entry_id,
                    ..
                } => !source_id.is_nil() && source_entry_id == self.id,
            }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteObservation {
    pub epoch: i64,
    pub revision: i64,
    pub legacy_import_allowed: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboxState {
    Prepared,
    InFlight,
    Unresolved,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutboxEntry {
    pub command: DurableHistoryCommand,
    pub state: OutboxState,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationSource {
    pub id: Uuid,
    pub fingerprint: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClearBarrier {
    pub mutation_id: Uuid,
    pub cutoff: u64,
    pub expected_epoch: i64,
}
/// Private local state; this entire type must never be sent to an API.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub version: u32,
    pub scope: Scope,
    pub store_id: Uuid,
    pub sequence: u64,
    pub remote: Option<RemoteObservation>,
    pub admissions: BTreeMap<Uuid, Admission>,
    pub entries: BTreeMap<Uuid, HistoryEntry>,
    pub outbox: BTreeMap<Uuid, OutboxEntry>,
    pub receipts: BTreeMap<Uuid, HistoryReceipt>,
    pub deleted_ids: BTreeSet<Uuid>,
    pub clear_barrier: Option<ClearBarrier>,
    pub migration_sources: BTreeMap<Uuid, MigrationSource>,
}
impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistorySnapshot")
            .field("sequence", &self.sequence)
            .field("admissions", &self.admissions.len())
            .field("outbox", &self.outbox.len())
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    Invalid,
    Conflict,
    Revoked,
    QueueFull,
    Closed,
    Io,
    AmbiguousCommit,
    Locked,
    Limit,
    EpochUnqualified,
}
impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "History storage {self:?}")
    }
}
impl std::error::Error for StoreError {}
#[derive(Clone)]
pub enum Transition {
    Read,
    Admit(Admission),
    /// Fresh authorized observation; admission qualification is deliberately separate.
    Observe(RemoteObservation),
    RegisterSource(MigrationSource),
    Stage(DurableHistoryCommand),
    Begin(Uuid),
    MarkUnresolved(Uuid),
    Acknowledge {
        mutation_id: Uuid,
        response: HistoryMutationResponse,
    },
}
impl std::fmt::Debug for Transition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Read => "Read",
            Self::Admit(_) => "Admit",
            Self::Observe(_) => "Observe",
            Self::RegisterSource(_) => "RegisterSource",
            Self::Stage(_) => "Stage",
            Self::Begin(_) => "Begin",
            Self::MarkUnresolved(_) => "MarkUnresolved",
            Self::Acknowledge { .. } => "Acknowledge",
        })
    }
}
impl Snapshot {
    fn empty(scope: Scope) -> Self {
        Self {
            version: 1,
            scope,
            store_id: Uuid::new_v4(),
            sequence: 0,
            remote: None,
            admissions: BTreeMap::new(),
            entries: BTreeMap::new(),
            outbox: BTreeMap::new(),
            receipts: BTreeMap::new(),
            deleted_ids: BTreeSet::new(),
            clear_barrier: None,
            migration_sources: BTreeMap::new(),
        }
    }
    fn validate(&self) -> Result<(), StoreError> {
        if self.outbox.len() > MAX_COMMANDS {
            return Err(StoreError::Limit);
        }
        if self.version != 1
            || !self.scope.valid()
            || self.store_id.is_nil()
            || self.sequence > (u64::MAX >> 2)
        {
            return Err(StoreError::Invalid);
        }
        if self
            .remote
            .as_ref()
            .is_some_and(|r| r.epoch <= 0 || r.revision < 0)
        {
            return Err(StoreError::Invalid);
        }
        let mut bytes = 0usize;
        for (id, o) in &self.outbox {
            let m = o.command.metadata().map_err(|_| StoreError::Invalid)?;
            if m.mutation_id != *id
                || Scope::from(&o.command.scope()) != self.scope
                || self.receipts.contains_key(id)
            {
                return Err(StoreError::Invalid);
            }
            bytes = bytes
                .checked_add(o.command.byte_len())
                .ok_or(StoreError::Limit)?;
        }
        if bytes > MAX_COMMAND_BYTES {
            return Err(StoreError::Limit);
        }
        for (id, a) in &self.admissions {
            if *id != a.id || !a.validate() || a.local_sequence > self.sequence
            {
                return Err(StoreError::Invalid);
            }
            if let Source::Legacy { source_id, .. } = a.provenance.source {
                if !self.migration_sources.contains_key(&source_id) {
                    return Err(StoreError::Invalid);
                }
            }
        }
        for (id, r) in &self.entries {
            if *id != r.record.id
                || r.record.schema_version != 1
                || r.revision <= 0
                || self.deleted_ids.contains(id)
            {
                return Err(StoreError::Invalid);
            }
        }
        for (id, r) in &self.receipts {
            if *id != r.mutation_id
                || r.schema_version != 1
                || r.epoch <= 0
                || r.revision <= 0
            {
                return Err(StoreError::Invalid);
            }
        }
        if self.migration_sources.iter().any(|(id, s)| {
            *id != s.id
                || id.is_nil()
                || s.fingerprint.is_empty()
                || s.fingerprint.len() > 4096
        }) {
            return Err(StoreError::Invalid);
        }
        if self.clear_barrier.as_ref().is_some_and(|c| {
            c.mutation_id.is_nil()
                || c.cutoff > self.sequence
                || c.expected_epoch <= 0
        }) {
            return Err(StoreError::Invalid);
        }
        Ok(())
    }
    /// An epoch advance proves all earlier portable writes obsolete, including
    /// entries represented only by an outbox command (no Admission is required).
    fn fence_epoch(&mut self, epoch: i64) -> Result<(), StoreError> {
        self.deleted_ids.extend(self.entries.keys().copied());
        self.entries.clear();
        for outbox in self.outbox.values() {
            let m =
                outbox.command.metadata().map_err(|_| StoreError::Invalid)?;
            if m.epoch < epoch
                && matches!(
                    m.kind,
                    HistoryCommandKind::Put | HistoryCommandKind::Import
                )
            {
                self.deleted_ids.extend(m.entry_ids);
            }
        }
        for admission in self.admissions.values_mut() {
            if admission
                .provenance
                .observed_epoch
                .is_some_and(|old| old < epoch)
            {
                admission.qualification = Qualification::ClearSuppressed;
            }
        }
        Ok(())
    }
    fn apply(&mut self, t: &Transition) -> Result<(), StoreError> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .filter(|s| *s <= u64::MAX >> 2)
            .ok_or(StoreError::Limit)?;
        match t {
            Transition::Read => return Err(StoreError::Invalid),
            Transition::Admit(a) => {
                if !a.validate() || self.deleted_ids.contains(&a.id) {
                    return Err(StoreError::Invalid);
                }
                if let Some(old) = self.admissions.get(&a.id) {
                    let mut copy = a.clone();
                    copy.local_sequence = old.local_sequence;
                    if serde_json::to_vec(old).ok()
                        != serde_json::to_vec(&copy).ok()
                    {
                        return Err(StoreError::Conflict);
                    }
                } else {
                    let mut a = a.clone();
                    a.local_sequence = self.sequence;
                    // Preserve uncertainty; observing a server never implicitly qualifies it.
                    if self.clear_barrier.is_some()
                        && a.qualification == Qualification::ReadyAtEpoch
                    {
                        a.qualification = Qualification::AwaitingEpoch;
                    }
                    self.admissions.insert(a.id, a);
                }
            }
            Transition::Observe(r) => {
                if r.epoch <= 0
                    || r.revision < 0
                    || self.remote.as_ref().is_some_and(|old| {
                        r.epoch < old.epoch
                            || r.revision < old.revision
                            || (!old.legacy_import_allowed
                                && r.legacy_import_allowed)
                    })
                {
                    return Err(StoreError::Conflict);
                }
                if self.remote.as_ref().is_some_and(|old| r.epoch > old.epoch) {
                    self.fence_epoch(r.epoch)?;
                }
                self.remote = Some(r.clone());
            }
            Transition::RegisterSource(source) => {
                if self.migration_sources.values().any(|old| {
                    (old.id == source.id
                        && old.fingerprint != source.fingerprint)
                        || (old.fingerprint == source.fingerprint
                            && old.id != source.id)
                }) {
                    return Err(StoreError::Conflict);
                }
                self.migration_sources.insert(source.id, source.clone());
            }
            Transition::Stage(command) => {
                let m = command.metadata().map_err(|_| StoreError::Invalid)?;
                if Scope::from(&command.scope()) != self.scope {
                    return Err(StoreError::Invalid);
                }
                if let Some(old) = self.outbox.get(&m.mutation_id) {
                    if serde_json::to_vec(&old.command).ok()
                        != serde_json::to_vec(command).ok()
                    {
                        return Err(StoreError::Conflict);
                    }
                    return self.validate();
                }
                if self.receipts.contains_key(&m.mutation_id) {
                    return Err(StoreError::Conflict);
                }
                let remote =
                    self.remote.as_ref().ok_or(StoreError::EpochUnqualified)?;
                if m.epoch != remote.epoch
                    || (m.kind == HistoryCommandKind::Import
                        && !remote.legacy_import_allowed)
                {
                    return Err(StoreError::EpochUnqualified);
                }
                if matches!(
                    m.kind,
                    HistoryCommandKind::Put | HistoryCommandKind::Import
                ) && (self.clear_barrier.is_some()
                    || m.entry_ids
                        .iter()
                        .any(|id| self.deleted_ids.contains(id)))
                {
                    return Err(StoreError::Conflict);
                }
                if m.kind == HistoryCommandKind::Delete {
                    for id in &m.entry_ids {
                        self.deleted_ids.insert(*id);
                        self.entries.remove(id);
                        self.admissions.remove(id);
                    }
                }
                if m.kind == HistoryCommandKind::Clear {
                    if self.clear_barrier.is_some() {
                        return Err(StoreError::Conflict);
                    }
                    self.clear_barrier = Some(ClearBarrier {
                        mutation_id: m.mutation_id,
                        cutoff: self.sequence,
                        expected_epoch: m.epoch,
                    });
                }
                self.outbox.insert(
                    m.mutation_id,
                    OutboxEntry {
                        command: command.clone(),
                        state: OutboxState::Prepared,
                    },
                );
            }
            Transition::Begin(id) => {
                let entry =
                    self.outbox.get_mut(id).ok_or(StoreError::Invalid)?;
                let m = entry
                    .command
                    .metadata()
                    .map_err(|_| StoreError::Invalid)?;
                if self.remote.as_ref().is_none_or(|r| r.epoch != m.epoch) {
                    return Err(StoreError::EpochUnqualified);
                }
                if matches!(
                    m.kind,
                    HistoryCommandKind::Put | HistoryCommandKind::Import
                ) && (self.clear_barrier.is_some()
                    || m.entry_ids
                        .iter()
                        .any(|id| self.deleted_ids.contains(id)))
                {
                    return Err(StoreError::Conflict);
                }
                entry.state = OutboxState::InFlight;
            }
            Transition::MarkUnresolved(id) => {
                let o = self.outbox.get_mut(id).ok_or(StoreError::Invalid)?;
                if o.state == OutboxState::Prepared {
                    return Err(StoreError::Conflict);
                }
                o.state = OutboxState::Unresolved;
            }
            Transition::Acknowledge {
                mutation_id,
                response,
            } => {
                let o =
                    self.outbox.get(mutation_id).ok_or(StoreError::Invalid)?;
                if o.state == OutboxState::Prepared {
                    return Err(StoreError::Conflict);
                }
                o.command
                    .validate_response(response)
                    .map_err(|_| StoreError::Invalid)?;
                let m =
                    o.command.metadata().map_err(|_| StoreError::Invalid)?;
                // A newer local delete/clear must not be undone by a valid old receipt.
                if let Some(entry) = &response.entry {
                    if !self.deleted_ids.contains(&entry.record.id)
                        && self.clear_barrier.is_none()
                        && self
                            .remote
                            .as_ref()
                            .is_some_and(|r| r.epoch == response.receipt.epoch)
                        && self
                            .entries
                            .get(&entry.record.id)
                            .is_none_or(|old| old.revision < entry.revision)
                    {
                        self.entries.insert(entry.record.id, entry.clone());
                    }
                }
                if m.kind == HistoryCommandKind::Clear {
                    // Even Superseded is attributable history, not permission to
                    // clear projections from a later already-observed epoch.
                    if self
                        .remote
                        .as_ref()
                        .is_none_or(|r| response.receipt.epoch > r.epoch)
                    {
                        self.fence_epoch(response.receipt.epoch)?;
                        self.remote = Some(RemoteObservation {
                            epoch: response.receipt.epoch,
                            revision: self
                                .remote
                                .as_ref()
                                .map_or(response.receipt.revision, |r| {
                                    r.revision.max(response.receipt.revision)
                                }),
                            legacy_import_allowed: false,
                        });
                    }
                    if self
                        .clear_barrier
                        .as_ref()
                        .is_some_and(|c| c.mutation_id == *mutation_id)
                    {
                        let c = self.clear_barrier.take().unwrap();
                        let removed = self
                            .admissions
                            .values()
                            .filter(|a| a.local_sequence <= c.cutoff)
                            .map(|a| a.id)
                            .collect::<Vec<_>>();
                        self.deleted_ids.extend(removed.iter().copied());
                        for id in removed {
                            self.admissions.remove(&id);
                        }
                    }
                }
                self.receipts.insert(*mutation_id, response.receipt.clone());
                self.outbox.remove(mutation_id);
            }
        }
        self.validate()
    }
}
#[cfg(test)]
#[path = "history_sync/tests.rs"]
mod tests;
