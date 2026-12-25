pub(crate) mod source;
// User-visible history is independent of operation recovery. Immutable
// checkpoints become visible only after an atomic index publication.
use super::{Checkpoint, Workspace};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    pub discover: bool,
    /// Keep recovery reachable from Collections even after a restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<bool>,
    pub updated_at: i64,
    /// First local record time. Older indexes retain their last known timestamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<i64>,
    checkpoint: String,
    revision: u64,
}
impl Summary {
    pub fn pending(&self) -> bool {
        // Keep an unreadable old draft available for recovery.
        self.discover && self.pending.unwrap_or(true)
    }

    pub fn timestamp(&self) -> i64 {
        self.recorded_at.unwrap_or(self.updated_at)
    }

    pub fn label(&self) -> std::borrow::Cow<'_, str> {
        if let Some(name) = &self.display_name {
            return name.as_str().into();
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct DiscoveryIntent {
            original_intent: String,
            semantic_steering: Vec<SteeringLabel>,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum SteeringLabel {
            Typed(
                ferrex_core::api::types::semantic_discovery::DiscoverySteering,
            ),
            Legacy(String),
        }
        if self.discover
            && let Ok(prompt) =
                serde_json::from_str::<DiscoveryIntent>(&self.title)
            && !prompt.original_intent.trim().is_empty()
        {
            // Decode the historical envelope without rewriting its bytes.
            for steering in prompt.semantic_steering {
                match steering {
                    SteeringLabel::Typed(value) => drop(value),
                    SteeringLabel::Legacy(value) => drop(value),
                }
            }
            return prompt.original_intent.into();
        }
        self.title.as_str().into()
    }
}

/// Presentation only: use immutable submissions linked by typed session identity.
/// Never rewrite the source checkpoint or infer chronology from UUIDs or titles.
pub(super) fn present(
    mut rows: Vec<Summary>,
    snapshot: Option<&super::history_sync::Snapshot>,
) -> Vec<Summary> {
    if let Some(snapshot) = snapshot {
        let mut times = BTreeMap::<Uuid, i64>::new();
        for (id, identity) in &snapshot.recorded {
            if let Some(admission) = snapshot.admissions.get(id) {
                let timestamp = admission.recorded_at.timestamp_millis();
                times
                    .entry(identity.session_id)
                    .and_modify(|time| *time = (*time).min(timestamp))
                    .or_insert(timestamp);
            }
        }
        for row in &mut rows {
            if let Some(timestamp) = times.get(&row.id) {
                row.recorded_at = Some(*timestamp);
            }
        }
    }
    rows.sort_by_key(|row| std::cmp::Reverse((row.timestamp(), row.id)));
    rows
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    version: u32,
    sequence: u64,
    cleared_at: u64,
    #[serde(default)]
    drafts_cleared_at: u64,
    entries: BTreeMap<Uuid, Summary>,
    deleted: BTreeSet<Uuid>,
}
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
    index: Arc<Mutex<Index>>,
    source: Arc<source::LeaseState>,
    rows: Arc<Mutex<Vec<Summary>>>,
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
        let store = Self {
            root,
            source: Arc::new(source::LeaseState::new(index.sequence)),
            rows: Arc::default(),
            index: Arc::new(Mutex::new(index)),
            next: Arc::new(AtomicU64::new(next)),
            active: Arc::new(AtomicBool::new(true)),
        };
        {
            // Old indexes know the kind but omit the pending bit. Verify
            // just those draft checkpoints on the blocking store thread.
            // The next normal publication persists these flags.
            let mut index = store.index.lock().unwrap();
            for entry in index
                .entries
                .values_mut()
                .filter(|entry| entry.discover && entry.pending.is_none())
            {
                if let Ok(record) = store.read_entry(entry) {
                    entry.pending = Some(
                        record
                            .journal
                            .is_some_and(|journal| journal.pending.is_some()),
                    );
                }
            }
            *store.rows.lock().unwrap() = Self::rows(&index);
        }
        Ok(store)
    }
    pub fn invalidate(&self) {
        self.source.invalidate(u64::MAX);
        self.active.store(false, Ordering::Release);
    }
    pub fn ticket(&self) -> u64 {
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        self.source.invalidate(ticket);
        ticket
    }
    pub fn summaries(&self) -> Vec<Summary> {
        self.rows.lock().unwrap().clone()
    }
    fn rows(index: &Index) -> Vec<Summary> {
        let mut rows = index.entries.values().cloned().collect::<Vec<_>>();
        rows.sort_by_key(|r| std::cmp::Reverse((r.timestamp(), r.id)));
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
        let cutoff = if record.journal.is_some() {
            index.drafts_cleared_at
        } else {
            index.cleared_at
        };
        let pending = record
            .journal
            .as_ref()
            .is_some_and(|journal| journal.pending.is_some());
        if (ticket <= cutoff && !pending)
            || index.deleted.contains(&record.id)
            || index
                .entries
                .get(&record.id)
                .is_some_and(|e| e.revision >= ticket)
        {
            self.source.publish(ticket, index.sequence);
            return Ok(false);
        }
        self.source.invalidate(ticket);
        let bytes = serde_json::to_vec(&record)
            .map_err(|_| "Could not encode history.")?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("This draft is too large for history. Your other entries are safe.".into());
        }
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let name = format!("{}-{digest}.json", record.id);
        let path = self.root.join(&name);
        atomic_write(&path, &bytes)?;
        let recorded_at = index
            .entries
            .get(&record.id)
            .map(Summary::timestamp)
            .unwrap_or(record.updated_at);
        let display_name = index
            .entries
            .get(&record.id)
            .and_then(|entry| entry.display_name.clone());
        let old = index.entries.insert(
            record.id,
            Summary {
                id: record.id,
                title: record.search.query.clone(),
                display_name,
                discover: record.journal.is_some(),
                pending: Some(pending),
                updated_at: record.updated_at,
                recorded_at: Some(recorded_at),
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
        *self.rows.lock().unwrap() = Self::rows(&index);
        self.source.publish(ticket, index.sequence);
        if let Some(old) = old.filter(|o| o.checkpoint != name) {
            let _ = fs::remove_file(self.root.join(old.checkpoint));
        }
        Ok(true)
    }
    /// A label belongs to the local index, never to the submitted query or
    /// immutable checkpoint. Later cursor saves retain it under the same lock.
    pub async fn rename(&self, id: Uuid, name: String) -> Result<(), String> {
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 160 {
            return Err("Use a name between 1 and 160 characters.".into());
        }
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut index = this.index.lock().unwrap();
            if !this.active.load(Ordering::Acquire) {
                return Err("History access changed.".into());
            }
            let entry = index
                .entries
                .get_mut(&id)
                .ok_or("This history entry was removed.")?;
            entry.display_name = Some(name);
            let ticket = this.ticket();
            index.sequence = index.sequence.max(ticket);
            if let Err(error) = this.publish(&index) {
                this.invalidate();
                return Err(error);
            }
            *this.rows.lock().unwrap() = Self::rows(&index);
            this.source.publish(ticket, index.sequence);
            Ok(())
        })
        .await
        .map_err(|_| "History renaming was interrupted.".to_owned())?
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
            this.read_entry(entry)
        })
        .await
        .map_err(|_| "History loading was interrupted.".to_owned())?
    }
    /// Freeze the clear cutoff when the command is made, before its future is
    /// polled. Searches started afterward survive a delayed clear publication.
    pub fn remove(
        &self,
        ids: Vec<Uuid>,
        clear: Option<Workspace>,
        in_flight: BTreeSet<Uuid>,
    ) -> impl std::future::Future<Output = Result<Vec<Uuid>, String>> + Send + 'static
    {
        let this = self.clone();
        let ticket = self.ticket();
        let ids: BTreeSet<_> = ids.into_iter().collect();
        async move {
            tokio::task::spawn_blocking(move || {
                let mut index = this.index.lock().unwrap();
                if !this.active.load(Ordering::Acquire) {
                    return Err("History access changed.".into());
                }
                this.source.invalidate(ticket);
                let mut ids = ids;
                if let Some(workspace) = clear {
                    ids.extend(
                        index
                            .entries
                            .values()
                            .filter(|e| {
                                e.revision <= ticket
                                    && e.discover == workspace.builder()
                            })
                            .map(|e| e.id),
                    );
                }
                let mut removed = vec![];
                let mut cleared = vec![];
                for id in ids {
                    // Unfinished commands include unconfirmed collection writes.
                    // Never erase their only route back to status and recovery.
                    if in_flight.contains(&id)
                        || index.entries.get(&id).is_some_and(Summary::pending)
                    {
                        continue;
                    }
                    index.deleted.insert(id);
                    cleared.push(id);
                    if let Some(entry) = index.entries.remove(&id) {
                        removed.push(entry.checkpoint);
                    }
                }
                if let Some(workspace) = clear {
                    let cutoff = if workspace.builder() {
                        &mut index.drafts_cleared_at
                    } else {
                        &mut index.cleared_at
                    };
                    *cutoff = (*cutoff).max(ticket);
                }
                index.sequence = index.sequence.max(ticket);
                if let Err(error) = this.publish(&index) {
                    this.invalidate();
                    return Err(error);
                }
                *this.rows.lock().unwrap() = Self::rows(&index);
                this.source.publish(ticket, index.sequence);
                for name in removed {
                    let _ = fs::remove_file(this.root.join(name));
                }
                Ok(cleared)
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
// All three stores flush bytes before publishing. On Windows an ordinary
// read-only directory handle cannot be opened and flushed like a file.
// Keep the writable handle through rename and flush it again there.
#[cfg(windows)]
pub(crate) fn finish_publication(
    file: &File,
    _directory: &Path,
) -> std::io::Result<()> {
    file.sync_all()
}

#[cfg(not(windows))]
pub(crate) fn finish_publication(
    _file: &File,
    directory: &Path,
) -> std::io::Result<()> {
    File::open(directory)?.sync_all()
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
        finish_publication(&file, path.parent().unwrap())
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
