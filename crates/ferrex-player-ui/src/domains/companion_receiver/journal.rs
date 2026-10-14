//! Bounded companion-only durable writer. No UI, HTTP, History or channel IO.
use super::ReceiverIdentity;
use ferrex_core::api::types::companion::connected::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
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
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECORDS: usize = 256;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub origin: String,
    pub server_id: Uuid,
    pub account_id: Uuid,
    pub auth_session_id: Uuid,
    pub device_session_id: Uuid,
    pub incarnation: Uuid,
}
impl From<&ReceiverIdentity> for Scope {
    fn from(id: &ReceiverIdentity) -> Self {
        Self {
            origin: id.credentials.origin.clone(),
            server_id: id.server_id,
            account_id: id.credentials.account_id,
            auth_session_id: id.credentials.auth_session_id,
            device_session_id: id.credentials.device_session_id,
            incarnation: id.incarnation,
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub epoch: Option<EpochRecord>,
    pub scope: Scope,
    pub version: u64,
    pub cursor: u64,
    pub records: BTreeMap<Uuid, Record>,
    /// Omitted in old schema1 bytes, so existing checksums remain unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrollment: Option<EnrollmentSeed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor: Option<ExecutorRecord>,
}
#[derive(Debug, Clone)]
pub enum Transition {
    Enrolled(EnrollmentSeed),
    AttachExecutor(ExecutorRecord),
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
#[derive(Debug, PartialEq, Eq)]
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
}
impl Store {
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
            serde_json::from_slice(&bounded_read(&index_path, 64 * 1024)?)
                .map_err(|_| JournalError::Corrupt)?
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
        if index.len() > 8
            || index.iter().any(|key| {
                key.len() != 64
                    || !key.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            return Err(JournalError::Corrupt);
        }
        for entry in fs::read_dir(root)
            .map_err(|_| JournalError::Unavailable)?
            .take(12)
        {
            let entry = entry.map_err(|_| JournalError::Unavailable)?;
            let name = entry.file_name();
            if name != "writer.lock"
                && name != "index.json"
                && !index.iter().any(|key| name == key.as_str())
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
                || envelope.payload.records.len() > MAX_RECORDS
            {
                return Err(JournalError::Corrupt);
            }
            if envelope.payload.scope != scope {
                return Err(JournalError::ScopeChanged);
            }
            envelope.payload
        } else {
            if index.len() == 8 {
                return Err(JournalError::Capacity);
            }
            if directory.exists() {
                return Err(JournalError::Corrupt);
            }
            fs::create_dir(&directory)
                .map_err(|_| JournalError::Unavailable)?;
            let snapshot = Snapshot {
                epoch: None,
                scope,
                version: 0,
                cursor: 0,
                records: BTreeMap::new(),
                enrollment: None,
                executor: None,
            };
            write_snapshot(&path, &snapshot)?;
            index.push(key);
            atomic_write(
                &index_path,
                &serde_json::to_vec(&index)
                    .map_err(|_| JournalError::Invalid)?,
            )?;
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
}
fn apply(
    snapshot: &mut Snapshot,
    transition: Transition,
) -> Result<(), JournalError> {
    match transition {
        Transition::RetiredFacts(facts) => {
            let record = snapshot
                .records
                .get_mut(&facts.last_receipt.operation_id)
                .ok_or(JournalError::Invalid)?;
            if facts.version != 1
                || !facts.authority_retired
                || !facts.requires_fresh_selection
                || facts.endpoint != RecoveredEndpoint::Receiver
                || facts.original_auth_session_id
                    != snapshot.scope.auth_session_id
                || facts.last_receipt.action != record.delivery.receipt.action
                || facts.last_receipt.expected
                    != record.delivery.receipt.expected
                || facts.effect_unknown
                    == matches!(
                        facts.last_receipt.execution,
                        Execution::Observed | Execution::FailedBeforeEffect
                    )
                || record.permit.as_ref().is_some_and(|permit| {
                    facts.last_receipt.execution_id != Some(permit.execution_id)
                })
                || record.retired_facts.as_ref().is_some_and(|old| {
                    facts.last_receipt.sequence < old.last_receipt.sequence
                })
            {
                return Err(JournalError::Conflict);
            }
            record.retired_facts = Some(facts);
        }
        Transition::AttachExecutor(executor) => {
            if snapshot.executor.is_some()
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
                    old.acknowledged.is_none()
                        || (old.acknowledged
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
                    || delivery.receipt.expected.fence.incarnation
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
                    if snapshot.records.len() == MAX_RECORDS {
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
                        },
                    );
                }
            }
            snapshot.cursor = page.next_sequence;
        }
        Transition::Authorization { operation, request } => {
            validate_bytes(&request)?;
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
                    .permit
                    .as_ref()
                    .is_none_or(|permit| permit.execution_id != execution)
            {
                return Err(JournalError::Conflict);
            }
            record.dispatch_started = true;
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
                || record.permit.as_ref().is_none_or(|permit| {
                    permit.execution_id != request.request.execution_id
                })
            {
                return Err(JournalError::Conflict);
            }
            record.observation = Some(request);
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
                || record.permit.as_ref().is_some_and(|permit| {
                    matches!(
                        receipt.execution,
                        Execution::Authorized
                            | Execution::Observed
                            | Execution::Unknown
                    ) && receipt.execution_id != Some(permit.execution_id)
                })
                || receipt.action != record.delivery.receipt.action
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
    file.write_all(bytes)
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
