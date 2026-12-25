//! Filesystem watch provider for library actors.
//!
//! A thin wrapper around `notify` that debounces raw filesystem notifications
//! into batches and forwards them as `LibraryActorCommand::FsEvents` messages
//! through the scan orchestrator mailbox. Overflow conditions are surfaced
//! explicitly so the library actor can fall back to breadth-first rescans of the
//! affected subtree.

use crate::{
    database::traits::{FileWatchEvent, FileWatchEventType},
    domain::scan::orchestration::{
        FileSystemEvent, FileSystemEventKind, LibraryActorCommand,
        LibraryCommandExecutor, LibraryRootsId,
        config::{WatchConfig, WatchStrategy},
        scan_cursor::normalize_path,
    },
    error::{MediaError, Result},
    types::ids::LibraryId,
};

use std::collections::{HashMap, HashSet};
use std::env;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use notify::event::{
    AccessKind, AccessMode, EventKind, ModifyKind, RemoveKind, RenameMode,
};
use notify::{
    Config as NotifyConfig, Event, PollWatcher, RecommendedWatcher,
    RecursiveMode, Watcher,
};
use sha2::{Digest, Sha256};
use tokio::sync::{RwLock, mpsc};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::{Duration, MissedTickBehavior, interval};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, trace, warn};
use uuid::Uuid;

pub mod event_bus;
pub mod watcher;

pub use event_bus::{FileChangeEventBus, PostgresFileChangeEventBus};

// `watcher` currently holds the markdown design for the upcoming reimplementation that will unify
// realtime watchers, polling fallback, and the Postgres event bus. Once the design solidifies we
// will fold that module into this file and retire the legacy service below.

/// Version field stamped on emitted `FileSystemEvent`s.
pub const EVENT_VERSION: u16 = 1;

const FS_WATCH_CONSUMER_GROUP: &str = "fs-watch-service";

static PENDING_WATCH_IO: AtomicUsize = AtomicUsize::new(0);

/// Blocking watcher owners (initialization, active handles or teardown).
/// A nonzero value is not a completion receipt; process exit must bound the wait.
pub fn pending_watch_io() -> usize {
    PENDING_WATCH_IO.load(Ordering::SeqCst)
}

struct WatchIo;
impl WatchIo {
    fn track() -> Self {
        PENDING_WATCH_IO.fetch_add(1, Ordering::SeqCst);
        Self
    }
}
impl Drop for WatchIo {
    fn drop(&mut self) {
        PENDING_WATCH_IO.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Configuration knobs for watch processing.
#[derive(Clone, Debug)]
pub struct FsWatchConfig {
    /// Debounce window for coalescing rapid event bursts per library root.
    pub debounce_window: Duration,
    /// Maximum number of filesystem events bundled into a single flush.
    pub max_batch_events: usize,
    /// Native/poll/auto backend strategy for filesystem watches.
    pub strategy: WatchStrategy,
    /// Polling cadence for backends that cannot deliver native filesystem events.
    pub poll_interval: Duration,
    /// Maximum backoff for poll-oriented recovery loops.
    pub poll_backoff_max: Duration,
}

impl Default for FsWatchConfig {
    fn default() -> Self {
        Self {
            debounce_window: Duration::from_millis(250),
            max_batch_events: 1024,
            strategy: WatchStrategy::Auto,
            poll_interval: Duration::from_secs(30),
            poll_backoff_max: Duration::from_secs(5 * 60),
        }
    }
}

impl From<WatchConfig> for FsWatchConfig {
    fn from(cfg: WatchConfig) -> Self {
        Self {
            debounce_window: Duration::from_millis(
                cfg.debounce_window_ms.max(1),
            ),
            max_batch_events: cfg.max_batch_events.max(1),
            strategy: cfg.strategy,
            poll_interval: Duration::from_millis(cfg.poll_interval_ms.max(1)),
            poll_backoff_max: Duration::from_millis(
                cfg.poll_backoff_max_ms.max(1),
            ),
        }
    }
}

/// Observer hook for surfacing watcher errors.
pub trait FsWatchObserver: Send + Sync {
    fn on_error(&self, library_id: LibraryId, error: &str);
}

/// No-op observer used when metrics instrumentation is not wired up.
pub struct NoopFsWatchObserver;

/// Point-in-time watcher registration health for scan observability.
#[derive(Clone, Debug, Default)]
pub struct FsWatchRuntimeSnapshot {
    pub registered_libraries: usize,
    pub active_libraries: usize,
    pub initializing_libraries: usize,
    pub registered_roots: usize,
    pub active_roots: usize,
}

impl FsWatchObserver for NoopFsWatchObserver {
    fn on_error(&self, _library_id: LibraryId, _error: &str) {}
}

impl fmt::Debug for NoopFsWatchObserver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NoopFsWatchObserver")
    }
}

/// Dispatches debounced filesystem notifications through the scan orchestrator.
pub struct FsWatchService<O: FsWatchObserver = NoopFsWatchObserver> {
    config: FsWatchConfig,
    observer: Arc<O>,
    command_executor: Arc<dyn LibraryCommandExecutor>,
    event_bus: Option<Arc<dyn FileChangeEventBus>>,
    consumer_group: String,
    stopping: CancellationToken,
    libraries: Arc<RwLock<HashMap<LibraryId, LibraryWatch>>>,
}

impl<O: FsWatchObserver + 'static> fmt::Debug for FsWatchService<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("FsWatchService");
        debug
            .field("config", &self.config)
            .field("observer_type", &std::any::type_name::<O>())
            .field("command_executor", &"LibraryCommandExecutor")
            .field("durable_event_bus", &self.event_bus.is_some())
            .field("consumer_group", &self.consumer_group);

        match self.libraries.try_read() {
            Ok(guard) => {
                let library_count = guard.len();
                let active_watchers = guard
                    .values()
                    .filter(|entry| entry.watchers.is_some())
                    .count();
                debug
                    .field("library_count", &library_count)
                    .field("active_watchers", &active_watchers);
            }
            Err(_) => {
                debug.field("libraries", &"<locked>");
            }
        }

        debug.finish()
    }
}

impl<O: FsWatchObserver + 'static> FsWatchService<O> {
    pub fn new(
        config: FsWatchConfig,
        observer: Arc<O>,
        command_executor: Arc<dyn LibraryCommandExecutor>,
    ) -> Self {
        Self {
            config,
            observer,
            command_executor,
            event_bus: None,
            consumer_group: FS_WATCH_CONSUMER_GROUP.to_owned(),
            stopping: CancellationToken::new(),
            libraries: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn with_event_bus(
        config: FsWatchConfig,
        observer: Arc<O>,
        command_executor: Arc<dyn LibraryCommandExecutor>,
        event_bus: Arc<dyn FileChangeEventBus>,
    ) -> Self {
        Self::with_event_bus_and_group(
            config,
            observer,
            command_executor,
            event_bus,
            FS_WATCH_CONSUMER_GROUP,
        )
    }

    pub fn with_event_bus_and_group(
        config: FsWatchConfig,
        observer: Arc<O>,
        command_executor: Arc<dyn LibraryCommandExecutor>,
        event_bus: Arc<dyn FileChangeEventBus>,
        consumer_group: impl Into<String>,
    ) -> Self {
        Self {
            config,
            observer,
            command_executor,
            event_bus: Some(event_bus),
            consumer_group: consumer_group.into(),
            stopping: CancellationToken::new(),
            libraries: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Attach notify watchers for the supplied library roots. Events are
    /// debounced and forwarded to the orchestrator command executor.
    pub async fn register_library(
        &self,
        library_id: LibraryId,
        roots: Vec<(LibraryRootsId, PathBuf)>,
    ) -> Result<()> {
        self.register_with_initializer(
            library_id,
            roots,
            |config, roots, tx, cancel| {
                init_watchers(config, roots, tx, cancel)
            },
        )
        .await
    }

    async fn register_with_initializer(
        &self,
        library_id: LibraryId,
        roots: Vec<(LibraryRootsId, PathBuf)>,
        initialize: impl FnOnce(
            FsWatchConfig,
            Vec<(LibraryRootsId, PathBuf)>,
            mpsc::Sender<WatchMessage>,
            CancellationToken,
        ) -> Result<Vec<ActiveWatcher>>
        + Send
        + 'static,
    ) -> Result<()> {
        if self.stopping.is_cancelled() {
            return Err(MediaError::Internal(
                "fs_watch service is stopping".into(),
            ));
        }
        {
            let guard = self.libraries.read().await;
            if guard.contains_key(&library_id) {
                return Ok(());
            }
        }

        let resolved_roots = resolve_roots(roots);
        let capacity = self.config.max_batch_events.max(64) * 4;
        let (tx, rx) = mpsc::channel::<WatchMessage>(capacity);

        let flush_task = spawn_watch_loop(
            library_id,
            resolved_roots.clone(),
            Arc::clone(&self.observer),
            Arc::clone(&self.command_executor),
            self.event_bus.clone(),
            self.consumer_group.clone(),
            rx,
            self.config.clone(),
        );

        let mut guard = self.libraries.write().await;
        if self.stopping.is_cancelled() || guard.contains_key(&library_id) {
            flush_task.abort();
            return Ok(());
        }
        let cancel = self.stopping.child_token();

        guard.insert(
            library_id,
            LibraryWatch {
                watchers: None,
                cancel: cancel.clone(),
                init_task: None,
                worker: None,
                flush_task,
                tx: tx.clone(),
                root_count: resolved_roots.len(),
            },
        );

        let libraries = Arc::clone(&self.libraries);
        let observer = Arc::clone(&self.observer);
        let watcher_roots = resolved_roots.clone();
        let watcher_tx = tx.clone();
        let watcher_config = self.config.clone();

        let registration_tx = tx.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let work = WatchIo::track();
        let worker_cancel = cancel.clone();
        let worker = spawn_blocking(move || {
            let _work = work;
            if worker_cancel.is_cancelled() {
                return;
            }
            match initialize(
                watcher_config,
                watcher_roots,
                watcher_tx,
                worker_cancel.clone(),
            ) {
                Ok(watchers) => {
                    if !worker_cancel.is_cancelled() {
                        let _ = ready_tx.send(Ok(watchers.len()));
                        // Keep all notify handles on this blocking owner. Their
                        // Drop can join notify threads, so must never block a
                        // Tokio async worker (including late/stale results).
                        tokio::runtime::Handle::current()
                            .block_on(worker_cancel.cancelled());
                    }
                    drop(watchers);
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error.to_string()));
                }
            }
        });
        let init_task = tokio::spawn(async move {
            let result = ready_rx.await;
            let mut guard = libraries.write().await;
            if cancel.is_cancelled()
                || !guard.get(&library_id).is_some_and(|entry| {
                    entry.tx.same_channel(&registration_tx)
                })
            {
                return;
            }
            match result {
                Ok(Ok(root_count)) => {
                    if let Some(entry) = guard.get_mut(&library_id) {
                        entry.watchers = Some(root_count);
                        info!(%library_id, "fs_watch watchers initialized");
                    }
                }
                result => {
                    let message = match result {
                        Ok(Err(error)) => error,
                        Err(error) => format!(
                            "watcher initialization ended before readiness: {error}"
                        ),
                        _ => unreachable!(),
                    };
                    error!(%library_id, "fs_watch initialization failed: {}", message);
                    observer.on_error(library_id, &message);
                    if let Some(entry) = guard.remove(&library_id) {
                        entry.cancel.cancel();
                        entry.flush_task.abort();
                    }
                }
            }
        });
        let entry = guard
            .get_mut(&library_id)
            .expect("registration held under write lock");
        entry.init_task = Some(init_task);
        entry.worker = Some(worker);
        drop(guard);
        drop(tx);
        Ok(())
    }

    /// A synthetic initializer barrier for process-level cold-start regression.
    /// Uses the same owned initialization path; never enabled in release builds.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub async fn register_with_init_barrier_for_test(
        &self,
        library_id: LibraryId,
        roots: Vec<(LibraryRootsId, PathBuf)>,
        entered: std::sync::mpsc::Sender<()>,
        release: std::sync::mpsc::Receiver<()>,
    ) -> Result<()> {
        self.register_with_initializer(
            library_id,
            roots,
            move |config, roots, tx, cancel| {
                let _ = entered.send(());
                let _ = release.recv();
                init_watchers(config, roots, tx, cancel)
            },
        )
        .await
    }

    #[cfg(test)]
    /// Register only the watch loop so injected fs-watch tests do not race
    /// platform notify backends.
    async fn register_library_for_test(
        &self,
        library_id: LibraryId,
        roots: Vec<(LibraryRootsId, PathBuf)>,
    ) -> Result<()> {
        {
            let guard = self.libraries.read().await;
            if guard.contains_key(&library_id) {
                return Ok(());
            }
        }

        let resolved_roots = resolve_roots(roots);
        let capacity = self.config.max_batch_events.max(64) * 4;
        let (tx, rx) = mpsc::channel::<WatchMessage>(capacity);

        let flush_task = spawn_watch_loop(
            library_id,
            resolved_roots.clone(),
            Arc::clone(&self.observer),
            Arc::clone(&self.command_executor),
            self.event_bus.clone(),
            self.consumer_group.clone(),
            rx,
            self.config.clone(),
        );

        let mut guard = self.libraries.write().await;
        if guard.contains_key(&library_id) {
            flush_task.abort();
            return Ok(());
        }

        guard.insert(
            library_id,
            LibraryWatch {
                watchers: None,
                cancel: self.stopping.child_token(),
                init_task: None,
                worker: None,
                flush_task,
                tx: tx.clone(),
                root_count: resolved_roots.len(),
            },
        );
        drop(guard);

        drop(tx);

        Ok(())
    }

    /// Stop admission immediately; existing durable events remain unacknowledged
    /// if their dispatch has not completed when the flush task is canceled.
    pub fn request_stop(&self) {
        self.stopping.cancel();
    }

    /// Stop watching one incarnation of a library. A replacement is independent.
    pub async fn unregister_library(&self, library_id: LibraryId) {
        let watch = self.libraries.write().await.remove(&library_id);
        if let Some(watch) = watch {
            let mut tasks = tokio::task::JoinSet::new();
            watch.stop(&mut tasks);
            finish_stopping(tasks).await;
        }
    }

    /// Cancel and join async owners; bound OS watcher teardown separately.
    pub async fn shutdown(&self) {
        self.request_stop();
        let mut guard = self.libraries.write().await;
        let watches: Vec<_> = guard.drain().map(|(_, watch)| watch).collect();
        drop(guard);
        let mut tasks = tokio::task::JoinSet::new();
        for watch in watches {
            watch.stop(&mut tasks);
        }
        finish_stopping(tasks).await;
    }

    pub async fn runtime_snapshot(&self) -> FsWatchRuntimeSnapshot {
        let guard = self.libraries.read().await;
        let registered_libraries = guard.len();
        let active_libraries = guard
            .values()
            .filter(|watch| watch.watchers.is_some())
            .count();
        let registered_roots =
            guard.values().map(|watch| watch.root_count).sum();
        let active_roots =
            guard.values().filter_map(|watch| watch.watchers).sum();

        FsWatchRuntimeSnapshot {
            registered_libraries,
            active_libraries,
            initializing_libraries: registered_libraries
                .saturating_sub(active_libraries),
            registered_roots,
            active_roots,
        }
    }

    #[cfg(test)]
    pub async fn watcher_count(&self) -> usize {
        self.libraries.read().await.len()
    }

    async fn send_watch_message(
        &self,
        library_id: LibraryId,
        message: WatchMessage,
    ) -> Result<()> {
        let tx = {
            let guard = self.libraries.read().await;
            guard
                .get(&library_id)
                .map(|watch| watch.tx.clone())
                .ok_or_else(|| {
                    MediaError::Internal(format!(
                        "watcher not registered for library {library_id}"
                    ))
                })?
        };
        tx.send(message).await.map_err(|err| {
            MediaError::Internal(format!(
                "failed to send test watch message: {err}"
            ))
        })
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub async fn inject_notify_event_for_test(
        &self,
        library_id: LibraryId,
        event: Event,
    ) -> Result<()> {
        self.send_watch_message(library_id, WatchMessage::Event(event))
            .await
    }

    #[cfg(test)]
    async fn send_watch_message_for_test(
        &self,
        library_id: LibraryId,
        message: WatchMessage,
    ) -> Result<()> {
        self.send_watch_message(library_id, message).await
    }
}

impl<O: FsWatchObserver> Drop for FsWatchService<O> {
    fn drop(&mut self) {
        self.stopping.cancel();
    }
}

struct LibraryWatch {
    watchers: Option<usize>,
    cancel: CancellationToken,
    init_task: Option<JoinHandle<()>>,
    worker: Option<JoinHandle<()>>,
    flush_task: JoinHandle<()>,
    tx: mpsc::Sender<WatchMessage>,
    root_count: usize,
}

impl LibraryWatch {
    fn stop(self, tasks: &mut tokio::task::JoinSet<()>) {
        self.cancel.cancel();
        // Close the receiver first: notify callbacks can be blocked sending to
        // a full channel, and dropping notify may wait for those callbacks.
        self.flush_task.abort();
        if let Some(task) = &self.init_task {
            task.abort();
        }
        tasks.spawn(async move {
            let _ = self.flush_task.await;
            if let Some(task) = self.init_task {
                let _ = task.await;
            }
            drop(self.tx);
            if let Some(worker) = self.worker {
                let _ = worker.await;
            }
        });
    }
}

async fn finish_stopping(mut tasks: tokio::task::JoinSet<()>) {
    if tokio::time::timeout(Duration::from_secs(1), async {
        while tasks.join_next().await.is_some() {}
    })
    .await
    .is_err()
    {
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        warn!(
            pending_watch_io = pending_watch_io(),
            "fs_watch teardown wait expired; OS IO may remain until process exit"
        );
    }
}

impl fmt::Debug for LibraryWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let watcher_count = self.watchers;
        f.debug_struct("LibraryWatch")
            .field("watcher_count", &watcher_count)
            .field("root_count", &self.root_count)
            .field("flush_task_finished", &self.flush_task.is_finished())
            .field("tx_closed", &self.tx.is_closed())
            .finish()
    }
}

enum ActiveWatcher {
    Native { _watcher: RecommendedWatcher },
    Poll { _watcher: PollWatcher },
}

impl fmt::Debug for ActiveWatcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            ActiveWatcher::Native { .. } => "Native",
            ActiveWatcher::Poll { .. } => "Poll",
        };
        f.debug_tuple("ActiveWatcher").field(&kind).finish()
    }
}

enum WatchMessage {
    Event(Event),
    Error(String),
}

struct NormalizedWatchEvent {
    root_id: LibraryRootsId,
    root_path: PathBuf,
    event: FileSystemEvent,
    file_size: Option<i64>,
    file_modified_at: Option<chrono::DateTime<chrono::Utc>>,
}

struct PendingWatchEvent {
    event_id: Option<Uuid>,
    event: FileSystemEvent,
}

enum PersistedWatchEvent {
    Dispatch { event_id: Option<Uuid> },
    Duplicate,
}

impl fmt::Debug for WatchMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WatchMessage::Event(event) => {
                let path_count = event.paths.len();
                f.debug_struct("WatchMessage::Event")
                    .field("kind", &event.kind)
                    .field("path_count", &path_count)
                    .finish()
            }
            WatchMessage::Error(message) => f
                .debug_struct("WatchMessage::Error")
                .field("message", message)
                .finish(),
        }
    }
}

fn spawn_watch_loop<O: FsWatchObserver + 'static>(
    library_id: LibraryId,
    roots: Vec<(LibraryRootsId, PathBuf)>,
    observer: Arc<O>,
    command_executor: Arc<dyn LibraryCommandExecutor>,
    event_bus: Option<Arc<dyn FileChangeEventBus>>,
    consumer_group: String,
    mut rx: mpsc::Receiver<WatchMessage>,
    config: FsWatchConfig,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut pending: HashMap<LibraryRootsId, Vec<PendingWatchEvent>> =
            HashMap::new();
        let replay_cadence = config
            .poll_interval
            .min(Duration::from_secs(30))
            .max(config.debounce_window);
        let mut replay_tick = interval(replay_cadence);
        replay_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            let debounce = tokio::time::sleep(config.debounce_window);
            tokio::pin!(debounce);

            let msg = tokio::select! {
                msg = rx.recv() => msg,
                _ = &mut debounce, if !pending.is_empty() => {
                    if let Err(err) = flush_pending(
                        library_id,
                        &mut pending,
                        &command_executor,
                        event_bus.clone(),
                        &consumer_group,
                    ).await {
                        observer.on_error(library_id, &err.to_string());
                    }
                    continue;
                }
                _ = replay_tick.tick(), if event_bus.is_some() => {
                    if let Err(err) = replay_unacknowledged_events(
                        library_id,
                        &roots,
                        &mut pending,
                        &command_executor,
                        event_bus.clone(),
                        &consumer_group,
                        config.max_batch_events,
                    ).await {
                        observer.on_error(library_id, &err.to_string());
                    }
                    continue;
                }
            };

            let Some(msg) = msg else {
                if let Err(err) = flush_pending(
                    library_id,
                    &mut pending,
                    &command_executor,
                    event_bus.clone(),
                    &consumer_group,
                )
                .await
                {
                    observer.on_error(library_id, &err.to_string());
                }
                break;
            };

            // A backend that lost events (inotify queue overflow, FSEvents
            // MustScanSubDirs) reports a pathless rescan request; treat it
            // like any other watcher overflow.
            let msg = match msg {
                WatchMessage::Event(event) if event.need_rescan() => {
                    WatchMessage::Error(
                        "filesystem watcher lost events and requested a rescan"
                            .into(),
                    )
                }
                other => other,
            };

            match msg {
                WatchMessage::Event(event) => {
                    if let Some(normalized) =
                        convert_event(library_id, &roots, event).await
                    {
                        let root_id = normalized.root_id;
                        match persist_normalized_event(
                            event_bus.clone(),
                            &normalized,
                        )
                        .await
                        {
                            Ok(PersistedWatchEvent::Dispatch { event_id }) => {
                                let pending_event = PendingWatchEvent {
                                    event_id,
                                    event: normalized.event,
                                };
                                let entry = pending.entry(root_id).or_default();
                                entry.push(pending_event);
                                if entry.len() >= config.max_batch_events
                                    && let Err(err) = flush_pending(
                                        library_id,
                                        &mut pending,
                                        &command_executor,
                                        event_bus.clone(),
                                        &consumer_group,
                                    )
                                    .await
                                {
                                    observer
                                        .on_error(library_id, &err.to_string());
                                }
                            }
                            Ok(PersistedWatchEvent::Duplicate) => {
                                trace!(
                                    %library_id,
                                    root_id = root_id.0,
                                    "skipping duplicate durable fs_watch event"
                                );
                            }
                            Err(err) => {
                                observer.on_error(library_id, &err.to_string());
                            }
                        }
                    }
                }
                WatchMessage::Error(error) => {
                    observer.on_error(library_id, &error);
                    if let Ok(overflow_events) =
                        overflow_for_roots(library_id, &roots)
                    {
                        for normalized in overflow_events {
                            let root_id = normalized.root_id;
                            match persist_normalized_event(
                                event_bus.clone(),
                                &normalized,
                            )
                            .await
                            {
                                Ok(PersistedWatchEvent::Dispatch {
                                    event_id,
                                }) => {
                                    pending.entry(root_id).or_default().push(
                                        PendingWatchEvent {
                                            event_id,
                                            event: normalized.event,
                                        },
                                    );
                                }
                                Ok(PersistedWatchEvent::Duplicate) => {
                                    trace!(
                                        %library_id,
                                        root_id = root_id.0,
                                        "skipping duplicate durable overflow event"
                                    );
                                }
                                Err(err) => {
                                    observer
                                        .on_error(library_id, &err.to_string());
                                }
                            }
                        }
                        if let Err(err) = flush_pending(
                            library_id,
                            &mut pending,
                            &command_executor,
                            event_bus.clone(),
                            &consumer_group,
                        )
                        .await
                        {
                            observer.on_error(library_id, &err.to_string());
                        }
                    };
                }
            }
        }
    })
}

async fn flush_pending(
    library_id: LibraryId,
    pending: &mut HashMap<LibraryRootsId, Vec<PendingWatchEvent>>,
    command_executor: &Arc<dyn LibraryCommandExecutor>,
    event_bus: Option<Arc<dyn FileChangeEventBus>>,
    consumer_group: &str,
) -> Result<()> {
    let root_ids: Vec<_> = pending.keys().copied().collect();
    let mut first_error = None;

    for root_id in root_ids {
        let result = match pending.get_mut(&root_id) {
            Some(events) if !events.is_empty() => {
                dispatch_events(
                    library_id,
                    command_executor,
                    event_bus.clone(),
                    consumer_group,
                    root_id,
                    events,
                )
                .await
            }
            _ => Ok(()),
        };
        if let Err(err) = result
            && first_error.is_none()
        {
            first_error = Some(err);
        }
    }
    pending.retain(|_, events| !events.is_empty());

    first_error.map_or(Ok(()), Err)
}

async fn dispatch_events(
    library_id: LibraryId,
    command_executor: &Arc<dyn LibraryCommandExecutor>,
    event_bus: Option<Arc<dyn FileChangeEventBus>>,
    consumer_group: &str,
    root_id: LibraryRootsId,
    events: &mut Vec<PendingWatchEvent>,
) -> Result<()> {
    if events.is_empty() {
        return Ok(());
    }

    let mut actor_events: Vec<FileSystemEvent> =
        events.iter().map(|pending| pending.event.clone()).collect();

    let correlation_hint = actor_events
        .iter()
        .filter_map(|event| event.correlation_id)
        .next();

    if let Some(correlation) = correlation_hint {
        for event in actor_events.iter_mut() {
            if event.correlation_id.is_none() {
                event.correlation_id = Some(correlation);
            }
        }
    }

    let command = LibraryActorCommand::FsEvents {
        root: root_id,
        events: actor_events,
        correlation_id: correlation_hint,
    };

    command_executor
        .execute_library_command(library_id, command)
        .await?;

    if let Some(event_bus) = event_bus {
        let mut acknowledged = 0usize;
        for pending in events.iter() {
            if let Some(event_id) = pending.event_id
                && let Err(err) = event_bus.ack(consumer_group, event_id).await
            {
                events.drain(..acknowledged);
                return Err(err);
            }
            acknowledged += 1;
        }
        events.drain(..acknowledged);
    } else {
        events.clear();
    }

    Ok(())
}

async fn persist_normalized_event(
    event_bus: Option<Arc<dyn FileChangeEventBus>>,
    normalized: &NormalizedWatchEvent,
) -> Result<PersistedWatchEvent> {
    let Some(event_bus) = event_bus else {
        return Ok(PersistedWatchEvent::Dispatch { event_id: None });
    };

    let event_id = Uuid::now_v7();
    let record = to_file_watch_event(event_id, normalized);
    if event_bus.publish(record).await? {
        Ok(PersistedWatchEvent::Dispatch {
            event_id: Some(event_id),
        })
    } else {
        Ok(PersistedWatchEvent::Duplicate)
    }
}

fn to_file_watch_event(
    event_id: Uuid,
    normalized: &NormalizedWatchEvent,
) -> FileWatchEvent {
    let event = &normalized.event;
    FileWatchEvent {
        id: event_id,
        event_version: i32::from(event.version),
        library_id: event.library_id,
        library_root_id: i32::from(normalized.root_id.0),
        root_path: normalized.root_path.to_string_lossy().to_string(),
        event_type: file_watch_event_type(&event.kind),
        file_path: event.path.to_string_lossy().to_string(),
        path_key: event.path_key.clone(),
        old_path: event
            .old_path
            .as_ref()
            .map(|path| path.to_string_lossy().to_string()),
        fingerprint: event.fingerprint.clone(),
        file_size: normalized.file_size,
        file_modified_at: normalized.file_modified_at,
        correlation_id: event.correlation_id,
        idempotency_key: event.idempotency_key.clone(),
        detected_at: event.occurred_at,
        processed: false,
        processed_at: None,
        processing_attempts: 0,
        last_error: None,
    }
}

fn file_watch_event_type(kind: &FileSystemEventKind) -> FileWatchEventType {
    match kind {
        FileSystemEventKind::Created => FileWatchEventType::Created,
        FileSystemEventKind::Modified => FileWatchEventType::Modified,
        FileSystemEventKind::Deleted => FileWatchEventType::Deleted,
        FileSystemEventKind::Moved => FileWatchEventType::Moved,
        FileSystemEventKind::Overflow => FileWatchEventType::Overflow,
    }
}

fn file_system_event_kind(kind: &FileWatchEventType) -> FileSystemEventKind {
    match kind {
        FileWatchEventType::Created => FileSystemEventKind::Created,
        FileWatchEventType::Modified => FileSystemEventKind::Modified,
        FileWatchEventType::Deleted => FileSystemEventKind::Deleted,
        FileWatchEventType::Moved => FileSystemEventKind::Moved,
        FileWatchEventType::Overflow => FileSystemEventKind::Overflow,
    }
}

async fn replay_unacknowledged_events(
    library_id: LibraryId,
    roots: &[(LibraryRootsId, PathBuf)],
    pending: &mut HashMap<LibraryRootsId, Vec<PendingWatchEvent>>,
    command_executor: &Arc<dyn LibraryCommandExecutor>,
    event_bus: Option<Arc<dyn FileChangeEventBus>>,
    consumer_group: &str,
    batch_limit: usize,
) -> Result<()> {
    let Some(event_bus) = event_bus else {
        return Ok(());
    };

    let limit = batch_limit.clamp(1, i32::MAX as usize) as i32;
    loop {
        let records =
            event_bus.get_unprocessed_events(library_id, limit).await?;
        if records.is_empty() {
            return Ok(());
        }
        let page_is_full = records.len() == limit as usize;
        let mut known_event_ids: HashSet<_> = pending
            .values()
            .flat_map(|events| events.iter().filter_map(|event| event.event_id))
            .collect();

        for record in records {
            if !known_event_ids.insert(record.id) {
                continue;
            }
            let pending_event = replay_record_to_pending(&record, roots)?;
            let root_id = LibraryRootsId(record.library_root_id as u16);
            pending.entry(root_id).or_default().push(pending_event);
        }

        flush_pending(
            library_id,
            pending,
            command_executor,
            Some(Arc::clone(&event_bus)),
            consumer_group,
        )
        .await?;

        if !page_is_full {
            return Ok(());
        }
    }
}

fn replay_record_to_pending(
    record: &FileWatchEvent,
    roots: &[(LibraryRootsId, PathBuf)],
) -> Result<PendingWatchEvent> {
    let root_id = u16::try_from(record.library_root_id).map_err(|_| {
        MediaError::Internal(format!(
            "invalid file watch root id {} for event {}",
            record.library_root_id, record.id
        ))
    })?;
    let root_id = LibraryRootsId(root_id);

    if !roots.iter().any(|(candidate, _)| *candidate == root_id) {
        return Err(MediaError::Internal(format!(
            "file watch event {} references unregistered root {}",
            record.id, record.library_root_id
        )));
    }

    Ok(PendingWatchEvent {
        event_id: Some(record.id),
        event: FileSystemEvent {
            version: u16::try_from(record.event_version)
                .unwrap_or(EVENT_VERSION),
            correlation_id: record.correlation_id,
            idempotency_key: record.idempotency_key.clone(),
            library_id: record.library_id,
            path_key: record.path_key.clone(),
            fingerprint: record.fingerprint.clone(),
            path: PathBuf::from(&record.file_path),
            old_path: record.old_path.as_ref().map(PathBuf::from),
            kind: file_system_event_kind(&record.event_type),
            occurred_at: record.detected_at,
        },
    })
}

async fn convert_event(
    library_id: LibraryId,
    roots: &[(LibraryRootsId, PathBuf)],
    event: Event,
) -> Option<NormalizedWatchEvent> {
    // inotify reports every open (ffprobe, playback, thumbnailing, read_dir)
    // as an access event. Only a close after write means the content changed.
    if let EventKind::Access(access) = &event.kind
        && !matches!(access, AccessKind::Close(AccessMode::Write))
    {
        return None;
    }

    let (root_id, root_path) = locate_root(&event, roots)?;

    let (path, old_path) = extract_paths(&event, root_path)?;
    let kind = classify_event(&event.kind);

    let path_key = normalize_path(&path).ok()?;
    let old_path_key =
        old_path.as_ref().and_then(|path| normalize_path(path).ok());
    let occurred_at = chrono::Utc::now();
    let (file_size, file_modified_at) = file_metadata(&path).await;
    let metadata_token = file_modified_at
        .as_ref()
        .map(|modified| {
            modified
                .timestamp_nanos_opt()
                .unwrap_or_default()
                .to_string()
        })
        .or_else(|| file_size.map(|size| size.to_string()))
        .unwrap_or_else(|| occurred_at.timestamp().to_string());
    let kind_token = format!("{:?}", kind);
    let idempotency_key = encode_hash(&[
        "fs",
        &library_id.to_string(),
        &root_id.0.to_string(),
        &kind_token,
        &path_key,
        old_path_key.as_deref().unwrap_or(""),
        &metadata_token,
    ]);

    let event = FileSystemEvent {
        version: EVENT_VERSION,
        correlation_id: None,
        idempotency_key,
        library_id,
        path_key,
        fingerprint: None,
        path,
        old_path,
        kind,
        occurred_at,
    };

    Some(NormalizedWatchEvent {
        root_id,
        root_path: root_path.clone(),
        event,
        file_size,
        file_modified_at,
    })
}

fn locate_root<'a>(
    event: &Event,
    roots: &'a [(LibraryRootsId, PathBuf)],
) -> Option<(LibraryRootsId, &'a PathBuf)> {
    let primary = event.paths.first()?;
    for (root_id, root_path) in roots {
        if path_within_root(primary, root_path) {
            return Some((*root_id, root_path));
        }
    }
    None
}

fn path_within_root(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
}

fn extract_paths(
    event: &Event,
    root_path: &Path,
) -> Option<(PathBuf, Option<PathBuf>)> {
    let mut paths = event.paths.iter();
    let first = paths.next()?;

    match event.kind {
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            let old = sanitize_path(root_path, first)?;
            let second = paths.next().and_then(|p| sanitize_path(root_path, p));
            let new = second.unwrap_or_else(|| old.clone());
            Some((fallback_root(root_path, new), Some(old)))
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
            let old = sanitize_path(root_path, first)?;
            Some((fallback_root(root_path, old.clone()), Some(old)))
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
            let new = sanitize_path(root_path, first)?;
            Some((fallback_root(root_path, new), None))
        }
        EventKind::Other => Some((root_path.to_path_buf(), None)),
        _ => {
            let new = sanitize_path(root_path, first)?;
            Some((fallback_root(root_path, new), None))
        }
    }
}

fn fallback_root(root_path: &Path, candidate: PathBuf) -> PathBuf {
    if candidate.as_os_str().is_empty() {
        root_path.to_path_buf()
    } else {
        candidate
    }
}

fn classify_event(kind: &EventKind) -> FileSystemEventKind {
    match kind {
        EventKind::Create(_) => FileSystemEventKind::Created,
        EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Metadata(_)) => {
            FileSystemEventKind::Modified
        }
        EventKind::Modify(ModifyKind::Name(_)) => FileSystemEventKind::Moved,
        EventKind::Remove(
            RemoveKind::File | RemoveKind::Folder | RemoveKind::Any,
        ) => FileSystemEventKind::Deleted,
        EventKind::Other => FileSystemEventKind::Overflow,
        _ => FileSystemEventKind::Modified,
    }
}

async fn file_metadata(
    path: &Path,
) -> (Option<i64>, Option<chrono::DateTime<chrono::Utc>>) {
    // Off the async worker: watched roots may be slow network mounts.
    match tokio::fs::metadata(path).await {
        Ok(metadata) => {
            let size = i64::try_from(metadata.len()).ok();
            let modified = metadata
                .modified()
                .ok()
                .map(chrono::DateTime::<chrono::Utc>::from);
            (size, modified)
        }
        Err(_) => (None, None),
    }
}

fn sanitize_path(root: &Path, path: &Path) -> Option<PathBuf> {
    if !path_within_root(path, root) {
        return None;
    }

    let rel = path.strip_prefix(root).ok()?;
    let mut clean = PathBuf::new();
    for component in rel.components() {
        match component {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir => {
                if !clean.pop() {
                    return None;
                }
            }
            _ => return None,
        }
    }

    let mut normalized = root.to_path_buf();
    normalized.push(clean);
    Some(normalized)
}

fn overflow_for_roots(
    library_id: LibraryId,
    roots: &[(LibraryRootsId, PathBuf)],
) -> Result<Vec<NormalizedWatchEvent>> {
    roots
        .iter()
        .map(|(root_id, root_path)| -> Result<_> {
            let path_key = normalize_path(root_path)?;
            let occurred_at = chrono::Utc::now();
            let overflow_token = occurred_at
                .timestamp_nanos_opt()
                .unwrap_or_default()
                .to_string();
            let idempotency_key = encode_hash(&[
                "fs-overflow",
                &library_id.to_string(),
                &root_id.0.to_string(),
                &path_key,
                &overflow_token,
            ]);

            let event = FileSystemEvent {
                version: EVENT_VERSION,
                correlation_id: None,
                idempotency_key,
                library_id,
                path_key,
                fingerprint: None,
                path: root_path.clone(),
                old_path: None,
                kind: FileSystemEventKind::Overflow,
                occurred_at,
            };

            Ok(NormalizedWatchEvent {
                root_id: *root_id,
                root_path: root_path.clone(),
                event,
                file_size: None,
                file_modified_at: None,
            })
        })
        .collect()
}

fn resolve_roots(
    roots: Vec<(LibraryRootsId, PathBuf)>,
) -> Vec<(LibraryRootsId, PathBuf)> {
    let cwd =
        env::current_dir().unwrap_or_else(|_| PathBuf::from("../../../../.."));
    roots
        .into_iter()
        .map(|(id, path)| {
            if path.is_absolute() {
                (id, path)
            } else {
                (id, cwd.join(path))
            }
        })
        .collect()
}

/// Whether something can change in there without a word of the kernel. A share
/// that is mounted on first use shows as `autofs` for as long as it is off.
///
/// Some are missing on purpose. To look through everything every 30 seconds
/// would keep disks awake: those that `fuse.shfs` (Unraid) and `fuse.mergerfs`
/// join, and those of the host that a virtual machine has folders from (`9p`,
/// `virtiofs`, `vboxsf`). The kernel reports what this machine changes there.
/// For `fuse.rclone`, it would send a provider too many requests.
fn is_network_filesystem_type(filesystem_type: &str) -> bool {
    matches!(
        filesystem_type,
        "autofs"
            | "cifs"
            | "smb3"
            | "nfs"
            | "nfs4"
            | "ceph"
            | "fuse.sshfs"
            | "fuse.glusterfs"
    )
}

fn effective_watch_strategy(
    configured: WatchStrategy,
    network_filesystem_type: Option<&str>,
) -> WatchStrategy {
    if configured == WatchStrategy::Auto
        && network_filesystem_type.is_some_and(is_network_filesystem_type)
    {
        WatchStrategy::Poll
    } else {
        configured
    }
}

/// A path as the list of mounts writes it, with `\040` for a space.
fn decode_mountinfo_path(encoded: &str) -> PathBuf {
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0usize;

    while index < bytes.len() {
        if bytes[index] == b'\\' && index + 3 < bytes.len() {
            let digits = &bytes[index + 1..index + 4];
            if digits.iter().all(|digit| matches!(digit, b'0'..=b'7')) {
                let value = (digits[0] - b'0') * 64
                    + (digits[1] - b'0') * 8
                    + (digits[2] - b'0');
                decoded.push(value);
                index += 4;
                continue;
            }
        }

        decoded.push(bytes[index]);
        index += 1;
    }

    PathBuf::from(String::from_utf8_lossy(&decoded).into_owned())
}

/// The line about the mount that a path is on. The last one at a folder hides
/// the others there.
pub(super) fn mount_of<'a>(path: &Path, mountinfo: &'a str) -> Option<&'a str> {
    let mounts = mountinfo.lines().filter_map(|mount| {
        let folder = decode_mountinfo_path(mount.split(' ').nth(4)?);
        let depth = folder.components().count();
        path.starts_with(folder).then_some((depth, mount))
    });
    let nearest = mounts.max_by_key(|(depth, _)| *depth);
    nearest.map(|(_, mount)| mount)
}

#[cfg(target_os = "linux")]
fn network_filesystem_type_from_mountinfo(
    mountinfo: &str,
    path: &Path,
) -> Option<String> {
    let (_, filesystem) = mount_of(path, mountinfo)?.split_once(" - ")?;
    let kind = filesystem.split_whitespace().next()?;
    is_network_filesystem_type(kind).then(|| kind.to_owned())
}

#[cfg(target_os = "linux")]
fn network_filesystem_type(path: &Path) -> Option<String> {
    // Some shares are mounted only once somebody looks into their folder. The
    // list does not have them before that.
    let _ = std::fs::read_dir(path);
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    network_filesystem_type_from_mountinfo(&mountinfo, &resolved)
}

#[cfg(not(target_os = "linux"))]
fn network_filesystem_type(_path: &Path) -> Option<String> {
    None
}

fn init_watchers(
    config: FsWatchConfig,
    watcher_roots: Vec<(LibraryRootsId, PathBuf)>,
    watcher_tx: mpsc::Sender<WatchMessage>,
    cancel: CancellationToken,
) -> Result<Vec<ActiveWatcher>> {
    let mut watchers = Vec::with_capacity(watcher_roots.len());
    for (_root_id, root_path) in &watcher_roots {
        if cancel.is_cancelled() {
            break;
        }
        let network_filesystem = network_filesystem_type(root_path);
        let strategy = effective_watch_strategy(
            config.strategy,
            network_filesystem.as_deref(),
        );
        if let Some(filesystem_type) = network_filesystem.as_deref() {
            match config.strategy {
                WatchStrategy::Auto => warn!(
                    path = %root_path.display(),
                    filesystem_type,
                    "network filesystem detected; auto watch strategy selected polling"
                ),
                WatchStrategy::Native => warn!(
                    path = %root_path.display(),
                    filesystem_type,
                    "network filesystem detected with forced native watch strategy; notifications may be unreliable; configure polling for reliable change detection"
                ),
                WatchStrategy::Poll => {}
            }
        }

        if cancel.is_cancelled() {
            break;
        }
        match strategy {
            WatchStrategy::Native => {
                let watcher =
                    build_native_watcher(root_path, watcher_tx.clone())?;
                watchers.push(ActiveWatcher::Native { _watcher: watcher });
            }
            WatchStrategy::Poll => {
                let poller = build_poll_watcher(
                    root_path,
                    watcher_tx.clone(),
                    config.poll_interval,
                )?;
                watchers.push(ActiveWatcher::Poll { _watcher: poller });
            }
            WatchStrategy::Auto => {
                match build_native_watcher(root_path, watcher_tx.clone()) {
                    Ok(watcher) => watchers
                        .push(ActiveWatcher::Native { _watcher: watcher }),
                    Err(native_err) => {
                        let native_err_msg = native_err.to_string();
                        warn!(
                            path = %root_path.display(),
                            "native watcher unavailable, falling back to polling: {}",
                            native_err_msg
                        );

                        match build_poll_watcher(
                            root_path,
                            watcher_tx.clone(),
                            config.poll_interval,
                        ) {
                            Ok(poller) => watchers
                                .push(ActiveWatcher::Poll { _watcher: poller }),
                            Err(poll_err) => {
                                let poll_err_msg = poll_err.to_string();
                                return Err(MediaError::Internal(format!(
                                    "failed to watch {} (native error: {}; polling error: {})",
                                    root_path.display(),
                                    native_err_msg,
                                    poll_err_msg
                                )));
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(watchers)
}

fn build_native_watcher(
    root_path: &Path,
    watcher_tx: mpsc::Sender<WatchMessage>,
) -> Result<RecommendedWatcher> {
    let handler = build_event_handler(watcher_tx, root_path.to_path_buf());
    let mut watcher = RecommendedWatcher::new(handler, NotifyConfig::default())
        .map_err(|err| {
            MediaError::Internal(format!(
                "failed to create watcher for {}: {}",
                root_path.display(),
                err
            ))
        })?;

    watcher
        .watch(root_path, RecursiveMode::Recursive)
        .map_err(|err| {
            MediaError::Internal(format!(
                "failed to watch {}: {}",
                root_path.display(),
                err
            ))
        })?;

    Ok(watcher)
}

fn build_poll_watcher(
    root_path: &Path,
    watcher_tx: mpsc::Sender<WatchMessage>,
    poll_interval: Duration,
) -> Result<PollWatcher> {
    let handler = build_event_handler(watcher_tx, root_path.to_path_buf());
    let config = NotifyConfig::default().with_poll_interval(poll_interval);
    let mut watcher = PollWatcher::new(handler, config).map_err(|err| {
        MediaError::Internal(format!(
            "failed to create poll watcher for {}: {}",
            root_path.display(),
            err
        ))
    })?;

    watcher
        .watch(root_path, RecursiveMode::Recursive)
        .map_err(|err| {
            MediaError::Internal(format!(
                "failed to watch {} via polling: {}",
                root_path.display(),
                err
            ))
        })?;

    Ok(watcher)
}

fn build_event_handler(
    tx_event: mpsc::Sender<WatchMessage>,
    path_hint: PathBuf,
) -> impl FnMut(std::result::Result<Event, notify::Error>) + Send + 'static {
    let channel_closed = AtomicBool::new(false);
    move |res| {
        if channel_closed.load(Ordering::Relaxed) {
            return;
        }

        let message = match res {
            Ok(event) => WatchMessage::Event(event),
            Err(err) => WatchMessage::Error(err.to_string()),
        };

        match tx_event.try_send(message) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                warn!(
                    "fs_watch channel full for {}; scheduling overflow replay",
                    path_hint.display()
                );
                if tx_event
                    .blocking_send(WatchMessage::Error(
                        "fs_watch channel full; persisted overflow fallback"
                            .into(),
                    ))
                    .is_err()
                    && !channel_closed.swap(true, Ordering::Relaxed)
                {
                    warn!(
                        "fs_watch channel send failed for {}: channel closed",
                        path_hint.display()
                    );
                }
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                if !channel_closed.swap(true, Ordering::Relaxed) {
                    warn!(
                        "fs_watch channel send failed for {}: channel closed",
                        path_hint.display()
                    );
                }
            }
        }
    }
}

fn encode_hash(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
    }
    let digest = hasher.finalize();
    URL_SAFE_NO_PAD.encode(&digest[..16])
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use async_trait::async_trait;
    use chrono::Utc;
    use notify::Event;
    use notify::event::{
        AccessKind, AccessMode, CreateKind, DataChange, EventKind, Flag,
        ModifyKind,
    };
    use tempfile::tempdir;
    use tokio::sync::Mutex;
    use tokio::time;
    use uuid::Uuid;

    #[cfg(target_os = "linux")]
    use super::network_filesystem_type_from_mountinfo;
    use super::{
        EVENT_VERSION, FsWatchConfig, FsWatchService, NoopFsWatchObserver,
        WatchConfig, WatchMessage, WatchStrategy, convert_event,
        effective_watch_strategy, encode_hash,
    };
    use crate::database::traits::{FileWatchEvent, FileWatchEventType};
    use crate::domain::scan::MediaCandidate;
    use crate::domain::scan::fs_watch::event_bus::FileChangeEventBus;
    use crate::domain::scan::orchestration::lease::DequeueRequest;
    use crate::domain::scan::orchestration::scan_cursor::normalize_path;
    use crate::domain::scan::orchestration::{
        CorrelationCache, DedupeKey, DefaultLibraryActor, DependencyKey,
        DispatchStatus, EnqueueRequest, FileSystemEvent, FileSystemEventKind,
        FolderScanJob, InMemoryBudget, InProcJobEventBus, JobDispatcher,
        JobEvent, JobEventPayload, JobHandle, JobId, JobKind, JobLease,
        JobPayload, JobPriority, LeaseExpiryScanner, LeaseId, LeaseRenewal,
        LibraryActorCommand, LibraryActorConfig, LibraryActorHandle,
        LibraryCommandExecutor, LibraryRootsId, NoopActorObserver,
        OrchestratorConfig, OrchestratorRuntime, OrchestratorRuntimeBuilder,
        QueueService, ScanReason, StartMode,
    };
    use crate::error::{MediaError, Result};
    use crate::types::{
        LibraryType, ids::LibraryId, prelude::LibraryReference,
    };

    type TestRuntime =
        OrchestratorRuntime<RecordingQueue, InProcJobEventBus, InMemoryBudget>;

    #[test]
    fn fs_watch_config_preserves_forced_poll_strategy() {
        let watch = WatchConfig {
            strategy: WatchStrategy::Poll,
            poll_interval_ms: 2_500,
            poll_backoff_max_ms: 42_000,
            ..WatchConfig::default()
        };

        let config = FsWatchConfig::from(watch);

        assert_eq!(config.strategy, WatchStrategy::Poll);
        assert_eq!(config.poll_interval, Duration::from_millis(2_500));
        assert_eq!(config.poll_backoff_max, Duration::from_millis(42_000));
    }

    #[test]
    fn auto_watch_strategy_prefers_polling_for_cifs_and_nfs() {
        for filesystem_type in ["autofs", "cifs", "smb3", "nfs", "nfs4"] {
            assert_eq!(
                effective_watch_strategy(
                    WatchStrategy::Auto,
                    Some(filesystem_type),
                ),
                WatchStrategy::Poll
            );
        }

        assert_eq!(
            effective_watch_strategy(WatchStrategy::Auto, Some("ext4")),
            WatchStrategy::Auto
        );
        assert_eq!(
            effective_watch_strategy(WatchStrategy::Native, Some("nfs4")),
            WatchStrategy::Native
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mountinfo_detection_uses_longest_mount_and_decodes_paths() {
        let mountinfo = concat!(
            "20 1 0:1 / / rw - ext4 /dev/root rw\n",
            "21 20 0:2 / /mnt/TV\\040Shows rw - nfs4 host:/shows rw\n",
            "22 21 0:3 / /mnt/TV\\040Shows/local rw - ext4 /dev/loop0 rw\n",
        );

        assert_eq!(
            network_filesystem_type_from_mountinfo(
                mountinfo,
                Path::new("/mnt/TV Shows/Series/Example"),
            )
            .as_deref(),
            Some("nfs4")
        );
        assert_eq!(
            network_filesystem_type_from_mountinfo(
                mountinfo,
                Path::new("/mnt/TV Shows/local/Movie"),
            ),
            None,
            "a nested local mount must override its network parent"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn what_was_mounted_last_on_a_folder_counts() {
        for (kinds, is_share) in [
            // A share that is mounted on first use, then one that is off.
            ("autofs nfs4", true),
            ("autofs cifs", true),
            ("autofs", true),
            // Disks of the server itself on top of something else.
            ("autofs ext4", false),
            ("nfs4 ext4", false),
            // Other kinds of shares.
            ("ceph", true),
            ("fuse.sshfs", true),
            ("fuse.glusterfs", true),
            // Nobody should look through these all the time.
            ("fuse.shfs", false),
            ("fuse.mergerfs", false),
            ("9p", false),
            ("virtiofs", false),
            ("vboxsf", false),
            ("fuse.rclone", false),
        ] {
            let mounts = kinds.split(' ').map(|kind| {
                format!("21 20 0:2 / /mnt/films rw - {kind} source rw\n")
            });
            let share = network_filesystem_type_from_mountinfo(
                &mounts.collect::<String>(),
                Path::new("/mnt/films/Dune (2021)"),
            );
            let last = kinds.split(' ').next_back().filter(|_| is_share);
            assert_eq!(share.as_deref(), last, "{kinds}");
        }
    }

    #[tokio::test]
    async fn convert_event_ignores_access_except_close_after_write() {
        let root = tempdir().unwrap();
        let roots = vec![(LibraryRootsId(0), root.path().to_path_buf())];
        let file = root.path().join("Show/S01E01.mkv");
        let library = LibraryId::new();

        for access in [
            AccessKind::Open(AccessMode::Any),
            AccessKind::Close(AccessMode::Read),
            AccessKind::Read,
        ] {
            let event =
                Event::new(EventKind::Access(access)).add_path(file.clone());
            assert!(
                convert_event(library, &roots, event).await.is_none(),
                "{access:?} must not be treated as a modification"
            );
        }

        let event =
            Event::new(EventKind::Access(AccessKind::Close(AccessMode::Write)))
                .add_path(file.clone());
        let normalized = convert_event(library, &roots, event)
            .await
            .expect("close after write still reports a change");
        assert!(matches!(
            normalized.event.kind,
            FileSystemEventKind::Modified
        ));
    }

    #[derive(Clone, Debug)]
    struct RecordedRequest {
        job: FolderScanJob,
        priority: JobPriority,
        correlation_id: Option<Uuid>,
    }

    #[derive(Clone, Default)]
    struct RecordingQueue {
        records: Arc<Mutex<Vec<RecordedRequest>>>,
        accepted_by_dedupe: Arc<Mutex<HashMap<String, JobId>>>,
        fail_next_enqueue: Arc<AtomicBool>,
        enqueue_attempts: Arc<AtomicUsize>,
    }

    impl std::fmt::Debug for RecordingQueue {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let queued = self
                .records
                .try_lock()
                .map(|records| records.len())
                .unwrap_or_default();
            f.debug_struct("RecordingQueue")
                .field("queued", &queued)
                .finish()
        }
    }

    impl RecordingQueue {
        async fn records(&self) -> Vec<RecordedRequest> {
            self.records.lock().await.clone()
        }

        fn fail_next_enqueue(&self) {
            self.fail_next_enqueue.store(true, Ordering::SeqCst);
        }

        fn enqueue_attempts(&self) -> usize {
            self.enqueue_attempts.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl QueueService for RecordingQueue {
        async fn enqueue(&self, request: EnqueueRequest) -> Result<JobHandle> {
            self.enqueue_attempts.fetch_add(1, Ordering::SeqCst);
            if self.fail_next_enqueue.swap(false, Ordering::SeqCst) {
                return Err(MediaError::Internal(
                    "transient in-memory enqueue failure".into(),
                ));
            }
            let payload = request.payload.clone();
            let dedupe_key = request.dedupe_key().to_string();

            let mut accepted = self.accepted_by_dedupe.lock().await;
            if let Some(existing) = accepted.get(&dedupe_key).copied() {
                return Ok(JobHandle::merged(
                    existing,
                    &payload,
                    request.priority,
                ));
            }

            let job_id = JobId::new();
            accepted.insert(dedupe_key, job_id);
            drop(accepted);

            if let JobPayload::FolderScan(job) = payload.clone() {
                self.records.lock().await.push(RecordedRequest {
                    job,
                    priority: request.priority,
                    correlation_id: request.correlation_id,
                });
            }

            Ok(JobHandle::accepted(job_id, &payload, request.priority))
        }

        async fn dequeue(
            &self,
            _request: DequeueRequest,
        ) -> Result<Option<JobLease>> {
            Ok(None)
        }

        async fn renew(&self, _renewal: LeaseRenewal) -> Result<JobLease> {
            Err(MediaError::Internal(
                "renew not implemented in RecordingQueue".into(),
            ))
        }

        async fn complete(&self, _lease_id: LeaseId) -> Result<()> {
            Ok(())
        }

        async fn fail(
            &self,
            _lease_id: LeaseId,
            _retryable: bool,
            _error: Option<String>,
        ) -> Result<()> {
            Ok(())
        }

        async fn dead_letter(
            &self,
            _lease_id: LeaseId,
            _error: Option<String>,
        ) -> Result<()> {
            Ok(())
        }

        async fn queue_depth(&self, kind: JobKind) -> Result<usize> {
            Ok(self
                .records()
                .await
                .into_iter()
                .filter(|record| {
                    JobPayload::FolderScan(record.job.clone()).kind() == kind
                })
                .count())
        }

        async fn release_dependency(
            &self,
            _library_id: LibraryId,
            _dependency_key: &DependencyKey,
        ) -> Result<u64> {
            Ok(0)
        }
    }

    #[async_trait]
    impl LeaseExpiryScanner for RecordingQueue {
        async fn scan_expired_leases(&self) -> Result<u64> {
            Ok(0)
        }
    }

    #[derive(Debug)]
    struct NoopDispatcher;

    #[async_trait]
    impl JobDispatcher for NoopDispatcher {
        async fn dispatch(&self, _lease: &JobLease) -> DispatchStatus {
            DispatchStatus::Success
        }
    }

    #[derive(Debug)]
    struct NoopCommandExecutor;

    #[async_trait]
    impl LibraryCommandExecutor for NoopCommandExecutor {
        async fn execute_library_command(
            &self,
            _library_id: LibraryId,
            _command: LibraryActorCommand,
        ) -> Result<()> {
            Ok(())
        }
    }

    #[derive(Clone, Default)]
    struct MemoryFileChangeEventBus {
        events: Arc<Mutex<Vec<FileWatchEvent>>>,
        acked: Arc<Mutex<Vec<Uuid>>>,
        fail_next_ack: Arc<AtomicBool>,
        fail_next_replay: Arc<AtomicBool>,
    }

    impl MemoryFileChangeEventBus {
        async fn events(&self) -> Vec<FileWatchEvent> {
            self.events.lock().await.clone()
        }

        async fn acked(&self) -> Vec<Uuid> {
            self.acked.lock().await.clone()
        }

        async fn clear(&self) {
            self.events.lock().await.clear();
            self.acked.lock().await.clear();
        }

        fn fail_next_ack(&self) {
            self.fail_next_ack.store(true, Ordering::SeqCst);
        }

        fn fail_next_replay(&self) {
            self.fail_next_replay.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl FileChangeEventBus for MemoryFileChangeEventBus {
        async fn publish(&self, event: FileWatchEvent) -> Result<bool> {
            let mut events = self.events.lock().await;
            if events.iter().any(|existing| {
                existing.idempotency_key == event.idempotency_key
            }) {
                return Ok(false);
            }
            events.push(event);
            Ok(true)
        }

        async fn ack(&self, _group: &str, event_id: Uuid) -> Result<()> {
            if self.fail_next_ack.swap(false, Ordering::SeqCst) {
                return Err(MediaError::Internal(
                    "transient in-memory fs watch ack failure".into(),
                ));
            }
            let mut events = self.events.lock().await;
            let event = events
                .iter_mut()
                .find(|event| event.id == event_id)
                .ok_or_else(|| {
                    MediaError::Internal(format!(
                        "missing in-memory file watch event {event_id}"
                    ))
                })?;
            event.processed = true;
            event.processed_at = Some(Utc::now());
            drop(events);
            self.acked.lock().await.push(event_id);
            Ok(())
        }

        async fn get_unprocessed_events(
            &self,
            library_id: LibraryId,
            limit: i32,
        ) -> Result<Vec<FileWatchEvent>> {
            if self.fail_next_replay.swap(false, Ordering::SeqCst) {
                return Err(MediaError::Internal(
                    "transient in-memory fs watch replay failure".into(),
                ));
            }
            let mut events: Vec<_> = self
                .events
                .lock()
                .await
                .iter()
                .filter(|event| {
                    event.library_id == library_id && !event.processed
                })
                .cloned()
                .collect();
            events.sort_by(|left, right| {
                left.detected_at
                    .cmp(&right.detected_at)
                    .then_with(|| left.id.cmp(&right.id))
            });
            events.truncate(limit.max(0) as usize);
            Ok(events)
        }

        async fn mark_processed(&self, event_id: Uuid) -> Result<()> {
            self.ack("test", event_id).await
        }

        async fn cleanup_retention(&self, _days_to_keep: i32) -> Result<u32> {
            Ok(0)
        }
    }

    #[derive(Clone, Default)]
    struct RecordingCommandExecutor {
        commands: Arc<Mutex<Vec<LibraryActorCommand>>>,
        fail: bool,
        assert_unacked_on_execute: Option<Arc<MemoryFileChangeEventBus>>,
    }

    impl RecordingCommandExecutor {
        async fn commands(&self) -> Vec<LibraryActorCommand> {
            self.commands.lock().await.clone()
        }

        async fn clear(&self) {
            self.commands.lock().await.clear();
        }
    }

    #[async_trait]
    impl LibraryCommandExecutor for RecordingCommandExecutor {
        async fn execute_library_command(
            &self,
            _library_id: LibraryId,
            command: LibraryActorCommand,
        ) -> Result<()> {
            if let Some(bus) = &self.assert_unacked_on_execute {
                let events = bus.events().await;
                assert!(
                    events.iter().any(|event| !event.processed),
                    "event must be durably persisted and unacked before handoff"
                );
            }
            self.commands.lock().await.push(command);
            if self.fail {
                Err(MediaError::Internal("handoff failed".into()))
            } else {
                Ok(())
            }
        }
    }

    struct RuntimeHarness {
        runtime: Arc<TestRuntime>,
        queue: Arc<RecordingQueue>,
        events: Arc<InProcJobEventBus>,
        library_id: LibraryId,
    }

    async fn runtime_harness(root: PathBuf) -> Result<RuntimeHarness> {
        let library_id = LibraryId::new();
        let queue = Arc::new(RecordingQueue::default());
        let events = Arc::new(InProcJobEventBus::new(32));
        let config = OrchestratorConfig::default();
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
        let dispatcher = Arc::new(NoopDispatcher);

        let runtime = Arc::new(
            OrchestratorRuntimeBuilder::new(config)
                .with_queue(Arc::clone(&queue))
                .with_events(Arc::clone(&events))
                .with_budget(budget)
                .with_dispatcher(dispatcher)
                .with_correlations(CorrelationCache::default())
                .build()?,
        );

        let actor_config = LibraryActorConfig {
            library: LibraryReference {
                id: library_id,
                name: "Watch Test".into(),
                library_type: LibraryType::Movies,
                paths: vec![root.clone()],
            },
            root_paths: vec![root.clone()],
            max_outstanding_jobs: 16,
        };
        let actor = DefaultLibraryActor::new(
            actor_config,
            Arc::clone(&queue),
            Arc::new(NoopActorObserver),
            Arc::clone(&events),
            CorrelationCache::default(),
        );
        let actor: LibraryActorHandle = Arc::new(Mutex::new(Box::new(actor)));

        runtime.register_library_actor(library_id, actor).await?;
        runtime.start_mailbox_runner().await?;

        Ok(RuntimeHarness {
            runtime,
            queue,
            events,
            library_id,
        })
    }

    fn make_fs_event(
        library_id: LibraryId,
        path: &Path,
        kind: FileSystemEventKind,
        correlation_id: Option<Uuid>,
    ) -> Result<FileSystemEvent> {
        let path_key = normalize_path(path)?;
        Ok(FileSystemEvent {
            version: EVENT_VERSION,
            correlation_id,
            idempotency_key: encode_hash(&[
                "fs-test",
                &library_id.to_string(),
                &path_key,
            ]),
            library_id,
            path_key,
            fingerprint: None,
            path: path.to_path_buf(),
            old_path: None,
            kind,
            occurred_at: Utc::now(),
        })
    }

    async fn wait_for_records(
        queue: &RecordingQueue,
        expected: usize,
    ) -> Vec<RecordedRequest> {
        time::timeout(Duration::from_secs(2), async {
            loop {
                let records = queue.records().await;
                if records.len() >= expected {
                    return records;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("queued folder scan records")
    }

    /// Lost events mean another look at the library folder, which can hold
    /// films itself, and at the folders in it.
    async fn assert_overflow_rescans(
        queue: &RecordingQueue,
        library: &Path,
        film: &Path,
    ) -> Result<()> {
        let mut folders = Vec::new();
        for record in wait_for_records(queue, 2).await {
            assert_eq!(record.priority, JobPriority::P0);
            assert_eq!(record.job.scan_reason, ScanReason::WatcherOverflow);
            folders.push(record.job.context.folder_path_norm().to_string());
        }
        folders.sort();
        assert_eq!(folders, [normalize_path(library)?, normalize_path(film)?]);
        Ok(())
    }

    async fn wait_for_enqueued_event(
        rx: &mut tokio::sync::broadcast::Receiver<JobEvent>,
    ) -> JobEvent {
        time::timeout(Duration::from_secs(2), async {
            loop {
                let event = rx.recv().await.expect("job event");
                if matches!(event.payload, JobEventPayload::Enqueued { .. }) {
                    return event;
                }
            }
        })
        .await
        .expect("published enqueue event")
    }

    async fn wait_for_commands(
        executor: &RecordingCommandExecutor,
        expected: usize,
    ) -> Vec<LibraryActorCommand> {
        time::timeout(Duration::from_secs(2), async {
            loop {
                let commands = executor.commands().await;
                if commands.len() >= expected {
                    return commands;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("recorded library commands")
    }

    async fn wait_for_published_events(
        bus: &MemoryFileChangeEventBus,
        expected: usize,
    ) -> Vec<FileWatchEvent> {
        time::timeout(Duration::from_secs(2), async {
            loop {
                let events = bus.events().await;
                if events.len() >= expected {
                    return events;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("published durable file watch events")
    }

    async fn wait_for_acked_events(
        bus: &MemoryFileChangeEventBus,
        expected: usize,
    ) -> Vec<FileWatchEvent> {
        time::timeout(Duration::from_secs(2), async {
            loop {
                let events = bus.events().await;
                let acked = bus.acked().await;
                if events.len() >= expected
                    && acked.len() >= expected
                    && events.iter().take(expected).all(|event| event.processed)
                {
                    return events;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("acked durable file watch events")
    }

    async fn clear_startup_watch_noise(
        bus: &MemoryFileChangeEventBus,
        executor: &RecordingCommandExecutor,
    ) {
        time::sleep(Duration::from_millis(50)).await;
        bus.clear().await;
        executor.clear().await;
    }

    fn durable_event(
        library_id: LibraryId,
        root: &Path,
        path: &Path,
        kind: FileWatchEventType,
    ) -> Result<FileWatchEvent> {
        let id = Uuid::now_v7();
        Ok(FileWatchEvent {
            id,
            event_version: i32::from(EVENT_VERSION),
            library_id,
            library_root_id: 0,
            root_path: root.to_string_lossy().to_string(),
            event_type: kind,
            file_path: path.to_string_lossy().to_string(),
            path_key: normalize_path(path)?,
            old_path: None,
            fingerprint: None,
            file_size: Some(5),
            file_modified_at: Some(Utc::now()),
            correlation_id: Some(Uuid::now_v7()),
            idempotency_key: format!("test:{library_id}:{id}"),
            detected_at: Utc::now(),
            processed: false,
            processed_at: None,
            processing_attempts: 0,
            last_error: None,
        })
    }

    #[tokio::test]
    async fn canceled_initialization_cannot_remove_a_replacement() -> Result<()>
    {
        let root = tempdir().unwrap();
        let library = LibraryId::new();
        let service = FsWatchService::new(
            FsWatchConfig::default(),
            Arc::new(NoopFsWatchObserver),
            Arc::new(NoopCommandExecutor),
        );
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        service
            .register_with_initializer(
                library,
                vec![(LibraryRootsId(0), root.path().into())],
                move |_, _, _, _| {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Err(MediaError::Internal(
                        "late synthetic initialization failure".into(),
                    ))
                },
            )
            .await?;
        time::timeout(Duration::from_secs(2), async {
            while entered_rx.try_recv().is_err() {
                time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        service.unregister_library(library).await;
        service
            .register_library_for_test(
                library,
                vec![(LibraryRootsId(0), root.path().into())],
            )
            .await?;
        release_tx.send(()).unwrap();
        time::sleep(Duration::from_millis(50)).await;
        assert_eq!(service.watcher_count().await, 1);
        service.shutdown().await;
        assert_eq!(service.watcher_count().await, 0);
        assert!(service.register_library(library, vec![]).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn registers_and_unregisters_library() -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();

        let service: FsWatchService = FsWatchService::new(
            FsWatchConfig::default(),
            Arc::new(NoopFsWatchObserver),
            Arc::new(NoopCommandExecutor),
        );

        let library_id = LibraryId::new();
        service
            .register_library(library_id, vec![(LibraryRootsId(0), root)])
            .await?;
        assert_eq!(service.watcher_count().await, 1);
        service.unregister_library(library_id).await;
        assert_eq!(service.watcher_count().await, 0);
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_persists_before_dispatch_and_acks_after_handoff()
    -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Durable A");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let library_id = LibraryId::new();
        let bus = Arc::new(MemoryFileChangeEventBus::default());
        let event_bus: Arc<dyn FileChangeEventBus> = bus.clone();
        let executor = RecordingCommandExecutor {
            assert_unacked_on_execute: Some(Arc::clone(&bus)),
            ..RecordingCommandExecutor::default()
        };
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            Arc::new(executor.clone());
        let service: FsWatchService = FsWatchService::with_event_bus(
            FsWatchConfig {
                debounce_window: Duration::from_millis(25),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5 * 60),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
            event_bus,
        );

        service
            .register_library_for_test(
                library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;
        clear_startup_watch_noise(&bus, &executor).await;
        service
            .send_watch_message_for_test(
                library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Create(CreateKind::File))
                        .add_path(media_path),
                ),
            )
            .await?;

        let commands = wait_for_commands(&executor, 1).await;
        assert!(matches!(commands[0], LibraryActorCommand::FsEvents { .. }));
        let events = wait_for_acked_events(&bus, 1).await;
        assert_eq!(events[0].event_type, FileWatchEventType::Created);
        assert_eq!(events[0].library_root_id, 0);
        assert!(events[0].processed);
        assert_eq!(bus.acked().await, vec![events[0].id]);
        service.unregister_library(library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_leaves_durable_event_unacked_when_handoff_fails()
    -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Durable B");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let library_id = LibraryId::new();
        let bus = Arc::new(MemoryFileChangeEventBus::default());
        let event_bus: Arc<dyn FileChangeEventBus> = bus.clone();
        let executor = RecordingCommandExecutor {
            fail: true,
            ..RecordingCommandExecutor::default()
        };
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            Arc::new(executor.clone());
        let service: FsWatchService = FsWatchService::with_event_bus(
            FsWatchConfig {
                debounce_window: Duration::from_millis(25),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5 * 60),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
            event_bus,
        );

        service
            .register_library_for_test(
                library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;
        clear_startup_watch_noise(&bus, &executor).await;
        service
            .send_watch_message_for_test(
                library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Modify(ModifyKind::Data(
                        DataChange::Content,
                    )))
                    .add_path(media_path),
                ),
            )
            .await?;

        let _commands = wait_for_commands(&executor, 1).await;
        let events = wait_for_published_events(&bus, 1).await;
        assert_eq!(events[0].event_type, FileWatchEventType::Modified);
        assert!(!events[0].processed);
        assert!(bus.acked().await.is_empty());
        service.unregister_library(library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_does_not_ack_active_path_until_retry_succeeds()
    -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Active Movie");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let harness = runtime_harness(root.clone()).await?;
        harness
            .runtime
            .submit_library_command_and_wait(
                harness.library_id,
                LibraryActorCommand::Start {
                    mode: StartMode::Bulk,
                    correlation_id: Some(Uuid::now_v7()),
                },
            )
            .await?;
        // The library folder itself and the folder of the film.
        assert_eq!(wait_for_records(&harness.queue, 2).await.len(), 2);

        let bus = Arc::new(MemoryFileChangeEventBus::default());
        let event_bus: Arc<dyn FileChangeEventBus> = bus.clone();
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            harness.runtime.clone();
        let service: FsWatchService = FsWatchService::with_event_bus(
            FsWatchConfig {
                debounce_window: Duration::from_millis(15),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
            event_bus,
        );
        service
            .register_library_for_test(
                harness.library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;
        service
            .send_watch_message_for_test(
                harness.library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Modify(ModifyKind::Data(
                        DataChange::Content,
                    )))
                    .add_path(media_path),
                ),
            )
            .await?;

        let durable = wait_for_published_events(&bus, 1).await;
        time::sleep(Duration::from_millis(75)).await;
        assert!(!bus.events().await[0].processed);
        assert!(bus.acked().await.is_empty());

        harness
            .runtime
            .submit_library_command_and_wait(
                harness.library_id,
                LibraryActorCommand::JobCompleted {
                    job_id: JobId::new(),
                    dedupe_key: DedupeKey::FolderScan {
                        candidate: MediaCandidate::new(
                            harness.library_id,
                            normalize_path(&movie_dir)?,
                        ),
                    },
                },
            )
            .await?;

        let acked = wait_for_acked_events(&bus, 1).await;
        assert_eq!(acked[0].id, durable[0].id);
        service.unregister_library(harness.library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_does_not_ack_paused_actor_until_resume()
    -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Paused Movie");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let harness = runtime_harness(root.clone()).await?;
        harness
            .runtime
            .submit_library_command_and_wait(
                harness.library_id,
                LibraryActorCommand::Pause,
            )
            .await?;

        let bus = Arc::new(MemoryFileChangeEventBus::default());
        let event_bus: Arc<dyn FileChangeEventBus> = bus.clone();
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            harness.runtime.clone();
        let service: FsWatchService = FsWatchService::with_event_bus(
            FsWatchConfig {
                debounce_window: Duration::from_millis(15),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
            event_bus,
        );
        service
            .register_library_for_test(
                harness.library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;
        service
            .send_watch_message_for_test(
                harness.library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Create(CreateKind::File))
                        .add_path(media_path),
                ),
            )
            .await?;

        let durable = wait_for_published_events(&bus, 1).await;
        time::sleep(Duration::from_millis(75)).await;
        assert!(!bus.events().await[0].processed);
        assert!(bus.acked().await.is_empty());

        harness
            .runtime
            .submit_library_command_and_wait(
                harness.library_id,
                LibraryActorCommand::Resume,
            )
            .await?;
        let acked = wait_for_acked_events(&bus, 1).await;
        assert_eq!(acked[0].id, durable[0].id);

        service.unregister_library(harness.library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_retries_after_enqueue_failure_and_acks_once()
    -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Retry Enqueue Movie");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let harness = runtime_harness(root.clone()).await?;
        harness.queue.fail_next_enqueue();
        let bus = Arc::new(MemoryFileChangeEventBus::default());
        let event_bus: Arc<dyn FileChangeEventBus> = bus.clone();
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            harness.runtime.clone();
        let service: FsWatchService = FsWatchService::with_event_bus(
            FsWatchConfig {
                debounce_window: Duration::from_millis(15),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
            event_bus,
        );
        service
            .register_library_for_test(
                harness.library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;
        service
            .send_watch_message_for_test(
                harness.library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Create(CreateKind::File))
                        .add_path(media_path),
                ),
            )
            .await?;

        let durable = wait_for_published_events(&bus, 1).await;
        let records = wait_for_records(&harness.queue, 1).await;
        let acked = wait_for_acked_events(&bus, 1).await;
        assert_eq!(records.len(), 1);
        assert_eq!(harness.queue.enqueue_attempts(), 2);
        assert_eq!(acked[0].id, durable[0].id);
        time::sleep(Duration::from_millis(50)).await;
        assert_eq!(harness.queue.records().await.len(), 1);
        assert_eq!(bus.acked().await, vec![durable[0].id]);

        service.unregister_library(harness.library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_replays_unacked_events_on_register() -> Result<()>
    {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Durable C");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let library_id = LibraryId::new();
        let bus = Arc::new(MemoryFileChangeEventBus::default());
        let stored = durable_event(
            library_id,
            &root,
            &media_path,
            FileWatchEventType::Created,
        )?;
        assert!(bus.publish(stored.clone()).await?);
        let event_bus: Arc<dyn FileChangeEventBus> = bus.clone();
        let executor = RecordingCommandExecutor::default();
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            Arc::new(executor.clone());
        let service: FsWatchService = FsWatchService::with_event_bus(
            FsWatchConfig::default(),
            Arc::new(NoopFsWatchObserver),
            command_executor,
            event_bus,
        );

        service
            .register_library_for_test(
                library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;

        let commands = wait_for_commands(&executor, 1).await;
        assert!(matches!(commands[0], LibraryActorCommand::FsEvents { .. }));
        assert_eq!(bus.acked().await, vec![stored.id]);
        assert!(bus.events().await[0].processed);
        service.unregister_library(library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_recovers_from_transient_initial_replay_failure()
    -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Durable Replay");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let library_id = LibraryId::new();
        let bus = Arc::new(MemoryFileChangeEventBus::default());
        let stored = durable_event(
            library_id,
            &root,
            &media_path,
            FileWatchEventType::Created,
        )?;
        assert!(bus.publish(stored.clone()).await?);
        bus.fail_next_replay();

        let event_bus: Arc<dyn FileChangeEventBus> = bus.clone();
        let executor = RecordingCommandExecutor::default();
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            Arc::new(executor.clone());
        let service: FsWatchService = FsWatchService::with_event_bus(
            FsWatchConfig {
                debounce_window: Duration::from_millis(10),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_millis(40),
                poll_backoff_max: Duration::from_secs(1),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
            event_bus,
        );

        service
            .register_library_for_test(
                library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;
        assert_eq!(service.runtime_snapshot().await.registered_libraries, 1);

        let events = wait_for_acked_events(&bus, 1).await;
        assert_eq!(events[0].id, stored.id);
        assert_eq!(executor.commands().await.len(), 1);
        service.unregister_library(library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_retries_retained_batch_after_ack_failure()
    -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Durable Ack");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let library_id = LibraryId::new();
        let bus = Arc::new(MemoryFileChangeEventBus::default());
        bus.fail_next_ack();
        let event_bus: Arc<dyn FileChangeEventBus> = bus.clone();
        let executor = RecordingCommandExecutor::default();
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            Arc::new(executor.clone());
        let service: FsWatchService = FsWatchService::with_event_bus(
            FsWatchConfig {
                debounce_window: Duration::from_millis(15),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
            event_bus,
        );

        service
            .register_library_for_test(
                library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;
        service
            .send_watch_message_for_test(
                library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Modify(ModifyKind::Data(
                        DataChange::Content,
                    )))
                    .add_path(media_path),
                ),
            )
            .await?;

        let commands = wait_for_commands(&executor, 2).await;
        assert_eq!(commands.len(), 2, "the retained batch should be retried");
        assert_eq!(wait_for_acked_events(&bus, 1).await.len(), 1);
        service.unregister_library(library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_skips_duplicate_idempotency_keys() -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Durable D");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let library_id = LibraryId::new();
        let bus = Arc::new(MemoryFileChangeEventBus::default());
        let event_bus: Arc<dyn FileChangeEventBus> = bus.clone();
        let executor = RecordingCommandExecutor::default();
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            Arc::new(executor.clone());
        let service: FsWatchService = FsWatchService::with_event_bus(
            FsWatchConfig {
                debounce_window: Duration::from_millis(25),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5 * 60),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
            event_bus,
        );

        service
            .register_library_for_test(
                library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;
        clear_startup_watch_noise(&bus, &executor).await;
        for _ in 0..2 {
            service
                .send_watch_message_for_test(
                    library_id,
                    WatchMessage::Event(
                        Event::new(EventKind::Modify(ModifyKind::Data(
                            DataChange::Content,
                        )))
                        .add_path(media_path.clone()),
                    ),
                )
                .await?;
        }

        let commands = wait_for_commands(&executor, 1).await;
        assert_eq!(commands.len(), 1);
        assert_eq!(wait_for_published_events(&bus, 1).await.len(), 1);
        time::sleep(Duration::from_millis(100)).await;
        assert_eq!(executor.commands().await.len(), 1);
        assert_eq!(bus.events().await.len(), 1);
        service.unregister_library(library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_persists_overflow_records() -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Durable E");
        std::fs::create_dir_all(&movie_dir).unwrap();

        let library_id = LibraryId::new();
        let bus = Arc::new(MemoryFileChangeEventBus::default());
        let event_bus: Arc<dyn FileChangeEventBus> = bus.clone();
        let executor = RecordingCommandExecutor::default();
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            Arc::new(executor.clone());
        let service: FsWatchService = FsWatchService::with_event_bus(
            FsWatchConfig {
                debounce_window: Duration::from_millis(25),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5 * 60),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
            event_bus,
        );

        service
            .register_library_for_test(
                library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;
        clear_startup_watch_noise(&bus, &executor).await;
        service
            .send_watch_message_for_test(
                library_id,
                WatchMessage::Error("overflow".into()),
            )
            .await?;

        let _commands = wait_for_commands(&executor, 1).await;
        let events = wait_for_published_events(&bus, 1).await;
        assert_eq!(events[0].event_type, FileWatchEventType::Overflow);
        assert!(events[0].processed);
        service.unregister_library(library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn direct_fs_events_command_enqueues_deduped_folder_scan()
    -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Movie A");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let harness = runtime_harness(root).await?;
        let correlation_id = Uuid::now_v7();
        let mut job_rx = harness.events.subscribe();
        let events = vec![
            make_fs_event(
                harness.library_id,
                &media_path,
                FileSystemEventKind::Created,
                Some(correlation_id),
            )?,
            make_fs_event(
                harness.library_id,
                &media_path,
                FileSystemEventKind::Modified,
                None,
            )?,
        ];

        harness
            .runtime
            .submit_library_command(
                harness.library_id,
                LibraryActorCommand::FsEvents {
                    root: LibraryRootsId(0),
                    events,
                    correlation_id: Some(correlation_id),
                },
            )
            .await?;

        let records = wait_for_records(&harness.queue, 1).await;
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record.priority, JobPriority::P0);
        assert_eq!(record.correlation_id, Some(correlation_id));
        assert_eq!(record.job.scan_reason, ScanReason::HotChange);
        assert_eq!(
            record.job.context.folder_path_norm(),
            normalize_path(&movie_dir)?.as_str()
        );

        let event = wait_for_enqueued_event(&mut job_rx).await;
        assert_eq!(event.meta.correlation_id, correlation_id);
        assert!(matches!(
            event.payload,
            JobEventPayload::Enqueued {
                kind: JobKind::FolderScan,
                priority: JobPriority::P0,
                ..
            }
        ));

        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_coalesces_burst_into_single_command() -> Result<()>
    {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Burst Movie");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let first_media = movie_dir.join("feature-a.mkv");
        let second_media = movie_dir.join("feature-b.mkv");
        std::fs::write(&first_media, b"movie-a").unwrap();
        std::fs::write(&second_media, b"movie-b").unwrap();

        let library_id = LibraryId::new();
        let executor = RecordingCommandExecutor::default();
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            Arc::new(executor.clone());
        let service: FsWatchService = FsWatchService::new(
            FsWatchConfig {
                debounce_window: Duration::from_millis(100),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5 * 60),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
        );
        service
            .register_library_for_test(
                library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;

        service
            .send_watch_message_for_test(
                library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Create(CreateKind::File))
                        .add_path(first_media.clone()),
                ),
            )
            .await?;
        service
            .send_watch_message_for_test(
                library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Modify(ModifyKind::Data(
                        DataChange::Content,
                    )))
                    .add_path(second_media.clone()),
                ),
            )
            .await?;

        let commands = wait_for_commands(&executor, 1).await;
        assert_eq!(commands.len(), 1);
        let LibraryActorCommand::FsEvents {
            root,
            events: actor_events,
            correlation_id,
        } = &commands[0]
        else {
            panic!("expected FsEvents command");
        };
        assert_eq!(*root, LibraryRootsId(0));
        assert!(correlation_id.is_none());
        assert_eq!(actor_events.len(), 2);
        assert!(actor_events.iter().any(|event| {
            event.path == first_media
                && matches!(event.kind, FileSystemEventKind::Created)
        }));
        assert!(actor_events.iter().any(|event| {
            event.path == second_media
                && matches!(event.kind, FileSystemEventKind::Modified)
        }));

        time::sleep(Duration::from_millis(150)).await;
        assert_eq!(executor.commands().await.len(), 1);
        service.unregister_library(library_id).await;
        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_batch_enqueues_deduped_folder_scan() -> Result<()>
    {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Movie B");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let media_path = movie_dir.join("feature.mkv");
        std::fs::write(&media_path, b"movie").unwrap();

        let harness = runtime_harness(root.clone()).await?;
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            harness.runtime.clone();
        let service: FsWatchService = FsWatchService::new(
            FsWatchConfig {
                debounce_window: Duration::from_millis(25),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5 * 60),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
        );
        service
            .register_library_for_test(
                harness.library_id,
                vec![(LibraryRootsId(0), root)],
            )
            .await?;

        let mut job_rx = harness.events.subscribe();
        // Native and polling watchers both enter the service through
        // WatchMessage::Event; inject that shared seam to keep the test
        // deterministic without relying on platform-specific notify timing.
        service
            .send_watch_message_for_test(
                harness.library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Create(CreateKind::File))
                        .add_path(media_path.clone()),
                ),
            )
            .await?;
        service
            .send_watch_message_for_test(
                harness.library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Modify(ModifyKind::Data(
                        DataChange::Content,
                    )))
                    .add_path(media_path),
                ),
            )
            .await?;

        let records = wait_for_records(&harness.queue, 1).await;
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record.priority, JobPriority::P0);
        assert_eq!(record.job.scan_reason, ScanReason::HotChange);
        assert_eq!(
            record.job.context.folder_path_norm(),
            normalize_path(&movie_dir)?.as_str()
        );

        let event = wait_for_enqueued_event(&mut job_rx).await;
        assert!(matches!(
            event.payload,
            JobEventPayload::Enqueued {
                kind: JobKind::FolderScan,
                priority: JobPriority::P0,
                ..
            }
        ));
        service.unregister_library(harness.library_id).await;

        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_overflow_enqueues_p0_rescan_for_root_child()
    -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Movie C");
        std::fs::create_dir_all(&movie_dir).unwrap();

        let harness = runtime_harness(root.clone()).await?;
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            harness.runtime.clone();
        let service: FsWatchService = FsWatchService::new(
            FsWatchConfig {
                debounce_window: Duration::from_millis(25),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5 * 60),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
        );
        service
            .register_library_for_test(
                harness.library_id,
                vec![(LibraryRootsId(0), root.clone())],
            )
            .await?;

        let mut job_rx = harness.events.subscribe();
        // Watcher backend errors use the same service channel before being
        // converted into overflow rescans.
        service
            .send_watch_message_for_test(
                harness.library_id,
                WatchMessage::Error("overflow".into()),
            )
            .await?;

        assert_overflow_rescans(&harness.queue, &root, &movie_dir).await?;

        let event = wait_for_enqueued_event(&mut job_rx).await;
        assert!(matches!(
            event.payload,
            JobEventPayload::Enqueued {
                kind: JobKind::FolderScan,
                priority: JobPriority::P0,
                ..
            }
        ));
        service.unregister_library(harness.library_id).await;

        Ok(())
    }

    #[tokio::test]
    async fn fs_watch_service_rescan_event_enqueues_p0_rescan_for_root_child()
    -> Result<()> {
        let tmp = tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let movie_dir = root.join("Movie C");
        std::fs::create_dir_all(&movie_dir).unwrap();

        let harness = runtime_harness(root.clone()).await?;
        let command_executor: Arc<dyn LibraryCommandExecutor> =
            harness.runtime.clone();
        let service: FsWatchService = FsWatchService::new(
            FsWatchConfig {
                debounce_window: Duration::from_millis(25),
                max_batch_events: 16,
                strategy: WatchStrategy::Auto,
                poll_interval: Duration::from_secs(1),
                poll_backoff_max: Duration::from_secs(5 * 60),
            },
            Arc::new(NoopFsWatchObserver),
            command_executor,
        );
        service
            .register_library_for_test(
                harness.library_id,
                vec![(LibraryRootsId(0), root.clone())],
            )
            .await?;

        let mut job_rx = harness.events.subscribe();
        // notify reports an inotify queue overflow (and FSEvents
        // MustScanSubDirs) as a pathless event carrying the rescan flag.
        service
            .send_watch_message_for_test(
                harness.library_id,
                WatchMessage::Event(
                    Event::new(EventKind::Other).set_flag(Flag::Rescan),
                ),
            )
            .await?;

        assert_overflow_rescans(&harness.queue, &root, &movie_dir).await?;

        let event = wait_for_enqueued_event(&mut job_rx).await;
        assert!(matches!(
            event.payload,
            JobEventPayload::Enqueued {
                kind: JobKind::FolderScan,
                priority: JobPriority::P0,
                ..
            }
        ));
        service.unregister_library(harness.library_id).await;

        Ok(())
    }
}
