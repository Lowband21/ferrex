//! Bounded companion-only durable writer. No UI, HTTP, History or channel IO.
use super::ReceiverIdentity;
use super::observation_order::{
    advances_expected, observed_after, reaches_expected,
};
use ferrex_core::api::types::companion::connected::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
};
use tokio::sync::oneshot;
use uuid::Uuid;
mod queue_boundary;
mod replacement;
mod transfer;
#[cfg(test)]
pub(crate) use queue_boundary::tests::source as historical_boundary_source;
pub use queue_boundary::{
    BoundaryRecord, BoundaryTransition, NormalEofReceipt,
    NormalObservationReceipt,
};
pub use replacement::{
    ReplacementRecord, ReplacementRequest, ReplacementTransition,
};
pub use transfer::{TransferRecord, TransferTransition};
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECORDS: usize = 256;
pub(super) fn context_compatible(
    expected: Option<&PlaybackContext>,
    current: Option<&PlaybackContext>,
) -> bool {
    match (expected, current) {
        (
            Some(PlaybackContext::FiniteChannel {
                mode_revision: a,
                session_revision: b,
                ticket: c,
            }),
            Some(PlaybackContext::FiniteChannel {
                mode_revision: x,
                session_revision: y,
                ticket: z,
            }),
        ) => x >= a && y >= b && c == z,
        (
            Some(PlaybackContext::PersonalChannel {
                mode_revision: a,
                session_revision: b,
                ticket: c,
            }),
            Some(PlaybackContext::PersonalChannel {
                mode_revision: x,
                session_revision: y,
                ticket: z,
            }),
        ) => x >= a && y >= b && c == z,
        _ => expected == current,
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub origin: String,
    pub server_id: Uuid,
    pub account_id: Uuid,
    pub auth_session_id: Uuid,
    pub device_session_id: Uuid,
    /// None is an actual not-yet-enrolled scope, never a fabricated incarnation.
    pub incarnation: Option<Uuid>,
}
impl From<&ReceiverIdentity> for Scope {
    fn from(id: &ReceiverIdentity) -> Self {
        Self {
            origin: id.credentials.origin.clone(),
            server_id: id.server_id,
            account_id: id.credentials.account_id,
            auth_session_id: id.credentials.auth_session_id,
            device_session_id: id.credentials.device_session_id,
            incarnation: Some(id.incarnation),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredRequest<T> {
    pub request: T,
    pub bytes: Vec<u8>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub delivery: CommandDelivery,
    pub authorization: Option<StoredRequest<AuthorizeCommand>>,
    pub permit: Option<ExecutionPermit>,
    pub dispatch_started: bool,
    pub observation: Option<StoredRequest<ObservedCommand>>,
    pub receipt: Option<CommandReceipt>,
    pub unknown: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired_facts: Option<RetiredCommandFacts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement: Option<RetirementRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<StoredRequest<ReportFailure>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_instance_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_facts: Option<ChannelStartReply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<ReplacementRecord>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetirementRecord {
    pub request: StoredRequest<RetireReceiverCommand>,
    pub dispatched: bool,
    pub response: Option<RetiredReceiverFacts>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpochRequest {
    pub expected_control_epoch: i64,
    pub local_sequence: i64,
    pub bytes: Vec<u8>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpochRecord {
    pub request: EpochRequest,
    pub acknowledged: Option<i64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentSeed {
    pub control_epoch: u64,
    pub local_sequence: u64,
    pub snapshot_sequence: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutorRecord {
    pub instance_id: Uuid,
    pub native_owner_id: Uuid,
    pub local_generation: u64,
    pub run_id: Uuid,
    pub client_device_id: Uuid,
    pub dispatch_sequence: u64,
    pub closed_at: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistrationRecord {
    pub request_id: Uuid,
    pub bytes: Vec<u8>,
    pub dispatched: bool,
    pub receipt: Option<ferrex_core::api::types::companion::ReceiverPresence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_effect: Option<RegistrationNoEffect>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegistrationNoEffect {
    Rejected,
    NotDispatched,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReenrollmentCas {
    pub incarnation: Option<Uuid>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReenrollmentOrigin {
    pub original: Scope,
    pub client_device_id: Uuid,
    pub native_owner_id: Option<Uuid>,
    pub local_generation: Option<u64>,
    pub cas: Option<ReenrollmentCas>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeStopRecord {
    pub request: StoredRequest<StoppedReceiverPlayback>,
    pub authority: Option<ReceiverPlaybackAuthority>,
    /// An older local-event request can remain unconfirmed after factual Stop
    /// conclusively retired its authority. Preserve its exact original bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired_epoch: Option<EpochRecord>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_stops: Option<BTreeMap<Uuid, NativeStopRecord>>,
    pub epoch: Option<EpochRecord>,
    pub scope: Scope,
    pub version: u64,
    pub cursor: u64,
    pub records: BTreeMap<Uuid, Record>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundaries: Option<BTreeMap<Uuid, BoundaryRecord>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfers: Option<BTreeMap<Uuid, TransferRecord>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_cursor: Option<u64>,
    /// Omitted in old schema1 bytes, so existing checksums remain unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrollment: Option<EnrollmentSeed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor: Option<ExecutorRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_executors: Option<BTreeMap<Uuid, ExecutorRecord>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration: Option<RegistrationRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_registrations: Option<BTreeMap<Uuid, RegistrationRecord>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reenrollment: Option<ReenrollmentOrigin>,
}
impl Snapshot {
    pub(super) fn confirmed_stop_epoch(&self, after: i64) -> Option<i64> {
        self.native_stops
            .iter()
            .flat_map(|m| m.values())
            .filter_map(|stop| {
                let authority = stop.authority.as_ref()?;
                (Some(authority.incarnation) == self.scope.incarnation
                    && authority.session.is_none()
                    && authority.context.is_none()
                    && authority.control_epoch
                        == stop.request.request.snapshot.fence.control_epoch)
                    .then_some(authority.control_epoch)
                    .and_then(|epoch| i64::try_from(epoch).ok())
                    .filter(|epoch| *epoch > after)
            })
            .max()
    }
    pub(super) fn resolved_control_epoch(&self) -> Option<i64> {
        let after = self
            .epoch
            .as_ref()
            .map_or(-1, |epoch| epoch.request.expected_control_epoch);
        self.epoch
            .as_ref()
            .and_then(|epoch| epoch.acknowledged)
            .into_iter()
            .chain(self.confirmed_stop_epoch(after))
            .max()
    }
    pub fn native_generation_retired(&self, generation: u64) -> bool {
        self.native_stops.iter().flat_map(|m| m.values()).any(|r| {
            r.authority.is_some()
                && r.request.request.expected.local_generation >= generation
                && Some(r.request.request.expected.incarnation)
                    == self.scope.incarnation
        })
    }
    pub fn record_count(&self) -> usize {
        self.records.len()
            + self.boundaries.as_ref().map_or(0, BTreeMap::len)
            + self.transfers.as_ref().map_or(0, BTreeMap::len)
    }
    pub(super) fn original_executor(
        &self,
        record: &Record,
    ) -> Option<&ExecutorRecord> {
        let generation = record.retirement_fence()?.local_generation;
        let instance = if record.replacement_target_known() {
            Some(record.replacement.as_ref()?.target_executor_instance_id)
        } else {
            record.executor_instance_id
        };
        match instance {
            Some(instance) => self
                .executor
                .as_ref()
                .filter(|executor| executor.instance_id == instance)
                .or_else(|| self.closed_executors.as_ref()?.get(&instance))
                .filter(|executor| executor.local_generation == generation),
            // Legacy single-owner metadata is factual only. A live Driver still
            // needs its actual non-restorable native witness for any new effect.
            None => self
                .executor
                .as_ref()
                .filter(|executor| executor.local_generation == generation),
        }
    }
}
#[derive(Debug, Clone)]
pub enum Transition {
    NativeStopPrepared(StoredRequest<StoppedReceiverPlayback>),
    NativeStopped {
        executor: Uuid,
        authority: ReceiverPlaybackAuthority,
    },
    Transfer(TransferTransition),
    Replacement(ReplacementTransition),
    Boundary(BoundaryTransition),
    Failure {
        operation: Uuid,
        request: StoredRequest<ReportFailure>,
    },
    ReenrollmentCas(ReenrollmentCas),
    RegistrationNoEffect {
        request_id: Uuid,
        classification: RegistrationNoEffect,
    },
    RetirementPrepared {
        operation: Uuid,
        request: StoredRequest<RetireReceiverCommand>,
    },
    RetirementDispatched(Uuid),
    ReceiverRetired(RetiredReceiverFacts),
    RegistrationPrepared {
        request_id: Uuid,
        bytes: Vec<u8>,
    },
    RegistrationDispatched(Uuid),
    Registered(ferrex_core::api::types::companion::ReceiverPresence),
    Enrolled(EnrollmentSeed),
    AttachExecutor(ExecutorRecord),
    ReopenCancelledTransfer {
        operation: Uuid,
        previous: Uuid,
        next: ExecutorRecord,
    },
    RotateExecutor {
        previous: Uuid,
        next: ExecutorRecord,
    },
    CloseExecutor {
        instance_id: Uuid,
        dispatch_barrier: u64,
    },
    RetiredFacts(RetiredCommandFacts),
    Received(CommandEventPage),
    EpochPrepared(EpochRequest),
    EpochAcknowledged(i64),
    Authorization {
        operation: Uuid,
        request: StoredRequest<AuthorizeCommand>,
    },
    Permit(ExecutionPermit),
    Dispatch {
        operation: Uuid,
        execution: Uuid,
    },
    Observation {
        operation: Uuid,
        request: StoredRequest<ObservedCommand>,
    },
    Receipt(CommandReceipt),
    ChannelFacts(ChannelStartReply),
    Unknown(Uuid),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalError {
    Unavailable,
    Locked,
    Corrupt,
    ScopeChanged,
    Capacity,
    Busy,
    Revoked,
    Conflict,
    Invalid,
    Uncertain,
}
#[derive(Debug, PartialEq)]
pub struct Durable {
    pub version: u64,
    pub snapshot: Snapshot,
}
#[derive(Debug)]
pub struct PendingWrite(oneshot::Receiver<Result<Durable, JournalError>>);
impl PendingWrite {
    pub async fn finish(self) -> Result<Durable, JournalError> {
        self.0.await.unwrap_or(Err(JournalError::Uncertain))
    }
}
#[derive(Debug)]
pub struct Journal {
    sender: SyncSender<Message>,
    revoked: Arc<AtomicBool>,
}
#[derive(Debug)]
enum Message {
    RetainedScopes(oneshot::Sender<Result<Vec<Scope>, JournalError>>),
    ReenrollmentScope {
        version: u64,
        scope: Scope,
        origin: ReenrollmentOrigin,
        reply: oneshot::Sender<Result<Snapshot, JournalError>>,
    },
    BindReceiver {
        version: u64,
        presence: ferrex_core::api::types::companion::ReceiverPresence,
        reply: oneshot::Sender<Result<Snapshot, JournalError>>,
    },
    Write {
        version: u64,
        transition: Transition,
        reply: oneshot::Sender<Result<Durable, JournalError>>,
    },
    Close(oneshot::Sender<()>),
}
impl Journal {
    /// All lock/filesystem work happens on this dedicated bounded worker.
    pub async fn open(
        root: PathBuf,
        scope: Scope,
    ) -> Result<(Self, Snapshot), JournalError> {
        let (sender, receiver) = mpsc::sync_channel(16);
        let (ready, opened) = oneshot::channel();
        let revoked = Arc::new(AtomicBool::new(false));
        thread::Builder::new()
            .name("companion-journal".into())
            .spawn(move || {
                let mut store = match Store::open(&root, scope) {
                    Ok(store) => store,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                if ready.send(Ok(store.snapshot.clone())).is_err() {
                    return;
                }
                let mut close = None;
                while let Ok(message) = receiver.recv() {
                    match message {
                        Message::RetainedScopes(reply) => {
                            let result = store.retained_scopes();
                            let _ = reply.send(result);
                        }
                        Message::Write {
                            version,
                            transition,
                            reply,
                        } => {
                            let result = store.write(version, transition);
                            let uncertain =
                                result == Err(JournalError::Uncertain);
                            let _ = reply.send(result);
                            if uncertain {
                                break;
                            }
                        }
                        Message::Close(reply) => {
                            close = Some(reply);
                            break;
                        }
                        Message::ReenrollmentScope {
                            version,
                            scope,
                            origin,
                            reply,
                        } => {
                            let result = store
                                .reenrollment_scope(version, scope, origin);
                            let uncertain =
                                result == Err(JournalError::Uncertain);
                            let _ = reply.send(result);
                            if uncertain {
                                break;
                            }
                        }
                        Message::BindReceiver {
                            version,
                            presence,
                            reply,
                        } => {
                            let result = store.bind_receiver(version, presence);
                            let uncertain =
                                result == Err(JournalError::Uncertain);
                            let _ = reply.send(result);
                            if uncertain {
                                break;
                            }
                        }
                    }
                }
                drop(store);
                if let Some(reply) = close {
                    let _ = reply.send(());
                }
            })
            .map_err(|_| JournalError::Unavailable)?;
        let snapshot =
            opened.await.map_err(|_| JournalError::Unavailable)??;
        Ok((Self { sender, revoked }, snapshot))
    }
    /// Read validated retained scopes on the existing journal owner. No history
    /// or writer ownership changes while binding legacy process provenance.
    pub(super) async fn retained_scopes(
        &self,
    ) -> Result<Vec<Scope>, JournalError> {
        if self.revoked.load(Ordering::SeqCst) {
            return Err(JournalError::Revoked);
        }
        let (reply, done) = oneshot::channel();
        self.sender
            .try_send(Message::RetainedScopes(reply))
            .map_err(|_| JournalError::Busy)?;
        done.await.map_err(|_| JournalError::Unavailable)?
    }
    pub fn submit(
        &self,
        version: u64,
        transition: Transition,
    ) -> Result<PendingWrite, JournalError> {
        if self.revoked.load(Ordering::SeqCst) {
            return Err(JournalError::Revoked);
        }
        let (reply, done) = oneshot::channel();
        self.sender
            .try_send(Message::Write {
                version,
                transition,
                reply,
            })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => JournalError::Busy,
                mpsc::TrySendError::Disconnected(_) => {
                    JournalError::Unavailable
                }
            })?;
        Ok(PendingWrite(done))
    }
    pub fn revoke(&self) {
        self.revoked.store(true, Ordering::SeqCst);
    }
    pub(super) async fn bind_receiver(
        &self,
        version: u64,
        presence: ferrex_core::api::types::companion::ReceiverPresence,
    ) -> Result<Snapshot, JournalError> {
        if self.revoked.load(Ordering::SeqCst) {
            return Err(JournalError::Revoked);
        }
        let (reply, done) = oneshot::channel();
        self.sender
            .try_send(Message::BindReceiver {
                version,
                presence,
                reply,
            })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => JournalError::Busy,
                mpsc::TrySendError::Disconnected(_) => {
                    JournalError::Unavailable
                }
            })?;
        done.await.map_err(|_| JournalError::Uncertain)?
    }
    pub(super) async fn reenrollment_scope(
        &self,
        version: u64,
        scope: Scope,
        origin: ReenrollmentOrigin,
    ) -> Result<Snapshot, JournalError> {
        if self.revoked.load(Ordering::SeqCst) {
            return Err(JournalError::Revoked);
        }
        let (reply, done) = oneshot::channel();
        self.sender
            .try_send(Message::ReenrollmentScope {
                version,
                scope,
                origin,
                reply,
            })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => JournalError::Busy,
                mpsc::TrySendError::Disconnected(_) => {
                    JournalError::Unavailable
                }
            })?;
        done.await.map_err(|_| JournalError::Uncertain)?
    }
    pub async fn close(self) -> Result<(), JournalError> {
        let (reply, done) = oneshot::channel();
        self.sender
            .try_send(Message::Close(reply))
            .map_err(|_| JournalError::Busy)?;
        done.await.map_err(|_| JournalError::Unavailable)
    }
}
#[derive(Serialize, Deserialize)]
struct Envelope {
    schema: u16,
    checksum: String,
    payload: Snapshot,
}
struct Store {
    _lock: File,
    path: PathBuf,
    snapshot: Snapshot,
    root: PathBuf,
    index: Vec<String>,
}
impl Store {
    fn retained_scopes(&self) -> Result<Vec<Scope>, JournalError> {
        let mut scopes = Vec::new();
        for key in &self.index {
            match indexed_snapshot(&self.root, key) {
                Ok(snapshot) => scopes.push(snapshot.scope),
                Err(error)
                    if self.path == self.root.join(key).join("state.json") =>
                {
                    return Err(error);
                }
                Err(error) => {
                    // Historical corruption cannot classify an enrollment, but
                    // cannot block unrelated current enrollment either. Preserve
                    // its bytes and leave associated process provenance unscoped.
                    log::warn!(
                        "Retained receiver enrollment remains unscoped: {error:?}"
                    );
                }
            }
        }
        Ok(scopes)
    }
    fn open(root: &Path, scope: Scope) -> Result<Self, JournalError> {
        fs::create_dir_all(root).map_err(|_| JournalError::Unavailable)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("writer.lock"))
            .map_err(|_| JournalError::Unavailable)?;
        lock.try_lock().map_err(|_| JournalError::Locked)?;
        let key = hex(&Sha256::digest(
            serde_json::to_vec(&scope).map_err(|_| JournalError::Invalid)?,
        ));
        let index_path = root.join("index.json");
        let mut index: Vec<String> = if index_path.exists() {
            read_scope_index(&index_path).map_err(|error| {
                if error.kind() == io::ErrorKind::InvalidData {
                    JournalError::Corrupt
                } else {
                    JournalError::Unavailable
                }
            })?
        } else {
            if fs::read_dir(root)
                .map_err(|_| JournalError::Unavailable)?
                .any(|entry| {
                    entry.map_or(true, |entry| {
                        entry.file_name() != "writer.lock"
                    })
                })
            {
                return Err(JournalError::Corrupt);
            }
            Vec::new()
        };
        let indexed: HashSet<_> = index.iter().map(String::as_str).collect();
        for entry in
            fs::read_dir(root).map_err(|_| JournalError::Unavailable)?
        {
            let entry = entry.map_err(|_| JournalError::Unavailable)?;
            let name = entry.file_name();
            if name != "writer.lock"
                && name != "index.json"
                && !name.to_str().is_some_and(|key| indexed.contains(key))
            {
                return Err(JournalError::Corrupt);
            }
        }
        let directory = root.join(&key);
        let path = directory.join("state.json");
        let snapshot = if index.contains(&key) {
            if !fs::symlink_metadata(&directory)
                .map_err(|_| JournalError::Corrupt)?
                .file_type()
                .is_dir()
            {
                return Err(JournalError::Corrupt);
            }
            let envelope: Envelope =
                serde_json::from_slice(&bounded_read(&path, MAX_BYTES)?)
                    .map_err(|_| JournalError::Corrupt)?;
            if envelope.schema != 1
                || envelope.checksum != checksum(&envelope.payload)?
                || envelope.payload.record_count() > MAX_RECORDS
            {
                return Err(JournalError::Corrupt);
            }
            if envelope.payload.scope != scope {
                return Err(JournalError::ScopeChanged);
            }
            envelope.payload
        } else {
            if directory.exists() {
                return Err(JournalError::Corrupt);
            }
            fs::create_dir(&directory)
                .map_err(|_| JournalError::Unavailable)?;
            let snapshot = Snapshot {
                native_stops: None,
                epoch: None,
                scope,
                version: 0,
                cursor: 0,
                records: BTreeMap::new(),
                boundaries: None,
                transfers: None,
                transfer_cursor: None,
                enrollment: None,
                executor: None,
                closed_executors: None,
                registration: None,
                closed_registrations: None,
                reenrollment: None,
            };
            write_snapshot(&path, &snapshot)?;
            index.push(key);
            write_scope_index(&index_path, &index)?;
            snapshot
        };
        // A partial replace is never promoted, cleaned into empty truth or replayed.
        if fs::read_dir(&directory)
            .map_err(|_| JournalError::Unavailable)?
            .any(|entry| {
                entry.map_or(true, |entry| entry.file_name() != "state.json")
            })
        {
            return Err(JournalError::Corrupt);
        }
        Ok(Self {
            _lock: lock,
            path,
            snapshot,
            root: root.to_path_buf(),
            index,
        })
    }
    fn write(
        &mut self,
        version: u64,
        transition: Transition,
    ) -> Result<Durable, JournalError> {
        if version != self.snapshot.version {
            return Err(JournalError::Conflict);
        }
        if matches!(&transition, Transition::RegistrationPrepared { .. })
            && self.snapshot.reenrollment.is_none()
        {
            for key in &self.index {
                let old = indexed_snapshot(&self.root, key)?;
                if old.scope.origin == self.snapshot.scope.origin
                    && old.scope.server_id == self.snapshot.scope.server_id
                    && old.scope.account_id == self.snapshot.scope.account_id
                    && old.scope.device_session_id
                        == self.snapshot.scope.device_session_id
                    && old
                        .records
                        .values()
                        .any(|record| record.dispatch_started)
                    && old
                        .executor
                        .as_ref()
                        .is_none_or(|executor| executor.closed_at.is_none())
                {
                    return Err(JournalError::Conflict);
                }
            }
        }
        let mut next = self.snapshot.clone();
        apply(&mut next, transition)?;
        next.version = version.checked_add(1).ok_or(JournalError::Capacity)?;
        write_snapshot(&self.path, &next)?;
        self.snapshot = next;
        Ok(Durable {
            version: self.snapshot.version,
            snapshot: self.snapshot.clone(),
        })
    }
    fn bind_receiver(
        &mut self,
        version: u64,
        presence: ferrex_core::api::types::companion::ReceiverPresence,
    ) -> Result<Snapshot, JournalError> {
        use ferrex_core::api::types::companion::{
            PresenceState, ReceiverPlatform,
        };
        if self.snapshot.version != version
            || self.snapshot.scope.incarnation.is_some()
            || !self.snapshot.records.is_empty()
            || self.snapshot.executor.is_some()
            || presence.incarnation.is_nil()
            || presence.client_device_id.is_nil()
            || presence.device_session_id
                != self.snapshot.scope.device_session_id
            || presence.platform != ReceiverPlatform::Iced
            || presence.state != PresenceState::Fresh
            || self
                .snapshot
                .registration
                .as_ref()
                .is_some_and(|registration| {
                    registration.no_effect.is_none()
                        && registration.receipt.as_ref().is_none_or(|receipt| {
                            receipt.incarnation != presence.incarnation
                                || receipt.client_device_id
                                    != presence.client_device_id
                        })
                })
        {
            return Err(JournalError::Conflict);
        }
        let mut scope = self.snapshot.scope.clone();
        scope.incarnation = Some(presence.incarnation);
        let key = hex(&Sha256::digest(
            serde_json::to_vec(&scope).map_err(|_| JournalError::Invalid)?,
        ));
        let path = self.root.join(&key).join("state.json");
        let snapshot = if self.index.contains(&key) {
            let snapshot = indexed_snapshot(&self.root, &key)?;
            if snapshot.scope != scope
                || (self.snapshot.reenrollment.is_some()
                    && snapshot.reenrollment != self.snapshot.reenrollment)
            {
                return Err(JournalError::ScopeChanged);
            }
            snapshot
        } else {
            let directory = self.root.join(&key);
            if directory.exists() {
                return Err(JournalError::Corrupt);
            }
            fs::create_dir(&directory)
                .map_err(|_| JournalError::Unavailable)?;
            let snapshot = Snapshot {
                native_stops: None,
                scope,
                version: 0,
                cursor: 0,
                records: BTreeMap::new(),
                boundaries: None,
                transfers: None,
                transfer_cursor: None,
                epoch: None,
                enrollment: None,
                executor: None,
                closed_executors: None,
                registration: self.snapshot.registration.clone(),
                closed_registrations: self
                    .snapshot
                    .closed_registrations
                    .clone(),
                reenrollment: self.snapshot.reenrollment.clone(),
            };
            write_snapshot(&path, &snapshot)?;
            let mut index = self.index.clone();
            index.push(key);
            write_scope_index(&self.root.join("index.json"), &index)?;
            self.index = index;
            snapshot
        };
        self.path = path;
        self.snapshot = snapshot.clone();
        Ok(snapshot)
    }
    fn reenrollment_scope(
        &mut self,
        version: u64,
        scope: Scope,
        mut origin: ReenrollmentOrigin,
    ) -> Result<Snapshot, JournalError> {
        if version != self.snapshot.version
            || scope == origin.original
            || origin.original.incarnation.is_none()
            || origin.client_device_id.is_nil()
            || scope.origin != origin.original.origin
            || scope.server_id != origin.original.server_id
            || scope.account_id != origin.original.account_id
            || scope.device_session_id != origin.original.device_session_id
            || (scope.incarnation.is_none()
                && scope.auth_session_id == origin.original.auth_session_id)
            || !matches!(
                (origin.native_owner_id, origin.local_generation),
                (None, None) | (Some(_), Some(1..))
            )
            || (self.snapshot.scope != origin.original
                && self
                    .snapshot
                    .reenrollment
                    .as_ref()
                    .is_none_or(|known| known.original != origin.original))
        {
            return Err(JournalError::ScopeChanged);
        }
        let original_key = hex(&Sha256::digest(
            serde_json::to_vec(&origin.original)
                .map_err(|_| JournalError::Invalid)?,
        ));
        let original = indexed_snapshot(&self.root, &original_key)?;
        if original.scope != origin.original {
            return Err(JournalError::ScopeChanged);
        }
        if let Some(executor) = original.executor.as_ref() {
            if executor.closed_at != Some(executor.dispatch_sequence)
                || original.closed_executors.as_ref().is_some_and(|closed| {
                    closed.values().any(|executor| {
                        executor.closed_at != Some(executor.dispatch_sequence)
                    })
                })
                || Some(executor.native_owner_id) != origin.native_owner_id
                || Some(executor.local_generation) != origin.local_generation
                || executor.client_device_id != origin.client_device_id
                || original.records.values().any(|record| {
                    record.dispatch_started
                        && record.dispatch_sequence.is_none()
                })
            {
                return Err(JournalError::Conflict);
            }
        } else if original.records.values().any(|record| {
            record.authorization.is_some() || record.dispatch_started
        }) {
            return Err(JournalError::Conflict);
        }
        origin.cas = None;
        let key = hex(&Sha256::digest(
            serde_json::to_vec(&scope).map_err(|_| JournalError::Invalid)?,
        ));
        let path = self.root.join(&key).join("state.json");
        let snapshot = if self.index.contains(&key) {
            let known = indexed_snapshot(&self.root, &key)?;
            let mut source =
                known.reenrollment.clone().ok_or(JournalError::Conflict)?;
            source.cas = None;
            if known.scope != scope || source != origin {
                return Err(JournalError::ScopeChanged);
            }
            known
        } else {
            let directory = self.root.join(&key);
            if directory.exists() {
                return Err(JournalError::Corrupt);
            }
            fs::create_dir(&directory)
                .map_err(|_| JournalError::Unavailable)?;
            let snapshot = Snapshot {
                native_stops: None,
                scope,
                version: 0,
                cursor: 0,
                records: BTreeMap::new(),
                boundaries: None,
                transfers: None,
                transfer_cursor: None,
                epoch: None,
                enrollment: None,
                executor: None,
                closed_executors: None,
                registration: None,
                closed_registrations: None,
                reenrollment: Some(origin),
            };
            write_snapshot(&path, &snapshot)?;
            let mut index = self.index.clone();
            index.push(key);
            write_scope_index(&self.root.join("index.json"), &index)?;
            self.index = index;
            snapshot
        };
        self.path = path;
        self.snapshot = snapshot.clone();
        Ok(snapshot)
    }
}
fn indexed_snapshot(root: &Path, key: &str) -> Result<Snapshot, JournalError> {
    let directory = root.join(key);
    if !fs::symlink_metadata(&directory)
        .map_err(|_| JournalError::Corrupt)?
        .file_type()
        .is_dir()
        || fs::read_dir(&directory)
            .map_err(|_| JournalError::Unavailable)?
            .any(|entry| {
                entry.map_or(true, |entry| entry.file_name() != "state.json")
            })
    {
        return Err(JournalError::Corrupt);
    }
    let envelope: Envelope = serde_json::from_slice(&bounded_read(
        &directory.join("state.json"),
        MAX_BYTES,
    )?)
    .map_err(|_| JournalError::Corrupt)?;
    if envelope.schema != 1
        || envelope.checksum != checksum(&envelope.payload)?
        || envelope.payload.record_count() > MAX_RECORDS
        || hex(&Sha256::digest(
            serde_json::to_vec(&envelope.payload.scope)
                .map_err(|_| JournalError::Invalid)?,
        )) != key
    {
        return Err(JournalError::Corrupt);
    }
    Ok(envelope.payload)
}
fn apply(
    snapshot: &mut Snapshot,
    transition: Transition,
) -> Result<(), JournalError> {
    match transition {
        Transition::NativeStopPrepared(request) => {
            validate_bytes(&request)?;
            let r = &request.request;
            let proof = &r.closed_executor;
            let executor = snapshot
                .executor
                .as_ref()
                .filter(|e| e.instance_id == proof.executor_instance_id)
                .or_else(|| {
                    snapshot
                        .closed_executors
                        .as_ref()?
                        .get(&proof.executor_instance_id)
                })
                .ok_or(JournalError::Conflict)?;
            if Some(r.expected.incarnation) != snapshot.scope.incarnation
                || executor.local_generation != r.expected.local_generation
                || executor.closed_at != Some(proof.dispatch_barrier)
                || executor.dispatch_sequence != proof.drained_through
                || proof.dispatch_barrier != proof.drained_through
                || r.snapshot.fence.local_generation
                    <= r.expected.local_generation
                || r.snapshot.fence.control_epoch
                    != r.expected
                        .control_epoch
                        .checked_add(1)
                        .ok_or(JournalError::Capacity)?
                || r.snapshot.state != RuntimeState::Idle
                || r.snapshot.context.is_some()
            {
                return Err(JournalError::Conflict);
            }
            let stops = snapshot.native_stops.get_or_insert_with(BTreeMap::new);
            if let Some(old) = stops.get(&proof.executor_instance_id) {
                if old.request != request {
                    return Err(JournalError::Conflict);
                }
            } else {
                stops.insert(
                    proof.executor_instance_id,
                    NativeStopRecord {
                        request,
                        authority: None,
                        retired_epoch: None,
                    },
                );
            }
        }
        Transition::NativeStopped {
            executor,
            authority,
        } => {
            let record = snapshot
                .native_stops
                .as_mut()
                .and_then(|m| m.get_mut(&executor))
                .ok_or(JournalError::Conflict)?;
            if authority.incarnation
                != record.request.request.expected.incarnation
                || authority.session.is_some()
                || authority.context.is_some()
                || authority.control_epoch
                    != record.request.request.snapshot.fence.control_epoch
            {
                return Err(JournalError::Conflict);
            }
            if let Some(epoch) = snapshot.epoch.as_ref().filter(|epoch| {
                epoch.acknowledged.is_none()
                    && i64::try_from(authority.control_epoch).is_ok_and(
                        |control| {
                            control > epoch.request.expected_control_epoch
                        },
                    )
            }) {
                if record
                    .retired_epoch
                    .as_ref()
                    .is_some_and(|saved| saved != epoch)
                {
                    return Err(JournalError::Conflict);
                }
                record.retired_epoch = Some(epoch.clone());
            }
            record.authority = Some(authority);
        }
        Transition::Transfer(t) => transfer::apply_transfer(snapshot, t)?,
        Transition::Replacement(t) => {
            replacement::apply_replacement(snapshot, t)?
        }
        Transition::Boundary(t) => queue_boundary::apply_boundary(snapshot, t)?,
        Transition::Failure { operation, request } => {
            validate_bytes(&request)?;
            let record = snapshot
                .records
                .get_mut(&operation)
                .ok_or(JournalError::Invalid)?;
            if record.failure.is_some()
                || record.effect_permit().is_none_or(|permit| {
                    permit.execution_id != request.request.execution_id
                })
            {
                return Err(JournalError::Conflict);
            }
            record.failure = Some(request);
        }
        Transition::ReenrollmentCas(cas) => {
            let origin = snapshot
                .reenrollment
                .as_mut()
                .ok_or(JournalError::Invalid)?;
            if snapshot.scope.incarnation.is_some()
                || cas.incarnation.is_some_and(|id| id.is_nil())
                || snapshot.registration.as_ref().is_some_and(|registration| {
                    registration.no_effect.is_none()
                })
            {
                return Err(JournalError::Conflict);
            }
            origin.cas = Some(cas);
        }
        Transition::RegistrationNoEffect {
            request_id,
            classification,
        } => {
            let registration = snapshot
                .registration
                .as_mut()
                .ok_or(JournalError::Invalid)?;
            if snapshot.scope.incarnation.is_some()
                || registration.request_id != request_id
                || !registration.dispatched
                || registration.receipt.is_some()
                || registration.no_effect.is_some()
            {
                return Err(JournalError::Conflict);
            }
            registration.no_effect = Some(classification);
        }
        Transition::RetirementPrepared { operation, request } => {
            validate_bytes(&request)?;
            let executor = snapshot
                .original_executor(
                    snapshot
                        .records
                        .get(&operation)
                        .ok_or(JournalError::Invalid)?,
                )
                .cloned()
                .ok_or(JournalError::Conflict)?;
            let record = snapshot
                .records
                .get_mut(&operation)
                .ok_or(JournalError::Invalid)?;
            let wire = &request.request;
            let expected =
                record.retirement_fence().ok_or(JournalError::Conflict)?;
            let execution = record.retirement_execution();
            if record.retirement.is_some()
                || wire.version != 1
                || wire.request_id.get_version_num() != 7
                || wire.quiescence.witness_id.get_version_num() != 7
                || wire.original_auth_session_id
                    != snapshot.scope.auth_session_id
                || Some(wire.expected.incarnation) != snapshot.scope.incarnation
                || wire.expected != expected
                || execution != Some(wire.execution_id)
                || wire.execution_id.is_nil()
                || wire.quiescence.executor_instance_id != executor.instance_id
                || executor.closed_at != Some(wire.quiescence.dispatch_barrier)
                || executor.dispatch_sequence
                    != wire.quiescence.dispatch_barrier
                || wire.quiescence.drained_through
                    != wire.quiescence.dispatch_barrier
                || wire.quiescence.dispatch_barrier > i64::MAX as u64
                || executor.local_generation != wire.expected.local_generation
            {
                return Err(JournalError::Conflict);
            }
            record.retirement = Some(RetirementRecord {
                request,
                dispatched: false,
                response: None,
            });
        }
        Transition::RetirementDispatched(operation) => {
            let retirement = snapshot
                .records
                .get_mut(&operation)
                .and_then(|record| record.retirement.as_mut())
                .ok_or(JournalError::Invalid)?;
            if retirement.dispatched || retirement.response.is_some() {
                return Err(JournalError::Conflict);
            }
            retirement.dispatched = true;
        }
        Transition::ReceiverRetired(facts) => {
            let record = snapshot
                .records
                .get_mut(&facts.operation_id)
                .ok_or(JournalError::Invalid)?;
            if !admits_target_fact(
                record,
                facts.target_failed_before_effect.as_ref(),
            ) {
                return Err(JournalError::Conflict);
            }
            let retirement =
                record.retirement.as_mut().ok_or(JournalError::Invalid)?;
            if !retirement.dispatched
                || facts.version != 1
                || facts.request_id != retirement.request.request.request_id
                || facts.witness_id
                    != retirement.request.request.quiescence.witness_id
                || !facts.authority_retired
                || !facts.requires_fresh_selection
                || facts.receipt.operation_id != facts.operation_id
                || facts.receipt.version != 1
                || facts.receipt.sequence == 0
                || facts.receipt.sequence > i64::MAX as u64
                || facts.receipt.expected != record.delivery.receipt.expected
                || facts.receipt.action != record.delivery.receipt.action
                || facts.receipt.execution_id
                    != Some(retirement.request.request.execution_id)
                || facts.effect_unknown
                    == matches!(
                        facts.receipt.execution,
                        Execution::Observed | Execution::FailedBeforeEffect
                    )
                || (facts.effect_unknown
                    && facts.receipt.execution != Execution::Superseded)
                || retirement
                    .response
                    .as_ref()
                    .is_some_and(|old| old != &facts)
            {
                return Err(JournalError::Conflict);
            }
            retirement.response = Some(facts);
        }
        Transition::RegistrationPrepared { request_id, bytes } => {
            use ferrex_core::api::types::companion::{
                ReceiverPlatform, RegisterReceiver,
            };
            let wire: RegisterReceiver = serde_json::from_slice(&bytes)
                .map_err(|_| JournalError::Invalid)?;
            if snapshot.scope.incarnation.is_some()
                || snapshot
                    .registration
                    .as_ref()
                    .is_some_and(|old| old.no_effect.is_none())
                || request_id.is_nil()
                || wire.request_id != request_id
                || bytes.len() > 16 * 1024
                || wire.platform != ReceiverPlatform::Iced
                || wire.protocol_version != 1
                || !wire.supported_actions.is_empty()
                || match snapshot.reenrollment.as_ref() {
                    None => wire.expected_incarnation.is_some(),
                    Some(origin) => origin.cas.as_ref().is_none_or(|cas| {
                        cas.incarnation != wire.expected_incarnation
                    }),
                }
            {
                return Err(JournalError::Conflict);
            }
            if let Some(old) = snapshot.registration.take() {
                let closed = snapshot
                    .closed_registrations
                    .get_or_insert_with(BTreeMap::new);
                if closed.len() >= 16
                    || old.request_id == request_id
                    || closed.contains_key(&request_id)
                {
                    return Err(JournalError::Capacity);
                }
                closed.insert(old.request_id, old);
            }
            snapshot.registration = Some(RegistrationRecord {
                request_id,
                bytes,
                dispatched: false,
                receipt: None,
                no_effect: None,
            });
        }
        Transition::RegistrationDispatched(request_id) => {
            let registration = snapshot
                .registration
                .as_mut()
                .ok_or(JournalError::Invalid)?;
            if registration.request_id != request_id
                || registration.dispatched
                || registration.receipt.is_some()
                || registration.no_effect.is_some()
                || snapshot.scope.incarnation.is_some()
            {
                return Err(JournalError::Conflict);
            }
            registration.dispatched = true;
        }
        Transition::Registered(presence) => {
            let registration = snapshot
                .registration
                .as_mut()
                .ok_or(JournalError::Invalid)?;
            if !registration.dispatched || registration.no_effect.is_some() || snapshot.scope.incarnation.is_some() || presence.incarnation.is_nil()
                || snapshot.reenrollment.as_ref().is_some_and(|origin| presence.client_device_id != origin.client_device_id
                    || origin.cas.as_ref().is_some_and(|cas| cas.incarnation == Some(presence.incarnation)))
                || presence.device_session_id != snapshot.scope.device_session_id || presence.client_device_id.is_nil()
                || presence.platform != ferrex_core::api::types::companion::ReceiverPlatform::Iced
                || registration.receipt.as_ref().is_some_and(|old| old.incarnation != presence.incarnation || old.client_device_id != presence.client_device_id)
            { return Err(JournalError::Conflict); }
            registration.receipt = Some(presence);
        }
        Transition::RetiredFacts(facts) => {
            let record = snapshot
                .records
                .get_mut(&facts.last_receipt.operation_id)
                .ok_or(JournalError::Invalid)?;
            if !admits_target_fact(
                record,
                facts.target_failed_before_effect.as_ref(),
            ) {
                return Err(JournalError::Conflict);
            }
            if facts.version != 1
                || !facts.authority_retired
                || !facts.requires_fresh_selection
                || facts.endpoint != RecoveredEndpoint::Receiver
                || facts.original_auth_session_id
                    != snapshot.scope.auth_session_id
                || facts.last_receipt.action != record.delivery.receipt.action
                || facts.last_receipt.expected
                    != record.delivery.receipt.expected
                || facts.last_receipt.version != 1
                || facts.last_receipt.sequence == 0
                || facts.last_receipt.sequence > i64::MAX as u64
                || facts.channel_start_outcome.is_some_and(|outcome| {
                    !matches!(
                        outcome,
                        ChannelStartOutcome::Waiting
                            | ChannelStartOutcome::Exhausted
                            | ChannelStartOutcome::NeedsAttention
                    ) || !record.admits_channel_no_load(&facts.last_receipt)
                        || facts.target_failed_before_effect.is_some()
                        || !matches!(
                            record.delivery.receipt.action,
                            Action::PlaySelected {
                                target: StartTarget::FiniteChannel { .. }
                                    | StartTarget::PersonalChannel { .. },
                                placement: Placement::Now
                            } | Action::NextItem
                                | Action::NextTurn
                        )
                })
                || facts.effect_unknown
                    == matches!(
                        facts.last_receipt.execution,
                        Execution::Observed | Execution::FailedBeforeEffect
                    )
                || record.effect_permit().is_some_and(|permit| {
                    facts.last_receipt.execution_id != Some(permit.execution_id)
                        && !(record
                            .replacement
                            .as_ref()
                            .is_some_and(|r| r.permit.is_none())
                            && (facts.last_receipt.execution_id.is_some()
                                || facts.channel_start_outcome.is_some()))
                })
                || record.retired_facts.as_ref().is_some_and(|old| {
                    facts.last_receipt.sequence < old.last_receipt.sequence
                        || old.channel_start_outcome.is_some()
                            && old.channel_start_outcome
                                != facts.channel_start_outcome
                })
            {
                return Err(JournalError::Conflict);
            }
            record.retired_facts = Some(facts);
        }
        Transition::AttachExecutor(executor) => {
            if snapshot.executor.is_some()
                || snapshot
                    .closed_executors
                    .as_ref()
                    .is_some_and(|closed| !closed.is_empty())
                || snapshot
                    .records
                    .values()
                    .any(|record| record.dispatch_started)
                || executor.instance_id.is_nil()
                || executor.native_owner_id.is_nil()
                || executor.run_id.is_nil()
                || executor.client_device_id.is_nil()
                || executor.local_generation == 0
                || executor.dispatch_sequence != 0
                || executor.closed_at.is_some()
            {
                return Err(JournalError::Conflict);
            }
            snapshot.executor = Some(executor);
        }
        Transition::ReopenCancelledTransfer {
            operation,
            previous,
            next,
        } => {
            let transfer = snapshot
                .transfers
                .as_ref()
                .and_then(|records| records.get(&operation))
                .ok_or(JournalError::Conflict)?;
            let old =
                snapshot.executor.as_ref().ok_or(JournalError::Conflict)?;
            if transfer.role != TransferEndpointRole::Source
                || transfer.receipt.state != TransferState::Cancelled
                || transfer.receipt.ownership_committed
                || !transfer.receipt.source_ownership_verified_at_close
                || transfer.source_quiesced.is_none()
                || transfer.normal_receipt.is_none()
                || transfer.endpoint_executor_instance_id != Some(previous)
                || old.instance_id != previous
                || old.closed_at != Some(old.dispatch_sequence)
                || next.instance_id.is_nil()
                || next.instance_id == previous
                || next.native_owner_id != old.native_owner_id
                || next.local_generation != old.local_generation
                || next.run_id != old.run_id
                || next.client_device_id != old.client_device_id
                || next.dispatch_sequence != 0
                || next.closed_at.is_some()
            {
                return Err(JournalError::Conflict);
            }
            let old = old.clone();
            let closed =
                snapshot.closed_executors.get_or_insert_with(BTreeMap::new);
            if closed.len() >= MAX_RECORDS
                || closed.contains_key(&old.instance_id)
                || closed.contains_key(&next.instance_id)
            {
                return Err(JournalError::Conflict);
            }
            closed.insert(old.instance_id, old);
            snapshot.executor = Some(next);
        }
        Transition::RotateExecutor { previous, next } => {
            let old =
                snapshot.executor.as_ref().ok_or(JournalError::Conflict)?;
            if old.instance_id != previous
                || old.closed_at != Some(old.dispatch_sequence)
                || next.instance_id.is_nil()
                || next.native_owner_id.is_nil()
                || next.instance_id == old.instance_id
                || next.native_owner_id == old.native_owner_id
                || next.run_id != old.run_id
                || next.client_device_id != old.client_device_id
                || next.local_generation <= old.local_generation
                || next.local_generation > i64::MAX as u64
                || next.dispatch_sequence != 0
                || next.closed_at.is_some()
                || snapshot.closed_executors.as_ref().is_some_and(|closed| {
                    closed.contains_key(&next.instance_id)
                        || closed.contains_key(&old.instance_id)
                        || closed.values().any(|executor| {
                            executor.native_owner_id == next.native_owner_id
                                || executor.local_generation
                                    >= next.local_generation
                        })
                })
                || snapshot.records.values().any(|record| {
                    record.authorization.as_ref().is_some_and(|authorization| {
                        authorization.request.snapshot.fence.local_generation
                            == old.local_generation
                            && record.executor_instance_id
                                != Some(old.instance_id)
                    })
                })
            {
                return Err(JournalError::Conflict);
            }
            let old = old.clone();
            let closed =
                snapshot.closed_executors.get_or_insert_with(BTreeMap::new);
            if closed.len() >= MAX_RECORDS {
                return Err(JournalError::Capacity);
            }
            closed.insert(old.instance_id, old);
            snapshot.executor = Some(next);
        }
        Transition::CloseExecutor {
            instance_id,
            dispatch_barrier,
        } => {
            let executor =
                snapshot.executor.as_mut().ok_or(JournalError::Conflict)?;
            if executor.instance_id != instance_id
                || executor.dispatch_sequence != dispatch_barrier
                || executor
                    .closed_at
                    .is_some_and(|barrier| barrier != dispatch_barrier)
            {
                return Err(JournalError::Conflict);
            }
            executor.closed_at = Some(dispatch_barrier);
        }
        Transition::Enrolled(seed) => {
            if seed.control_epoch > i64::MAX as u64
                || seed.local_sequence > i64::MAX as u64
                || seed.snapshot_sequence.is_some_and(|sequence| sequence == 0 || sequence >= i64::MAX as u64)
                || snapshot.enrollment.as_ref().is_some_and(|old| {
                    seed.control_epoch < old.control_epoch || seed.local_sequence < old.local_sequence
                        || matches!((old.snapshot_sequence, seed.snapshot_sequence), (Some(old), Some(new)) if new < old)
                        || (old.snapshot_sequence.is_some() && seed.snapshot_sequence.is_none())
                })
            {
                return Err(JournalError::Conflict);
            }
            if let Some(epoch) = snapshot.epoch.as_mut() {
                if seed.control_epoch
                    < u64::try_from(
                        epoch
                            .acknowledged
                            .unwrap_or(epoch.request.expected_control_epoch),
                    )
                    .map_err(|_| JournalError::Invalid)?
                {
                    return Err(JournalError::Conflict);
                }
                if epoch.acknowledged.is_none()
                    && epoch.request.expected_control_epoch.checked_add(1)
                        == i64::try_from(seed.control_epoch).ok()
                    && u64::try_from(epoch.request.local_sequence).ok()
                        == Some(seed.local_sequence)
                {
                    epoch.acknowledged = i64::try_from(seed.control_epoch).ok();
                }
            }
            snapshot.enrollment = Some(seed);
        }
        Transition::EpochPrepared(request) => {
            let wire:ferrex_core::api::types::companion::operations::LocalSupersession=serde_json::from_slice(&request.bytes).map_err(|_|JournalError::Invalid)?;
            if request.bytes.len() > 64 * 1024
                || wire.expected_control_epoch != request.expected_control_epoch
                || wire.local_sequence != request.local_sequence
                || wire.expected_control_epoch < 0
                || wire.local_sequence <= 0
                || snapshot.epoch.as_ref().is_some_and(|old| {
                    snapshot.resolved_control_epoch().is_none()
                        || (snapshot.resolved_control_epoch()
                            != Some(request.expected_control_epoch)
                            && snapshot.enrollment.as_ref().is_none_or(
                                |seed| {
                                    i64::try_from(seed.control_epoch).ok()
                                        != Some(request.expected_control_epoch)
                                },
                            ))
                        || request.local_sequence <= old.request.local_sequence
                })
                || snapshot.enrollment.as_ref().is_some_and(|seed| {
                    u64::try_from(request.local_sequence)
                        .is_ok_and(|sequence| sequence <= seed.local_sequence)
                })
            {
                return Err(JournalError::Conflict);
            }
            if let Some(old) = snapshot
                .epoch
                .as_ref()
                .filter(|old| old.acknowledged.is_none())
                .cloned()
            {
                let control = snapshot
                    .resolved_control_epoch()
                    .ok_or(JournalError::Conflict)?;
                let stop = snapshot
                    .native_stops
                    .as_mut()
                    .into_iter()
                    .flat_map(|m| m.values_mut())
                    .find(|stop| {
                        stop.authority.as_ref().is_some_and(|a| {
                            i64::try_from(a.control_epoch).ok() == Some(control)
                        })
                    })
                    .ok_or(JournalError::Conflict)?;
                if stop
                    .retired_epoch
                    .as_ref()
                    .is_some_and(|saved| saved != &old)
                {
                    return Err(JournalError::Conflict);
                }
                stop.retired_epoch = Some(old);
            }
            snapshot.epoch = Some(EpochRecord {
                request,
                acknowledged: None,
            });
        }
        Transition::EpochAcknowledged(epoch) => {
            let record =
                snapshot.epoch.as_mut().ok_or(JournalError::Invalid)?;
            if record.acknowledged.is_some()
                || record.request.expected_control_epoch.checked_add(1)
                    != Some(epoch)
            {
                return Err(JournalError::Conflict);
            }
            record.acknowledged = Some(epoch);
        }
        Transition::Received(page) => {
            if page.events.len() > 64 || page.next_sequence < snapshot.cursor {
                return Err(JournalError::Invalid);
            }
            let mut previous = snapshot.cursor;
            for delivery in page.events {
                if delivery.event_sequence <= previous
                    || delivery.event_sequence > page.next_sequence
                    || delivery.receipt.operation_id.is_nil()
                    || delivery.payload_digest.is_empty()
                    || delivery.payload_digest.len() > 128
                    || Some(delivery.receipt.expected.fence.incarnation)
                        != snapshot.scope.incarnation
                {
                    return Err(JournalError::Invalid);
                }
                previous = delivery.event_sequence;
                let operation = delivery.receipt.operation_id;
                if let Some(record) = snapshot.records.get(&operation) {
                    if record.delivery.payload_digest != delivery.payload_digest
                        || record.delivery.receipt.action
                            != delivery.receipt.action
                        || record.delivery.receipt.expected
                            != delivery.receipt.expected
                    {
                        return Err(JournalError::Conflict);
                    }
                } else {
                    if snapshot.record_count() >= MAX_RECORDS {
                        return Err(JournalError::Capacity);
                    }
                    snapshot.records.insert(
                        operation,
                        Record {
                            delivery,
                            authorization: None,
                            permit: None,
                            dispatch_started: false,
                            observation: None,
                            receipt: None,
                            unknown: false,
                            dispatch_sequence: None,
                            retired_facts: None,
                            retirement: None,
                            failure: None,
                            executor_instance_id: None,
                            channel_facts: None,
                            replacement: None,
                        },
                    );
                }
            }
            snapshot.cursor = page.next_sequence;
        }
        Transition::Authorization { operation, request } => {
            validate_bytes(&request)?;
            if snapshot.executor.as_ref().is_some_and(|executor| {
                executor.closed_at.is_some()
                    || executor.local_generation
                        != request.request.snapshot.fence.local_generation
            }) {
                return Err(JournalError::Conflict);
            }
            let executor_instance_id = snapshot
                .executor
                .as_ref()
                .map(|executor| executor.instance_id);
            let record = snapshot
                .records
                .get_mut(&operation)
                .ok_or(JournalError::Invalid)?;
            if record.authorization.is_some()
                || record.permit.is_some()
                || record.unknown
                || request.request.payload_digest
                    != record.delivery.payload_digest
            {
                return Err(JournalError::Conflict);
            }
            record.authorization = Some(request);
            record.executor_instance_id = executor_instance_id;
        }
        Transition::Permit(permit) => {
            let record = snapshot
                .records
                .get_mut(&permit.operation_id)
                .ok_or(JournalError::Invalid)?;
            if record.authorization.is_none()
                || record.permit.is_some()
                || record.unknown
                || permit.execution_id.is_nil()
                || permit.action != record.delivery.receipt.action
            {
                return Err(JournalError::Conflict);
            }
            record.permit = Some(permit);
        }
        Transition::Dispatch {
            operation,
            execution,
        } => {
            let executor =
                snapshot.executor.as_mut().ok_or(JournalError::Conflict)?;
            if executor.closed_at.is_some() {
                return Err(JournalError::Conflict);
            }
            let sequence = executor
                .dispatch_sequence
                .checked_add(1)
                .filter(|sequence| *sequence <= i64::MAX as u64)
                .ok_or(JournalError::Capacity)?;
            let record = snapshot
                .records
                .get_mut(&operation)
                .ok_or(JournalError::Invalid)?;
            if record.dispatch_started
                || record.unknown
                || record
                    .executor_instance_id
                    .is_some_and(|instance| instance != executor.instance_id)
                || record.authorization.as_ref().is_none_or(|authorization| {
                    authorization.request.snapshot.fence.local_generation
                        != executor.local_generation
                })
                || record
                    .permit
                    .as_ref()
                    .is_none_or(|permit| permit.execution_id != execution)
            {
                return Err(JournalError::Conflict);
            }
            record.dispatch_started = true;
            record.executor_instance_id = Some(executor.instance_id);
            record.dispatch_sequence = Some(sequence);
            executor.dispatch_sequence = sequence;
        }
        Transition::Observation { operation, request } => {
            validate_bytes(&request)?;
            let record = snapshot
                .records
                .get_mut(&operation)
                .ok_or(JournalError::Invalid)?;
            if !record.dispatch_started
                || record.observation.is_some()
                || record.effect_permit().is_none_or(|permit| {
                    permit.execution_id != request.request.execution_id
                })
            {
                return Err(JournalError::Conflict);
            }
            record.observation = Some(request);
        }
        Transition::ChannelFacts(reply) => {
            let ChannelStartReply::Facts {
                ref receipt,
                outcome,
                target_failed_before_effect: ref target_fact,
            } = reply
            else {
                return Err(JournalError::Invalid);
            };
            let record = snapshot
                .records
                .get(&receipt.operation_id)
                .ok_or(JournalError::Invalid)?;
            if !(matches!(
                record.delivery.receipt.action,
                Action::PlaySelected {
                    target: StartTarget::FiniteChannel { .. }
                        | StartTarget::PersonalChannel { .. },
                    placement: Placement::Now
                }
            ) || record.replacement.is_some())
                || target_fact.as_ref().is_some_and(|fact| {
                    Some(fact.execution_id) != receipt.execution_id
                        || record
                            .replacement
                            .as_ref()
                            .map(|r| r.request.runtime().fence.clone())
                            .or_else(|| record.retirement_fence())
                            .is_none_or(|f| f != fact.expected)
                        || matches!(
                            receipt.observed,
                            Some(ObservedEffect::Started { .. })
                        )
                })
                || matches!(
                    outcome,
                    Some(
                        ChannelStartOutcome::Waiting
                            | ChannelStartOutcome::Exhausted
                            | ChannelStartOutcome::NeedsAttention
                    )
                ) && (!record.admits_channel_no_load(receipt)
                    || target_fact.is_some())
                || record.channel_facts.as_ref().is_some_and(|old| {
                    let ChannelStartReply::Facts {
                        receipt: previous,
                        outcome: old_outcome,
                        target_failed_before_effect: old_fact,
                    } = old
                    else {
                        return true;
                    };
                    previous.sequence > receipt.sequence
                        || previous.sequence == receipt.sequence
                            && old != &reply
                        || old_outcome.is_some() && *old_outcome != outcome
                        || old_fact.is_some() && old_fact != target_fact
                })
            {
                return Err(JournalError::Conflict);
            }
            let operation = receipt.operation_id;
            apply(snapshot, Transition::Receipt(receipt.clone()))?;
            snapshot.records.get_mut(&operation).unwrap().channel_facts =
                Some(reply);
        }
        Transition::Receipt(receipt) => {
            let record = snapshot
                .records
                .get_mut(&receipt.operation_id)
                .ok_or(JournalError::Invalid)?;
            if receipt.sequence == 0
                || receipt.sequence > i64::MAX as u64
                || record.receipt.as_ref().is_some_and(|old| {
                    old.sequence == receipt.sequence && old != &receipt
                })
                || record.observation.as_ref().is_some_and(|report| {
                    receipt.execution == Execution::Observed
                        && receipt.observed.as_ref()
                            != Some(&report.request.effect)
                })
                || record.effect_permit().is_some_and(|permit| {
                    matches!(
                        receipt.execution,
                        Execution::Authorized
                            | Execution::Observed
                            | Execution::Unknown
                    ) && receipt.execution_id != Some(permit.execution_id)
                        && !record
                            .replacement
                            .as_ref()
                            .is_some_and(|r| r.permit.is_none())
                })
                || receipt.action != record.delivery.receipt.action
                || receipt.expected != record.delivery.receipt.expected
                || receipt.version != 1
                || record
                    .receipt
                    .as_ref()
                    .is_some_and(|old| receipt.sequence < old.sequence)
            {
                return Err(JournalError::Conflict);
            }
            record.receipt = Some(receipt);
        }
        Transition::Unknown(operation) => {
            snapshot
                .records
                .get_mut(&operation)
                .ok_or(JournalError::Invalid)?
                .unknown = true;
        }
    }
    Ok(())
}
fn admits_target_fact(
    record: &Record,
    next: Option<&ReplacementTargetBeforeEffect>,
) -> bool {
    if next.is_some_and(|fact| {
        fact.execution_id.is_nil()
            || fact.expected.local_generation == 0
            || fact.expected.incarnation
                != record.delivery.receipt.expected.fence.incarnation
    }) {
        return false;
    }
    let known = record
        .retired_facts
        .as_ref()
        .and_then(|facts| facts.target_failed_before_effect.as_ref())
        .or_else(|| {
            record
                .retirement
                .as_ref()
                .and_then(|retirement| retirement.response.as_ref())
                .and_then(|facts| facts.target_failed_before_effect.as_ref())
        });
    known.is_none_or(|known| next == Some(known))
}
fn validate_bytes<T: Serialize + serde::de::DeserializeOwned + PartialEq>(
    request: &StoredRequest<T>,
) -> Result<(), JournalError> {
    if request.bytes.len() > 64 * 1024
        || serde_json::from_slice::<T>(&request.bytes)
            .map_err(|_| JournalError::Invalid)?
            != request.request
    {
        return Err(JournalError::Invalid);
    }
    Ok(())
}
fn checksum(snapshot: &Snapshot) -> Result<String, JournalError> {
    Ok(hex(&Sha256::digest(
        serde_json::to_vec(snapshot).map_err(|_| JournalError::Invalid)?,
    )))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
/// The index is metadata for retained incarnations, not a lifetime restart
/// quota. Read its canonical JSON hash strings incrementally: malformed input
/// cannot allocate an arbitrarily large string or whole-file byte buffer.
/// Each admitted entry is exactly one fixed-size scope key.
pub(super) fn read_scope_index(path: &Path) -> io::Result<Vec<String>> {
    fn invalid() -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid receiver scope index",
        )
    }
    fn next_token(
        bytes: &mut impl Iterator<Item = io::Result<u8>>,
    ) -> io::Result<Option<u8>> {
        loop {
            match bytes.next().transpose()? {
                Some(b' ' | b'\t' | b'\r' | b'\n') => {}
                next => return Ok(next),
            }
        }
    }
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(invalid());
    }
    let mut bytes = BufReader::new(File::open(path)?).bytes();
    if next_token(&mut bytes)? != Some(b'[') {
        return Err(invalid());
    }
    let mut index = Vec::new();
    let mut known = HashSet::new();
    let mut token = next_token(&mut bytes)?;
    if token != Some(b']') {
        loop {
            if token != Some(b'"') {
                return Err(invalid());
            }
            let mut key = [0u8; 64];
            for byte in &mut key {
                *byte = bytes.next().transpose()?.ok_or_else(invalid)?;
                if !byte.is_ascii_hexdigit() {
                    return Err(invalid());
                }
            }
            if bytes.next().transpose()? != Some(b'"') {
                return Err(invalid());
            }
            let key = String::from_utf8(key.to_vec()).map_err(|_| invalid())?;
            if !known.insert(key.clone()) {
                return Err(invalid());
            }
            index.push(key);
            match next_token(&mut bytes)? {
                Some(b',') => token = next_token(&mut bytes)?,
                Some(b']') => break,
                _ => return Err(invalid()),
            }
        }
    }
    if next_token(&mut bytes)?.is_some() {
        return Err(invalid());
    }
    Ok(index)
}
fn write_scope_index(
    path: &Path,
    index: &[String],
) -> Result<(), JournalError> {
    atomic_write_with(path, |file| {
        serde_json::to_writer(file, index).map_err(io::Error::other)
    })
}
fn bounded_read(path: &Path, limit: usize) -> Result<Vec<u8>, JournalError> {
    let metadata =
        fs::symlink_metadata(path).map_err(|_| JournalError::Corrupt)?;
    if !metadata.file_type().is_file() || metadata.len() > limit as u64 {
        return Err(JournalError::Corrupt);
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| JournalError::Unavailable)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| JournalError::Unavailable)?;
    if bytes.len() > limit {
        return Err(JournalError::Corrupt);
    }
    Ok(bytes)
}
fn write_snapshot(
    path: &Path,
    snapshot: &Snapshot,
) -> Result<(), JournalError> {
    let bytes = serde_json::to_vec(&Envelope {
        schema: 1,
        checksum: checksum(snapshot)?,
        payload: snapshot.clone(),
    })
    .map_err(|_| JournalError::Invalid)?;
    if bytes.len() > MAX_BYTES {
        return Err(JournalError::Capacity);
    }
    atomic_write(path, &bytes)
}
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), JournalError> {
    atomic_write_with(path, |file| file.write_all(bytes))
}
fn atomic_write_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<(), JournalError> {
    let parent = path.parent().ok_or(JournalError::Invalid)?;
    let temporary = parent.join(format!("replace-{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|_| JournalError::Uncertain)?;
    write(&mut file)
        .and_then(|_| file.sync_all())
        .map_err(|_| JournalError::Uncertain)?;
    drop(file);
    fault_checkpoint(1)?;
    fs::rename(&temporary, path).map_err(|_| JournalError::Uncertain)?;
    fault_checkpoint(2)?;
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| JournalError::Uncertain)
}
#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {static IO_FAULT:std::cell::Cell<u8>=const {std::cell::Cell::new(0)};}
fn fault_checkpoint(stage: u8) -> Result<(), JournalError> {
    #[cfg(test)]
    if IO_FAULT.with(|fault| fault.get() == stage) {
        return Err(JournalError::Uncertain);
    }
    let _ = stage;
    Ok(())
}
