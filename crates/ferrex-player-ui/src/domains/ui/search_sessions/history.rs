//! User-visible history is independent of operation recovery. Immutable
//! checkpoints become visible only after an atomic index publication.
use super::Checkpoint;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use uuid::Uuid;
const MAX_BYTES: u64 = 16 * 1024 * 1024;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Summary {
    pub id: Uuid,
    pub title: String,
    pub discover: bool,
    pub updated_at: i64,
    checkpoint: String,
    revision: u64,
}
#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    version: u32,
    sequence: u64,
    cleared_at: u64,
    entries: BTreeMap<Uuid, Summary>,
    deleted: BTreeSet<Uuid>,
}
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
    index: Arc<Mutex<Index>>,
    next: Arc<AtomicU64>,
    active: Arc<AtomicBool>,
}
impl Store {
    pub async fn open(
        server: String,
        owner: Uuid,
        server_id: Uuid,
    ) -> Result<Self, String> {
        tokio::task::spawn_blocking(move || {
            let dirs =
                directories::ProjectDirs::from("", "ferrex", "ferrex-player")
                    .ok_or("Could not locate history storage.")?;
            let endpoint = format!("{:x}", Sha256::digest(server.as_bytes()));
            Self::at(
                dirs.state_dir()
                    .unwrap_or(dirs.data_local_dir())
                    .join("search-history")
                    .join(format!("{}-{server_id}-{owner}", &endpoint[..16])),
            )
        })
        .await
        .map_err(|_| "History loading was interrupted.".to_owned())?
    }
    pub(super) fn at(root: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&root)
            .map_err(|_| "Could not create history storage.")?;
        let meta = fs::symlink_metadata(&root)
            .map_err(|_| "Could not inspect history storage.")?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err("History storage must be a private directory.".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            if meta.uid() != unsafe { libc::geteuid() } {
                return Err(
                    "History storage belongs to another account.".into()
                );
            }
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700))
                .map_err(|_| "Could not protect history storage.")?;
        }
        let index=match read(&root.join("index.json"))? {Some(bytes)=>serde_json::from_slice::<Index>(&bytes).map_err(|_|"Saved history could not be read. Existing data was preserved.")?,None=>Index {version:1,..Default::default()}};
        if index.version != 1 {
            return Err("This history version is not supported. Existing data was preserved.".into());
        }
        if index.entries.iter().any(|(id, entry)| {
            *id != entry.id || !valid_name(*id, &entry.checkpoint)
        }) {
            return Err(
                "History contains an invalid checkpoint reference.".into()
            );
        }
        let next = index
            .sequence
            .checked_add(1)
            .ok_or("History sequence exhausted.")?;
        Ok(Self {
            root,
            index: Arc::new(Mutex::new(index)),
            next: Arc::new(AtomicU64::new(next)),
            active: Arc::new(AtomicBool::new(true)),
        })
    }
    pub fn invalidate(&self) {
        self.active.store(false, Ordering::Release);
    }
    pub fn ticket(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }
    pub fn summaries(&self) -> Vec<Summary> {
        let mut rows = self
            .index
            .lock()
            .unwrap()
            .entries
            .values()
            .cloned()
            .collect::<Vec<_>>();
        rows.sort_by_key(|r| std::cmp::Reverse((r.updated_at, r.id)));
        rows
    }
    pub async fn save(
        &self,
        ticket: u64,
        record: Checkpoint,
    ) -> Result<bool, String> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.save_blocking(ticket, record))
            .await
            .map_err(|_| "History saving was interrupted.".to_owned())?
    }
    fn save_blocking(
        &self,
        ticket: u64,
        record: Checkpoint,
    ) -> Result<bool, String> {
        let mut index = self.index.lock().unwrap();
        if !self.active.load(Ordering::Acquire) {
            return Err(
                "History storage needs to be reopened before saving.".into()
            );
        }
        if ticket <= index.cleared_at
            || index.deleted.contains(&record.id)
            || index
                .entries
                .get(&record.id)
                .is_some_and(|e| e.revision >= ticket)
        {
            return Ok(false);
        }
        let bytes = serde_json::to_vec(&record)
            .map_err(|_| "Could not encode history.")?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("This exploration exceeds the history storage limit. Existing history was preserved.".into());
        }
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let name = format!("{}-{digest}.json", record.id);
        let path = self.root.join(&name);
        atomic_write(&path, &bytes)?;
        let old = index.entries.insert(
            record.id,
            Summary {
                id: record.id,
                title: record.search.query.clone(),
                discover: record.journal.is_some(),
                updated_at: record.updated_at,
                checkpoint: name.clone(),
                revision: ticket,
            },
        );
        index.sequence = index.sequence.max(ticket);
        // A directory fsync can fail after rename. Preserve both checkpoints
        // and stop this writer instead of rolling memory back over a possibly
        // committed index or deleting a checkpoint that the index references.
        if let Err(e) = self.publish(&index) {
            self.invalidate();
            return Err(e);
        }
        if let Some(old) = old.filter(|o| o.checkpoint != name) {
            let _ = fs::remove_file(self.root.join(old.checkpoint));
        }
        Ok(true)
    }
    pub async fn load(&self, id: Uuid) -> Result<Checkpoint, String> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let index = this.index.lock().unwrap();
            if !this.active.load(Ordering::Acquire) {
                return Err("History access changed.".into());
            }
            let entry = index
                .entries
                .get(&id)
                .ok_or("This history entry was removed.")?;
            let name = &entry.checkpoint;
            if !name.starts_with(&format!("{id}-"))
                || name.contains('/')
                || name.contains('\\')
            {
                return Err("Invalid history checkpoint reference.".into());
            }
            let bytes = read(&this.root.join(name))?
                .ok_or("This history entry is unavailable.")?;
            let digest = format!("{:x}", Sha256::digest(&bytes));
            if name != &format!("{id}-{digest}.json") {
                return Err("This history entry changed unexpectedly.".into());
            }
            let checkpoint: Checkpoint = serde_json::from_slice(&bytes)
                .map_err(|_| "This history entry could not be read.")?;
            if checkpoint.version != 1 || checkpoint.id != id {
                return Err("This history entry is incompatible.".into());
            }
            Ok(checkpoint)
        })
        .await
        .map_err(|_| "History loading was interrupted.".to_owned())?
    }
    /// Freeze the clear cutoff when the command is made, before its future is
    /// polled. Searches started afterward survive a delayed clear publication.
    pub fn remove(
        &self,
        ids: Vec<Uuid>,
        clear: bool,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send + 'static
    {
        let this = self.clone();
        let ticket = self.ticket();
        let ids = if clear {
            ids.into_iter()
                .chain(self.index.lock().unwrap().entries.keys().copied())
                .collect::<BTreeSet<_>>()
        } else {
            ids.into_iter().collect()
        };
        async move {
            tokio::task::spawn_blocking(move || {
                let mut index = this.index.lock().unwrap();
                if !this.active.load(Ordering::Acquire) {
                    return Err("History access changed.".into());
                }
                let mut removed = vec![];
                for id in ids {
                    index.deleted.insert(id);
                    if let Some(entry) = index.entries.remove(&id) {
                        removed.push(entry.checkpoint);
                    }
                }
                if clear {
                    index.cleared_at = index.cleared_at.max(ticket);
                }
                index.sequence = index.sequence.max(ticket);
                if let Err(error) = this.publish(&index) {
                    this.invalidate();
                    return Err(error);
                }
                for name in removed {
                    let _ = fs::remove_file(this.root.join(name));
                }
                Ok(())
            })
            .await
            .map_err(|_| "History removal was interrupted.".to_owned())?
        }
    }
    fn publish(&self, index: &Index) -> Result<(), String> {
        let bytes = serde_json::to_vec(index)
            .map_err(|_| "Could not encode history index.")?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("History storage is full. Existing entries were preserved; remove entries to make room.".into());
        }
        atomic_write(&self.root.join("index.json"), &bytes)
    }
}
fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Could not read private history storage.".into()),
    };
    let meta = file
        .metadata()
        .map_err(|_| "Could not inspect history storage.")?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err("Invalid history storage file.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
        {
            return Err("History needs private device storage.".into());
        }
    }
    let mut bytes = vec![];
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read history.")?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("History file exceeds its storage limit.".into());
    }
    Ok(Some(bytes))
}
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temporary = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temporary)
            .map_err(|_| "Could not save history.")?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| "Could not finish saving history.")?;
        fs::rename(&temporary, path)
            .map_err(|_| "Could not publish history.")?;
        File::open(path.parent().unwrap())
            .and_then(|f| f.sync_all())
            .map_err(|_| "Could not finish publishing history.")?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn valid_name(id: Uuid, name: &str) -> bool {
    name.strip_prefix(&format!("{id}-"))
        .and_then(|s| s.strip_suffix(".json"))
        .is_some_and(|s| {
            s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
        })
}
