use std::{
    any::{type_name, type_name_of_val},
    collections::{HashMap, HashSet},
    fmt,
    sync::Arc,
};

use tokio::sync::{Mutex, RwLock, broadcast, oneshot};
use uuid::Uuid;

use super::task_graph::{
    LibraryActorHandle, OrchestratorCommand, RuntimeTaskGraph,
};
use crate::domain::scan::actors::LibraryActorCommand;
use crate::domain::scan::orchestration::runtime::JobEventStream;
use crate::domain::scan::orchestration::{
    budget::WorkloadBudget,
    config::OrchestratorConfig,
    correlation::CorrelationCache,
    dispatcher::JobDispatcher,
    enqueuer::PipelineEnqueuer,
    events::{EventMeta, JobEvent, JobEventPayload, ScanEventBus},
    job::{JobId, JobKind},
    queue::{LeaseExpiryScanner, QueueService},
    run_cancellation::RemovedJob,
    scheduler::WeightedFairScheduler,
};
use crate::{
    error::{MediaError, Result},
    types::ids::LibraryId,
};

/// How many cancelled scans a worker may miss while it does nothing. It only
/// has to hear about those that touch the job it holds.
const REMOVED_JOBS_BACKLOG: usize = 16;

/// Orchestrator-owned command executor used by producers that should share the
/// normal library actor mailbox and enqueue/event publication path.
#[async_trait::async_trait]
pub trait LibraryCommandExecutor: Send + Sync {
    async fn execute_library_command(
        &self,
        library_id: LibraryId,
        command: LibraryActorCommand,
    ) -> Result<()>;
}

/// Supervises the lifetime of actors and queue workers inside a single
/// process. This is deliberately conservative until we firm up scheduling and
/// persistence behaviour.
pub struct OrchestratorRuntime<Q, E, B>
where
    Q: QueueService + LeaseExpiryScanner + 'static,
    E: ScanEventBus
        + JobEventStream
        + crate::domain::scan::orchestration::runtime::ScanEventStream
        + 'static,
    B: WorkloadBudget + 'static,
{
    config: OrchestratorConfig,
    queue: Arc<Q>,
    events: Arc<E>,
    budget: Arc<B>,
    dispatcher: Arc<dyn JobDispatcher>,
    correlations: CorrelationCache,
    scheduler: WeightedFairScheduler,
    library_actors: Arc<RwLock<HashMap<LibraryId, LibraryActorHandle>>>,
    mailbox_tx:
        Arc<Mutex<Option<tokio::sync::mpsc::Sender<OrchestratorCommand>>>>,
    removed_jobs: broadcast::Sender<Arc<HashSet<JobId>>>,
    task_graph: RuntimeTaskGraph,
}

impl<Q, E, B> fmt::Debug for OrchestratorRuntime<Q, E, B>
where
    Q: QueueService + LeaseExpiryScanner + 'static,
    E: ScanEventBus
        + JobEventStream
        + crate::domain::scan::orchestration::runtime::ScanEventStream
        + 'static,
    B: WorkloadBudget + 'static,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let queue_type = type_name::<Q>();
        let events_type = type_name::<E>();
        let budget_type = type_name::<B>();
        let dispatcher_type = type_name_of_val(self.dispatcher.as_ref());

        let library_actor_count = self
            .library_actors
            .try_read()
            .map(|guard| guard.len())
            .unwrap_or_default();
        let runtime_task_count = self.task_graph.try_task_count();
        let mailbox_ready = self
            .mailbox_tx
            .try_lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false);

        f.debug_struct("OrchestratorRuntime")
            .field("config", &self.config)
            .field("queue_type", &queue_type)
            .field("events_type", &events_type)
            .field("budget_type", &budget_type)
            .field("dispatcher_type", &dispatcher_type)
            .field("scheduler", &self.scheduler)
            .field("library_actor_count", &library_actor_count)
            .field("runtime_task_count", &runtime_task_count)
            .field("mailbox_ready", &mailbox_ready)
            .field(
                "shutdown_cancelled",
                &self.task_graph.is_shutdown_requested(),
            )
            .finish()
    }
}

impl<Q, E, B> OrchestratorRuntime<Q, E, B>
where
    Q: QueueService + LeaseExpiryScanner + 'static,
    E: ScanEventBus
        + JobEventStream
        + crate::domain::scan::orchestration::runtime::ScanEventStream
        + 'static,
    B: WorkloadBudget + 'static,
{
    pub fn new(
        config: OrchestratorConfig,
        queue: Arc<Q>,
        events: Arc<E>,
        budget: Arc<B>,
        dispatcher: Arc<dyn JobDispatcher>,
        correlations: CorrelationCache,
    ) -> Self {
        let scheduler =
            WeightedFairScheduler::new(&config.queue, config.priority_weights);

        Self {
            config,
            queue,
            events,
            budget,
            dispatcher,
            correlations,
            scheduler,
            library_actors: Arc::new(RwLock::new(HashMap::new())),
            mailbox_tx: Arc::new(Mutex::new(None)),
            removed_jobs: broadcast::Sender::new(REMOVED_JOBS_BACKLOG),
            task_graph: RuntimeTaskGraph::new(),
        }
    }

    pub fn config(&self) -> &OrchestratorConfig {
        &self.config
    }

    pub fn queue(&self) -> Arc<Q> {
        Arc::clone(&self.queue)
    }

    pub fn events(&self) -> Arc<E> {
        Arc::clone(&self.events)
    }

    pub fn budget(&self) -> Arc<B> {
        Arc::clone(&self.budget)
    }

    pub fn dispatcher(&self) -> Arc<dyn JobDispatcher> {
        Arc::clone(&self.dispatcher)
    }

    pub fn correlations(&self) -> CorrelationCache {
        self.correlations.clone()
    }

    pub fn enqueuer(&self) -> PipelineEnqueuer<Q, E> {
        PipelineEnqueuer::new(
            self.queue(),
            self.events(),
            self.correlations.clone(),
        )
    }

    pub fn scheduler(&self) -> WeightedFairScheduler {
        self.scheduler.clone()
    }

    /// Remove scheduler counts and reservations after a library's durable jobs
    /// have been deleted.
    pub async fn forget_library_scheduler_state(&self, library_id: LibraryId) {
        self.scheduler.forget_library(library_id).await;
    }

    /// Count the schedulable work again, after it changed without job events.
    pub async fn refresh_scheduler(&self) -> Result<()> {
        self.task_graph
            .prime_scheduler_from_persistence(self.queue(), self.scheduler())
            .await
    }

    /// Follow up on a cancelled run whose jobs have just left the queue.
    ///
    /// Workers that hold one of them stop at their next await and report it
    /// themselves. The others are reported here, and are no longer offered.
    pub async fn forget_removed_jobs(
        &self,
        library_id: LibraryId,
        correlation_id: Uuid,
        removed: &[RemovedJob],
    ) {
        let (leased, waiting): (Vec<_>, Vec<_>) =
            removed.iter().partition(|job| job.was_leased);
        if !leased.is_empty() {
            let leased = leased.iter().map(|job| job.job_id).collect();
            // Without a receiver there is no worker to stop.
            let _ = self.removed_jobs.send(Arc::new(leased));
        }
        self.correlations
            .forget(waiting.iter().map(|job| job.job_id))
            .await;
        if let Err(error) = self.refresh_scheduler().await {
            tracing::warn!(
                library = %library_id,
                %error,
                "scheduler keeps offering cancelled jobs until the next check"
            );
        }
        for job in waiting {
            let event = JobEvent {
                meta: EventMeta::new(
                    Some(correlation_id),
                    library_id,
                    job.dedupe_key.clone(),
                    job.kind.stored_path(&job.dedupe_key).and_then(|path| {
                        ferrex_model::SubjectKey::path(path).ok()
                    }),
                ),
                payload: JobEventPayload::Cancelled {
                    job_id: job.job_id,
                    kind: job.kind,
                    priority: job.priority,
                },
            };
            if let Err(error) = self.events.publish(event).await {
                tracing::warn!(job = %job.job_id, %error, "cancelled job was not announced");
            }
        }
    }

    pub async fn register_library_actor(
        &self,
        library_id: LibraryId,
        actor: LibraryActorHandle,
    ) -> Result<()> {
        let mut guard = self.library_actors.write().await;
        guard.insert(library_id, actor);
        Ok(())
    }

    /// Remove and shut down a library actor so no new work can be accepted for
    /// a library that is about to be deleted.
    pub async fn unregister_library_actor(
        &self,
        library_id: LibraryId,
    ) -> Result<bool> {
        let actor = {
            let mut guard = self.library_actors.write().await;
            guard.remove(&library_id)
        };

        let Some(actor) = actor else {
            return Ok(false);
        };

        let shutdown_result = actor
            .lock()
            .await
            .handle_command(LibraryActorCommand::Shutdown)
            .await;
        if let Err(error) = shutdown_result {
            self.library_actors.write().await.insert(library_id, actor);
            return Err(error);
        }
        Ok(true)
    }

    pub async fn library_actor(
        &self,
        library_id: LibraryId,
    ) -> Option<LibraryActorHandle> {
        let guard = self.library_actors.read().await;
        guard.get(&library_id).cloned()
    }

    pub async fn library_ids(&self) -> Vec<LibraryId> {
        let guard = self.library_actors.read().await;
        guard.keys().cloned().collect()
    }

    pub async fn start(&self) -> Result<()> {
        let recovered_expired = self.queue.scan_expired_leases().await?;
        if recovered_expired > 0 {
            tracing::info!(
                recovered_expired,
                "recovered expired leases before scheduler priming"
            );
        }
        self.task_graph
            .prime_scheduler_from_persistence(self.queue(), self.scheduler())
            .await?;

        self.task_graph
            .spawn_scheduler_observer(
                self.queue(),
                self.events(),
                self.scheduler(),
                self.correlations.clone(),
            )
            .await;

        self.task_graph
            .spawn_domain_event_router(self.events(), self.enqueuer())
            .await;

        self.spawn_worker_pool(
            JobKind::FolderScan,
            self.config.queue.max_parallel_scans,
        )
        .await;
        self.spawn_worker_pool(
            JobKind::SeriesResolve,
            self.config.queue.max_parallel_series_resolve,
        )
        .await;
        self.spawn_worker_pool(
            JobKind::MediaAnalyze,
            self.config.queue.max_parallel_analyses,
        )
        .await;
        self.spawn_worker_pool(
            JobKind::MetadataEnrich,
            self.config.queue.max_parallel_metadata,
        )
        .await;
        self.spawn_worker_pool(
            JobKind::EpisodeMatch,
            self.config.queue.max_parallel_metadata,
        )
        .await;
        self.spawn_worker_pool(
            JobKind::IndexUpsert,
            self.config.queue.max_parallel_index,
        )
        .await;
        self.spawn_worker_pool(
            JobKind::ImageFetch,
            self.config.queue.max_parallel_image_fetch,
        )
        .await;
        self.spawn_worker_pool(
            JobKind::TranscriptExtract,
            self.config.queue.max_parallel_transcript_extract,
        )
        .await;

        self.task_graph
            .spawn_housekeeper(
                self.queue(),
                self.scheduler(),
                std::time::Duration::from_millis(
                    self.config.lease.housekeeper_interval_ms,
                ),
            )
            .await;

        self.start_mailbox_runner().await?;

        Ok(())
    }
}

impl<Q, E, B> OrchestratorRuntime<Q, E, B>
where
    Q: QueueService + LeaseExpiryScanner + 'static,
    E: ScanEventBus
        + JobEventStream
        + crate::domain::scan::orchestration::runtime::ScanEventStream
        + 'static,
    B: WorkloadBudget + 'static,
{
    async fn spawn_worker_pool(&self, kind: JobKind, parallelism: usize) {
        self.task_graph
            .spawn_worker_pool(
                kind,
                parallelism,
                self.config.lease,
                self.queue(),
                self.events(),
                self.budget(),
                self.dispatcher(),
                Arc::clone(&self.mailbox_tx),
                self.correlations.clone(),
                self.scheduler(),
                &self.removed_jobs,
            )
            .await;
    }

    pub async fn start_mailbox_runner(&self) -> Result<()> {
        self.task_graph
            .start_mailbox_runner(
                Arc::clone(&self.mailbox_tx),
                Arc::clone(&self.library_actors),
                self.enqueuer(),
                self.events(),
            )
            .await
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.task_graph
            .shutdown(
                Arc::clone(&self.mailbox_tx),
                Arc::clone(&self.library_actors),
            )
            .await
    }

    #[cfg(test)]
    async fn runtime_task_count(&self) -> usize {
        self.task_graph.task_count().await
    }
}

impl<Q, E, B> OrchestratorRuntime<Q, E, B>
where
    Q: QueueService + LeaseExpiryScanner + 'static,
    E: ScanEventBus
        + JobEventStream
        + crate::domain::scan::orchestration::runtime::ScanEventStream
        + 'static,
    B: WorkloadBudget + 'static,
{
    pub async fn submit_library_command(
        &self,
        library_id: LibraryId,
        command: LibraryActorCommand,
    ) -> Result<()> {
        let tx = {
            let guard = self.mailbox_tx.lock().await;
            guard.clone().ok_or_else(|| {
                MediaError::Internal("mailbox not started".into())
            })?
        };
        tx.send(OrchestratorCommand::Library {
            library_id,
            command,
            completion: None,
        })
        .await
        .map_err(|e| MediaError::Internal(format!("mailbox send failed: {e}")))
    }

    pub async fn submit_library_command_and_wait(
        &self,
        library_id: LibraryId,
        command: LibraryActorCommand,
    ) -> Result<()> {
        let tx = {
            let guard = self.mailbox_tx.lock().await;
            guard.clone().ok_or_else(|| {
                MediaError::Internal("mailbox not started".into())
            })?
        };
        let (completion_tx, completion_rx) = oneshot::channel();
        tx.send(OrchestratorCommand::Library {
            library_id,
            command,
            completion: Some(completion_tx),
        })
        .await
        .map_err(|e| {
            MediaError::Internal(format!("mailbox send failed: {e}"))
        })?;

        completion_rx.await.map_err(|err| {
            MediaError::Internal(format!("mailbox response dropped: {err}"))
        })?
    }
}

#[async_trait::async_trait]
impl<Q, E, B> LibraryCommandExecutor for OrchestratorRuntime<Q, E, B>
where
    Q: QueueService + LeaseExpiryScanner + 'static,
    E: ScanEventBus
        + JobEventStream
        + crate::domain::scan::orchestration::runtime::ScanEventStream
        + 'static,
    B: WorkloadBudget + 'static,
{
    async fn execute_library_command(
        &self,
        library_id: LibraryId,
        command: LibraryActorCommand,
    ) -> Result<()> {
        self.submit_library_command_and_wait(library_id, command)
            .await
    }
}

/// Helper for constructing a runtime with explicit dependencies.
pub struct OrchestratorRuntimeBuilder<Q, E, B>
where
    Q: QueueService + LeaseExpiryScanner + 'static,
    E: ScanEventBus
        + JobEventStream
        + crate::domain::scan::orchestration::runtime::ScanEventStream
        + 'static,
    B: WorkloadBudget + 'static,
{
    config: OrchestratorConfig,
    queue: Option<Arc<Q>>,
    events: Option<Arc<E>>,
    budget: Option<Arc<B>>,
    dispatcher: Option<Arc<dyn JobDispatcher>>,
    correlations: Option<CorrelationCache>,
}

impl<Q, E, B> fmt::Debug for OrchestratorRuntimeBuilder<Q, E, B>
where
    Q: QueueService + LeaseExpiryScanner + 'static,
    E: ScanEventBus
        + JobEventStream
        + crate::domain::scan::orchestration::runtime::ScanEventStream
        + 'static,
    B: WorkloadBudget + 'static,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("OrchestratorRuntimeBuilder");
        debug.field("config", &self.config);
        debug.field("queue_set", &self.queue.is_some());
        debug.field("events_set", &self.events.is_some());
        debug.field("budget_set", &self.budget.is_some());
        debug.field("dispatcher_set", &self.dispatcher.is_some());
        debug.field("correlations_set", &self.correlations.is_some());

        if self.queue.is_some() {
            debug.field("queue_type", &type_name::<Q>());
        }
        if self.events.is_some() {
            debug.field("events_type", &type_name::<E>());
        }
        if self.budget.is_some() {
            debug.field("budget_type", &type_name::<B>());
        }

        debug.finish()
    }
}

impl<Q, E, B> OrchestratorRuntimeBuilder<Q, E, B>
where
    Q: QueueService + LeaseExpiryScanner + 'static,
    E: ScanEventBus
        + JobEventStream
        + crate::domain::scan::orchestration::runtime::ScanEventStream
        + 'static,
    B: WorkloadBudget + 'static,
{
    pub fn new(config: OrchestratorConfig) -> Self {
        Self {
            config,
            queue: None,
            events: None,
            budget: None,
            dispatcher: None,
            correlations: None,
        }
    }

    pub fn with_queue(mut self, queue: Arc<Q>) -> Self {
        self.queue = Some(queue);
        self
    }

    pub fn with_events(mut self, events: Arc<E>) -> Self {
        self.events = Some(events);
        self
    }

    pub fn with_budget(mut self, budget: Arc<B>) -> Self {
        self.budget = Some(budget);
        self
    }

    pub fn with_dispatcher(
        mut self,
        dispatcher: Arc<dyn JobDispatcher>,
    ) -> Self {
        self.dispatcher = Some(dispatcher);
        self
    }

    pub fn with_correlations(mut self, correlations: CorrelationCache) -> Self {
        self.correlations = Some(correlations);
        self
    }

    pub fn build(self) -> Result<OrchestratorRuntime<Q, E, B>> {
        let queue = self.queue.ok_or_else(|| {
            MediaError::Internal("queue dependency missing".into())
        })?;
        let events = self.events.ok_or_else(|| {
            MediaError::Internal("event publisher dependency missing".into())
        })?;
        let budget = self.budget.ok_or_else(|| {
            MediaError::Internal("budget manager dependency missing".into())
        })?;
        let dispatcher = self.dispatcher.ok_or_else(|| {
            MediaError::Internal("dispatcher dependency missing".into())
        })?;
        let correlations = self.correlations.unwrap_or_default();

        Ok(OrchestratorRuntime::new(
            self.config,
            queue,
            events,
            budget,
            dispatcher,
            correlations,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::scan::orchestration::budget::{
        BudgetToken, InMemoryBudget, WorkloadType,
    };
    use crate::domain::scan::orchestration::context::{
        FolderScanContext, MovieFolderScanContext, MovieRootPath,
    };
    use crate::domain::scan::orchestration::dispatcher::DispatchStatus;
    use crate::domain::scan::orchestration::events::{
        EventMeta, JobEvent, JobEventPayload, JobEventPublisher,
    };
    use crate::domain::scan::orchestration::job::{
        EnqueueRequest, FolderScanJob, JobHandle, JobId, JobPayload,
        JobPriority, JobRecord, JobState, ScanReason,
    };
    use crate::domain::scan::orchestration::lease::{
        DequeueRequest, JobLease, LeaseId, LeaseRenewal, QueueSelector,
    };
    use crate::domain::scan::orchestration::persistence::PostgresQueueService;
    use crate::domain::scan::orchestration::queue::{
        FailOutcome, QueueTransitionOutcome, ReadyQueueCount,
    };
    use crate::domain::scan::orchestration::runtime::InProcJobEventBus;
    use crate::types::ids::LibraryId;
    use async_trait::async_trait;
    use sqlx::PgPool;
    use std::collections::{HashMap, VecDeque};
    use std::fmt;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;
    use tokio::sync::Mutex as TokioMutex;
    use tokio::time;
    use uuid::Uuid;

    #[derive(Default)]
    struct DispatcherState {
        active: HashMap<LibraryId, usize>,
        max_seen: HashMap<LibraryId, usize>,
        completions: Vec<(LibraryId, JobPriority)>,
    }

    impl fmt::Debug for DispatcherState {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("DispatcherState")
                .field("active_libraries", &self.active.len())
                .field("max_seen_entries", &self.max_seen.len())
                .field("completion_count", &self.completions.len())
                .finish()
        }
    }

    struct TestDispatcher {
        delay: Duration,
        state: TokioMutex<DispatcherState>,
    }

    impl TestDispatcher {
        fn new(delay: Duration) -> Self {
            Self {
                delay,
                state: TokioMutex::new(DispatcherState::default()),
            }
        }
    }

    #[async_trait]
    impl JobDispatcher for TestDispatcher {
        async fn dispatch(&self, lease: &JobLease) -> DispatchStatus {
            record_dispatch_start(&self.state, lease).await;
            time::sleep(self.delay).await;
            record_dispatch_finish(&self.state, lease).await;

            DispatchStatus::Success
        }
    }

    struct ScriptedDispatcher {
        delay: Duration,
        statuses: TokioMutex<VecDeque<DispatchStatus>>,
        state: TokioMutex<DispatcherState>,
    }

    impl ScriptedDispatcher {
        fn new(delay: Duration, statuses: Vec<DispatchStatus>) -> Self {
            Self {
                delay,
                statuses: TokioMutex::new(VecDeque::from(statuses)),
                state: TokioMutex::new(DispatcherState::default()),
            }
        }

        async fn max_seen(&self, library_id: LibraryId) -> usize {
            self.state
                .lock()
                .await
                .max_seen
                .get(&library_id)
                .copied()
                .unwrap_or_default()
        }
    }

    #[async_trait]
    impl JobDispatcher for ScriptedDispatcher {
        async fn dispatch(&self, lease: &JobLease) -> DispatchStatus {
            record_dispatch_start(&self.state, lease).await;
            time::sleep(self.delay).await;
            record_dispatch_finish(&self.state, lease).await;

            self.statuses
                .lock()
                .await
                .pop_front()
                .unwrap_or(DispatchStatus::Success)
        }
    }

    #[derive(Default)]
    struct FirstCallNeverReturnsDispatcher {
        calls: AtomicUsize,
    }

    impl FirstCallNeverReturnsDispatcher {
        fn call_count(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl JobDispatcher for FirstCallNeverReturnsDispatcher {
        async fn dispatch(&self, _lease: &JobLease) -> DispatchStatus {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                std::future::pending::<DispatchStatus>().await
            } else {
                DispatchStatus::Success
            }
        }
    }

    async fn record_dispatch_start(
        state: &TokioMutex<DispatcherState>,
        lease: &JobLease,
    ) {
        let library_id = lease.job.payload.library_id();
        let mut state = state.lock().await;
        let current = {
            let counter = state.active.entry(library_id).or_insert(0);
            *counter += 1;
            *counter
        };

        let max_entry = state.max_seen.entry(library_id).or_insert(current);
        if current > *max_entry {
            *max_entry = current;
        }
    }

    async fn record_dispatch_finish(
        state: &TokioMutex<DispatcherState>,
        lease: &JobLease,
    ) {
        let library_id = lease.job.payload.library_id();
        let priority = lease.job.priority;
        let mut state = state.lock().await;
        if let Some(counter) = state.active.get_mut(&library_id) {
            *counter = counter.saturating_sub(1);
        }
        state.completions.push((library_id, priority));
    }

    #[derive(Default)]
    struct RecordingQueue {
        state: TokioMutex<RecordingQueueState>,
    }

    #[derive(Default)]
    struct RecordingQueueState {
        ready: VecDeque<JobRecord>,
        leased: HashMap<LeaseId, JobLease>,
        selectors: Vec<QueueSelector>,
        completed: usize,
        failures: usize,
        dead_letters: usize,
        renewals: usize,
        expired_scans: usize,
        complete_outcomes: VecDeque<ScriptedTransitionOutcome>,
        fail_outcomes: VecDeque<ScriptedFailOutcome>,
        dead_letter_outcomes: VecDeque<ScriptedTransitionOutcome>,
    }

    #[derive(Clone, Copy, Debug)]
    enum ScriptedTransitionOutcome {
        Applied,
        Requeued,
        Error,
    }

    #[derive(Clone, Copy, Debug)]
    enum ScriptedFailOutcome {
        RetryScheduled,
        Requeued,
        Terminal(JobState),
    }

    #[derive(Clone, Copy, Debug, Default)]
    struct RecordingQueueStats {
        ready: usize,
        leased: usize,
        completed: usize,
        failures: usize,
        dead_letters: usize,
        renewals: usize,
    }

    impl RecordingQueue {
        fn with_ready(jobs: Vec<JobRecord>) -> Self {
            Self {
                state: TokioMutex::new(RecordingQueueState {
                    ready: VecDeque::from(jobs),
                    ..RecordingQueueState::default()
                }),
            }
        }

        async fn selectors(&self) -> Vec<QueueSelector> {
            self.state.lock().await.selectors.clone()
        }

        async fn stats(&self) -> RecordingQueueStats {
            let state = self.state.lock().await;
            RecordingQueueStats {
                ready: state.ready.len(),
                leased: state.leased.len(),
                completed: state.completed,
                failures: state.failures,
                dead_letters: state.dead_letters,
                renewals: state.renewals,
            }
        }

        async fn script_complete(&self, outcome: ScriptedTransitionOutcome) {
            self.state.lock().await.complete_outcomes.push_back(outcome);
        }

        async fn script_fail(&self, outcome: ScriptedFailOutcome) {
            self.state.lock().await.fail_outcomes.push_back(outcome);
        }

        async fn script_dead_letter(&self, outcome: ScriptedTransitionOutcome) {
            self.state
                .lock()
                .await
                .dead_letter_outcomes
                .push_back(outcome);
        }
    }

    #[async_trait]
    impl QueueService for RecordingQueue {
        async fn enqueue(&self, request: EnqueueRequest) -> Result<JobHandle> {
            let job = JobRecord::new(request.payload.clone(), request.priority);
            let handle =
                JobHandle::accepted(job.id, &job.payload, job.priority);
            self.state.lock().await.ready.push_back(job);
            Ok(handle)
        }

        async fn dequeue(
            &self,
            request: DequeueRequest,
        ) -> Result<Option<JobLease>> {
            let mut state = self.state.lock().await;
            if let Some(selector) = request.selector {
                state.selectors.push(selector);
            }

            let position = state.ready.iter().position(|job| {
                if job.payload.kind() != request.kind {
                    return false;
                }
                match request.selector {
                    Some(selector) => {
                        job.payload.library_id() == selector.library_id
                            && job.priority == selector.priority
                    }
                    None => true,
                }
            });

            let Some(position) = position else {
                return Ok(None);
            };

            let mut job = state
                .ready
                .remove(position)
                .expect("position came from ready queue");
            job.state = JobState::Leased;
            job.lease_owner = Some(request.worker_id.clone());
            let lease =
                JobLease::new(job, request.worker_id, request.lease_ttl);
            state.leased.insert(lease.lease_id, lease.clone());
            Ok(Some(lease))
        }

        async fn renew(&self, renewal: LeaseRenewal) -> Result<JobLease> {
            let mut state = self.state.lock().await;
            let lease = {
                let lease = state
                    .leased
                    .get_mut(&renewal.lease_id)
                    .ok_or_else(|| {
                        MediaError::NotFound(format!(
                            "lease {} not found",
                            renewal.lease_id.0
                        ))
                    })?;
                lease.renewals += 1;
                lease.expires_at = chrono::Utc::now() + renewal.extend_by;
                lease.clone()
            };
            state.renewals += 1;
            Ok(lease)
        }

        async fn complete(&self, lease_id: LeaseId) -> Result<()> {
            let mut state = self.state.lock().await;
            state.leased.remove(&lease_id).ok_or_else(|| {
                MediaError::NotFound(format!("lease {} not found", lease_id.0))
            })?;
            state.completed += 1;
            Ok(())
        }

        async fn complete_with_outcome(
            &self,
            lease_id: LeaseId,
        ) -> Result<QueueTransitionOutcome> {
            let scripted =
                self.state.lock().await.complete_outcomes.pop_front();
            match scripted.unwrap_or(ScriptedTransitionOutcome::Applied) {
                ScriptedTransitionOutcome::Applied => {
                    self.complete(lease_id).await?;
                    Ok(QueueTransitionOutcome::Applied)
                }
                ScriptedTransitionOutcome::Requeued => {
                    Err(MediaError::Internal(
                        "scripted completion cannot requeue".into(),
                    ))
                }
                ScriptedTransitionOutcome::Error => Err(MediaError::Internal(
                    "scripted complete persistence failure".into(),
                )),
            }
        }

        async fn fail(
            &self,
            lease_id: LeaseId,
            retryable: bool,
            _error: Option<String>,
        ) -> Result<()> {
            let mut state = self.state.lock().await;
            let mut lease =
                state.leased.remove(&lease_id).ok_or_else(|| {
                    MediaError::NotFound(format!(
                        "lease {} not found",
                        lease_id.0
                    ))
                })?;
            state.failures += 1;
            if retryable {
                lease.job.state = JobState::Ready;
                lease.job.lease_owner = None;
                lease.job.lease_expires_at = None;
                state.ready.push_back(lease.job);
            }
            Ok(())
        }

        async fn fail_with_outcome(
            &self,
            lease_id: LeaseId,
            retryable: bool,
            error: Option<String>,
        ) -> Result<FailOutcome> {
            let scripted = self.state.lock().await.fail_outcomes.pop_front();
            let outcome = scripted.unwrap_or(if retryable {
                ScriptedFailOutcome::RetryScheduled
            } else {
                ScriptedFailOutcome::Terminal(JobState::Failed)
            });

            match outcome {
                ScriptedFailOutcome::RetryScheduled => {
                    self.fail(lease_id, true, error).await?;
                    Ok(FailOutcome::RetryScheduled)
                }
                ScriptedFailOutcome::Requeued => {
                    let mut state = self.state.lock().await;
                    let mut lease =
                        state.leased.remove(&lease_id).ok_or_else(|| {
                            MediaError::NotFound(format!(
                                "lease {} not found",
                                lease_id.0
                            ))
                        })?;
                    lease.job.state = JobState::Ready;
                    lease.job.attempts = 0;
                    lease.job.lease_owner = None;
                    lease.job.lease_expires_at = None;
                    state.failures += 1;
                    state.ready.push_back(lease.job);
                    Ok(FailOutcome::Requeued)
                }
                ScriptedFailOutcome::Terminal(state) => {
                    let mut queue_state = self.state.lock().await;
                    queue_state.leased.remove(&lease_id).ok_or_else(|| {
                        MediaError::NotFound(format!(
                            "lease {} not found",
                            lease_id.0
                        ))
                    })?;
                    queue_state.failures += 1;
                    match state {
                        JobState::Completed => queue_state.completed += 1,
                        JobState::DeadLetter => queue_state.dead_letters += 1,
                        _ => {}
                    }
                    Ok(FailOutcome::Terminal { state })
                }
            }
        }

        async fn dead_letter(
            &self,
            lease_id: LeaseId,
            _error: Option<String>,
        ) -> Result<()> {
            let mut state = self.state.lock().await;
            state.leased.remove(&lease_id).ok_or_else(|| {
                MediaError::NotFound(format!("lease {} not found", lease_id.0))
            })?;
            state.dead_letters += 1;
            Ok(())
        }

        async fn dead_letter_with_outcome(
            &self,
            lease_id: LeaseId,
            error: Option<String>,
        ) -> Result<QueueTransitionOutcome> {
            let scripted =
                self.state.lock().await.dead_letter_outcomes.pop_front();
            match scripted.unwrap_or(ScriptedTransitionOutcome::Applied) {
                ScriptedTransitionOutcome::Applied => {
                    self.dead_letter(lease_id, error).await?;
                    Ok(QueueTransitionOutcome::Applied)
                }
                ScriptedTransitionOutcome::Requeued => {
                    let mut state = self.state.lock().await;
                    let mut lease =
                        state.leased.remove(&lease_id).ok_or_else(|| {
                            MediaError::NotFound(format!(
                                "lease {} not found",
                                lease_id.0
                            ))
                        })?;
                    lease.job.state = JobState::Ready;
                    lease.job.attempts = 0;
                    lease.job.lease_owner = None;
                    lease.job.lease_expires_at = None;
                    state.failures += 1;
                    state.ready.push_back(lease.job);
                    Ok(QueueTransitionOutcome::Requeued)
                }
                ScriptedTransitionOutcome::Error => Err(MediaError::Internal(
                    "scripted dead-letter persistence failure".into(),
                )),
            }
        }

        async fn queue_depth(&self, kind: JobKind) -> Result<usize> {
            Ok(self
                .state
                .lock()
                .await
                .ready
                .iter()
                .filter(|job| job.payload.kind() == kind)
                .count())
        }

        async fn release_dependency(
            &self,
            _library_id: LibraryId,
            _dependency_key: &crate::domain::scan::orchestration::job::DependencyKey,
        ) -> Result<u64> {
            Ok(0)
        }

        async fn ready_counts_grouped(&self) -> Result<Vec<ReadyQueueCount>> {
            let state = self.state.lock().await;
            let mut grouped: HashMap<
                (JobKind, LibraryId, JobPriority),
                (usize, usize),
            > = HashMap::new();
            for job in &state.ready {
                grouped
                    .entry((
                        job.payload.kind(),
                        job.payload.library_id(),
                        job.priority,
                    ))
                    .or_default()
                    .0 += 1;
            }
            for lease in state.leased.values() {
                grouped
                    .entry((
                        lease.job.payload.kind(),
                        lease.job.payload.library_id(),
                        lease.job.priority,
                    ))
                    .or_default()
                    .1 += 1;
            }

            Ok(grouped
                .into_iter()
                .map(|((kind, library_id, priority), (ready, leased))| {
                    ReadyQueueCount {
                        kind,
                        library_id,
                        priority,
                        ready,
                        leased,
                    }
                })
                .collect())
        }
    }

    #[async_trait]
    impl LeaseExpiryScanner for RecordingQueue {
        async fn scan_expired_leases(&self) -> Result<u64> {
            self.state.lock().await.expired_scans += 1;
            Ok(0)
        }
    }

    fn folder_scan_record(
        library_id: LibraryId,
        path: &str,
        priority: JobPriority,
    ) -> JobRecord {
        let context = FolderScanContext::Movie(MovieFolderScanContext {
            library_id,
            movie_root_path: MovieRootPath::try_new(path)
                .expect("valid test movie root"),
        });
        let payload = JobPayload::FolderScan(FolderScanJob {
            context,
            scan_reason: ScanReason::BulkSeed,
            enqueue_time: chrono::Utc::now(),
            device_id: None,
        });
        JobRecord::new(payload, priority)
    }

    /// Passes every worker through the `has_budget` preflight so several can
    /// lease jobs and then wait in `acquire` for the wrapped budget's slots.
    struct AlwaysAdmitBudget(InMemoryBudget);

    #[async_trait]
    impl WorkloadBudget for AlwaysAdmitBudget {
        async fn try_acquire(
            &self,
            workload: WorkloadType,
            library_id: LibraryId,
        ) -> Result<Option<Arc<BudgetToken>>> {
            self.0.try_acquire(workload, library_id).await
        }

        async fn acquire(
            &self,
            workload: WorkloadType,
            library_id: LibraryId,
        ) -> Result<Arc<BudgetToken>> {
            self.0.acquire(workload, library_id).await
        }

        async fn release(&self, token: Arc<BudgetToken>) -> Result<()> {
            self.0.release(token).await
        }

        async fn utilization(
            &self,
            workload: WorkloadType,
        ) -> Result<(usize, usize)> {
            self.0.utilization(workload).await
        }

        async fn has_budget(&self, _workload: WorkloadType) -> Result<bool> {
            Ok(true)
        }
    }

    fn single_scan_worker_config() -> OrchestratorConfig {
        let mut config = OrchestratorConfig::default();
        config.queue.max_parallel_scans = 1;
        config.queue.max_parallel_series_resolve = 0;
        config.queue.max_parallel_analyses = 0;
        config.queue.max_parallel_metadata = 0;
        config.queue.max_parallel_index = 0;
        config.queue.max_parallel_image_fetch = 0;
        config.queue.max_parallel_transcript_extract = 0;
        config.queue.default_library_cap = 1;
        config.budget.library_scan_limit = 1;
        config.lease.housekeeper_interval_ms = 10_000;
        config
    }

    async fn wait_for_worker_accounting_to_release(
        runtime: &OrchestratorRuntime<
            RecordingQueue,
            InProcJobEventBus,
            InMemoryBudget,
        >,
        budget: &InMemoryBudget,
        library_id: LibraryId,
    ) {
        time::timeout(Duration::from_secs(2), async {
            loop {
                let scheduler_idle = runtime
                    .scheduler()
                    .snapshot()
                    .await
                    .get(&library_id)
                    .copied()
                    .unwrap_or_default()
                    == (0, 0);
                let (in_use, _) = budget
                    .utilization(WorkloadType::LibraryScan)
                    .await
                    .expect("budget utilization");
                if scheduler_idle && in_use == 0 {
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("worker releases scheduler and budget accounting");
    }

    #[tokio::test]
    async fn task_graph_tracks_startup_tasks_and_shutdown_drains_them() {
        let mut config = OrchestratorConfig::default();
        config.queue.max_parallel_scans = 0;
        config.queue.max_parallel_series_resolve = 0;
        config.queue.max_parallel_analyses = 0;
        config.queue.max_parallel_metadata = 0;
        config.queue.max_parallel_index = 0;
        config.queue.max_parallel_image_fetch = 0;
        config.queue.max_parallel_transcript_extract = 0;

        let queue = Arc::new(RecordingQueue::default());
        let events = Arc::new(InProcJobEventBus::new(32));
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
        let dispatcher =
            Arc::new(TestDispatcher::new(Duration::from_millis(0)));

        let runtime = OrchestratorRuntimeBuilder::new(config)
            .with_queue(queue)
            .with_events(events)
            .with_budget(budget)
            .with_dispatcher(dispatcher)
            .build()
            .expect("runtime build");

        runtime.start().await.expect("runtime start");

        assert_eq!(
            runtime.runtime_task_count().await,
            4,
            "scheduler observer, domain router, housekeeper, and mailbox runner are tracked"
        );

        runtime.shutdown().await.expect("runtime shutdown succeeds");
        assert_eq!(
            runtime.runtime_task_count().await,
            0,
            "shutdown drains all tracked runtime tasks"
        );
    }

    #[tokio::test]
    async fn worker_pool_uses_scheduler_selectors_and_balances_lifecycle_accounting()
     {
        let library_id = LibraryId::new();
        let mut config = OrchestratorConfig::default();
        config.queue.max_parallel_scans = 2;
        config.queue.max_parallel_series_resolve = 0;
        config.queue.max_parallel_analyses = 0;
        config.queue.max_parallel_metadata = 0;
        config.queue.max_parallel_index = 0;
        config.queue.max_parallel_image_fetch = 0;
        config.queue.max_parallel_transcript_extract = 0;
        config.queue.default_library_cap = 1;
        config.budget.library_scan_limit = 2;
        config.lease.lease_ttl_secs = 1;
        config.lease.renew_at_fraction = 0.0;
        config.lease.renew_min_margin_ms = 950;
        config.lease.housekeeper_interval_ms = 10;

        let queue = Arc::new(RecordingQueue::with_ready(vec![
            folder_scan_record(library_id, "/library/movie-a", JobPriority::P1),
            folder_scan_record(library_id, "/library/movie-b", JobPriority::P1),
        ]));
        let events = Arc::new(InProcJobEventBus::new(64));
        let mut job_events = events.subscribe();
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
        let dispatcher = Arc::new(ScriptedDispatcher::new(
            Duration::from_millis(120),
            vec![
                DispatchStatus::Retry {
                    error: "transient".into(),
                },
                DispatchStatus::DeadLetter {
                    error: "terminal".into(),
                },
                DispatchStatus::Success,
            ],
        ));

        let runtime = OrchestratorRuntimeBuilder::new(config)
            .with_queue(queue.clone())
            .with_events(events)
            .with_budget(budget.clone())
            .with_dispatcher(dispatcher.clone())
            .build()
            .expect("runtime build");

        runtime.start().await.expect("runtime start");

        time::timeout(Duration::from_secs(5), async {
            loop {
                let stats = queue.stats().await;
                if stats.completed == 1
                    && stats.failures == 1
                    && stats.dead_letters == 1
                {
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("worker lifecycle reached terminal outcomes");

        let selectors = queue.selectors().await;
        assert!(
            selectors.len() >= 3,
            "retry causes the requeued job to be selected again"
        );
        assert!(
            selectors
                .iter()
                .all(|selector| selector.library_id == library_id
                    && selector.priority == JobPriority::P1),
            "workers pass scheduler reservations through as queue selectors"
        );

        assert_eq!(
            dispatcher.max_seen(library_id).await,
            1,
            "per-library scheduler cap prevents concurrent dispatches"
        );

        let stats = queue.stats().await;
        assert!(
            stats.renewals > 0,
            "lease renewal task renews active dispatches"
        );

        let mut payloads = Vec::new();
        while let Ok(event) = job_events.try_recv() {
            payloads.push(event.payload);
        }

        assert_eq!(
            payloads
                .iter()
                .filter(|payload| matches!(
                    payload,
                    JobEventPayload::Dequeued { .. }
                ))
                .count(),
            3
        );
        assert!(payloads.iter().any(|payload| matches!(
            payload,
            JobEventPayload::LeaseRenewed { .. }
        )));
        assert_eq!(
            payloads
                .iter()
                .filter(|payload| matches!(
                    payload,
                    JobEventPayload::Failed {
                        retryable: true,
                        ..
                    }
                ))
                .count(),
            1
        );
        assert_eq!(
            payloads
                .iter()
                .filter(|payload| matches!(
                    payload,
                    JobEventPayload::DeadLettered { .. }
                ))
                .count(),
            1
        );
        assert_eq!(
            payloads
                .iter()
                .filter(|payload| matches!(
                    payload,
                    JobEventPayload::Completed { .. }
                ))
                .count(),
            1
        );

        let (in_use, _) = budget
            .utilization(WorkloadType::LibraryScan)
            .await
            .expect("budget utilization");
        assert_eq!(in_use, 0, "worker releases budget after dispatch");

        let scheduler_snapshot = runtime.scheduler().snapshot().await;
        assert_eq!(
            scheduler_snapshot
                .get(&library_id)
                .copied()
                .unwrap_or_default(),
            (0, 0),
            "scheduler inflight and ready accounting returns to zero"
        );

        runtime.shutdown().await.expect("runtime shutdown succeeds");
    }

    #[tokio::test]
    async fn waiting_worker_keeps_its_lease_renewed() {
        let library_id = LibraryId::new();
        let mut config = OrchestratorConfig::default();
        config.queue.max_parallel_scans = 2;
        config.queue.max_parallel_series_resolve = 0;
        config.queue.max_parallel_analyses = 0;
        config.queue.max_parallel_metadata = 0;
        config.queue.max_parallel_index = 0;
        config.queue.max_parallel_image_fetch = 0;
        config.queue.max_parallel_transcript_extract = 0;
        config.budget.library_scan_limit = 1;
        config.lease.lease_ttl_secs = 1;
        config.lease.renew_at_fraction = 0.5;
        config.lease.renew_min_margin_ms = 100;
        config.lease.housekeeper_interval_ms = 10_000;

        let queue = Arc::new(RecordingQueue::with_ready(vec![
            folder_scan_record(library_id, "/library/movie-a", JobPriority::P1),
            folder_scan_record(library_id, "/library/movie-b", JobPriority::P1),
        ]));
        let events = Arc::new(InProcJobEventBus::new(64));
        let budget = Arc::new(AlwaysAdmitBudget(InMemoryBudget::new(
            config.budget.clone(),
        )));
        let dispatcher = Arc::new(ScriptedDispatcher::new(
            Duration::from_millis(2_500),
            Vec::new(),
        ));

        let runtime = OrchestratorRuntimeBuilder::new(config)
            .with_queue(queue.clone())
            .with_events(events)
            .with_budget(budget.clone())
            .with_dispatcher(dispatcher)
            .build()
            .expect("runtime build");

        runtime.start().await.expect("runtime start");

        time::timeout(Duration::from_secs(1), async {
            loop {
                let (in_use, _) = budget
                    .utilization(WorkloadType::LibraryScan)
                    .await
                    .expect("budget utilization");
                if queue.stats().await.leased == 2 && in_use == 1 {
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("both workers lease a job while one holds the budget");

        // Outlive the 1 s TTL while the first dispatch (2.5 s) still holds the
        // only LibraryScan slot and the second worker waits in acquire.
        time::sleep(Duration::from_millis(1_300)).await;

        assert_eq!(
            budget
                .utilization(WorkloadType::LibraryScan)
                .await
                .expect("budget utilization"),
            (1, 1),
            "one worker holds the only slot and the other is still waiting"
        );
        {
            let state = queue.state.lock().await;
            assert_eq!(state.leased.len(), 2, "both jobs are still leased");
            let now = chrono::Utc::now();
            for lease in state.leased.values() {
                assert!(
                    lease.renewals > 0 && lease.expires_at > now,
                    "lease {} must stay renewed while its worker waits for \
                     budget (renewals {}, expires_at {})",
                    lease.lease_id.0,
                    lease.renewals,
                    lease.expires_at
                );
            }
        }

        runtime.shutdown().await.expect("runtime shutdown succeeds");
    }

    #[tokio::test]
    async fn dispatch_timeout_retries_never_returning_job_and_releases_accounting()
     {
        let library_id = LibraryId::new();
        let mut config = OrchestratorConfig::default();
        config.queue.max_parallel_scans = 1;
        config.queue.max_parallel_series_resolve = 0;
        config.queue.max_parallel_analyses = 0;
        config.queue.max_parallel_metadata = 0;
        config.queue.max_parallel_index = 0;
        config.queue.max_parallel_image_fetch = 0;
        config.queue.max_parallel_transcript_extract = 0;
        config.queue.default_library_cap = 1;
        config.budget.library_scan_limit = 1;
        config.lease.dispatch_timeout_ms = 25;
        config.lease.housekeeper_interval_ms = 10;

        let queue =
            Arc::new(RecordingQueue::with_ready(vec![folder_scan_record(
                library_id,
                "/library/timeout-movie",
                JobPriority::P1,
            )]));
        let events = Arc::new(InProcJobEventBus::new(64));
        let mut job_events = events.subscribe();
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
        let dispatcher = Arc::new(FirstCallNeverReturnsDispatcher::default());

        let runtime = OrchestratorRuntimeBuilder::new(config)
            .with_queue(queue.clone())
            .with_events(events)
            .with_budget(budget.clone())
            .with_dispatcher(dispatcher.clone())
            .build()
            .expect("runtime build");

        runtime.start().await.expect("runtime start");

        time::timeout(Duration::from_secs(2), async {
            loop {
                let stats = queue.stats().await;
                let scheduler_idle = runtime
                    .scheduler()
                    .snapshot()
                    .await
                    .get(&library_id)
                    .copied()
                    .unwrap_or_default()
                    == (0, 0);
                if stats.failures == 1 && stats.completed == 1 && scheduler_idle
                {
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("timed-out dispatch is retried and then completes");

        assert_eq!(dispatcher.call_count(), 2);
        let (in_use, _) = budget
            .utilization(WorkloadType::LibraryScan)
            .await
            .expect("budget utilization");
        assert_eq!(in_use, 0, "timeout releases the workload budget");

        let mut saw_retryable_timeout = false;
        while let Ok(event) = job_events.try_recv() {
            if matches!(
                event.payload,
                JobEventPayload::Failed {
                    retryable: true,
                    ..
                }
            ) {
                saw_retryable_timeout = true;
            }
        }
        assert!(
            saw_retryable_timeout,
            "timeout publishes a retryable failure event"
        );

        runtime.shutdown().await.expect("runtime shutdown succeeds");
    }

    #[tokio::test]
    async fn complete_persistence_failure_does_not_publish_terminal_success() {
        let library_id = LibraryId::new();
        let config = single_scan_worker_config();
        let queue =
            Arc::new(RecordingQueue::with_ready(vec![folder_scan_record(
                library_id,
                "/library/complete-persistence-failure",
                JobPriority::P1,
            )]));
        queue
            .script_complete(ScriptedTransitionOutcome::Error)
            .await;
        let events = Arc::new(InProcJobEventBus::new(64));
        let mut job_events = events.subscribe();
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
        let dispatcher = Arc::new(TestDispatcher::new(Duration::ZERO));

        let runtime = OrchestratorRuntimeBuilder::new(config)
            .with_queue(queue.clone())
            .with_events(events)
            .with_budget(budget.clone())
            .with_dispatcher(dispatcher)
            .build()
            .expect("runtime build");
        runtime.start().await.expect("runtime start");

        let mut payloads = Vec::new();
        time::timeout(Duration::from_secs(2), async {
            loop {
                let event = job_events
                    .recv()
                    .await
                    .expect("job event bus remains open");
                let done = matches!(
                    &event.payload,
                    JobEventPayload::Failed {
                        retryable: true,
                        ..
                    }
                );
                payloads.push(event.payload);
                if done {
                    break;
                }
            }
        })
        .await
        .expect("persistence uncertainty is published");

        wait_for_worker_accounting_to_release(
            &runtime,
            budget.as_ref(),
            library_id,
        )
        .await;
        time::sleep(Duration::from_millis(25)).await;
        while let Ok(event) = job_events.try_recv() {
            payloads.push(event.payload);
        }

        let stats = queue.stats().await;
        assert_eq!(stats.ready, 0);
        assert_eq!(
            stats.leased, 1,
            "failed persistence keeps the lease durable"
        );
        assert_eq!(stats.completed, 0);
        assert!(!payloads.iter().any(|payload| matches!(
            payload,
            JobEventPayload::Completed { .. }
        )));

        runtime.shutdown().await.expect("runtime shutdown succeeds");
    }

    #[tokio::test]
    async fn dead_letter_persistence_failure_does_not_publish_terminal_event() {
        let library_id = LibraryId::new();
        let config = single_scan_worker_config();
        let queue =
            Arc::new(RecordingQueue::with_ready(vec![folder_scan_record(
                library_id,
                "/library/dead-letter-persistence-failure",
                JobPriority::P1,
            )]));
        queue
            .script_dead_letter(ScriptedTransitionOutcome::Error)
            .await;
        let events = Arc::new(InProcJobEventBus::new(64));
        let mut job_events = events.subscribe();
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
        let dispatcher = Arc::new(ScriptedDispatcher::new(
            Duration::ZERO,
            vec![DispatchStatus::DeadLetter {
                error: "terminal dispatch failure".into(),
            }],
        ));

        let runtime = OrchestratorRuntimeBuilder::new(config)
            .with_queue(queue.clone())
            .with_events(events)
            .with_budget(budget.clone())
            .with_dispatcher(dispatcher)
            .build()
            .expect("runtime build");
        runtime.start().await.expect("runtime start");

        let mut payloads = Vec::new();
        time::timeout(Duration::from_secs(2), async {
            loop {
                let event = job_events
                    .recv()
                    .await
                    .expect("job event bus remains open");
                let done = matches!(
                    &event.payload,
                    JobEventPayload::Failed {
                        retryable: true,
                        ..
                    }
                );
                payloads.push(event.payload);
                if done {
                    break;
                }
            }
        })
        .await
        .expect("persistence uncertainty is published");

        wait_for_worker_accounting_to_release(
            &runtime,
            budget.as_ref(),
            library_id,
        )
        .await;
        time::sleep(Duration::from_millis(25)).await;
        while let Ok(event) = job_events.try_recv() {
            payloads.push(event.payload);
        }

        let stats = queue.stats().await;
        assert_eq!(stats.ready, 0);
        assert_eq!(
            stats.leased, 1,
            "failed persistence keeps the lease durable"
        );
        assert_eq!(stats.dead_letters, 0);
        assert!(!payloads.iter().any(|payload| matches!(
            payload,
            JobEventPayload::DeadLettered { .. }
        )));

        runtime.shutdown().await.expect("runtime shutdown succeeds");
    }

    #[tokio::test]
    async fn superseded_dead_letter_requeues_without_terminal_event() {
        let library_id = LibraryId::new();
        let config = single_scan_worker_config();
        let queue =
            Arc::new(RecordingQueue::with_ready(vec![folder_scan_record(
                library_id,
                "/library/superseded-dead-letter",
                JobPriority::P1,
            )]));
        queue
            .script_dead_letter(ScriptedTransitionOutcome::Requeued)
            .await;
        let events = Arc::new(InProcJobEventBus::new(64));
        let mut job_events = events.subscribe();
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
        let dispatcher = Arc::new(ScriptedDispatcher::new(
            Duration::ZERO,
            vec![
                DispatchStatus::DeadLetter {
                    error: "superseded terminal result".into(),
                },
                DispatchStatus::Success,
            ],
        ));

        let runtime = OrchestratorRuntimeBuilder::new(config)
            .with_queue(queue.clone())
            .with_events(events)
            .with_budget(budget.clone())
            .with_dispatcher(dispatcher)
            .build()
            .expect("runtime build");
        runtime.start().await.expect("runtime start");

        time::timeout(Duration::from_secs(2), async {
            loop {
                let stats = queue.stats().await;
                if stats.failures == 1 && stats.completed == 1 {
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("requeued work is immediately scheduled and completed");

        wait_for_worker_accounting_to_release(
            &runtime,
            budget.as_ref(),
            library_id,
        )
        .await;
        let mut payloads = Vec::new();
        while let Ok(event) = job_events.try_recv() {
            payloads.push(event.payload);
        }

        let stats = queue.stats().await;
        assert_eq!(stats.dead_letters, 0);
        assert_eq!(
            payloads
                .iter()
                .filter(|payload| matches!(
                    payload,
                    JobEventPayload::Dequeued { .. }
                ))
                .count(),
            2,
            "the requeued row must be advertised without waiting for housekeeper"
        );
        assert!(payloads.iter().any(|payload| matches!(
            payload,
            JobEventPayload::Failed {
                retryable: true,
                ..
            }
        )));
        assert!(!payloads.iter().any(|payload| matches!(
            payload,
            JobEventPayload::DeadLettered { .. }
        )));

        runtime.shutdown().await.expect("runtime shutdown succeeds");
    }

    #[tokio::test]
    async fn superseded_exhausted_failure_requeues_without_housekeeper() {
        let library_id = LibraryId::new();
        let config = single_scan_worker_config();
        let queue =
            Arc::new(RecordingQueue::with_ready(vec![folder_scan_record(
                library_id,
                "/library/superseded-exhausted-failure",
                JobPriority::P1,
            )]));
        queue.script_fail(ScriptedFailOutcome::Requeued).await;
        let events = Arc::new(InProcJobEventBus::new(64));
        let mut job_events = events.subscribe();
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
        let dispatcher = Arc::new(ScriptedDispatcher::new(
            Duration::ZERO,
            vec![
                DispatchStatus::Retry {
                    error: "superseded exhausted result".into(),
                },
                DispatchStatus::Success,
            ],
        ));

        let runtime = OrchestratorRuntimeBuilder::new(config)
            .with_queue(queue.clone())
            .with_events(events)
            .with_budget(budget.clone())
            .with_dispatcher(dispatcher)
            .build()
            .expect("runtime build");
        runtime.start().await.expect("runtime start");

        time::timeout(Duration::from_secs(2), async {
            loop {
                let stats = queue.stats().await;
                if stats.failures == 1 && stats.completed == 1 {
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("requeued exhausted work is immediately completed");
        wait_for_worker_accounting_to_release(
            &runtime,
            budget.as_ref(),
            library_id,
        )
        .await;

        let mut payloads = Vec::new();
        while let Ok(event) = job_events.try_recv() {
            payloads.push(event.payload);
        }
        let stats = queue.stats().await;
        assert_eq!(stats.dead_letters, 0);
        assert_eq!(
            payloads
                .iter()
                .filter(|payload| matches!(
                    payload,
                    JobEventPayload::Dequeued { .. }
                ))
                .count(),
            2,
            "FailOutcome::Requeued must advertise ready work before housekeeper"
        );
        assert!(payloads.iter().any(|payload| matches!(
            payload,
            JobEventPayload::Failed {
                retryable: true,
                ..
            }
        )));
        assert!(!payloads.iter().any(|payload| matches!(
            payload,
            JobEventPayload::DeadLettered { .. }
        )));

        runtime.shutdown().await.expect("runtime shutdown succeeds");
    }

    #[tokio::test]
    async fn retry_at_attempt_limit_publishes_durable_dead_letter_outcome() {
        let library_id = LibraryId::new();
        let config = single_scan_worker_config();
        let queue =
            Arc::new(RecordingQueue::with_ready(vec![folder_scan_record(
                library_id,
                "/library/retry-attempt-limit",
                JobPriority::P1,
            )]));
        queue
            .script_fail(ScriptedFailOutcome::Terminal(JobState::DeadLetter))
            .await;
        let events = Arc::new(InProcJobEventBus::new(64));
        let mut job_events = events.subscribe();
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
        let dispatcher = Arc::new(ScriptedDispatcher::new(
            Duration::ZERO,
            vec![DispatchStatus::Retry {
                error: "last retry failed".into(),
            }],
        ));

        let runtime = OrchestratorRuntimeBuilder::new(config)
            .with_queue(queue.clone())
            .with_events(events)
            .with_budget(budget.clone())
            .with_dispatcher(dispatcher)
            .build()
            .expect("runtime build");
        runtime.start().await.expect("runtime start");

        let mut payloads = Vec::new();
        time::timeout(Duration::from_secs(2), async {
            loop {
                let event = job_events
                    .recv()
                    .await
                    .expect("job event bus remains open");
                let done = matches!(
                    &event.payload,
                    JobEventPayload::DeadLettered { .. }
                );
                payloads.push(event.payload);
                if done {
                    break;
                }
            }
        })
        .await
        .expect("max-attempt retry publishes dead-letter event");

        wait_for_worker_accounting_to_release(
            &runtime,
            budget.as_ref(),
            library_id,
        )
        .await;
        while let Ok(event) = job_events.try_recv() {
            payloads.push(event.payload);
        }

        let stats = queue.stats().await;
        assert_eq!(stats.ready, 0, "terminal retry is not re-advertised");
        assert_eq!(stats.leased, 0);
        assert_eq!(stats.failures, 1);
        assert_eq!(stats.dead_letters, 1);
        assert!(!payloads.iter().any(|payload| matches!(
            payload,
            JobEventPayload::Failed {
                retryable: true,
                ..
            }
        )));

        runtime.shutdown().await.expect("runtime shutdown succeeds");
    }

    #[tokio::test]
    async fn scheduler_observer_skips_ready_for_merged_events() {
        let database_url = match std::env::var("DATABASE_URL") {
            Ok(url) => url,
            Err(_) => {
                eprintln!("skipping: DATABASE_URL not set");
                return;
            }
        };

        let pool = match PgPool::connect(&database_url).await {
            Ok(pool) => pool,
            Err(err) => {
                eprintln!(
                    "skipping: failed to connect to DATABASE_URL ({err})"
                );
                return;
            }
        };

        if let Err(err) = crate::MIGRATOR.run(&pool).await {
            eprintln!("skipping: migrations failed ({err})");
            return;
        }

        let library_id = LibraryId::new();

        let mut config = OrchestratorConfig::default();
        config.queue.max_parallel_scans = 0;
        config.queue.max_parallel_series_resolve = 0;
        config.queue.max_parallel_analyses = 0;
        config.queue.max_parallel_metadata = 0;
        config.queue.max_parallel_index = 0;
        config.queue.max_parallel_transcript_extract = 0;
        config.budget.library_scan_limit = 1;

        let queue = Arc::new(
            PostgresQueueService::new(pool.clone())
                .await
                .expect("queue init"),
        );
        let events = Arc::new(InProcJobEventBus::new(32));
        let budget = Arc::new(InMemoryBudget::new(config.budget.clone()));
        let dispatcher =
            Arc::new(TestDispatcher::new(Duration::from_millis(0)));

        let runtime = OrchestratorRuntimeBuilder::new(config)
            .with_queue(queue.clone())
            .with_events(events.clone())
            .with_budget(budget)
            .with_dispatcher(dispatcher)
            .with_correlations(CorrelationCache::default())
            .build()
            .expect("runtime build");

        runtime.start().await.expect("runtime start");

        let scheduler = runtime.scheduler();
        let correlations = runtime.correlations();

        let existing_job = JobId::new();
        let initial_correlation = Uuid::now_v7();
        let idempotency_key = format!("dedupe-{}", existing_job.0);

        let enqueued_event = JobEvent {
            meta: EventMeta::new(
                Some(initial_correlation),
                library_id,
                idempotency_key.clone(),
                None,
            ),
            payload: JobEventPayload::Enqueued {
                job_id: existing_job,
                kind: JobKind::FolderScan,
                priority: JobPriority::P1,
            },
        };

        events
            .publish(enqueued_event)
            .await
            .expect("publish enqueued event");

        time::timeout(Duration::from_secs(1), async {
            loop {
                let snapshot = scheduler.snapshot().await;
                if matches!(snapshot.get(&library_id), Some((_, ready)) if *ready == 1) {
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
            .await
            .expect("ready count reflected enqueued event");

        assert_eq!(
            correlations.fetch(&existing_job).await,
            Some(initial_correlation),
            "enqueued event should seed correlation cache",
        );

        if let Some(reservation) = scheduler.reserve(JobKind::FolderScan).await
        {
            scheduler.confirm(reservation.id).await;
            scheduler.record_completed(library_id).await;
        }

        time::timeout(Duration::from_secs(1), async {
            loop {
                let snapshot = scheduler.snapshot().await;
                if matches!(snapshot.get(&library_id), Some((_, ready)) if *ready == 0) {
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
            .await
            .expect("ready count drained after completion");

        let merged_job = JobId::new();
        let merged_correlation = Uuid::now_v7();

        let merged_event = JobEvent {
            meta: EventMeta::new(
                Some(merged_correlation),
                library_id,
                idempotency_key,
                None,
            ),
            payload: JobEventPayload::Merged {
                existing_job_id: existing_job,
                merged_job_id: merged_job,
                kind: JobKind::FolderScan,
                priority: JobPriority::P1,
            },
        };

        events
            .publish(merged_event)
            .await
            .expect("publish merged event");

        time::timeout(Duration::from_secs(1), async {
            loop {
                if correlations.fetch(&merged_job).await
                    == Some(merged_correlation)
                {
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("merged correlation recorded");

        let snapshot = scheduler.snapshot().await;
        assert_eq!(
            snapshot
                .get(&library_id)
                .map(|(_, ready)| *ready)
                .unwrap_or_default(),
            0,
            "merged events must not inflate ready counts",
        );

        assert_eq!(
            correlations.fetch(&existing_job).await,
            Some(initial_correlation),
            "existing correlation should remain stable after merge",
        );

        runtime.shutdown().await.expect("runtime shutdown succeeds");
    }
}
