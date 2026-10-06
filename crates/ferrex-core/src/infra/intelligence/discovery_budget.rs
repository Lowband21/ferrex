//! Shared, crash-safe accounting for the explicitly funded discovery experiment.
//!
//! Every physical HTTP attempt has its own reservation. A response without cost,
//! a dropped future, or a process crash keeps that reservation charged. The lock
//! lives in a separate inode so replacing the ledger never invalidates the lock.

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::intelligence::{
    IntelligenceProviderError, IntelligenceProviderResult,
};

pub const DISCOVERY_EXPERIMENT_LIMIT_MICROUSD: u64 = 10_000_000;
const LEDGER_VERSION: u32 = 1;
const EXPERIMENT: &str = "discover-reliability-initial-v1";

#[derive(Debug, Clone)]
pub struct SharedDiscoveryBudget {
    path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveryBudgetSnapshot {
    pub version: u32,
    pub experiment: String,
    pub limit_microusd: u64,
    /// Settled cost plus all unreconciled reservations.
    pub charged_microusd: u64,
    pub settled_microusd: u64,
    pub outstanding_microusd: u64,
    pub remaining_microusd: u64,
    pub reservations: usize,
    pub stopped_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Ledger {
    version: u32,
    experiment: String,
    limit_microusd: u64,
    stopped_reason: Option<String>,
    entries: BTreeMap<Uuid, Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    operation: String,
    model: String,
    reserved_microusd: u64,
    actual_microusd: Option<u64>,
    dispatched: bool,
    created_at: String,
    response_id: Option<String>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            version: LEDGER_VERSION,
            experiment: EXPERIMENT.into(),
            limit_microusd: DISCOVERY_EXPERIMENT_LIMIT_MICROUSD,
            stopped_reason: None,
            entries: BTreeMap::new(),
        }
    }
}

impl Ledger {
    fn snapshot(&self) -> IntelligenceProviderResult<DiscoveryBudgetSnapshot> {
        let (mut settled, mut outstanding) = (0_u64, 0_u64);
        for entry in self.entries.values() {
            let target = if entry.actual_microusd.is_some() {
                &mut settled
            } else {
                &mut outstanding
            };
            *target = target
                .checked_add(
                    entry.actual_microusd.unwrap_or(entry.reserved_microusd),
                )
                .ok_or_else(|| internal("budget accounting overflow"))?;
        }
        let charged = settled
            .checked_add(outstanding)
            .ok_or_else(|| internal("budget accounting overflow"))?;
        Ok(DiscoveryBudgetSnapshot {
            version: self.version,
            experiment: self.experiment.clone(),
            limit_microusd: self.limit_microusd,
            charged_microusd: charged,
            settled_microusd: settled,
            outstanding_microusd: outstanding,
            remaining_microusd: self.limit_microusd.saturating_sub(charged),
            reservations: self.entries.len(),
            stopped_reason: self.stopped_reason.clone(),
        })
    }
}

impl SharedDiscoveryBudget {
    /// The path is server configuration, shared by all roles and experiment
    /// processes. Opening a ledger cannot reset its limit, charges, or stop flag.
    pub fn open(path: impl Into<PathBuf>) -> IntelligenceProviderResult<Self> {
        let budget = Self { path: path.into() };
        if !budget.path.is_absolute() {
            return Err(invalid(
                "shared budget ledger must have an absolute path",
            ));
        }
        let parent = budget
            .path
            .parent()
            .ok_or_else(|| invalid("invalid ledger path"))?;
        fs::create_dir_all(parent).map_err(io_error)?;
        budget.with_ledger(|_| Ok(()))?;
        Ok(budget)
    }

    pub fn snapshot(
        &self,
    ) -> IntelligenceProviderResult<DiscoveryBudgetSnapshot> {
        self.with_ledger(|ledger| ledger.snapshot())
    }

    pub fn reserve(
        &self,
        operation: &str,
        model: &str,
        maximum_microusd: u64,
    ) -> IntelligenceProviderResult<Uuid> {
        if operation.is_empty() || operation.len() > 128 || model.len() > 256 {
            return Err(invalid("invalid budget reservation identity"));
        }
        self.with_ledger(|ledger| {
            if let Some(reason) = &ledger.stopped_reason {
                return Err(IntelligenceProviderError::Unavailable {
                    message: format!("paid discovery stopped: {reason}"),
                });
            }
            if maximum_microusd > ledger.snapshot()?.remaining_microusd {
                return Err(IntelligenceProviderError::ProviderStatus {
                    status: 402,
                    message: "shared discovery experiment budget exhausted"
                        .into(),
                });
            }
            let id = Uuid::new_v4();
            ledger.entries.insert(
                id,
                Entry {
                    operation: operation.into(),
                    model: model.into(),
                    reserved_microusd: maximum_microusd,
                    actual_microusd: None,
                    dispatched: false,
                    created_at: Utc::now().to_rfc3339(),
                    response_id: None,
                },
            );
            Ok(id)
        })
    }

    /// Persist dispatch before sending bytes. A crash after this point is
    /// intentionally indistinguishable from a charged request.
    pub fn mark_dispatched(&self, id: Uuid) -> IntelligenceProviderResult<()> {
        self.with_ledger(|ledger| {
            if ledger.stopped_reason.is_some() {
                return Err(IntelligenceProviderError::Unavailable {
                    message: "paid discovery is stopped".into(),
                });
            }
            let entry = entry_mut(ledger, id)?;
            if entry.dispatched || entry.actual_microusd.is_some() {
                return Err(invalid("reservation cannot be dispatched more than once or after release"));
            }
            entry.dispatched = true;
            Ok(())
        })
    }

    /// Only known not-dispatched attempts may be released without provider cost.
    pub fn release_before_dispatch(
        &self,
        id: Uuid,
    ) -> IntelligenceProviderResult<()> {
        self.with_ledger(|ledger| {
            let entry = entry_mut(ledger, id)?;
            if entry.dispatched {
                return Err(invalid("cannot release a dispatched reservation"));
            }
            entry.actual_microusd = Some(0);
            Ok(())
        })
    }

    pub fn reconcile(
        &self,
        id: Uuid,
        actual_microusd: Option<u64>,
        response_id: Option<&str>,
    ) -> IntelligenceProviderResult<()> {
        self.with_ledger(|ledger| {
            let entry = entry_mut(ledger, id)?;
            if !entry.dispatched {
                return Err(invalid(
                    "only dispatched attempts can be reconciled",
                ));
            }
            if let Some(prior) = entry.actual_microusd {
                if actual_microusd.is_some_and(|cost| cost != prior) {
                    return Err(invalid(
                        "reservation already reconciled to another cost",
                    ));
                }
                return Ok(());
            }
            if let Some(response_id) = response_id {
                if response_id.len() > 256 {
                    return Err(invalid(
                        "invalid accounting response identity",
                    ));
                }
                entry.response_id = Some(response_id.into());
            }
            entry.actual_microusd = actual_microusd;
            if actual_microusd
                .is_some_and(|actual| actual > entry.reserved_microusd)
            {
                // Persist the real charge and fail closed for all later requests.
                ledger.stopped_reason = Some(
                    "provider cost exceeded conservative reservation".into(),
                );
            }
            Ok(())
        })
    }

    pub fn stop(&self, reason: &str) -> IntelligenceProviderResult<()> {
        self.with_ledger(|ledger| {
            // Only internal, non-secret reason identifiers should be persisted.
            if !matches!(
                reason,
                "provider_credentials_or_credits"
                    | "provider_cost_exceeded_reservation"
            ) {
                return Err(invalid("invalid experiment stop reason"));
            }
            ledger.stopped_reason.get_or_insert_with(|| reason.into());
            Ok(())
        })
    }

    fn with_ledger<T>(
        &self,
        action: impl FnOnce(&mut Ledger) -> IntelligenceProviderResult<T>,
    ) -> IntelligenceProviderResult<T> {
        let lock_path = self.path.with_extension("lock");
        let lock = private_open(&lock_path, false)?;
        lock.lock().map_err(io_error)?;
        let mut ledger: Ledger = match fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
                internal("shared discovery budget ledger is corrupt")
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ledger::default()
            }
            Err(error) => return Err(io_error(error)),
        };
        if ledger.version != LEDGER_VERSION
            || ledger.experiment != EXPERIMENT
            || ledger.limit_microusd != DISCOVERY_EXPERIMENT_LIMIT_MICROUSD
        {
            return Err(invalid("shared budget ledger policy mismatch"));
        }
        let result = action(&mut ledger)?;
        let bytes = serde_json::to_vec_pretty(&ledger)
            .map_err(|_| internal("could not serialize discovery budget"))?;
        let temporary =
            self.path.with_extension(format!("{}.tmp", Uuid::new_v4()));
        let write_result = (|| {
            let mut file = private_open(&temporary, true)?;
            file.write_all(&bytes).map_err(io_error)?;
            file.sync_all().map_err(io_error)?;
            fs::rename(&temporary, &self.path).map_err(io_error)?;
            File::open(self.path.parent().expect("validated ledger parent"))
                .and_then(|parent| parent.sync_all())
                .map_err(io_error)?;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        write_result?;
        Ok(result)
    }
}

fn entry_mut(
    ledger: &mut Ledger,
    id: Uuid,
) -> IntelligenceProviderResult<&mut Entry> {
    ledger
        .entries
        .get_mut(&id)
        .ok_or_else(|| invalid("unknown budget reservation"))
}

fn private_open(
    path: &Path,
    exclusive: bool,
) -> IntelligenceProviderResult<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if exclusive {
        options.create_new(true);
    } else {
        options.create(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // The server state directory is private, setgid ferrex, and can grant
        // the explicitly authorized experiment operator a default ACL. Keep
        // the ledger and stable lock usable by both actors after atomic replace.
        options.mode(0o660);
    }
    let file = options.open(path).map_err(io_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata().map_err(io_error)?.permissions().mode() & 0o777
            != 0o660
        {
            file.set_permissions(fs::Permissions::from_mode(0o660))
                .map_err(io_error)?;
        }
    }
    Ok(file)
}

pub(crate) fn usd_to_microusd(cost: f64) -> IntelligenceProviderResult<u64> {
    if !cost.is_finite() || cost < 0.0 || cost * 1_000_000.0 >= u64::MAX as f64
    {
        return Err(invalid("provider cost must be finite and nonnegative"));
    }
    Ok((cost * 1_000_000.0).ceil() as u64)
}

fn invalid(message: &str) -> IntelligenceProviderError {
    IntelligenceProviderError::InvalidRequest {
        message: message.into(),
    }
}
fn internal(message: &str) -> IntelligenceProviderError {
    IntelligenceProviderError::Internal {
        message: message.into(),
    }
}
fn io_error(_: std::io::Error) -> IntelligenceProviderError {
    internal("could not read or durably write shared discovery budget")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_subprocess_worker() {
        let Ok(path) = std::env::var("FERREX_BUDGET_SUBPROCESS_TEST_PATH")
        else {
            return;
        };
        let amount: u64 = std::env::var("FERREX_BUDGET_SUBPROCESS_TEST_AMOUNT")
            .unwrap()
            .parse()
            .unwrap();
        let path = PathBuf::from(path);
        if std::env::var("FERREX_BUDGET_SUBPROCESS_TEST_BARRIER").is_ok() {
            let started = std::time::Instant::now();
            while !path.with_extension("start").exists() {
                if started.elapsed() > std::time::Duration::from_secs(3) {
                    std::process::exit(124);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        let ledger = SharedDiscoveryBudget::open(path).unwrap();
        let Ok(id) = ledger.reserve("subprocess", "frozen-test-model", amount)
        else {
            std::process::exit(75);
        };
        ledger.mark_dispatched(id).unwrap();
        // Abrupt exit deliberately bypasses test cleanup and never reconciles.
        std::process::exit(0);
    }

    #[test]
    fn independent_processes_preserve_crash_charge_and_share_remaining_limit() {
        use std::process::{Command, Stdio};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("budget.json");
        let executable = std::env::current_exe().unwrap();
        let worker = |amount: u64, barrier: bool| {
            let mut command = Command::new(&executable);
            command.args(["--exact", "infra::intelligence::discovery_budget::tests::budget_subprocess_worker"])
                .env("FERREX_BUDGET_SUBPROCESS_TEST_PATH", &path)
                .env("FERREX_BUDGET_SUBPROCESS_TEST_AMOUNT", amount.to_string())
                .stdout(Stdio::null()).stderr(Stdio::null());
            if barrier {
                command.env("FERREX_BUDGET_SUBPROCESS_TEST_BARRIER", "1");
            }
            command
        };
        assert!(worker(3_000_000, false).status().unwrap().success());
        let restarted = SharedDiscoveryBudget::open(&path)
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(restarted.outstanding_microusd, 3_000_000);
        assert_eq!(restarted.remaining_microusd, 7_000_000);
        let mut children: Vec<_> = (0..12)
            .map(|_| worker(1_000_000, true).spawn().unwrap())
            .collect();
        fs::write(path.with_extension("start"), b"start").unwrap();
        let codes: Vec<_> = children
            .iter_mut()
            .map(|child| child.wait().unwrap().code().unwrap())
            .collect();
        assert!(codes.iter().all(|code| matches!(code, 0 | 75)));
        assert_eq!(codes.iter().filter(|code| **code == 0).count(), 7);
        let restarted = SharedDiscoveryBudget::open(path)
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(
            restarted.charged_microusd,
            DISCOVERY_EXPERIMENT_LIMIT_MICROUSD
        );
        assert_eq!(restarted.settled_microusd, 0);
    }

    #[test]
    fn simultaneous_process_handles_share_one_limit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("budget.json");
        SharedDiscoveryBudget::open(&path).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(12));
        let handles: Vec<_> = (0..12)
            .map(|_| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let ledger = SharedDiscoveryBudget::open(path).unwrap();
                    barrier.wait();
                    ledger.reserve("classify", "jev", 1_000_000).is_ok()
                })
            })
            .collect();
        assert_eq!(
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .filter(|ok| *ok)
                .count(),
            10
        );
        let summary = SharedDiscoveryBudget::open(path)
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(summary.charged_microusd, 10_000_000);
        assert_eq!(summary.remaining_microusd, 0);
    }

    #[test]
    fn crash_unknown_cost_and_cancellation_keep_reservations() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("budget.json");
        let ledger = SharedDiscoveryBudget::open(&path).unwrap();
        let id = ledger.reserve("selection", "model", 3_000_000).unwrap();
        ledger.mark_dispatched(id).unwrap();
        ledger.reconcile(id, None, Some("response-1")).unwrap();
        assert!(ledger.release_before_dispatch(id).is_err());
        assert!(ledger.mark_dispatched(id).is_err());
        drop(ledger);
        let ledger = SharedDiscoveryBudget::open(path).unwrap();
        assert_eq!(ledger.snapshot().unwrap().outstanding_microusd, 3_000_000);
        ledger.reconcile(id, Some(123), Some("response-1")).unwrap();
        ledger.reconcile(id, Some(123), Some("response-1")).unwrap();
        assert!(ledger.reconcile(id, Some(124), None).is_err());
        assert_eq!(ledger.snapshot().unwrap().charged_microusd, 123);
    }

    #[test]
    fn terminal_stop_survives_restart_and_cost_overrun_is_charged() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("budget.json");
        let ledger = SharedDiscoveryBudget::open(&path).unwrap();
        let id = ledger.reserve("classify", "jev", 2).unwrap();
        ledger.mark_dispatched(id).unwrap();
        ledger.reconcile(id, Some(3), None).unwrap();
        let ledger = SharedDiscoveryBudget::open(path).unwrap();
        assert_eq!(ledger.snapshot().unwrap().settled_microusd, 3);
        assert!(ledger.reserve("classify", "jev", 1).is_err());
        assert_eq!(usd_to_microusd(0.000000001).unwrap(), 1);
        assert!(usd_to_microusd(f64::NAN).is_err());
        assert!(usd_to_microusd(-0.1).is_err());
        let directory = tempfile::tempdir().unwrap();
        let ledger =
            SharedDiscoveryBudget::open(directory.path().join("budget.json"))
                .unwrap();
        let id = ledger.reserve("selection", "model", 100).unwrap();
        assert!(ledger.reconcile(id, Some(0), None).is_err());
        ledger.release_before_dispatch(id).unwrap();
        assert!(ledger.mark_dispatched(id).is_err());
    }
}
