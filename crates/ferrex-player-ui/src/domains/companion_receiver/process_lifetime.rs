//! Device-wide ownership held until process exit, independently of journals,
//! authentication and live connections. In-process native threads cannot outlive
//! this lease. Legacy processes without this provenance never yield a proof.
use ferrex_core::api::types::companion::connected::{
    ClosePreviousExecutor, ExecutorClosureProof, ExecutorClosureReconciliation,
    ReceiverFence, ReconcileExecutorClosure,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisteredExecutor {
    pub request_id: Uuid,
    pub issued_at: chrono::DateTime<chrono::Utc>,
    pub origin: String,
    pub account_id: Uuid,
    pub client_device_id: Uuid,
    pub incarnation: Uuid,
    pub executor_instance_id: Uuid,
    pub expected: ReceiverFence,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProcessRecord {
    version: u16,
    lifetime: String,
    process_id: Uuid,
    pid: u32,
    boot_id: Option<String>,
    start_ticks: Option<u64>,
    executors: Vec<RegisteredExecutor>,
    #[serde(default)]
    unretired: Vec<RegisteredExecutor>,
    #[serde(default)]
    pending_closures: Vec<PendingProcessClosure>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingProcessClosure {
    pub current_incarnation: Uuid,
    pub request: ClosePreviousExecutor,
    pub bytes: Vec<u8>,
    #[serde(default)]
    pub fenced: bool,
    #[serde(default)]
    pub replaces: Option<OriginalProcessClosure>,
    #[serde(default)]
    pub reconciliations: Vec<ProcessClosureReconciliation>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OriginalProcessClosure {
    pub incarnation: Uuid,
    pub request: ClosePreviousExecutor,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessClosureReconciliation {
    pub incarnation: Uuid,
    pub request: ReconcileExecutorClosure,
    pub bytes: Vec<u8>,
}
#[derive(Debug)]
pub struct ProcessLease {
    _lock: File,
    root: PathBuf,
    lock_id: Uuid,
    current: Mutex<ProcessRecord>,
}
// Entries are intentionally never removed: dropping a receiver/runtime/session
// must not release native lifetime ownership while offline output still exists.
static PROCESS_LEASES: OnceLock<Mutex<HashMap<PathBuf, Arc<ProcessLease>>>> =
    OnceLock::new();

pub fn acquire(root: PathBuf) -> io::Result<Arc<ProcessLease>> {
    let mut leases = PROCESS_LEASES
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| io::Error::other("process lease unavailable"))?;
    if let Some(lease) = leases.get(&root) {
        return Ok(lease.clone());
    }
    fs::create_dir_all(&root)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("process.lock"))?;
    lock.try_lock().map_err(|_| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            "another playback process holds this device",
        )
    })?;
    let predecessor = fs::read(root.join("process.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ProcessRecord>(&bytes).ok())
        .filter(|r| {
            r.version == 1
                && r.lifetime == "process_static_v1"
                && !r.process_id.is_nil()
        });
    let (mut unretired, pending_closures) = if let Some(previous) = predecessor
    {
        if !predecessor_terminated(&previous) {
            return Err(io::Error::other(
                "previous process termination is unproved",
            ));
        }
        let mut chain = previous.unretired;
        chain.extend(previous.executors);
        (chain, previous.pending_closures)
    } else {
        (vec![], vec![])
    };
    unretired.sort_by_key(|e| (e.incarnation, e.executor_instance_id));
    unretired.dedup_by_key(|e| (e.incarnation, e.executor_instance_id));
    if unretired.len() > 64 || pending_closures.len() > 64 {
        return Err(io::Error::other("unretired process capacity reached"));
    }
    let current = ProcessRecord {
        version: 1,
        lifetime: "process_static_v1".into(),
        process_id: Uuid::now_v7(),
        pid: std::process::id(),
        boot_id: boot_id(),
        start_ticks: process_start(std::process::id()).ok(),
        executors: vec![],
        unretired,
        pending_closures,
    };
    let lease = Arc::new(ProcessLease {
        _lock: lock,
        root: root.clone(),
        lock_id: Uuid::now_v7(),
        current: Mutex::new(current),
    });
    lease.persist()?;
    leases.insert(root, lease.clone());
    Ok(lease)
}
fn boot_id() -> Option<String> {
    fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|s| s.trim().to_owned())
}
fn process_start(pid: u32) -> io::Result<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let fields = stat
        .rsplit_once(')')
        .ok_or_else(|| io::Error::other("invalid process identity"))?
        .1;
    fields
        .split_whitespace()
        .nth(19)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| io::Error::other("invalid process identity"))
}
fn predecessor_terminated(record: &ProcessRecord) -> bool {
    // The kernel's acquired process-lifetime lock is necessary. Verify recorded
    // boot/start identity as an independent guard against a live predecessor;
    // PID absence alone and a journal writer lock are never accepted.
    let (Some(old_boot), Some(start)) = (&record.boot_id, record.start_ticks)
    else {
        return false;
    };
    let Some(current_boot) = boot_id() else {
        return false;
    };
    if old_boot != &current_boot {
        return true;
    }
    match process_start(record.pid) {
        Ok(current) => current != start,
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}
impl ProcessLease {
    fn persist(&self) -> io::Result<()> {
        let record = self
            .current
            .lock()
            .map_err(|_| io::Error::other("process lease unavailable"))?;
        let bytes = serde_json::to_vec(&*record).map_err(io::Error::other)?;
        let path = self.root.join("process.next.json");
        fs::write(&path, bytes)?;
        File::open(&path)?.sync_all()?;
        fs::rename(path, self.root.join("process.json"))?;
        File::open(&self.root)?.sync_all()
    }
    pub fn register(&self, executor: RegisteredExecutor) -> io::Result<()> {
        {
            let mut record = self
                .current
                .lock()
                .map_err(|_| io::Error::other("process lease unavailable"))?;
            if let Some(old) = record.executors.iter_mut().find(|e| {
                e.incarnation == executor.incarnation
                    && e.origin == executor.origin
                    && e.account_id == executor.account_id
            }) {
                if old.executor_instance_id != executor.executor_instance_id {
                    return Err(io::Error::other(
                        "immutable process executor changed",
                    ));
                }
                *old = executor;
            } else {
                if record.executors.len() >= 64 {
                    return Err(io::Error::other(
                        "process executor capacity reached",
                    ));
                }
                record.executors.push(executor);
            }
        }
        self.persist()
    }
    pub fn executor_id(&self, incarnation: Uuid) -> Uuid {
        self.current
            .lock()
            .ok()
            .and_then(|r| {
                r.executors
                    .iter()
                    .find(|e| e.incarnation == incarnation)
                    .map(|e| e.executor_instance_id)
            })
            .unwrap_or_else(Uuid::now_v7)
    }
    pub fn registered(&self, incarnation: Uuid) -> Option<RegisteredExecutor> {
        self.current
            .lock()
            .ok()?
            .executors
            .iter()
            .find(|e| e.incarnation == incarnation)
            .cloned()
    }
    pub fn process_run_id(&self) -> Uuid {
        self.current
            .lock()
            .expect("process lifetime record")
            .process_id
    }
    pub fn predecessors(
        &self,
        origin: &str,
        account: Uuid,
        device: Uuid,
    ) -> Vec<RegisteredExecutor> {
        self.current
            .lock()
            .map(|r| {
                r.unretired
                    .iter()
                    .filter(|e| {
                        e.origin == origin
                            && e.account_id == account
                            && e.client_device_id == device
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn prepare_closure(
        &self,
        current_incarnation: Uuid,
        predecessor: &RegisteredExecutor,
    ) -> io::Result<PendingProcessClosure> {
        let pending;
        {
            let mut record = self
                .current
                .lock()
                .map_err(|_| io::Error::other("process lease unavailable"))?;
            if let Some(saved) = record.pending_closures.iter().rev().find(|p| {
                p.request.previous_incarnation == predecessor.incarnation
                    && matches!(p.request.proof, ExecutorClosureProof::ExclusiveProcessLock { terminated_executor_instance_id: Some(id), .. } if id == predecessor.executor_instance_id) && !p.fenced
            }) {
                return Ok(saved.clone());
            }
            if !record.unretired.iter().any(|e| {
                e.incarnation == predecessor.incarnation
                    && e.executor_instance_id
                        == predecessor.executor_instance_id
                    && e.origin == predecessor.origin
                    && e.account_id == predecessor.account_id
                    && e.client_device_id == predecessor.client_device_id
            }) {
                return Err(io::Error::other(
                    "predecessor lifetime provenance is unproved",
                ));
            }
            let original = record
                .pending_closures
                .iter()
                .rev()
                .find(|p| {
                    p.request.previous_incarnation == predecessor.incarnation
                        && p.fenced
                })
                .cloned();
            let witness_id = original
                .as_ref()
                .map(|p| match p.request.proof {
                    ExecutorClosureProof::ExclusiveProcessLock {
                        witness_id,
                        ..
                    } => witness_id,
                })
                .unwrap_or_else(Uuid::now_v7);
            let request = ClosePreviousExecutor {
                version: 1,
                request_id: Uuid::now_v7(),
                issued_at: chrono::Utc::now(),
                previous_incarnation: predecessor.incarnation,
                expected: predecessor.expected.clone(),
                executor_instance_id: record
                    .executors
                    .iter()
                    .find(|e| {
                        e.incarnation == current_incarnation
                            && e.origin == predecessor.origin
                            && e.account_id == predecessor.account_id
                            && e.client_device_id
                                == predecessor.client_device_id
                    })
                    .ok_or_else(|| {
                        io::Error::other(
                            "successor process executor is not registered",
                        )
                    })?
                    .executor_instance_id,
                proof: ExecutorClosureProof::ExclusiveProcessLock {
                    witness_id,
                    exclusive_lock_id: self.lock_id,
                    terminated_executor_instance_id: Some(
                        predecessor.executor_instance_id,
                    ),
                },
            };
            pending = PendingProcessClosure {
                current_incarnation,
                bytes: serde_json::to_vec(&request)
                    .map_err(io::Error::other)?,
                request,
                fenced: false,
                replaces: original.map(|p| OriginalProcessClosure {
                    incarnation: p.current_incarnation,
                    request: p.request,
                }),
                reconciliations: vec![],
            };
            if record.pending_closures.len() >= 64 {
                return Err(io::Error::other(
                    "closure attempt capacity reached",
                ));
            }
            record.pending_closures.push(pending.clone());
        }
        self.persist()?;
        Ok(pending)
    }
    pub fn acknowledge_closure(&self, previous: Uuid) -> io::Result<()> {
        {
            let mut record = self
                .current
                .lock()
                .map_err(|_| io::Error::other("process lease unavailable"))?;
            record.unretired.retain(|e| e.incarnation != previous);
            record
                .pending_closures
                .retain(|p| p.request.previous_incarnation != previous);
        }
        self.persist()
    }
    pub fn prepare_reconciliation(
        &self,
        current: Uuid,
        pending: &PendingProcessClosure,
    ) -> io::Result<ProcessClosureReconciliation> {
        let result;
        {
            let mut record = self
                .current
                .lock()
                .map_err(|_| io::Error::other("process lease unavailable"))?;
            let saved = record
                .pending_closures
                .iter_mut()
                .find(|p| p.request.request_id == pending.request.request_id)
                .ok_or_else(|| {
                    io::Error::other("original closure not retained")
                })?;
            if let Some(original) = saved
                .reconciliations
                .iter()
                .find(|r| r.incarnation == current)
            {
                return Ok(original.clone());
            }
            let (original_endpoint_incarnation, original_request, replacement) =
                if current == pending.current_incarnation {
                    let original = pending.replaces.as_ref().ok_or_else(|| io::Error::other("closure does not require replacement reconciliation"))?;
                    (
                        original.incarnation,
                        original.request.clone(),
                        Some(pending.request.clone()),
                    )
                } else {
                    (pending.current_incarnation, pending.request.clone(), None)
                };
            let request = ReconcileExecutorClosure {
                request_id: Uuid::now_v7(),
                issued_at: chrono::Utc::now(),
                original_endpoint_incarnation,
                original_request,
                replacement,
            };
            result = ProcessClosureReconciliation {
                incarnation: current,
                bytes: serde_json::to_vec(&request)
                    .map_err(io::Error::other)?,
                request,
            };
            if saved.reconciliations.len() >= 64 {
                return Err(io::Error::other(
                    "closure reconciliation capacity reached",
                ));
            }
            saved.reconciliations.push(result.clone());
        }
        self.persist()?;
        Ok(result)
    }
    pub fn acknowledge_fenced_attempt(
        &self,
        pending: &PendingProcessClosure,
        reply: &ExecutorClosureReconciliation,
    ) -> io::Result<()> {
        let ExecutorClosureReconciliation::Fenced {
            original_request_id,
            previous_incarnation,
            original_endpoint_incarnation,
            current_incarnation,
            replacement_required: true,
        } = reply
        else {
            return Err(io::Error::other("explicit retirement fence required"));
        };
        {
            let mut record = self
                .current
                .lock()
                .map_err(|_| io::Error::other("process lease unavailable"))?;
            let saved = record
                .pending_closures
                .iter_mut()
                .find(|p| p.request.request_id == pending.request.request_id)
                .ok_or_else(|| {
                    io::Error::other("original closure not retained")
                })?;
            if *original_request_id != pending.request.request_id
                || *previous_incarnation != pending.request.previous_incarnation
                || *original_endpoint_incarnation != pending.current_incarnation
                || !saved.reconciliations.iter().any(|r| {
                    r.incarnation == *current_incarnation
                        && r.request.original_request == pending.request
                        && r.request.replacement.is_none()
                })
            {
                return Err(io::Error::other(
                    "retirement fence identity changed",
                ));
            }
            saved.fenced = true;
        }
        self.persist()
    }
    pub fn lock_path(&self) -> &Path {
        &self.root
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{BufRead, Write};
    fn executor() -> RegisteredExecutor {
        RegisteredExecutor {
            request_id: Uuid::now_v7(),
            issued_at: chrono::Utc::now(),
            origin: "http://fixture.invalid".into(),
            account_id: Uuid::from_u128(1),
            client_device_id: Uuid::from_u128(2),
            incarnation: Uuid::from_u128(3),
            executor_instance_id: Uuid::from_u128(4),
            expected: ReceiverFence {
                incarnation: Uuid::from_u128(3),
                control_epoch: 7,
                local_generation: 2,
            },
        }
    }
    #[test]
    #[ignore = "child process of process_lifetime_proves_predecessor_exit_without_journal_assumptions"]
    fn process_fixture() {
        let Some(root) = std::env::var_os("FERREX_PROCESS_LEASE_FIXTURE")
        else {
            return;
        };
        let lease = acquire(root.into()).unwrap();
        match std::env::var("FERREX_PROCESS_LEASE_PHASE").as_deref() {
            Ok("B") => {
                let prior = lease.predecessors(
                    "http://fixture.invalid",
                    Uuid::from_u128(1),
                    Uuid::from_u128(2),
                );
                let mut next = executor();
                next.incarnation = Uuid::from_u128(6);
                next.expected.incarnation = next.incarnation;
                next.executor_instance_id = Uuid::from_u128(7);
                lease.register(next).unwrap();
                let pending = lease
                    .prepare_closure(Uuid::from_u128(6), &prior[0])
                    .unwrap();
                fs::write(
                    lease.root.join("first-close.json"),
                    serde_json::to_vec(&pending).unwrap(),
                )
                .unwrap();
                // Simulate B exiting after dispatch with a lost acknowledgement.
                // Neither A's chain entry nor the original bytes are removed.
            }
            Ok("C") => {
                let prior = lease.predecessors(
                    "http://fixture.invalid",
                    Uuid::from_u128(1),
                    Uuid::from_u128(2),
                );
                assert_eq!(prior.len(), 2);
                let original: PendingProcessClosure = serde_json::from_slice(
                    &fs::read(lease.root.join("first-close.json")).unwrap(),
                )
                .unwrap();
                let pending = lease
                    .prepare_closure(
                        Uuid::from_u128(9),
                        prior
                            .iter()
                            .find(|p| p.incarnation == Uuid::from_u128(3))
                            .unwrap(),
                    )
                    .unwrap();
                assert_eq!(
                    pending.bytes, original.bytes,
                    "C cannot mint new closure request/witness bytes after B loses the acknowledgement"
                );
                assert_eq!(
                    pending.current_incarnation,
                    original.current_incarnation
                );
                assert_eq!(
                    serde_json::to_vec(&pending.request).unwrap(),
                    pending.bytes
                );
                lease.acknowledge_closure(Uuid::from_u128(3)).unwrap();
                assert_eq!(
                    lease
                        .predecessors(
                            "http://fixture.invalid",
                            Uuid::from_u128(1),
                            Uuid::from_u128(2)
                        )
                        .len(),
                    1
                );
                fs::write(
                    lease.root.join("chain-verified"),
                    b"A-to-B-to-C-exact-recovery",
                )
                .unwrap();
            }
            Ok("F") => {
                let prior = lease.predecessors(
                    "http://fixture.invalid",
                    Uuid::from_u128(1),
                    Uuid::from_u128(2),
                );
                let a = prior
                    .iter()
                    .find(|p| p.incarnation == Uuid::from_u128(3))
                    .unwrap();
                let mut current = executor();
                current.incarnation = Uuid::from_u128(9);
                current.expected.incarnation = current.incarnation;
                current.executor_instance_id = Uuid::from_u128(10);
                lease.register(current).unwrap();
                let pending =
                    lease.prepare_closure(Uuid::from_u128(9), a).unwrap();
                let read = lease
                    .prepare_reconciliation(Uuid::from_u128(9), &pending)
                    .unwrap();
                assert!(read.request.replacement.is_none());
                assert_eq!(
                    read.bytes,
                    lease
                        .prepare_reconciliation(Uuid::from_u128(9), &pending)
                        .unwrap()
                        .bytes
                );
                let unproved = ExecutorClosureReconciliation::Facts { facts: ferrex_core::api::types::companion::connected::ExecutorClosureFacts { authority_retired: false, effect_unknown: true, requires_fresh_selection: true, retired_operations: 0 } };
                assert!(
                    lease
                        .acknowledge_fenced_attempt(&pending, &unproved)
                        .is_err()
                );
                assert_eq!(
                    lease.prepare_closure(Uuid::from_u128(9), a).unwrap().bytes,
                    pending.bytes,
                    "a generic response cannot permit a replacement"
                );
                let fenced = ExecutorClosureReconciliation::Fenced {
                    original_request_id: pending.request.request_id,
                    previous_incarnation: pending.request.previous_incarnation,
                    original_endpoint_incarnation: pending.current_incarnation,
                    current_incarnation: Uuid::from_u128(9),
                    replacement_required: true,
                };
                lease.acknowledge_fenced_attempt(&pending, &fenced).unwrap();
                let replacement =
                    lease.prepare_closure(Uuid::from_u128(9), a).unwrap();
                assert_ne!(
                    replacement.request.request_id,
                    pending.request.request_id
                );
                assert_eq!(
                    replacement.request.executor_instance_id,
                    Uuid::from_u128(10)
                );
                let witness = |p: &ClosePreviousExecutor| match p.proof {
                    ExecutorClosureProof::ExclusiveProcessLock {
                        witness_id,
                        terminated_executor_instance_id,
                        ..
                    } => (witness_id, terminated_executor_instance_id),
                };
                assert_eq!(
                    witness(&replacement.request),
                    witness(&pending.request)
                );
                let replace = lease
                    .prepare_reconciliation(Uuid::from_u128(9), &replacement)
                    .unwrap();
                assert_eq!(replace.request.original_request, pending.request);
                assert_eq!(
                    replace.request.replacement.as_ref(),
                    Some(&replacement.request)
                );
                fs::write(
                    lease.root.join("fenced-chain-verified"),
                    b"explicit-fence-required",
                )
                .unwrap();
            }
            _ => lease.register(executor()).unwrap(),
        }
        println!("PROCESS_LEASE_READY");
        std::io::stdout().flush().unwrap();
        let mut input = String::new();
        std::io::stdin().read_line(&mut input).unwrap();
        assert_eq!(input.trim(), "exit");
    }
    #[test]
    fn uncommitted_predecessor_attempt_needs_explicit_fence_before_linked_replacement()
     {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("uncommitted-chain");
        for phase in ["A", "B", "F"] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "domains::companion_receiver::process_lifetime::tests::process_fixture", "--ignored", "--nocapture"])
                .env("FERREX_PROCESS_LEASE_FIXTURE", &root).env("FERREX_PROCESS_LEASE_PHASE", phase)
                .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
            let mut output =
                std::io::BufReader::new(child.stdout.take().unwrap());
            loop {
                let mut line = String::new();
                assert!(output.read_line(&mut line).unwrap() > 0);
                if line.contains("PROCESS_LEASE_READY") {
                    break;
                }
            }
            child.stdin.take().unwrap().write_all(b"exit\n").unwrap();
            assert!(
                child.wait().unwrap().success(),
                "phase {phase} must exit successfully"
            );
        }
        assert_eq!(
            fs::read(root.join("fenced-chain-verified")).unwrap(),
            b"explicit-fence-required"
        );
        let record: ProcessRecord = serde_json::from_slice(
            &fs::read(root.join("process.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(record.pending_closures.len(), 2);
        assert!(record.pending_closures[0].fenced);
        assert!(
            !record.pending_closures[1].fenced,
            "unknown replacement acknowledgement stays retained"
        );
        assert_eq!(
            record.unretired.len(),
            2,
            "neither A nor B is discarded before factual retirement"
        );
    }
    #[test]
    fn interrupted_successor_preserves_unretired_chain_and_lost_acknowledgement_bytes()
     {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("chain");
        for phase in ["A", "B", "C"] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "domains::companion_receiver::process_lifetime::tests::process_fixture", "--ignored", "--nocapture"])
                .env("FERREX_PROCESS_LEASE_FIXTURE", &root).env("FERREX_PROCESS_LEASE_PHASE", phase)
                .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
            let mut output =
                std::io::BufReader::new(child.stdout.take().unwrap());
            loop {
                let mut line = String::new();
                assert!(output.read_line(&mut line).unwrap() > 0);
                if line.contains("PROCESS_LEASE_READY") {
                    break;
                }
            }
            child.stdin.take().unwrap().write_all(b"exit\n").unwrap();
            assert!(
                child.wait().unwrap().success(),
                "phase {phase} must exit successfully"
            );
        }
        assert_eq!(
            fs::read(root.join("chain-verified")).unwrap(),
            b"A-to-B-to-C-exact-recovery"
        );
        let record: ProcessRecord = serde_json::from_slice(
            &fs::read(root.join("process.json")).unwrap(),
        )
        .unwrap();
        assert!(record.pending_closures.is_empty());
        assert_eq!(
            record.unretired.len(),
            1,
            "B is retained until its own retirement acknowledgement"
        );
        assert_eq!(record.unretired[0].incarnation, Uuid::from_u128(6));
    }
    #[test]
    fn process_lifetime_proves_predecessor_exit_without_journal_assumptions() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("process");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "domains::companion_receiver::process_lifetime::tests::process_fixture", "--ignored", "--nocapture"])
            .env("FERREX_PROCESS_LEASE_FIXTURE", &root)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
        loop {
            let mut line = String::new();
            assert!(output.read_line(&mut line).unwrap() > 0);
            if line.contains("PROCESS_LEASE_READY") {
                break;
            }
        }
        let other = OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join("process.lock"))
            .unwrap();
        assert!(
            other.try_lock().is_err(),
            "a live predecessor keeps its lock even after registration/runtime work finishes"
        );
        child.stdin.take().unwrap().write_all(b"exit\n").unwrap();
        assert!(
            child.wait().unwrap().success(),
            "actual predecessor process exit is observed"
        );
        let lease = acquire(root.clone()).unwrap();
        let prior = lease.predecessors(
            "http://fixture.invalid",
            Uuid::from_u128(1),
            Uuid::from_u128(2),
        );
        assert_eq!(prior.len(), 1);
        let mut current = executor();
        current.incarnation = Uuid::from_u128(5);
        current.expected.incarnation = current.incarnation;
        current.executor_instance_id = Uuid::from_u128(7);
        lease.register(current).unwrap();
        assert!(
            matches!(lease.prepare_closure(Uuid::from_u128(5), &prior[0]).unwrap().request.proof, ExecutorClosureProof::ExclusiveProcessLock { terminated_executor_instance_id: Some(id), .. } if id == Uuid::from_u128(4))
        );
        drop(lease);
        assert!(
            other.try_lock().is_err(),
            "dropping a runtime or caller's Arc cannot release the process-wide lease"
        );
        let legacy_root = temporary.path().join("legacy");
        fs::create_dir_all(&legacy_root).unwrap();
        fs::write(
            legacy_root.join("process.json"),
            b"{\"legacy_journal_lock_only\":true}",
        )
        .unwrap();
        let legacy = acquire(legacy_root).unwrap();
        assert!(
            legacy
                .prepare_closure(Uuid::from_u128(5), &executor())
                .is_err(),
            "legacy/unregistered executor closure must remain unproved"
        );
    }
}
