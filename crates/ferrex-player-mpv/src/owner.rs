//! Dedicated serialized owner thread for [`crate::MpvSession`].

use std::{
    sync::mpsc::{
        self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError,
    },
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant},
};

use crate::{
    MpvEndFileReason, MpvEvent, MpvFormat, MpvFrameReply, MpvFrameRequest,
    MpvFunctionTable, MpvHookId, MpvHookRegistrationId, MpvLogLevel, MpvNode,
    MpvObservationId, MpvRequestId, MpvSession, MpvSessionConfig,
    MpvSessionError,
};
#[cfg(feature = "vulkan-render")]
use crate::{
    render::{
        MpvRenderUpdateSignal, MpvVulkanOutputProfile, MpvVulkanRenderContext,
        MpvVulkanRenderError,
    },
    render_owner::{
        MpvVulkanRenderClient, MpvVulkanRenderCreateRequest,
        MpvVulkanRenderOwner, MpvVulkanRenderStartup,
        MpvVulkanRenderWorkerError, PendingMpvVulkanRenderOwner,
    },
};

/// Timing bounds for the serialized owner thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MpvWorkerConfig {
    /// Maximum time to initialize the native core.
    pub startup_timeout: Duration,
    /// Maximum time a caller waits for native queue acceptance.
    pub request_timeout: Duration,
    /// Maximum time to drain stop/final events before native termination.
    pub shutdown_timeout: Duration,
    /// Recovery wake interval in case a platform loses an external signal.
    pub recovery_wake_interval: Duration,
}

impl Default for MpvWorkerConfig {
    fn default() -> Self {
        Self {
            startup_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(2),
            shutdown_timeout: Duration::from_secs(3),
            recovery_wake_interval: Duration::from_secs(1),
        }
    }
}

/// Result of ordered stop/event drain before the native core is destroyed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MpvShutdownReport {
    /// Stop request submitted during shutdown, if the core was still running.
    pub stop_request: Option<MpvRequestId>,
    /// Whether the matching async command reply was copied.
    pub stop_reply_received: bool,
    /// Whether an end-file event was copied during shutdown.
    pub end_file_received: bool,
    /// Whether the bounded drain reached its deadline.
    pub timed_out: bool,
    /// Number of copied native events forwarded during shutdown.
    pub forwarded_events: usize,
    /// Queueing failure, if stop could not be submitted.
    pub stop_error: Option<MpvSessionError>,
}

/// Failure to start or communicate with the serialized owner.
#[derive(Debug, thiserror::Error)]
pub enum MpvWorkerError {
    /// Native owner thread could not be spawned.
    #[error("could not spawn libmpv owner thread: {0}")]
    Spawn(#[source] std::io::Error),
    /// Session initialization failed on the owner thread.
    #[error("libmpv owner startup failed: {0}")]
    Startup(MpvSessionError),
    /// Owner did not complete startup within the configured bound.
    #[error("timed out waiting for libmpv owner startup")]
    StartupTimeout,
    /// Owner command channel is closed.
    #[error("libmpv owner command channel is closed")]
    CommandChannelClosed,
    /// Owner did not acknowledge a request within the configured bound.
    #[error("timed out waiting for libmpv owner request acknowledgement")]
    RequestTimeout,
    /// A serialized native operation failed.
    #[error(transparent)]
    Session(#[from] MpvSessionError),
    /// The dedicated Vulkan render owner failed.
    #[cfg(feature = "vulkan-render")]
    #[error(transparent)]
    VulkanRender(#[from] MpvVulkanRenderWorkerError),
    /// Owner thread panicked.
    #[error("libmpv owner thread panicked")]
    OwnerPanicked,
}

type Response<T> = SyncSender<Result<T, MpvSessionError>>;

#[cfg(feature = "vulkan-render")]
type VulkanContextResponse =
    SyncSender<Result<MpvVulkanRenderContext, MpvVulkanRenderError>>;

enum OwnerCommand {
    Command(Vec<String>, Response<MpvRequestId>),
    NodeCommand(MpvNode, Response<MpvRequestId>),
    Cancel(MpvRequestId, Response<()>),
    /// Answered by an event alone, so that nobody waits for it.
    CaptureFrame(MpvFrameRequest),
    SetProperty(String, MpvNode, Response<MpvRequestId>),
    GetProperty(String, MpvFormat, Response<MpvRequestId>),
    Observe(String, MpvFormat, Response<MpvObservationId>),
    Unobserve(MpvObservationId, Response<()>),
    AddHook(String, i32, Response<MpvHookRegistrationId>),
    ContinueHook(MpvHookId, Response<()>),
    SetEvent(u32, bool, Response<()>),
    SetLogLevel(MpvLogLevel, Response<()>),
    #[cfg(feature = "vulkan-render")]
    ApplyOutputProfile(MpvVulkanOutputProfile, SyncSender<Result<(), String>>),
    #[cfg(feature = "vulkan-render")]
    CreateVulkanRenderContext {
        request: MpvVulkanRenderCreateRequest,
        update_signal: std::sync::Arc<MpvRenderUpdateSignal>,
        response: VulkanContextResponse,
    },
    Shutdown(SyncSender<MpvShutdownReport>),
}

/// Revocable control-owner channel used only while render submissions are
/// excluded. A native handle is never exposed to the render owner.
#[cfg(feature = "vulkan-render")]
#[derive(Clone)]
pub(crate) struct MpvOutputProfileControl {
    command_tx: Sender<OwnerCommand>,
    owner_thread: Thread,
}

#[cfg(feature = "vulkan-render")]
impl MpvOutputProfileControl {
    pub(crate) fn apply(
        &self,
        profile: MpvVulkanOutputProfile,
    ) -> Result<(), String> {
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.command_tx
            .send(OwnerCommand::ApplyOutputProfile(profile, response_tx))
            .map_err(|_| "output profile control owner is closed".to_owned())?;
        self.owner_thread.unpark();
        // The owner bounds acknowledgment collection. Keep the submission gate
        // held until it has stopped applying this batch; a caller-side timeout
        // must not permit a render to race a partially applied profile.
        response_rx
            .recv()
            .map_err(|_| "output profile control owner stopped".to_owned())?
    }
}

/// Thread-safe command side of one serialized libmpv owner.
///
/// Native handles never cross this boundary. Every received [`MpvEvent`] owns
/// its complete payload and can be moved into an application reducer safely.
pub struct MpvWorker {
    command_tx: Sender<OwnerCommand>,
    event_rx: Receiver<MpvEvent>,
    owner_thread: Thread,
    join: Option<JoinHandle<()>>,
    config: MpvWorkerConfig,
    #[cfg(feature = "vulkan-render")]
    render_owner: Option<MpvVulkanRenderOwner>,
    shutdown_rx: Option<Receiver<MpvShutdownReport>>,
    shutdown_report: Option<MpvShutdownReport>,
}

impl std::fmt::Debug for MpvWorker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MpvWorker")
            .field("owner_thread", &self.owner_thread.id())
            .field("config", &self.config)
            .field("shutdown_report", &self.shutdown_report)
            .finish_non_exhaustive()
    }
}

impl MpvWorker {
    /// Spawn a thread, then create and initialize libmpv on that thread.
    pub fn spawn(
        functions: MpvFunctionTable,
        session_config: MpvSessionConfig,
        worker_config: MpvWorkerConfig,
    ) -> Result<Self, MpvWorkerError> {
        Self::spawn_inner(functions, session_config, worker_config, None)
    }

    /// Spawn an owner and emit a coalescible signal after copied events are
    /// available. Notification delivery is best-effort and never blocks the
    /// native owner; callers should use a bounded channel and drain all events
    /// after each signal.
    pub fn spawn_with_event_notifier(
        functions: MpvFunctionTable,
        session_config: MpvSessionConfig,
        worker_config: MpvWorkerConfig,
        event_notifier: SyncSender<()>,
    ) -> Result<Self, MpvWorkerError> {
        Self::spawn_inner(
            functions,
            session_config,
            worker_config,
            Some(event_notifier),
        )
    }

    /// Spawn the serialized control owner together with its dedicated Vulkan
    /// render owner.
    ///
    /// Context creation borrows the private control-owner handle exactly once.
    /// The returned client then routes every render operation to the separate
    /// render-only thread. If the startup carries a frame notifier, the same
    /// coalescible channel also wakes for copied control events.
    #[cfg(feature = "vulkan-render")]
    pub fn spawn_with_vulkan_renderer(
        functions: MpvFunctionTable,
        session_config: MpvSessionConfig,
        worker_config: MpvWorkerConfig,
        render_startup: MpvVulkanRenderStartup,
    ) -> Result<(Self, MpvVulkanRenderClient), MpvWorkerError> {
        let (request, render_config, notifier) = render_startup.into_parts();
        let pending = PendingMpvVulkanRenderOwner::prepare(
            render_config,
            notifier.clone(),
        )?;
        let mut worker = Self::spawn_inner(
            functions,
            session_config,
            worker_config,
            notifier,
        )?;
        let context = worker.create_vulkan_render_context(
            request,
            pending.update_signal(),
            render_config.startup_timeout,
        )?;
        let (mut render_owner, _) = pending.start(context)?;
        render_owner.set_output_profile_control(MpvOutputProfileControl {
            command_tx: worker.command_tx.clone(),
            owner_thread: worker.owner_thread.clone(),
        });
        let client = render_owner.client();
        worker.render_owner = Some(render_owner);
        Ok((worker, client))
    }

    fn spawn_inner(
        functions: MpvFunctionTable,
        session_config: MpvSessionConfig,
        worker_config: MpvWorkerConfig,
        event_notifier: Option<SyncSender<()>>,
    ) -> Result<Self, MpvWorkerError> {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let (startup_tx, startup_rx) = mpsc::sync_channel(1);

        let join = thread::Builder::new()
            .name("ferrex-libmpv-owner".into())
            .spawn(move || {
                let session = MpvSession::create(functions, session_config);
                match session {
                    Ok(session) => {
                        let _ = startup_tx.send(Ok(thread::current()));
                        run_owner(
                            session,
                            command_rx,
                            event_tx,
                            event_notifier,
                            worker_config,
                        );
                    }
                    Err(error) => {
                        let _ = startup_tx.send(Err(error));
                    }
                }
            })
            .map_err(MpvWorkerError::Spawn)?;

        let owner_thread =
            match startup_rx.recv_timeout(worker_config.startup_timeout) {
                Ok(Ok(owner_thread)) => owner_thread,
                Ok(Err(error)) => {
                    let _ = join.join();
                    return Err(MpvWorkerError::Startup(error));
                }
                Err(RecvTimeoutError::Timeout) => {
                    // The thread may still be in native initialization. It owns all
                    // resources and will tear them down when command senders drop.
                    drop(command_tx);
                    return Err(MpvWorkerError::StartupTimeout);
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let panicked = join.join().is_err();
                    return Err(if panicked {
                        MpvWorkerError::OwnerPanicked
                    } else {
                        MpvWorkerError::CommandChannelClosed
                    });
                }
            };

        Ok(Self {
            command_tx,
            event_rx,
            owner_thread,
            join: Some(join),
            config: worker_config,
            #[cfg(feature = "vulkan-render")]
            render_owner: None,
            shutdown_rx: None,
            shutdown_report: None,
        })
    }

    /// Submit a pre-split arbitrary command.
    pub fn command_async<I, S>(
        &self,
        arguments: I,
    ) -> Result<MpvRequestId, MpvWorkerError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let arguments = arguments.into_iter().map(Into::into).collect();
        self.request(|response| OwnerCommand::Command(arguments, response))
    }

    /// Submit an arbitrary node-valued command.
    pub fn command_node_async(
        &self,
        command: MpvNode,
    ) -> Result<MpvRequestId, MpvWorkerError> {
        self.request(|response| OwnerCommand::NodeCommand(command, response))
    }

    /// Ask for a copy of the picture on the screen, and return at once.
    ///
    /// One [`MpvEvent::Frame`] answers it, with or without a picture. Other
    /// requests wait for the owner to pass them on. This one does not, so it
    /// cannot hold up whoever draws the player.
    pub fn capture_frame(
        &self,
        request: MpvFrameRequest,
    ) -> Result<(), MpvWorkerError> {
        self.command_tx
            .send(OwnerCommand::CaptureFrame(request))
            .map_err(|_| MpvWorkerError::CommandChannelClosed)?;
        self.owner_thread.unpark();
        Ok(())
    }

    /// Request cancellation of an in-flight command.
    pub fn cancel_request(
        &self,
        id: MpvRequestId,
    ) -> Result<(), MpvWorkerError> {
        self.request(|response| OwnerCommand::Cancel(id, response))
    }

    /// Set any typed or node-valued property.
    pub fn set_property_async(
        &self,
        name: impl Into<String>,
        value: MpvNode,
    ) -> Result<MpvRequestId, MpvWorkerError> {
        self.request(|response| {
            OwnerCommand::SetProperty(name.into(), value, response)
        })
    }

    /// Read any typed or node-valued property.
    pub fn get_property_async(
        &self,
        name: impl Into<String>,
        format: MpvFormat,
    ) -> Result<MpvRequestId, MpvWorkerError> {
        self.request(|response| {
            OwnerCommand::GetProperty(name.into(), format, response)
        })
    }

    /// Observe any property.
    pub fn observe_property(
        &self,
        name: impl Into<String>,
        format: MpvFormat,
    ) -> Result<MpvObservationId, MpvWorkerError> {
        self.request(|response| {
            OwnerCommand::Observe(name.into(), format, response)
        })
    }

    /// Remove one property observation.
    pub fn unobserve_property(
        &self,
        id: MpvObservationId,
    ) -> Result<(), MpvWorkerError> {
        self.request(|response| OwnerCommand::Unobserve(id, response))
    }

    /// Register an arbitrary mpv hook.
    pub fn add_hook(
        &self,
        name: impl Into<String>,
        priority: i32,
    ) -> Result<MpvHookRegistrationId, MpvWorkerError> {
        self.request(|response| {
            OwnerCommand::AddHook(name.into(), priority, response)
        })
    }

    /// Continue one received hook.
    pub fn continue_hook(&self, id: MpvHookId) -> Result<(), MpvWorkerError> {
        self.request(|response| OwnerCommand::ContinueHook(id, response))
    }

    /// Enable or disable a native event ID.
    pub fn set_event_enabled(
        &self,
        event_id: u32,
        enabled: bool,
    ) -> Result<(), MpvWorkerError> {
        self.request(|response| {
            OwnerCommand::SetEvent(event_id, enabled, response)
        })
    }

    /// Change native log filtering.
    pub fn set_log_level(
        &self,
        level: MpvLogLevel,
    ) -> Result<(), MpvWorkerError> {
        self.request(|response| OwnerCommand::SetLogLevel(level, response))
    }

    /// Drain all currently forwarded native events without blocking.
    pub fn drain_events(&self) -> Vec<MpvEvent> {
        self.event_rx.try_iter().collect()
    }

    /// Receive one forwarded native event with a deadline.
    pub fn recv_event_timeout(
        &self,
        timeout: Duration,
    ) -> Result<MpvEvent, RecvTimeoutError> {
        self.event_rx.recv_timeout(timeout)
    }

    /// Obtain another client for this worker's Vulkan render owner.
    #[cfg(feature = "vulkan-render")]
    pub fn vulkan_render_client(&self) -> Option<MpvVulkanRenderClient> {
        self.render_owner.as_ref().map(MpvVulkanRenderOwner::client)
    }

    /// Begin ordered shutdown without waiting for native teardown.
    ///
    /// Poll [`Self::try_finish_shutdown`] on subsequent event-loop turns.
    pub fn begin_shutdown(&mut self) -> Result<(), MpvWorkerError> {
        if self.shutdown_report.is_some() || self.shutdown_rx.is_some() {
            return Ok(());
        }

        #[cfg(feature = "vulkan-render")]
        if let Some(render_owner) = self.render_owner.as_mut() {
            render_owner.begin_shutdown()?;
            if !render_owner.try_finish_shutdown()? {
                return Ok(());
            }
            self.render_owner = None;
        }

        self.begin_control_shutdown()
    }

    fn begin_control_shutdown(&mut self) -> Result<(), MpvWorkerError> {
        if self.shutdown_report.is_some() || self.shutdown_rx.is_some() {
            return Ok(());
        }
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        if self
            .command_tx
            .send(OwnerCommand::Shutdown(response_tx))
            .is_err()
        {
            return Err(MpvWorkerError::CommandChannelClosed);
        }
        self.shutdown_rx = Some(response_rx);
        self.owner_thread.unpark();
        Ok(())
    }

    /// Poll an ordered shutdown without blocking the caller.
    ///
    /// `Ok(None)` means native teardown is still pending and the caller must
    /// yield back to its platform event loop. A completed report is not made
    /// observable until the owner has dropped `MpvSession`, including removal
    /// of the wakeup callback and `mpv_terminate_destroy`.
    pub fn try_finish_shutdown(
        &mut self,
    ) -> Result<Option<MpvShutdownReport>, MpvWorkerError> {
        if let Some(report) = self.shutdown_report.clone() {
            return Ok(Some(report));
        }

        #[cfg(feature = "vulkan-render")]
        if let Some(render_owner) = self.render_owner.as_mut() {
            if !render_owner.try_finish_shutdown()? {
                return Ok(None);
            }
            self.render_owner = None;
            self.begin_control_shutdown()?;
        }

        let Some(response_rx) = self.shutdown_rx.as_ref() else {
            return Ok(None);
        };
        match response_rx.try_recv() {
            Ok(report) => {
                self.shutdown_rx = None;
                self.join_owner()?;
                self.shutdown_report = Some(report.clone());
                Ok(Some(report))
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                self.shutdown_rx = None;
                self.join_owner()?;
                Err(MpvWorkerError::CommandChannelClosed)
            }
        }
    }

    /// Whether ordered native teardown has started but has not completed.
    #[cfg(not(feature = "vulkan-render"))]
    pub const fn shutdown_pending(&self) -> bool {
        self.shutdown_rx.is_some() && self.shutdown_report.is_none()
    }

    /// Whether render-context or control-core teardown is still pending.
    #[cfg(feature = "vulkan-render")]
    pub fn shutdown_pending(&self) -> bool {
        if self.shutdown_report.is_some() {
            return false;
        }
        if self
            .render_owner
            .as_ref()
            .is_some_and(MpvVulkanRenderOwner::shutdown_pending)
        {
            return true;
        }
        self.shutdown_rx.is_some()
    }

    /// Stop, drain final events, destroy libmpv on its owner thread, and join.
    /// Calling this more than once returns the first report.
    ///
    /// Event loops can poll [`Self::try_finish_shutdown`] instead.
    pub fn shutdown(&mut self) -> Result<MpvShutdownReport, MpvWorkerError> {
        if let Some(report) = self.shutdown_report.clone() {
            return Ok(report);
        }
        self.begin_shutdown()?;

        #[cfg(feature = "vulkan-render")]
        if let Some(render_owner) = self.render_owner.as_mut() {
            render_owner.shutdown()?;
            self.render_owner = None;
            self.begin_control_shutdown()?;
        }

        let response_timeout = self
            .config
            .shutdown_timeout
            .saturating_add(self.config.request_timeout);
        let response_rx = self
            .shutdown_rx
            .as_ref()
            .expect("begin_shutdown installs a completion receiver");
        let report = match response_rx.recv_timeout(response_timeout) {
            Ok(report) => report,
            Err(RecvTimeoutError::Timeout) => {
                return Err(MpvWorkerError::RequestTimeout);
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.shutdown_rx = None;
                self.join_owner()?;
                return Err(MpvWorkerError::CommandChannelClosed);
            }
        };
        self.shutdown_rx = None;
        self.join_owner()?;
        self.shutdown_report = Some(report.clone());
        Ok(report)
    }

    fn request<T>(
        &self,
        make_command: impl FnOnce(Response<T>) -> OwnerCommand,
    ) -> Result<T, MpvWorkerError> {
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.command_tx
            .send(make_command(response_tx))
            .map_err(|_| MpvWorkerError::CommandChannelClosed)?;
        self.owner_thread.unpark();
        match response_rx.recv_timeout(self.config.request_timeout) {
            Ok(result) => result.map_err(MpvWorkerError::Session),
            Err(RecvTimeoutError::Timeout) => {
                Err(MpvWorkerError::RequestTimeout)
            }
            Err(RecvTimeoutError::Disconnected) => {
                Err(MpvWorkerError::CommandChannelClosed)
            }
        }
    }

    #[cfg(feature = "vulkan-render")]
    fn create_vulkan_render_context(
        &self,
        request: MpvVulkanRenderCreateRequest,
        update_signal: std::sync::Arc<MpvRenderUpdateSignal>,
        _startup_timeout: Duration,
    ) -> Result<MpvVulkanRenderContext, MpvWorkerError> {
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.command_tx
            .send(OwnerCommand::CreateVulkanRenderContext {
                request,
                update_signal,
                response: response_tx,
            })
            .map_err(|_| MpvWorkerError::CommandChannelClosed)?;
        self.owner_thread.unpark();
        // Context creation borrows the imported Vulkan ownership graph. Once
        // the request reaches the control owner, returning on a wall-clock
        // timeout would let the caller release that graph while libmpv may
        // still be entering the native create call. Treat creation as an
        // unbounded lifetime barrier; startup timing still bounds owner-thread
        // handshakes that do not borrow caller-owned native resources.
        match response_rx.recv() {
            Ok(result) => result.map_err(|error| {
                MpvWorkerError::VulkanRender(
                    MpvVulkanRenderWorkerError::Render(error),
                )
            }),
            Err(_) => Err(MpvWorkerError::CommandChannelClosed),
        }
    }

    fn join_owner(&mut self) -> Result<(), MpvWorkerError> {
        if let Some(join) = self.join.take() {
            join.join().map_err(|_| MpvWorkerError::OwnerPanicked)?;
        }
        Ok(())
    }
}

impl Drop for MpvWorker {
    fn drop(&mut self) {
        // A timed explicit shutdown must not let field-drop order close the
        // control channel before the render context is gone. The render owner
        // uses a safety-first blocking Drop after its bounded attempt fails.
        #[cfg(feature = "vulkan-render")]
        if let Some(mut render_owner) = self.render_owner.take() {
            let _ = render_owner.shutdown();
            drop(render_owner);
        }

        // Explicit shutdown remains time-bounded for responsive callers, but
        // dropping the owner is the final lifetime boundary. Never detach a
        // control thread that may still own the mpv core: enqueue teardown,
        // wait for the core destructor, and join before fields can disappear.
        let _ = self.begin_control_shutdown();
        if let Some(response_rx) = self.shutdown_rx.take()
            && let Ok(report) = response_rx.recv()
        {
            self.shutdown_report = Some(report);
        }
        let _ = self.join_owner();
    }
}

fn run_owner(
    mut session: MpvSession,
    command_rx: Receiver<OwnerCommand>,
    event_tx: Sender<MpvEvent>,
    event_notifier: Option<SyncSender<()>>,
    config: MpvWorkerConfig,
) {
    let shutdown_completion = 'owner: loop {
        loop {
            match command_rx.try_recv() {
                Ok(OwnerCommand::Shutdown(response)) => {
                    let report = ordered_shutdown(
                        &mut session,
                        &event_tx,
                        event_notifier.as_ref(),
                        config.shutdown_timeout,
                    );
                    break 'owner Some((response, report));
                }
                #[cfg(feature = "vulkan-render")]
                Ok(OwnerCommand::ApplyOutputProfile(profile, response)) => {
                    let result = apply_output_profile(
                        &mut session,
                        profile,
                        &event_tx,
                        event_notifier.as_ref(),
                        config.request_timeout,
                    );
                    let _ = response.send(result);
                }
                Ok(OwnerCommand::CaptureFrame(request)) => {
                    if !session.capture_frame(request) {
                        let refused = MpvEvent::Frame(MpvFrameReply {
                            token: request.token,
                            frame: None,
                        });
                        forward_event(
                            &event_tx,
                            event_notifier.as_ref(),
                            refused,
                        );
                    }
                }
                Ok(command) => process_command(&mut session, command),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = ordered_shutdown(
                        &mut session,
                        &event_tx,
                        event_notifier.as_ref(),
                        config.shutdown_timeout,
                    );
                    break 'owner None;
                }
            }
        }

        match session.drain_events() {
            Ok(events) => {
                for event in events {
                    if !forward_event(&event_tx, event_notifier.as_ref(), event)
                    {
                        let _ = ordered_shutdown(
                            &mut session,
                            &event_tx,
                            event_notifier.as_ref(),
                            config.shutdown_timeout,
                        );
                        break 'owner None;
                    }
                }
            }
            Err(_) => break 'owner None,
        }

        session.wait_for_wakeup(config.recovery_wake_interval);
    };

    // Publish completion only after the native owner has released the core.
    drop(session);
    if let Some((response, report)) = shutdown_completion {
        let _ = response.send(report);
    }
}

fn process_command(session: &mut MpvSession, command: OwnerCommand) {
    match command {
        OwnerCommand::Command(arguments, response) => {
            let _ = response.send(session.command_async(arguments));
        }
        OwnerCommand::NodeCommand(command, response) => {
            let _ = response.send(session.command_node_async(&command));
        }
        OwnerCommand::Cancel(id, response) => {
            let _ = response.send(session.cancel_request(id));
        }
        OwnerCommand::SetProperty(name, value, response) => {
            let _ = response.send(session.set_property_async(&name, &value));
        }
        OwnerCommand::GetProperty(name, format, response) => {
            let _ = response.send(session.get_property_async(&name, format));
        }
        OwnerCommand::Observe(name, format, response) => {
            let _ = response.send(session.observe_property(&name, format));
        }
        OwnerCommand::Unobserve(id, response) => {
            let _ = response.send(session.unobserve_property(id));
        }
        OwnerCommand::AddHook(name, priority, response) => {
            let _ = response.send(session.add_hook(&name, priority));
        }
        OwnerCommand::ContinueHook(id, response) => {
            let _ = response.send(session.continue_hook(id));
        }
        OwnerCommand::SetEvent(event_id, enabled, response) => {
            let _ = response.send(session.set_event_enabled(event_id, enabled));
        }
        OwnerCommand::SetLogLevel(level, response) => {
            let _ = response.send(session.set_log_level(level));
        }
        #[cfg(feature = "vulkan-render")]
        OwnerCommand::CreateVulkanRenderContext {
            request,
            update_signal,
            response,
        } => {
            let _ = response.send(
                session.create_vulkan_render_context(request, update_signal),
            );
        }
        OwnerCommand::Shutdown(_) => {
            unreachable!("shutdown handled by owner loop")
        }
        OwnerCommand::CaptureFrame(_) => {
            unreachable!("captures handled by owner loop")
        }
        #[cfg(feature = "vulkan-render")]
        OwnerCommand::ApplyOutputProfile(..) => {
            unreachable!("output profile acknowledgment handled by owner loop")
        }
    }
}

#[cfg(feature = "vulkan-render")]
fn apply_output_profile(
    session: &mut MpvSession,
    profile: MpvVulkanOutputProfile,
    event_tx: &Sender<MpvEvent>,
    event_notifier: Option<&SyncSender<()>>,
    timeout: Duration,
) -> Result<(), String> {
    profile.validate()?;
    let mut pending = std::collections::BTreeMap::new();
    for option in profile.options() {
        let id = session
            .set_property_async(
                option.name(),
                &MpvNode::String(option.value().to_owned()),
            )
            .map_err(|error| {
                format!(
                    "output profile {} submission failed: {error}",
                    option.name()
                )
            })?;
        pending.insert(id, option.name().to_owned());
    }
    let deadline = Instant::now() + timeout;
    while !pending.is_empty() {
        let mut rejected = None;
        for event in
            session.drain_events().map_err(|error| error.to_string())?
        {
            if let MpvEvent::AsyncReply(reply) = &event
                && let Some(name) = pending.remove(&reply.id)
            {
                if let Err(error) = &reply.result {
                    rejected.get_or_insert_with(|| {
                        format!("output profile {name} rejected: {error}")
                    });
                }
                continue;
            }
            if !forward_event(event_tx, event_notifier, event) {
                return Err("output profile event consumer is closed".into());
            }
        }
        if let Some(error) = rejected {
            return Err(error);
        }
        if pending.is_empty() {
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!(
                "output profile acknowledgment timed out; unresolved properties: {:?}",
                pending.values().collect::<Vec<_>>()
            ));
        }
        session.wait_for_wakeup(remaining.min(Duration::from_millis(25)));
    }
    Ok(())
}

fn forward_event(
    event_tx: &Sender<MpvEvent>,
    event_notifier: Option<&SyncSender<()>>,
    event: MpvEvent,
) -> bool {
    if event_tx.send(event).is_err() {
        return false;
    }
    if let Some(notifier) = event_notifier {
        // A full channel already represents pending work. A disconnected
        // notifier does not affect event ownership or ordered shutdown.
        let _ = notifier.try_send(());
    }
    true
}

fn ordered_shutdown(
    session: &mut MpvSession,
    event_tx: &Sender<MpvEvent>,
    event_notifier: Option<&SyncSender<()>>,
    timeout: Duration,
) -> MpvShutdownReport {
    let mut report = MpvShutdownReport::default();
    if session.is_shutting_down() {
        return report;
    }

    match session.command_async(["stop"]) {
        Ok(id) => report.stop_request = Some(id),
        Err(error) => {
            report.stop_error = Some(error);
            return report;
        }
    }

    let deadline = Instant::now() + timeout;
    let mut quiet_since = None;
    loop {
        let events = match session.drain_events() {
            Ok(events) => events,
            Err(error) => {
                report.stop_error = Some(error);
                return report;
            }
        };
        if events.is_empty() {
            if report.stop_reply_received {
                let quiet = quiet_since.get_or_insert_with(Instant::now);
                if quiet.elapsed() >= Duration::from_millis(25) {
                    return report;
                }
            }
        } else {
            quiet_since = None;
        }

        for event in events {
            if matches!(
                &event,
                MpvEvent::AsyncReply(reply)
                    if Some(reply.id) == report.stop_request
            ) {
                report.stop_reply_received = true;
            }
            if matches!(
                &event,
                MpvEvent::EndFile(end)
                    if matches!(
                        end.reason,
                        MpvEndFileReason::Stop
                            | MpvEndFileReason::Eof
                            | MpvEndFileReason::Quit
                    )
            ) {
                report.end_file_received = true;
            }
            report.forwarded_events = report.forwarded_events.saturating_add(1);
            let _ = forward_event(event_tx, event_notifier, event);
        }

        let now = Instant::now();
        if now >= deadline {
            report.timed_out = true;
            return report;
        }
        session.wait_for_wakeup(
            deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(25)),
        );
    }
}

#[cfg(all(test, feature = "vulkan-render"))]
mod vulkan_owner_tests {
    use std::{
        cell::RefCell,
        collections::VecDeque,
        ffi::{CStr, c_char, c_int, c_void},
        ptr::{self, NonNull},
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };

    use ash::vk::{self, Handle};

    use super::*;
    use crate::{
        MpvClientApiVersion,
        raw::{
            EVENT_NONE, EVENT_SET_PROPERTY_REPLY, MpvControlApi, RawMpvEvent,
            RawMpvHandle, RawMpvNode, WakeupCallback,
        },
        render::{
            MpvRenderApi, MpvRenderParam, MpvVulkanInitParams, MpvVulkanQueue,
        },
    };

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static LIFECYCLE: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    static DELAY_RENDER_FREE: AtomicBool = AtomicBool::new(false);
    static DELAY_RENDER_CREATE: AtomicBool = AtomicBool::new(false);
    static PROFILE_ENABLED: AtomicBool = AtomicBool::new(false);
    static HOLD_PROFILE_REPLIES: AtomicBool = AtomicBool::new(false);
    static REJECT_PROFILE_REPLY: AtomicBool = AtomicBool::new(false);
    static PROFILE_REPLIES: Mutex<VecDeque<(u64, i32)>> =
        Mutex::new(VecDeque::new());
    static PROFILE_WRITES: Mutex<Vec<(String, String)>> =
        Mutex::new(Vec::new());

    thread_local! {
        static NONE_EVENT: Box<RawMpvEvent> = Box::new(RawMpvEvent {
            event_id: EVENT_NONE,
            error: 0,
            reply_userdata: 0,
            data: ptr::null_mut(),
        });
        static PROFILE_EVENT: RefCell<Box<RawMpvEvent>> = RefCell::new(Box::new(RawMpvEvent {
            event_id: EVENT_NONE, error: 0, reply_userdata: 0, data: ptr::null_mut(),
        }));
    }

    fn record(event: &'static str) {
        LIFECYCLE.lock().unwrap().push(event);
    }

    unsafe extern "C" fn fake_version() -> std::ffi::c_ulong {
        MpvClientApiVersion::new(2, 6).packed() as std::ffi::c_ulong
    }

    unsafe extern "C" fn fake_create() -> *mut RawMpvHandle {
        NonNull::<u8>::dangling().as_ptr().cast()
    }

    unsafe extern "C" fn fake_initialize(_handle: *mut RawMpvHandle) -> c_int {
        record("initialize");
        0
    }

    unsafe extern "C" fn fake_destroy(_handle: *mut RawMpvHandle) {
        record("destroy");
    }

    unsafe extern "C" fn fake_terminate(_handle: *mut RawMpvHandle) {
        record("terminate");
    }

    unsafe extern "C" fn fake_set_option_string(
        _handle: *mut RawMpvHandle,
        _name: *const c_char,
        _value: *const c_char,
    ) -> c_int {
        0
    }

    unsafe extern "C" fn fake_command_async(
        _handle: *mut RawMpvHandle,
        _id: u64,
        _arguments: *mut *const c_char,
    ) -> c_int {
        -1
    }

    unsafe extern "C" fn fake_command_node_async(
        _handle: *mut RawMpvHandle,
        _id: u64,
        _command: *mut RawMpvNode,
    ) -> c_int {
        -1
    }

    unsafe extern "C" fn fake_abort(_handle: *mut RawMpvHandle, _id: u64) {}

    unsafe extern "C" fn fake_set_property_async(
        _handle: *mut RawMpvHandle,
        id: u64,
        name: *const c_char,
        _format: u32,
        data: *mut c_void,
    ) -> c_int {
        if !PROFILE_ENABLED.load(Ordering::Acquire) {
            return -1;
        }
        assert_eq!(thread::current().name(), Some("ferrex-libmpv-owner"));
        // SAFETY: the session passes live NUL-terminated string values.
        let (name, value) = unsafe {
            (
                CStr::from_ptr(name).to_string_lossy().into_owned(),
                CStr::from_ptr(*data.cast::<*const c_char>())
                    .to_string_lossy()
                    .into_owned(),
            )
        };
        PROFILE_WRITES.lock().unwrap().push((name, value));
        let error = if REJECT_PROFILE_REPLY.swap(false, Ordering::AcqRel) {
            -11
        } else {
            0
        };
        PROFILE_REPLIES.lock().unwrap().push_back((id, error));
        0
    }

    unsafe extern "C" fn fake_get_property_async(
        _handle: *mut RawMpvHandle,
        _id: u64,
        _name: *const c_char,
        _format: u32,
    ) -> c_int {
        -1
    }

    unsafe extern "C" fn fake_observe_property(
        _handle: *mut RawMpvHandle,
        _id: u64,
        _name: *const c_char,
        _format: u32,
    ) -> c_int {
        -1
    }

    unsafe extern "C" fn fake_unobserve_property(
        _handle: *mut RawMpvHandle,
        _id: u64,
    ) -> c_int {
        -1
    }

    unsafe extern "C" fn fake_request_logs(
        _handle: *mut RawMpvHandle,
        _level: *const c_char,
    ) -> c_int {
        0
    }

    unsafe extern "C" fn fake_wait_event(
        _handle: *mut RawMpvHandle,
        _timeout: f64,
    ) -> *mut RawMpvEvent {
        if !HOLD_PROFILE_REPLIES.load(Ordering::Acquire)
            && let Some((id, error)) =
                PROFILE_REPLIES.lock().unwrap().pop_front()
        {
            return PROFILE_EVENT.with(|slot| {
                let mut event = slot.borrow_mut();
                **event = RawMpvEvent {
                    event_id: EVENT_SET_PROPERTY_REPLY,
                    error,
                    reply_userdata: id,
                    data: ptr::null_mut(),
                };
                ptr::from_mut(event.as_mut())
            });
        }
        NONE_EVENT.with(|event| ptr::from_ref(event.as_ref()).cast_mut())
    }

    unsafe extern "C" fn fake_set_wakeup_callback(
        _handle: *mut RawMpvHandle,
        _callback: WakeupCallback,
        _userdata: *mut c_void,
    ) {
    }

    unsafe extern "C" fn fake_request_event(
        _handle: *mut RawMpvHandle,
        _event: u32,
        _enabled: c_int,
    ) -> c_int {
        0
    }

    unsafe extern "C" fn fake_hook_add(
        _handle: *mut RawMpvHandle,
        _id: u64,
        _name: *const c_char,
        _priority: c_int,
    ) -> c_int {
        -1
    }

    unsafe extern "C" fn fake_hook_continue(
        _handle: *mut RawMpvHandle,
        _id: u64,
    ) -> c_int {
        -1
    }

    fn fake_control_table() -> MpvFunctionTable {
        // SAFETY: every fake has the matching ABI and remains process-live.
        unsafe {
            let control = MpvControlApi::from_raw_parts(
                fake_set_option_string,
                fake_command_async,
                fake_command_node_async,
                fake_abort,
                fake_set_property_async,
                fake_get_property_async,
                fake_observe_property,
                fake_unobserve_property,
                fake_request_logs,
                fake_wait_event,
                fake_set_wakeup_callback,
                fake_request_event,
                fake_hook_add,
                fake_hook_continue,
            );
            MpvFunctionTable::from_raw_parts(
                fake_version,
                fake_create,
                fake_initialize,
                fake_destroy,
                fake_terminate,
            )
            .with_control_api(control)
        }
    }

    unsafe extern "C" fn fake_render_create(
        result: *mut *mut c_void,
        _handle: *mut c_void,
        _params: *mut MpvRenderParam,
    ) -> c_int {
        if DELAY_RENDER_CREATE.swap(false, Ordering::AcqRel) {
            thread::sleep(Duration::from_millis(30));
        }
        record("render_create");
        // SAFETY: the wrapper passes a valid result pointer.
        unsafe { *result = NonNull::<u8>::dangling().as_ptr().cast() };
        0
    }

    unsafe extern "C" fn fake_render_set_parameter(
        _context: *mut c_void,
        _parameter: MpvRenderParam,
    ) -> c_int {
        0
    }

    unsafe extern "C" fn fake_render_set_update_callback(
        _context: *mut c_void,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        _userdata: *mut c_void,
    ) {
        record(if callback.is_some() {
            "render_callback_set"
        } else {
            "render_callback_clear"
        });
    }

    unsafe extern "C" fn fake_render_update(_context: *mut c_void) -> u64 {
        0
    }

    unsafe extern "C" fn fake_render(
        _context: *mut c_void,
        _params: *mut MpvRenderParam,
    ) -> c_int {
        assert_eq!(thread::current().name(), Some("ferrex-libmpv-render"));
        record("render");
        0
    }

    unsafe extern "C" fn fake_report_swap(_context: *mut c_void) {}

    unsafe extern "C" fn fake_render_free(_context: *mut c_void) {
        if DELAY_RENDER_FREE.swap(false, Ordering::AcqRel) {
            thread::sleep(Duration::from_millis(30));
        }
        record("render_free");
    }

    fn fake_render_api() -> MpvRenderApi {
        // SAFETY: every fake has the matching render API ABI.
        unsafe {
            MpvRenderApi::from_raw_parts(
                fake_render_create,
                fake_render_set_parameter,
                fake_render_set_update_callback,
                fake_render_update,
                fake_render,
                fake_report_swap,
                fake_render_free,
            )
        }
    }

    fn dummy_init() -> MpvVulkanInitParams {
        MpvVulkanInitParams {
            instance: vk::Instance::null(),
            api_version: vk::API_VERSION_1_2,
            physical_device: vk::PhysicalDevice::null(),
            device: vk::Device::null(),
            get_instance_proc_addr: None,
            graphics_queue: MpvVulkanQueue {
                family_index: 0,
                queue_count: 1,
            },
            compute_queue: MpvVulkanQueue::default(),
            transfer_queue: MpvVulkanQueue::default(),
            enabled_extensions: ptr::null(),
            num_enabled_extensions: 0,
            enabled_features: ptr::null(),
            lock_queue: None,
            unlock_queue: None,
            queue_ctx: ptr::null_mut(),
        }
    }

    fn profile_test_worker(
        timeout: Duration,
    ) -> (MpvWorker, MpvVulkanRenderClient) {
        LIFECYCLE.lock().unwrap().clear();
        PROFILE_WRITES.lock().unwrap().clear();
        PROFILE_REPLIES.lock().unwrap().clear();
        PROFILE_ENABLED.store(true, Ordering::Release);
        // SAFETY: the fake ignores the inert Vulkan identities.
        let startup = unsafe {
            MpvVulkanRenderStartup::new(fake_render_api(), dummy_init(), None)
        };
        MpvWorker::spawn_with_vulkan_renderer(
            fake_control_table(),
            MpvSessionConfig::vulkan_composited(
                crate::render::MpvVulkanOutputMode::SdrSrgb,
            ),
            MpvWorkerConfig {
                request_timeout: timeout,
                ..MpvWorkerConfig::default()
            },
            startup,
        )
        .unwrap()
    }

    fn profile_test_target() -> crate::render::MpvVulkanTarget {
        crate::render::MpvVulkanTarget {
            image: vk::Image::from_raw(11),
            format: vk::Format::R16G16B16A16_SFLOAT,
            extent: vk::Extent2D {
                width: 1280,
                height: 720,
            },
            usage: vk::ImageUsageFlags::COLOR_ATTACHMENT,
            current_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            final_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            current_queue_family: vk::QUEUE_FAMILY_IGNORED,
            final_queue_family: vk::QUEUE_FAMILY_IGNORED,
            wait_semaphore: vk::Semaphore::null(),
            wait_value: 0,
            signal_semaphore: vk::Semaphore::from_raw(2),
            signal_value: 1,
        }
    }

    #[test]
    fn output_profile_waits_for_native_replies_before_allowing_render() {
        let _guard = TEST_LOCK.lock().unwrap();
        HOLD_PROFILE_REPLIES.store(true, Ordering::Release);
        let (mut worker, client) = profile_test_worker(Duration::from_secs(2));
        let profile = MpvVulkanOutputProfile {
            mode: crate::render::MpvVulkanOutputMode::ScRgb,
            reference_white_nits: 203,
            target_peak_nits: 4000,
        };
        let applying = worker.vulkan_render_client().unwrap();
        let apply =
            thread::spawn(move || applying.apply_output_profile(profile));
        let deadline = Instant::now() + Duration::from_secs(1);
        while PROFILE_WRITES.lock().unwrap().len() < profile.options().len() {
            assert!(Instant::now() < deadline, "profile was not submitted");
            thread::yield_now();
        }
        let (rendered_tx, rendered_rx) = mpsc::sync_channel(1);
        let render = thread::spawn(move || {
            // SAFETY: the fake renderer ignores these stable inert handles.
            let result = unsafe { client.render(profile_test_target()) };
            rendered_tx.send(result).unwrap();
        });
        assert!(matches!(
            rendered_rx.recv_timeout(Duration::from_millis(20)),
            Err(RecvTimeoutError::Timeout)
        ));
        HOLD_PROFILE_REPLIES.store(false, Ordering::Release);
        apply.join().unwrap().unwrap();
        rendered_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap();
        render.join().unwrap();
        assert!(
            PROFILE_WRITES
                .lock()
                .unwrap()
                .contains(&("target-peak".into(), "4000".into()))
        );
        assert_eq!(
            LIFECYCLE
                .lock()
                .unwrap()
                .iter()
                .filter(|event| **event == "initialize")
                .count(),
            1
        );
        assert_eq!(
            LIFECYCLE
                .lock()
                .unwrap()
                .iter()
                .filter(|event| **event == "render_create")
                .count(),
            1
        );
        worker.shutdown().unwrap();
        PROFILE_ENABLED.store(false, Ordering::Release);
    }

    #[test]
    fn rejected_or_unacknowledged_output_profile_fences_later_frames() {
        let _guard = TEST_LOCK.lock().unwrap();
        for timeout in [false, true] {
            HOLD_PROFILE_REPLIES.store(timeout, Ordering::Release);
            REJECT_PROFILE_REPLY.store(!timeout, Ordering::Release);
            let (mut worker, client) =
                profile_test_worker(Duration::from_millis(30));
            let profile = MpvVulkanOutputProfile {
                mode: crate::render::MpvVulkanOutputMode::ScRgb,
                reference_white_nits: 203,
                target_peak_nits: 800,
            };
            assert!(client.apply_output_profile(profile).is_err());
            // Even a late success cannot unpoison a partially applied batch.
            HOLD_PROFILE_REPLIES.store(false, Ordering::Release);
            assert!(client.apply_output_profile(profile).is_err());
            assert!(unsafe { client.render(profile_test_target()) }.is_err());
            assert!(!LIFECYCLE.lock().unwrap().contains(&"render"));
            worker.shutdown().unwrap();
        }
        PROFILE_ENABLED.store(false, Ordering::Release);
    }

    #[test]
    fn a_capture_that_mpv_refuses_is_answered_without_a_picture() {
        let _guard = TEST_LOCK.lock().unwrap();
        let mut worker = MpvWorker::spawn_inner(
            fake_control_table(),
            MpvSessionConfig::native_window(),
            MpvWorkerConfig::default(),
            None,
        )
        .unwrap();
        let request = MpvFrameRequest {
            token: 5,
            max_width: 960,
            max_height: 540,
            color: crate::MpvFrameColor::Sdr,
        };
        worker.capture_frame(request).unwrap();
        assert_eq!(
            worker.recv_event_timeout(Duration::from_secs(5)),
            Ok(MpvEvent::Frame(MpvFrameReply {
                token: 5,
                frame: None,
            }))
        );
        worker.shutdown().unwrap();
        assert!(worker.capture_frame(request).is_err());
    }

    #[test]
    fn render_context_creation_waits_past_startup_timeout_as_a_lifetime_barrier()
     {
        let _guard = TEST_LOCK.lock().unwrap();
        LIFECYCLE.lock().unwrap().clear();
        DELAY_RENDER_CREATE.store(true, Ordering::Release);
        let pending = PendingMpvVulkanRenderOwner::prepare(
            crate::MpvVulkanRenderWorkerConfig::default(),
            None,
        )
        .unwrap();
        let mut worker = MpvWorker::spawn_inner(
            fake_control_table(),
            MpvSessionConfig::vulkan_composited(
                crate::render::MpvVulkanOutputMode::ScRgb,
            ),
            MpvWorkerConfig::default(),
            None,
        )
        .unwrap();
        let (request, _, _) = unsafe {
            MpvVulkanRenderStartup::new(fake_render_api(), dummy_init(), None)
        }
        .into_parts();

        let started = Instant::now();
        let context = worker
            .create_vulkan_render_context(
                request,
                pending.update_signal(),
                Duration::from_millis(1),
            )
            .unwrap();
        assert!(started.elapsed() >= Duration::from_millis(20));

        let (mut render_owner, _) = pending.start(context).unwrap();
        render_owner.shutdown().unwrap();
        worker.shutdown().unwrap();
    }

    #[test]
    fn worker_joins_client_stopped_context_before_terminating_control_owner() {
        let _guard = TEST_LOCK.lock().unwrap();
        LIFECYCLE.lock().unwrap().clear();
        DELAY_RENDER_FREE.store(false, Ordering::Release);
        // SAFETY: the fake API ignores the inert Vulkan identities and all
        // imported values remain valid through this test's ordered shutdown.
        let startup = unsafe {
            MpvVulkanRenderStartup::new(fake_render_api(), dummy_init(), None)
        };
        let (mut worker, client) = MpvWorker::spawn_with_vulkan_renderer(
            fake_control_table(),
            MpvSessionConfig::vulkan_composited(
                crate::render::MpvVulkanOutputMode::ScRgb,
            ),
            MpvWorkerConfig::default(),
            startup,
        )
        .unwrap();

        assert!(client.is_running());
        assert!(worker.vulkan_render_client().is_some());
        client.shutdown_render_context_blocking().unwrap();
        worker.shutdown().unwrap();
        assert!(!client.is_running());
        assert!(worker.vulkan_render_client().is_none());

        let lifecycle = LIFECYCLE.lock().unwrap();
        let render_free = lifecycle
            .iter()
            .position(|event| *event == "render_free")
            .unwrap();
        let terminate = lifecycle
            .iter()
            .position(|event| *event == "terminate")
            .unwrap();
        assert!(render_free < terminate, "{lifecycle:?}");
        assert_eq!(
            lifecycle.as_slice(),
            [
                "initialize",
                "render_create",
                "render_callback_set",
                "render_callback_clear",
                "render_free",
                "terminate",
            ]
        );
    }

    #[test]
    fn worker_drop_preserves_render_before_core_order_after_timeout() {
        let _guard = TEST_LOCK.lock().unwrap();
        LIFECYCLE.lock().unwrap().clear();
        DELAY_RENDER_FREE.store(true, Ordering::Release);
        let render_config = crate::MpvVulkanRenderWorkerConfig {
            shutdown_timeout: Duration::from_millis(1),
            ..crate::MpvVulkanRenderWorkerConfig::default()
        };
        // SAFETY: the fake API ignores the inert Vulkan identities and all
        // imported values remain valid until worker Drop completes.
        let startup = unsafe {
            MpvVulkanRenderStartup::new(fake_render_api(), dummy_init(), None)
        }
        .with_worker_config(render_config);
        let (mut worker, client) = MpvWorker::spawn_with_vulkan_renderer(
            fake_control_table(),
            MpvSessionConfig::vulkan_composited(
                crate::render::MpvVulkanOutputMode::ScRgb,
            ),
            MpvWorkerConfig::default(),
            startup,
        )
        .unwrap();

        assert!(matches!(
            worker.shutdown(),
            Err(MpvWorkerError::VulkanRender(
                MpvVulkanRenderWorkerError::RequestTimeout
            ))
        ));
        drop(worker);
        assert!(!client.is_running());

        let lifecycle = LIFECYCLE.lock().unwrap();
        let render_free = lifecycle
            .iter()
            .position(|event| *event == "render_free")
            .unwrap();
        let terminate = lifecycle
            .iter()
            .position(|event| *event == "terminate")
            .unwrap();
        assert!(render_free < terminate, "{lifecycle:?}");
    }
}

#[cfg(all(test, feature = "linked"))]
mod linked_tests {
    use super::*;

    #[test]
    fn worker_serializes_real_property_and_ordered_shutdown() {
        let (notifier_tx, notifier_rx) = mpsc::sync_channel(1);
        let mut worker = MpvWorker::spawn_with_event_notifier(
            MpvFunctionTable::linked(),
            MpvSessionConfig::default(),
            MpvWorkerConfig::default(),
            notifier_tx,
        )
        .unwrap();
        let request = worker
            .get_property_async("mpv-version", MpvFormat::String)
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            notifier_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("copied events notify the consumer");
            let events = worker.drain_events();
            if events.iter().any(|event| {
                matches!(
                    event,
                    MpvEvent::AsyncReply(reply) if reply.id == request
                )
            }) {
                break;
            }
            assert!(Instant::now() < deadline, "property reply timed out");
        }

        let report = worker.shutdown().unwrap();
        assert!(report.stop_request.is_some());
        assert!(report.stop_reply_received, "{report:?}");
        assert!(!report.timed_out, "{report:?}");
        assert_eq!(worker.shutdown().unwrap(), report);
    }
}

#[cfg(all(test, feature = "linked"))]
mod linked_headless_shutdown_tests {
    use super::*;

    #[test]
    fn worker_supports_poll_driven_headless_shutdown() {
        let mut worker = MpvWorker::spawn(
            MpvFunctionTable::linked(),
            MpvSessionConfig::default(),
            MpvWorkerConfig::default(),
        )
        .unwrap();

        worker.begin_shutdown().unwrap();
        assert!(worker.shutdown_pending());
        let deadline = Instant::now() + Duration::from_secs(5);
        let report = loop {
            if let Some(report) = worker.try_finish_shutdown().unwrap() {
                break report;
            }
            assert!(
                Instant::now() < deadline,
                "poll-driven headless shutdown timed out"
            );
            thread::sleep(Duration::from_millis(1));
        };

        assert!(!worker.shutdown_pending());
        assert!(report.stop_request.is_some());
        assert!(report.stop_reply_received, "{report:?}");
        assert!(!report.timed_out, "{report:?}");
        assert_eq!(worker.try_finish_shutdown().unwrap(), Some(report));
    }
}
