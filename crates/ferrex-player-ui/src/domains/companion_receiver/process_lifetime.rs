//! Device-wide ownership held until process exit, independently of journals,
//! authentication and live connections. In-process native threads cannot outlive
//! this lease. Legacy processes without this provenance never yield a proof.
use ferrex_core::api::types::companion::connected::{
    ClosePreviousExecutor, ExecutorClosureProof, ExecutorClosureReconciliation,
    ReceiverFence, ReconcileExecutorClosure,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_session_id: Option<Uuid>,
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
fn closure_matches_enrollment(
    record: &ProcessRecord,
    attempt: &PendingProcessClosure,
    successor: &RegisteredExecutor,
) -> bool {
    let endpoint_matches = |incarnation, executor| {
        record.executors.iter().chain(&record.unretired).any(|e| {
            e.incarnation == incarnation
                && e.executor_instance_id == executor
                && e.origin == successor.origin
                && e.account_id == successor.account_id
                && e.client_device_id == successor.client_device_id
                && successor.device_session_id.is_some()
                && e.device_session_id == successor.device_session_id
        })
    };
    endpoint_matches(
        attempt.current_incarnation,
        attempt.request.executor_instance_id,
    ) && attempt.replaces.as_ref().is_none_or(|original| {
        endpoint_matches(
            original.incarnation,
            original.request.executor_instance_id,
        )
    })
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
                if old.executor_instance_id != executor.executor_instance_id
                    || old.device_session_id.is_some_and(|session| {
                        Some(session) != executor.device_session_id
                    })
                {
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
    pub fn needs_enrollment_binding(&self) -> bool {
        self.current
            .lock()
            .map(|record| {
                record
                    .unretired
                    .iter()
                    .chain(&record.executors)
                    .any(|e| e.device_session_id.is_none())
            })
            .unwrap_or(true)
    }
    pub fn bind_legacy_enrollments(
        &self,
        scopes: &[super::journal::Scope],
    ) -> io::Result<()> {
        {
            let mut record = self
                .current
                .lock()
                .map_err(|_| io::Error::other("process lease unavailable"))?;
            let ProcessRecord {
                unretired,
                executors,
                ..
            } = &mut *record;
            for executor in unretired.iter_mut().chain(executors) {
                let mut sessions = scopes
                    .iter()
                    .filter(|scope| {
                        scope.origin == executor.origin
                            && scope.account_id == executor.account_id
                            && scope.incarnation == Some(executor.incarnation)
                    })
                    .map(|scope| scope.device_session_id);
                let Some(session) = sessions.next() else {
                    continue;
                };
                if sessions.any(|other| other != session)
                    || executor
                        .device_session_id
                        .is_some_and(|old| old != session)
                {
                    return Err(io::Error::other(
                        "process enrollment provenance changed",
                    ));
                }
                executor.device_session_id = Some(session);
            }
        }
        self.persist()
    }
    /// Only proven matching enrollment may attempt closure. Foreign and
    /// unscoped history remain retained, never represented as closed. Server
    /// ownership/blockers still govern every new playback admission.
    pub fn predecessors_for_enrollment(
        &self,
        origin: &str,
        account: Uuid,
        device: Uuid,
        enrollment: Uuid,
    ) -> Vec<RegisteredExecutor> {
        self.predecessors(origin, account, device)
            .into_iter()
            .filter(|executor| executor.device_session_id == Some(enrollment))
            .collect()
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
            let successor = record.executors.iter().find(|e|
                e.incarnation == current_incarnation && e.origin == predecessor.origin
                    && e.account_id == predecessor.account_id && e.client_device_id == predecessor.client_device_id
                    && e.device_session_id.is_some() && e.device_session_id == predecessor.device_session_id)
                .cloned().ok_or_else(|| io::Error::other("successor enrollment is not registered for this predecessor"))?;
            if let Some(saved) = record.pending_closures.iter().rev().find(|p| {
                p.request.previous_incarnation == predecessor.incarnation
                    && closure_matches_enrollment(&record, p, &successor)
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
                        && closure_matches_enrollment(&record, p, &successor)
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
                executor_instance_id: successor.executor_instance_id,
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
    pub fn acknowledge_closure(
        &self,
        previous: Uuid,
        current_incarnation: Uuid,
    ) -> io::Result<()> {
        {
            let mut record = self
                .current
                .lock()
                .map_err(|_| io::Error::other("process lease unavailable"))?;
            let successor = record
                .executors
                .iter()
                .find(|e| {
                    e.incarnation == current_incarnation
                        && e.device_session_id.is_some()
                })
                .cloned()
                .ok_or_else(|| {
                    io::Error::other(
                        "closure acknowledgement enrollment unavailable",
                    )
                })?;
            let eligible: HashSet<_> = record
                .pending_closures
                .iter()
                .filter(|p| {
                    p.request.previous_incarnation == previous
                        && closure_matches_enrollment(&record, p, &successor)
                })
                .map(|p| p.request.request_id)
                .collect();
            record.unretired.retain(|e| {
                e.incarnation != previous
                    || e.device_session_id != successor.device_session_id
            });
            record
                .pending_closures
                .retain(|p| !eligible.contains(&p.request.request_id));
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
            device_session_id: Some(Uuid::from_u128(4)),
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
    fn retained_closure_selection_requires_original_endpoint_enrollment_and_keeps_foreign_history()
     {
        let temporary = tempfile::tempdir().unwrap();
        let lease = acquire(temporary.path().join("process")).unwrap();
        let predecessor = executor();
        let mut successor = executor();
        successor.incarnation = Uuid::from_u128(9);
        successor.expected.incarnation = successor.incarnation;
        successor.executor_instance_id = Uuid::from_u128(90);
        lease.register(successor.clone()).unwrap();
        let mut old_endpoint = successor.clone();
        old_endpoint.incarnation = Uuid::from_u128(6);
        old_endpoint.executor_instance_id = Uuid::from_u128(60);
        let mut foreign_endpoint = old_endpoint.clone();
        foreign_endpoint.incarnation = Uuid::from_u128(7);
        foreign_endpoint.executor_instance_id = Uuid::from_u128(70);
        foreign_endpoint.device_session_id = Some(Uuid::from_u128(22));
        let mut unknown_endpoint = foreign_endpoint.clone();
        unknown_endpoint.incarnation = Uuid::from_u128(8);
        unknown_endpoint.executor_instance_id = Uuid::from_u128(80);
        unknown_endpoint.device_session_id = None;
        lease.current.lock().unwrap().unretired = vec![
            predecessor.clone(),
            old_endpoint.clone(),
            foreign_endpoint.clone(),
            unknown_endpoint.clone(),
        ];
        // Policy fixture only: the process-exit proof itself stays covered by
        // the real child-process tests below; no native/HTTP effect is executed.
        let mut owned = lease
            .prepare_closure(successor.incarnation, &predecessor)
            .unwrap();
        owned.current_incarnation = old_endpoint.incarnation;
        owned.request.executor_instance_id = old_endpoint.executor_instance_id;
        owned.bytes = serde_json::to_vec(&owned.request).unwrap();
        let mut foreign = owned.clone();
        foreign.current_incarnation = foreign_endpoint.incarnation;
        foreign.request.request_id = Uuid::now_v7();
        foreign.request.executor_instance_id =
            foreign_endpoint.executor_instance_id;
        foreign.bytes = serde_json::to_vec(&foreign.request).unwrap();
        let mut unknown = foreign.clone();
        unknown.current_incarnation = unknown_endpoint.incarnation;
        unknown.request.request_id = Uuid::now_v7();
        unknown.request.executor_instance_id =
            unknown_endpoint.executor_instance_id;
        unknown.bytes = serde_json::to_vec(&unknown.request).unwrap();
        lease.current.lock().unwrap().pending_closures =
            vec![foreign.clone(), unknown.clone()];
        let fresh = lease
            .prepare_closure(successor.incarnation, &predecessor)
            .unwrap();
        assert_eq!(fresh.current_incarnation, successor.incarnation);
        assert_eq!(
            fresh.request.executor_instance_id,
            successor.executor_instance_id
        );
        assert!(
            fresh.replaces.is_none(),
            "fresh authorized-scope closure is not reconciliation/linking of foreign history"
        );
        assert_ne!(fresh.request.request_id, foreign.request.request_id);
        let retry = lease
            .prepare_closure(successor.incarnation, &predecessor)
            .unwrap();
        assert_eq!(
            retry.bytes, fresh.bytes,
            "failed/conflicting responses cannot churn authorized request identity"
        );
        assert_eq!(retry.request.request_id, fresh.request.request_id);
        let saved: ProcessRecord = serde_json::from_slice(
            &fs::read(lease.root.join("process.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved.pending_closures[0].bytes, foreign.bytes);
        assert_eq!(saved.pending_closures[1].bytes, unknown.bytes);
        assert_eq!(saved.pending_closures[2].bytes, fresh.bytes);
        lease.current.lock().unwrap().pending_closures =
            vec![owned.clone(), foreign.clone(), unknown.clone()];
        let selected = lease
            .prepare_closure(successor.incarnation, &predecessor)
            .unwrap();
        assert_eq!(
            selected.bytes, owned.bytes,
            "newer foreign/unscoped attempts cannot replace original matching bytes"
        );
        assert_eq!(selected.current_incarnation, old_endpoint.incarnation);
        {
            let mut record = lease.current.lock().unwrap();
            for attempt in &mut record.pending_closures {
                attempt.fenced = true;
            }
        }
        let replacement = lease
            .prepare_closure(successor.incarnation, &predecessor)
            .unwrap();
        assert_eq!(
            replacement.replaces.as_ref().unwrap().request,
            owned.request,
            "replacement links only a matching-enrollment original"
        );
        assert_ne!(replacement.request.request_id, owned.request.request_id);
        lease
            .acknowledge_closure(predecessor.incarnation, successor.incarnation)
            .unwrap();
        let saved: ProcessRecord = serde_json::from_slice(
            &fs::read(lease.root.join("process.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved.pending_closures.len(), 2);
        assert_eq!(saved.pending_closures[0].bytes, foreign.bytes);
        assert_eq!(saved.pending_closures[1].bytes, unknown.bytes);
    }
    #[tokio::test]
    async fn enrollment_scoped_recovery_backfills_verified_legacy_history_without_erasing_it()
     {
        use sha2::{Digest, Sha256};
        fn corrupt(root: &Path, scope: &super::super::journal::Scope) {
            let key = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(scope).unwrap())
            );
            let path = root.join(key).join("state.json");
            let mut envelope: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            envelope["checksum"] = serde_json::json!("damaged history");
            fs::write(path, serde_json::to_vec(&envelope).unwrap()).unwrap();
        }
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("journals");
        let old_scope = super::super::journal::Scope {
            origin: "http://fixture.invalid".into(),
            server_id: Uuid::from_u128(8),
            account_id: Uuid::from_u128(1),
            auth_session_id: Uuid::from_u128(7),
            device_session_id: Uuid::from_u128(22),
            incarnation: Some(Uuid::from_u128(3)),
        };
        let (journal, _) = super::super::journal::Journal::open(
            root.clone(),
            old_scope.clone(),
        )
        .await
        .unwrap();
        journal.close().await.unwrap();
        let mut unrelated_scope = old_scope.clone();
        unrelated_scope.incarnation = Some(Uuid::from_u128(99));
        let (unrelated, _) = super::super::journal::Journal::open(
            root.clone(),
            unrelated_scope.clone(),
        )
        .await
        .unwrap();
        unrelated.close().await.unwrap();
        corrupt(&root, &unrelated_scope);
        let mut current_scope = old_scope.clone();
        current_scope.device_session_id = Uuid::from_u128(4);
        current_scope.auth_session_id = Uuid::from_u128(9);
        current_scope.incarnation = Some(Uuid::from_u128(6));
        let (journal, _) = super::super::journal::Journal::open(
            root.clone(),
            current_scope.clone(),
        )
        .await
        .unwrap();
        let lease = acquire(temporary.path().join("process")).unwrap();
        let mut legacy = serde_json::to_value(executor()).unwrap();
        legacy.as_object_mut().unwrap().remove("device_session_id");
        let legacy: RegisteredExecutor =
            serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.device_session_id, None);
        let mut same_enrollment = executor();
        same_enrollment.incarnation = current_scope.incarnation.unwrap();
        same_enrollment.expected.incarnation = same_enrollment.incarnation;
        let mut unknown = executor();
        unknown.incarnation = Uuid::from_u128(99);
        unknown.expected.incarnation = unknown.incarnation;
        unknown.device_session_id = None;
        lease.current.lock().unwrap().unretired =
            vec![legacy, same_enrollment, unknown];
        let origin = &old_scope.origin;
        let current = || {
            lease.predecessors_for_enrollment(
                origin,
                old_scope.account_id,
                Uuid::from_u128(2),
                current_scope.device_session_id,
            )
        };
        assert_eq!(
            current().len(),
            1,
            "unscoped history is not a claim of matching enrollment or positive closure"
        );
        let scopes = journal.retained_scopes().await.unwrap();
        assert!(scopes.contains(&old_scope));
        assert!(scopes.contains(&current_scope));
        assert!(
            !scopes.contains(&unrelated_scope),
            "corrupt unrelated history cannot classify enrollment or block validated current history"
        );
        lease.bind_legacy_enrollments(&scopes).unwrap();
        assert_eq!(
            current().len(),
            1,
            "new enrollment must not submit old enrollment closure"
        );
        let old = lease.predecessors_for_enrollment(
            origin,
            old_scope.account_id,
            Uuid::from_u128(2),
            old_scope.device_session_id,
        );
        assert_eq!(
            old.len(),
            1,
            "same-enrollment unresolved executor still requires factual recovery"
        );
        assert_eq!(old[0].incarnation, old_scope.incarnation.unwrap());
        assert_eq!(
            lease
                .predecessors(origin, old_scope.account_id, Uuid::from_u128(2))
                .len(),
            3,
            "foreign and unknown history is retained without closure receipts"
        );
        let saved: ProcessRecord = serde_json::from_slice(
            &fs::read(lease.root.join("process.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            saved.unretired[0].device_session_id,
            Some(old_scope.device_session_id)
        );
        assert!(saved.unretired[2].device_session_id.is_none());
        assert!(
            saved.pending_closures.is_empty(),
            "classification cannot invent or replace a closure operation"
        );
        let mut changed_scope = old_scope;
        changed_scope.device_session_id = current_scope.device_session_id;
        assert!(
            lease.bind_legacy_enrollments(&[changed_scope]).is_err(),
            "verified enrollment identity is immutable"
        );
        corrupt(&root, &current_scope);
        assert_eq!(
            journal.retained_scopes().await.unwrap_err(),
            super::super::journal::JournalError::Corrupt,
            "active journal validation remains strict"
        );
        journal.close().await.unwrap();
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
                let mut current = executor();
                current.incarnation = Uuid::from_u128(9);
                current.expected.incarnation = current.incarnation;
                current.executor_instance_id = Uuid::from_u128(10);
                lease.register(current).unwrap();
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
                lease
                    .acknowledge_closure(Uuid::from_u128(3), Uuid::from_u128(9))
                    .unwrap();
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
