//! All filesystem handles and writer serialization live on this worker thread.
use super::*;
use ferrex_player_api::history::{
    HistoryError, HistorySession, PreparedHistoryMutation,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
};
use tokio::sync::oneshot;

const QUEUE: usize = 8;
const GRANTED: u64 = 1;
const REVOKED: u64 = 2;
#[derive(Debug)]
struct Lease {
    incarnation: Uuid,
    gate: AtomicU64,
    observed_epoch: AtomicI64,
}
impl Lease {
    fn active(&self) -> bool {
        self.gate.load(Ordering::SeqCst) & REVOKED == 0
    }
    fn revoke(&self) {
        self.gate.fetch_or(REVOKED, Ordering::SeqCst);
    }
    fn published(&self, sequence: u64) {
        let _ =
            self.gate
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |old| {
                    Some((sequence << 2) | (old & 3))
                });
    }
}
#[derive(Clone, Debug)]
pub struct StoreHandle {
    sender: SyncSender<Request>,
    lease: Arc<Lease>,
    scope: Scope,
}
#[derive(Debug)]
struct Request {
    transition: Transition,
    reply: oneshot::Sender<Result<Completion, StoreError>>,
}
#[derive(Debug)]
pub struct RejectedSubmission {
    pub error: StoreError,
    pub transition: Transition,
}
#[derive(Debug)]
pub struct Pending {
    receiver: oneshot::Receiver<Result<Completion, StoreError>>,
}
impl Pending {
    pub async fn finish(self) -> Result<Completion, StoreError> {
        self.receiver.await.map_err(|_| StoreError::Closed)?
    }
}
/// Data only, not permission to apply it to the UI. Check ContentTaskAuthority too.
#[derive(Debug, Clone)]
pub struct Completion {
    pub incarnation: Uuid,
    pub(super) snapshot: Arc<Snapshot>,
    lease: Arc<Lease>,
    begin: Option<Uuid>,
    consumed: Arc<AtomicBool>,
}
impl Completion {
    /// Read-only committed state; callers cannot replace the dispatch witness.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn is_current(&self, handle: &StoreHandle) -> bool {
        Arc::ptr_eq(&self.lease, &handle.lease)
            && self.lease.active()
            && self.snapshot.sequence
                == self.lease.gate.load(Ordering::SeqCst) >> 2
    }
}
/// A grant linearized before revocation remains an old-scope in-flight effect.
/// Dropping it never marks its durable command rejected or acknowledged.
pub struct DispatchGrant {
    session: HistorySession,
    command: PreparedHistoryMutation,
    lease: Arc<Lease>,
}
impl std::fmt::Debug for DispatchGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistoryDispatchGrant")
            .field("incarnation", &self.lease.incarnation)
            .finish_non_exhaustive()
    }
}
impl DispatchGrant {
    pub async fn execute(
        self,
    ) -> Result<HistoryMutationResponse, HistoryError> {
        self.session.execute(&self.command).await
    }
}
impl Drop for DispatchGrant {
    fn drop(&mut self) {
        let _ = self.lease.gate.fetch_update(
            Ordering::SeqCst,
            Ordering::SeqCst,
            |old| {
                if old & REVOKED == 0 && old & GRANTED != 0 {
                    Some(old & !GRANTED)
                } else {
                    None
                }
            },
        );
    }
}
impl StoreHandle {
    /// No filesystem work or waiting on an IO lock. In-flight IO may finish only
    /// in this immutable old namespace; results remain fenced by this lease.
    pub fn revoke(&self) {
        self.lease.revoke();
    }
    pub fn incarnation(&self) -> Uuid {
        self.lease.incarnation
    }
    pub fn try_submit(
        &self,
        transition: Transition,
    ) -> Result<Pending, RejectedSubmission> {
        if !self.lease.active() {
            return Err(RejectedSubmission {
                error: StoreError::Revoked,
                transition,
            });
        }
        let (reply, receiver) = oneshot::channel();
        match self.sender.try_send(Request { transition, reply }) {
            Ok(()) => Ok(Pending { receiver }),
            Err(e) => {
                let (error, r) = match e {
                    TrySendError::Full(r) => (StoreError::QueueFull, r),
                    TrySendError::Disconnected(r) => (StoreError::Closed, r),
                };
                Err(RejectedSubmission {
                    error,
                    transition: r.transition,
                })
            }
        }
    }
    /// Call only with a freshly requalified H1 session. Cached remote observations
    /// do not unlock dispatch after restart: an Observe transition is required.
    pub fn try_grant(
        &self,
        completion: &Completion,
        id: Uuid,
        session: &HistorySession,
    ) -> Result<DispatchGrant, StoreError> {
        if !completion.is_current(self)
            || Scope::from(session.scope()) != self.scope
        {
            return Err(StoreError::Revoked);
        }
        let entry = completion
            .snapshot
            .outbox
            .get(&id)
            .ok_or(StoreError::Invalid)?;
        let metadata =
            entry.command.metadata().map_err(|_| StoreError::Invalid)?;
        if entry.state != OutboxState::InFlight
            || self.lease.observed_epoch.load(Ordering::SeqCst)
                != metadata.epoch
        {
            return Err(StoreError::EpochUnqualified);
        }
        let command = session
            .restore_command(&entry.command)
            .map_err(|_| StoreError::Revoked)?;
        if completion.begin != Some(id)
            || completion.consumed.swap(true, Ordering::SeqCst)
        {
            return Err(StoreError::Conflict);
        }
        let expected = completion.snapshot.sequence << 2;
        self.lease
            .gate
            .compare_exchange(
                expected,
                expected | GRANTED,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .map_err(|_| StoreError::Revoked)?;
        Ok(DispatchGrant {
            session: session.clone(),
            command,
            lease: self.lease.clone(),
        })
    }
    /// The future performs no disk IO itself. Dropping the last handle closes
    /// the channel; worker teardown/file unlock remains on the worker thread.
    pub async fn open(
        base: PathBuf,
        scope: Scope,
    ) -> Result<(Self, Completion), StoreError> {
        Self::open_with(base, scope, Hooks::default()).await
    }
    async fn open_with(
        base: PathBuf,
        scope: Scope,
        hooks: Hooks,
    ) -> Result<(Self, Completion), StoreError> {
        if !scope.valid() {
            return Err(StoreError::Invalid);
        }
        let lease = Arc::new(Lease {
            incarnation: Uuid::new_v4(),
            gate: AtomicU64::new(0),
            observed_epoch: AtomicI64::new(0),
        });
        let (sender, receiver) = mpsc::sync_channel::<Request>(QUEUE);
        let (ready, opened) = oneshot::channel();
        let worker_lease = lease.clone();
        let worker_scope = scope.clone();
        std::thread::Builder::new()
            .name("history-io".into())
            .spawn(move || {
                let mut writer = match Writer::open(base, worker_scope, &hooks)
                {
                    Ok(w) => w,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                worker_lease.published(writer.snapshot.sequence);
                let first = Completion {
                    incarnation: worker_lease.incarnation,
                    snapshot: writer.snapshot.clone(),
                    lease: worker_lease.clone(),
                    begin: None,
                    consumed: Arc::new(AtomicBool::new(false)),
                };
                if ready.send(Ok(first)).is_err() {
                    return;
                }
                while let Ok(request) = receiver.recv() {
                    if !worker_lease.active() {
                        let _ = request.reply.send(Err(StoreError::Revoked));
                        continue;
                    }
                    let result =
                        if matches!(request.transition, Transition::Read) {
                            Ok(writer.snapshot.clone())
                        } else {
                            writer.commit(&request.transition, &hooks)
                        };
                    match result {
                        Ok(snapshot) => {
                            let begin = match &request.transition {
                                Transition::Begin(id) => Some(*id),
                                _ => None,
                            };
                            if let Transition::Observe(r) = request.transition {
                                worker_lease
                                    .observed_epoch
                                    .store(r.epoch, Ordering::SeqCst);
                            }
                            worker_lease.published(snapshot.sequence);
                            let _ = request.reply.send(Ok(Completion {
                                incarnation: worker_lease.incarnation,
                                snapshot,
                                lease: worker_lease.clone(),
                                begin,
                                consumed: Arc::new(AtomicBool::new(false)),
                            }));
                        }
                        Err(e) => {
                            if matches!(
                                e,
                                StoreError::Io | StoreError::AmbiguousCommit
                            ) {
                                worker_lease.revoke();
                            }
                            let _ = request.reply.send(Err(e));
                        }
                    }
                }
            })
            .map_err(|_| StoreError::Io)?;
        let first = opened.await.map_err(|_| StoreError::Closed)??;
        Ok((
            Self {
                sender,
                lease,
                scope,
            },
            first,
        ))
    }
}
#[derive(Default)]
struct Hooks {
    #[cfg(test)]
    callback:
        Option<Arc<dyn Fn(Point) -> Result<(), StoreError> + Send + Sync>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Point {
    BeforeWrite,
    BeforeRename,
    AfterRename,
}
impl Hooks {
    fn hit(&self, point: Point) -> Result<(), StoreError> {
        #[cfg(test)]
        if let Some(callback) = &self.callback {
            return callback(point);
        }
        let _ = point;
        Ok(())
    }
}
struct Writer {
    root: PathBuf,
    _lock: File,
    snapshot: Arc<Snapshot>,
}
impl Writer {
    fn open(
        base: PathBuf,
        scope: Scope,
        hooks: &Hooks,
    ) -> Result<Self, StoreError> {
        private_dir(&base)?;
        let digest = format!("{:x}", Sha256::digest(scope.origin.as_bytes()));
        let mut root = base;
        for part in [
            "v1".to_owned(),
            digest,
            scope.server_id.to_string(),
            scope.account_id.to_string(),
        ] {
            root = root.join(part);
            private_dir(&root)?;
        }
        let lock = private_open(&root.join("writer.lock"), true)?;
        lock.try_lock().map_err(|_| StoreError::Locked)?;
        let path = root.join("state.json");
        let snapshot = match private_read(&path)? {
            Some(bytes) => {
                let mut s: Snapshot = serde_json::from_slice(&bytes)
                    .map_err(|_| StoreError::Invalid)?;
                let upgrade = s.version == 1;
                if upgrade {
                    // v1 cannot smuggle v2 fields into an otherwise valid document.
                    if !s.qualified.is_empty()
                        || !s.recorded.is_empty()
                        || !s.import_fences.is_empty()
                        || s.remote_index.is_some()
                        || !s.migration_cursors.is_empty()
                    {
                        return Err(StoreError::Invalid);
                    }
                    s.version = 2;
                }
                s.validate()?;
                if s.scope != scope {
                    return Err(StoreError::Invalid);
                }
                if upgrade {
                    publish(&root, &s, hooks)?;
                }
                s
            }
            None => {
                let s = Snapshot::empty(scope);
                publish(&root, &s, hooks)?;
                s
            }
        };
        cleanup_owned_temps(&root)?;
        Ok(Self {
            root,
            _lock: lock,
            snapshot: Arc::new(snapshot),
        })
    }
    fn commit(
        &mut self,
        t: &Transition,
        hooks: &Hooks,
    ) -> Result<Arc<Snapshot>, StoreError> {
        let mut next = (*self.snapshot).clone();
        next.apply(t)?;
        publish(&self.root, &next, hooks)?;
        self.snapshot = Arc::new(next);
        Ok(self.snapshot.clone())
    }
}
fn private_dir(path: &Path) -> Result<(), StoreError> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(StoreError::Io),
    }
    let meta = fs::symlink_metadata(path).map_err(|_| StoreError::Io)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(StoreError::Invalid);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if meta.uid() != unsafe { libc::geteuid() } {
            return Err(StoreError::Invalid);
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| StoreError::Io)?;
    }
    Ok(())
}
fn private_open(path: &Path, create: bool) -> Result<File, StoreError> {
    let mut options = OpenOptions::new();
    options.read(true).write(create).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| StoreError::Io)?;
    check_file(&file)?;
    Ok(file)
}
fn check_file(file: &File) -> Result<(), StoreError> {
    let meta = file.metadata().map_err(|_| StoreError::Io)?;
    if !meta.is_file() || meta.len() > MAX_STATE_BYTES as u64 {
        return Err(StoreError::Invalid);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
        {
            return Err(StoreError::Invalid);
        }
    }
    Ok(())
}
fn private_read(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(StoreError::Io),
        _ => {}
    }
    let file = private_open(path, false)?;
    let mut bytes = vec![];
    file.take(MAX_STATE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| StoreError::Io)?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err(StoreError::Limit);
    }
    Ok(Some(bytes))
}
fn publish(
    root: &Path,
    snapshot: &Snapshot,
    hooks: &Hooks,
) -> Result<(), StoreError> {
    snapshot.validate()?;
    let bytes =
        serde_json::to_vec(snapshot).map_err(|_| StoreError::Invalid)?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err(StoreError::Limit);
    }
    hooks.hit(Point::BeforeWrite)?;
    cleanup_owned_temps(root)?;
    let temporary = root.join(format!("state-{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options.open(&temporary).map_err(|_| StoreError::Io)?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| StoreError::Io)?;
        hooks.hit(Point::BeforeRename)?;
        fs::rename(&temporary, root.join("state.json"))
            .map_err(|_| StoreError::AmbiguousCommit)?;
        hooks
            .hit(Point::AfterRename)
            .map_err(|_| StoreError::AmbiguousCommit)?;
        super::super::history::finish_publication(&file, root)
            .map_err(|_| StoreError::AmbiguousCommit)?;
        Ok(())
    })();
    if result.is_err() {
        // Only our unique temp name, never state.json. After rename it is absent;
        // failure remains ambiguous even if temp cleanup succeeds.
        match fs::remove_file(&temporary) {
            Ok(()) => {
                #[cfg(not(windows))]
                let _ = File::open(root).and_then(|f| f.sync_all());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {} // Next locked open must clean it before another write.
        }
    }
    result
}
/// Bounded recovery under the writer lock. No promotion of orphan snapshots and
/// no deletion of unknown names, symlinks, shared files or the committed state.
fn cleanup_owned_temps(root: &Path) -> Result<(), StoreError> {
    let mut removed = 0;
    let mut result = Ok(());
    for (visited, entry) in
        fs::read_dir(root).map_err(|_| StoreError::Io)?.enumerate()
    {
        if visited >= 128 || removed >= 64 {
            result = Err(StoreError::Limit);
            break;
        }
        let entry = entry.map_err(|_| StoreError::Io)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(id) = name
            .strip_prefix("state-")
            .and_then(|n| n.strip_suffix(".tmp"))
        else {
            continue;
        };
        if Uuid::parse_str(id).ok().is_none_or(|u| u.to_string() != id) {
            continue;
        }
        if !entry.file_type().map_err(|_| StoreError::Io)?.is_file() {
            return Err(StoreError::Invalid);
        }
        // Verify private owner/mode/link count and size before unlinking.
        drop(private_open(&entry.path(), false)?);
        fs::remove_file(entry.path()).map_err(|_| StoreError::Io)?;
        removed += 1;
    }
    #[cfg(not(windows))]
    if removed > 0 {
        File::open(root)
            .and_then(|f| f.sync_all())
            .map_err(|_| StoreError::Io)?;
    }
    result
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;
    pub async fn open(
        base: PathBuf,
        scope: Scope,
        callback: impl Fn(Point) -> Result<(), StoreError> + Send + Sync + 'static,
    ) -> Result<(StoreHandle, Completion), StoreError> {
        StoreHandle::open_with(
            base,
            scope,
            Hooks {
                callback: Some(Arc::new(callback)),
            },
        )
        .await
    }
    pub(crate) use super::Point;
}
