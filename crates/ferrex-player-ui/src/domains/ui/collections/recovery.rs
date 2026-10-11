//! Private collection-write journal. Contains no draft/view state or credentials.
use ferrex_player_api::collection_authoring::{
    CollectionAuthoringReceipt, StoredAuthoringWrite,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;
const MAX_RECORD: u64 = 6 * 1024 * 1024;
const MAX_TOTAL: u64 = 16 * 1024 * 1024;
const MAX_RECORDS: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub origin: String,
    pub server: Uuid,
    pub account: Uuid,
}
impl Scope {
    pub fn of(intent: &StoredAuthoringWrite) -> Self {
        Self {
            origin: intent.origin().into(),
            server: intent.server_id(),
            account: intent.account_id(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum Phase {
    Prepared,
    Dispatching,
    Acknowledged { receipt: CollectionAuthoringReceipt },
    Rejected { reason: String },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    version: u16,
    pub intent: StoredAuthoringWrite,
    integrity: String,
    #[serde(default)]
    created_in: Uuid,
    #[serde(default)]
    record_id: Uuid,
    generation: u64,
    pub phase: Phase,
}
#[derive(Debug, Clone)]
pub struct Ticket {
    record_id: Uuid,
    operation: Uuid,
    incarnation: Uuid,
    generation: u64,
}
#[derive(Debug)]
struct Inner {
    directory: PathBuf,
    scope: Scope,
    incarnation: Uuid,
    _lock: File,
    writer: Mutex<()>,
    #[cfg(test)]
    fail_before_publish: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    fail_after_rename: std::sync::atomic::AtomicBool,
}
#[derive(Debug, Clone)]
pub struct Journal(Arc<Inner>);
fn error() -> String {
    "Could not safely save or read this collection operation. No retry was sent.".into()
}
fn digest(intent: &StoredAuthoringWrite) -> Result<String, String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(intent).map_err(|_| error())?)
    ))
}
fn private_directory(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|_| error())?;
    if fs::symlink_metadata(path)
        .map_err(|_| error())?
        .file_type()
        .is_symlink()
    {
        return Err(error());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| error())?;
    }
    // Persist every newly-created ancestor entry before a later record can
    // authorize network dispatch. Syncing only the leaf misses mkdir durability.
    for directory in path.ancestors() {
        if !directory.as_os_str().is_empty() {
            File::open(directory)
                .and_then(|dir| dir.sync_all())
                .map_err(|_| error())?;
        }
    }
    Ok(())
}
fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}
impl Journal {
    /// Run filesystem methods on a blocking worker, never the UI thread.
    pub fn open(scope: Scope) -> Result<Self, String> {
        let dirs =
            directories::ProjectDirs::from("", "ferrex", "ferrex-player")
                .ok_or_else(error)?;
        Self::at(
            dirs.state_dir()
                .unwrap_or(dirs.data_local_dir())
                .join("collection-operations"),
            scope,
        )
    }
    pub(crate) fn at(root: PathBuf, scope: Scope) -> Result<Self, String> {
        if scope.server.is_nil()
            || scope.account.is_nil()
            || scope.origin.is_empty()
        {
            return Err(error());
        }
        private_directory(&root)?;
        let key = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&scope).map_err(|_| error())?)
        );
        let directory = root.join(key);
        private_directory(&directory)?;
        let lock_path = directory.join("writer.lock");
        let lock = match private_options().open(&lock_path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if !fs::symlink_metadata(&lock_path)
                    .map_err(|_| error())?
                    .file_type()
                    .is_file()
                {
                    return Err(error());
                }
                OpenOptions::new()
                    .write(true)
                    .open(lock_path)
                    .map_err(|_| error())?
            }
            Err(_) => return Err(error()),
        };
        lock.try_lock().map_err(|_| "Another collection operation is using recovery storage. Try again when it finishes.".to_owned())?;
        Ok(Self(Arc::new(Inner {
            directory,
            scope,
            incarnation: Uuid::new_v4(),
            _lock: lock,
            writer: Mutex::new(()),
            #[cfg(test)]
            fail_before_publish: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            fail_after_rename: std::sync::atomic::AtomicBool::new(false),
        })))
    }
    pub fn records(&self) -> Result<Vec<Record>, String> {
        let _guard = self.0.writer.lock().map_err(|_| error())?;
        self.read_all()
    }
    fn read_all(&self) -> Result<Vec<Record>, String> {
        let mut records = vec![];
        let mut bytes = 0;
        for entry in fs::read_dir(&self.0.directory).map_err(|_| error())? {
            let entry = entry.map_err(|_| error())?;
            if entry.path().extension().is_some_and(|ext| ext == "json") {
                let meta = entry.metadata().map_err(|_| error())?;
                bytes += meta.len();
                if records.len() >= MAX_RECORDS || bytes > MAX_TOTAL {
                    return Err(error());
                }
                let record = self.read(&entry.path())?;
                if entry.file_name().to_str()
                    != Some(&format!("{}.json", record.intent.operation_id()))
                {
                    return Err(error());
                }
                records.push(record);
            }
        }
        Ok(records)
    }
    fn read(&self, path: &Path) -> Result<Record, String> {
        let meta = fs::symlink_metadata(path).map_err(|_| error())?;
        if !meta.file_type().is_file() || meta.len() > MAX_RECORD {
            return Err(error());
        }
        let mut bytes = vec![];
        File::open(path)
            .map_err(|_| error())?
            .take(MAX_RECORD + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| error())?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(error());
        }
        let record: Record =
            serde_json::from_slice(&bytes).map_err(|_| error())?;
        record.intent.validate().map_err(|_| error())?;
        if record.version != 1
            || Scope::of(&record.intent) != self.0.scope
            || digest(&record.intent)? != record.integrity
        {
            return Err(error());
        }
        if let Phase::Acknowledged { receipt } = &record.phase {
            record
                .intent
                .validate_receipt(
                    receipt,
                    ferrex_player_api::history::Delivery::ReadOnly,
                )
                .map_err(|_| error())?;
        }
        Ok(record)
    }
    fn path(&self, operation: Uuid) -> PathBuf {
        self.0.directory.join(format!("{operation}.json"))
    }
    fn write(&self, record: &Record) -> Result<(), String> {
        let bytes = serde_json::to_vec(record).map_err(|_| error())?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(error());
        }
        let tmp = self.0.directory.join(format!(".{}.tmp", Uuid::new_v4()));
        let result = (|| {
            let mut file = private_options().open(&tmp).map_err(|_| error())?;
            file.write_all(&bytes)
                .and_then(|_| file.sync_all())
                .map_err(|_| error())?;
            #[cfg(test)]
            if self
                .0
                .fail_before_publish
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(error());
            }
            fs::rename(&tmp, self.path(record.intent.operation_id()))
                .map_err(|_| error())?;
            #[cfg(test)]
            if self
                .0
                .fail_after_rename
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(error());
            }
            File::open(&self.0.directory)
                .and_then(|dir| dir.sync_all())
                .map_err(|_| error())?;
            Ok(())
        })();
        let _ = fs::remove_file(tmp);
        result
    }
    /// New intent only; an existing operation can never acquire a new payload.
    pub fn prepare(
        &self,
        intent: StoredAuthoringWrite,
    ) -> Result<Ticket, String> {
        let _guard = self.0.writer.lock().map_err(|_| error())?;
        intent.validate().map_err(|_| error())?;
        if Scope::of(&intent) != self.0.scope {
            return Err(error());
        }
        let mut records = self.read_all()?;
        if records
            .iter()
            .any(|r| r.intent.operation_id() == intent.operation_id())
        {
            return Err("This operation already exists or recovery storage is full. Check its result before continuing.".into());
        }
        let record = Record {
            version: 1,
            integrity: digest(&intent)?,
            created_in: self.0.incarnation,
            record_id: Uuid::new_v4(),
            intent,
            generation: 0,
            phase: Phase::Prepared,
        };
        let incoming =
            serde_json::to_vec(&record).map_err(|_| error())?.len() as u64;
        // Retire only known terminal records or pre-dispatch records left by a
        // previous exclusive writer. Active and uncertain operations survive.
        records.sort_by_key(|r| {
            fs::metadata(self.path(r.intent.operation_id()))
                .and_then(|m| m.modified())
                .ok()
        });
        let mut total = records
            .iter()
            .map(|r| {
                serde_json::to_vec(r)
                    .map(|b| b.len() as u64)
                    .unwrap_or(MAX_TOTAL)
            })
            .sum::<u64>();
        let mut removed = false;
        while records.len() >= MAX_RECORDS || total + incoming > MAX_TOTAL {
            let Some(index) = records.iter().position(|r| {
                matches!(
                    r.phase,
                    Phase::Acknowledged { .. } | Phase::Rejected { .. }
                ) || (matches!(r.phase, Phase::Prepared)
                    && r.created_in != self.0.incarnation)
            }) else {
                if removed {
                    File::open(&self.0.directory)
                        .and_then(|dir| dir.sync_all())
                        .map_err(|_| error())?;
                }
                return Err("Recovery storage contains too many unresolved Saves. Check their results before another Save.".into());
            };
            let retired = records.remove(index);
            fs::remove_file(self.path(retired.intent.operation_id()))
                .map_err(|_| error())?;
            total -=
                serde_json::to_vec(&retired).map_err(|_| error())?.len() as u64;
            removed = true;
        }
        if removed {
            File::open(&self.0.directory)
                .and_then(|dir| dir.sync_all())
                .map_err(|_| error())?;
        }
        self.write(&record)?;
        Ok(Ticket {
            record_id: record.record_id,
            operation: record.intent.operation_id(),
            incarnation: self.0.incarnation,
            generation: 0,
        })
    }
    pub fn ticket(&self, operation: Uuid) -> Result<Ticket, String> {
        let _guard = self.0.writer.lock().map_err(|_| error())?;
        let record = self.read(&self.path(operation))?;
        Ok(Ticket {
            record_id: record.record_id,
            operation,
            incarnation: self.0.incarnation,
            generation: record.generation,
        })
    }
    pub fn advance(
        &self,
        ticket: &Ticket,
        phase: Phase,
    ) -> Result<Ticket, String> {
        let _guard = self.0.writer.lock().map_err(|_| error())?;
        if ticket.incarnation != self.0.incarnation {
            return Err(error());
        }
        let mut record = self.read(&self.path(ticket.operation))?;
        if record.generation != ticket.generation
            || record.record_id != ticket.record_id
        {
            return Err(error());
        }
        let allowed = matches!(
            (&record.phase, &phase),
            (Phase::Prepared, Phase::Dispatching | Phase::Rejected { .. })
                | (
                    Phase::Dispatching,
                    Phase::Acknowledged { .. }
                        | Phase::Rejected { .. }
                        | Phase::Dispatching
                )
        );
        let reconcile = if let (
            Phase::Acknowledged { receipt: old },
            Phase::Acknowledged { receipt: new },
        ) = (&record.phase, &phase)
        {
            let mut old_body =
                serde_json::to_value(old).map_err(|_| error())?;
            let mut new_body =
                serde_json::to_value(new).map_err(|_| error())?;
            for field in ["available", "replayed"] {
                old_body.as_object_mut().ok_or_else(error)?.remove(field);
                new_body.as_object_mut().ok_or_else(error)?.remove(field);
            }
            old_body == new_body && (old.available || !new.available)
        } else {
            false
        };
        if !allowed && !reconcile {
            return Err(error());
        }
        if let Phase::Acknowledged { receipt } = &phase {
            record
                .intent
                .validate_receipt(
                    receipt,
                    ferrex_player_api::history::Delivery::ReadOnly,
                )
                .map_err(|_| error())?;
        }
        record.generation += 1;
        record.phase = phase;
        self.write(&record)?;
        Ok(Ticket {
            generation: record.generation,
            ..ticket.clone()
        })
    }
}
#[cfg(test)]
mod tests;
