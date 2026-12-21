//! Dedicated owner thread for one libmpv Vulkan render context.
//!
//! libmpv requires render API work to remain independent from threads issuing
//! ordinary control API calls. The serialized [`crate::MpvSession`] owner
//! therefore creates the context while its handle is borrowed, then transfers
//! only the owned render context to the thread implemented here.

use std::{
    fmt,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc::{
            self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError,
        },
    },
    thread::{self, JoinHandle, Thread},
    time::Duration,
};

use ash::vk;

use crate::owner::MpvOutputProfileControl;
use crate::render::{
    MpvDrmDisplayParamsV2, MpvRenderApi, MpvRenderUpdateSignal,
    MpvVulkanInitParams, MpvVulkanOutputProfile, MpvVulkanRenderContext,
    MpvVulkanRenderError, MpvVulkanTarget,
};

const RENDER_RUNNING: u8 = 0;
const RENDER_CLOSING: u8 = 1;
const RENDER_STOPPED: u8 = 2;

struct RenderLifecycle {
    phase: AtomicU8,
    stopped_lock: Mutex<()>,
    stopped_cv: Condvar,
}

impl RenderLifecycle {
    fn new() -> Self {
        Self {
            phase: AtomicU8::new(RENDER_RUNNING),
            stopped_lock: Mutex::new(()),
            stopped_cv: Condvar::new(),
        }
    }

    fn phase(&self) -> u8 {
        self.phase.load(Ordering::Acquire)
    }

    fn mark_stopped(&self) {
        let _guard = self
            .stopped_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.phase.store(RENDER_STOPPED, Ordering::Release);
        self.stopped_cv.notify_all();
    }

    fn wait_stopped(&self) {
        let mut guard = self
            .stopped_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while self.phase() != RENDER_STOPPED {
            guard = self
                .stopped_cv
                .wait(guard)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}

struct RenderStoppedGuard(Arc<RenderLifecycle>);

impl Drop for RenderStoppedGuard {
    fn drop(&mut self) {
        self.0.mark_stopped();
    }
}

/// Timing bounds for the dedicated render owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MpvVulkanRenderWorkerConfig {
    /// Maximum time to start the render thread and transfer its context.
    pub startup_timeout: Duration,
    /// Maximum time a caller waits for one render API response.
    pub request_timeout: Duration,
    /// Maximum time an explicit shutdown waits for context destruction.
    pub shutdown_timeout: Duration,
    /// Recovery interval in case a platform loses an unpark notification.
    pub recovery_wake_interval: Duration,
}

impl Default for MpvVulkanRenderWorkerConfig {
    fn default() -> Self {
        Self {
            startup_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(2),
            shutdown_timeout: Duration::from_secs(3),
            recovery_wake_interval: Duration::from_secs(1),
        }
    }
}

/// Failure to start or communicate with the dedicated render owner.
#[derive(Debug, thiserror::Error)]
pub enum MpvVulkanRenderWorkerError {
    /// Native render owner thread could not be spawned.
    #[error("could not spawn libmpv Vulkan render thread: {0}")]
    Spawn(#[source] std::io::Error),
    /// The render thread or context transfer did not complete in time.
    #[error("timed out waiting for libmpv Vulkan render startup")]
    StartupTimeout,
    /// Context transfer or render command delivery failed.
    #[error("libmpv Vulkan render command channel is closed")]
    CommandChannelClosed,
    /// A render command did not complete within its configured bound.
    #[error("timed out waiting for a libmpv Vulkan render response")]
    RequestTimeout,
    /// A native render operation failed.
    #[error(transparent)]
    Render(#[from] MpvVulkanRenderError),
    /// A display profile was rejected or its application has unknown outcome.
    #[error("libmpv output profile failed: {0}")]
    OutputProfile(String),
    /// The render owner panicked.
    #[error("libmpv Vulkan render thread panicked")]
    OwnerPanicked,
}

/// Inputs used to create and start one dedicated Vulkan render owner.
///
/// Construction is unsafe because this value carries borrowed native Vulkan
/// object identities and optional callback userdata across the control-owner
/// startup boundary. It does not take ownership of that Vulkan graph.
pub struct MpvVulkanRenderStartup {
    create: MpvVulkanRenderCreateRequest,
    config: MpvVulkanRenderWorkerConfig,
    frame_notifier: Option<SyncSender<()>>,
}

impl fmt::Debug for MpvVulkanRenderStartup {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvVulkanRenderStartup")
            .field("create", &self.create)
            .field("config", &self.config)
            .field("has_frame_notifier", &self.frame_notifier.is_some())
            .finish()
    }
}

impl MpvVulkanRenderStartup {
    /// Describe one imported Vulkan device for render-context creation.
    ///
    /// # Safety
    ///
    /// Every Vulkan object, extension pointer, feature-chain pointer, queue
    /// callback, and callback userdata reachable from `init` must be valid for
    /// the documented libmpv lifetime. They must be safe to access from the
    /// control-owner thread during creation and from the dedicated render thread
    /// until its owner reports shutdown complete. `api` must originate from the
    /// same libmpv library instance as the control function table.
    pub unsafe fn new(
        api: MpvRenderApi,
        init: MpvVulkanInitParams,
        drm: Option<MpvDrmDisplayParamsV2>,
    ) -> Self {
        Self {
            create: MpvVulkanRenderCreateRequest { api, init, drm },
            config: MpvVulkanRenderWorkerConfig::default(),
            frame_notifier: None,
        }
    }

    /// Use explicit render-owner timing bounds.
    pub const fn with_worker_config(
        mut self,
        config: MpvVulkanRenderWorkerConfig,
    ) -> Self {
        self.config = config;
        self
    }

    /// Notify a bounded application channel when the render callback requests
    /// work. The signal is coalescible and carries no native payload. When this
    /// startup is passed to [`crate::MpvWorker`], copied control events use the
    /// same application wake channel.
    pub fn with_frame_notifier(mut self, notifier: SyncSender<()>) -> Self {
        self.frame_notifier = Some(notifier);
        self
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        MpvVulkanRenderCreateRequest,
        MpvVulkanRenderWorkerConfig,
        Option<SyncSender<()>>,
    ) {
        (self.create, self.config, self.frame_notifier)
    }
}

/// Owned context-creation request moved to the serialized control owner.
pub(crate) struct MpvVulkanRenderCreateRequest {
    pub(crate) api: MpvRenderApi,
    pub(crate) init: MpvVulkanInitParams,
    pub(crate) drm: Option<MpvDrmDisplayParamsV2>,
}

impl fmt::Debug for MpvVulkanRenderCreateRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvVulkanRenderCreateRequest")
            .field("api", &self.api)
            .field("init", &self.init)
            .field("drm", &self.drm)
            .finish()
    }
}

// SAFETY: the unsafe `MpvVulkanRenderStartup::new` contract requires the raw
// Vulkan graph and callback userdata to remain cross-thread valid. This wrapper
// is consumed exactly once by the control owner during context creation.
unsafe impl Send for MpvVulkanRenderCreateRequest {}

type RenderResponse<T> = SyncSender<Result<T, MpvVulkanRenderError>>;

enum RenderCommand {
    Update(RenderResponse<u64>),
    Render(MpvVulkanTarget, RenderResponse<()>),
    ReleaseTargets(Vec<vk::Image>, RenderResponse<()>),
    ReportSwap(RenderResponse<()>),
    Shutdown(SyncSender<()>),
}

/// Cloneable command side of one dedicated libmpv render owner.
///
/// Clients never own the render context or its thread. Shutdown authority stays
/// with [`MpvVulkanRenderOwner`], which lets [`crate::MpvWorker`] revoke every
/// client before destroying the associated mpv core.
#[derive(Clone)]
pub struct MpvVulkanRenderClient {
    command_tx: Sender<RenderCommand>,
    owner_thread: Thread,
    lifecycle: Arc<RenderLifecycle>,
    request_timeout: Duration,
    output_profile_control: Option<MpvOutputProfileControl>,
    // Serialize rendering with multi-property control transactions. A failed
    // transaction poisons future renders because some setters may have applied.
    submission_gate: Arc<Mutex<Option<String>>>,
}

impl fmt::Debug for MpvVulkanRenderClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvVulkanRenderClient")
            .field("owner_thread", &self.owner_thread.id())
            .field("phase", &self.lifecycle.phase())
            .field("request_timeout", &self.request_timeout)
            .finish_non_exhaustive()
    }
}

impl MpvVulkanRenderClient {
    /// Apply a complete output contract without loading media or replacing the
    /// session. Ordinary property calls remain on the control owner; rendering
    /// cannot occur until every native property reply has acknowledged success.
    /// Any failure fences all later renders on this client generation.
    pub fn apply_output_profile(
        &self,
        profile: MpvVulkanOutputProfile,
    ) -> Result<(), MpvVulkanRenderWorkerError> {
        profile
            .validate()
            .map_err(MpvVulkanRenderWorkerError::OutputProfile)?;
        let mut failure = self
            .submission_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(message) = failure.as_ref() {
            return Err(MpvVulkanRenderWorkerError::OutputProfile(
                message.clone(),
            ));
        }
        if self.lifecycle.phase() != RENDER_RUNNING {
            return Err(MpvVulkanRenderWorkerError::CommandChannelClosed);
        }
        let result = self
            .output_profile_control
            .as_ref()
            .ok_or_else(|| {
                "no output profile control owner is attached".to_owned()
            })
            .and_then(|control| control.apply(profile));
        if let Err(message) = result {
            *failure = Some(message.clone());
            return Err(MpvVulkanRenderWorkerError::OutputProfile(message));
        }
        Ok(())
    }

    /// Consume pending libmpv render updates on the render-only thread.
    pub fn update(&self) -> Result<u64, MpvVulkanRenderWorkerError> {
        self.request(RenderCommand::Update)
    }

    /// Submit rendering into one caller-owned Vulkan target.
    ///
    /// # Safety
    ///
    /// The target and every synchronization handle must obey
    /// `mpv_vulkan_target` for the duration of the call and subsequent GPU use.
    pub unsafe fn render(
        &self,
        target: MpvVulkanTarget,
    ) -> Result<(), MpvVulkanRenderWorkerError> {
        let failure = self
            .submission_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(message) = failure.as_ref() {
            return Err(MpvVulkanRenderWorkerError::OutputProfile(
                message.clone(),
            ));
        }
        self.request_blocking(|response| {
            RenderCommand::Render(target, response)
        })
    }

    /// Release mpv's cached wrapper for one still-live target image.
    ///
    /// # Safety
    ///
    /// The image must not race rendering and must remain live until this call
    /// returns. Host GPU and presentation completion remain the caller's duty.
    pub unsafe fn unregister_target(
        &self,
        image: vk::Image,
    ) -> Result<(), MpvVulkanRenderWorkerError> {
        // SAFETY: forwarded unchanged to the grouped lifetime barrier.
        unsafe { self.release_targets_blocking([image]) }
    }

    /// Release cached wrappers for still-live targets before host destruction.
    ///
    /// Unlike ordinary render requests, this is an unbounded lifetime barrier:
    /// it returns successfully only after every unregistration completed or
    /// after the render context itself was fully destroyed. A native error
    /// leaves the supplied images live in the caller's ownership; they must not
    /// be destroyed until a successful retry or owner shutdown completes.
    ///
    /// # Safety
    ///
    /// Every image must be registered with this context, must not race GPU or
    /// CPU rendering, and must remain live until this method returns `Ok(())`.
    pub unsafe fn release_targets_blocking<I>(
        &self,
        images: I,
    ) -> Result<(), MpvVulkanRenderWorkerError>
    where
        I: IntoIterator<Item = vk::Image>,
    {
        let images = images.into_iter().collect::<Vec<_>>();
        if images.is_empty() {
            return Ok(());
        }

        if !self.is_running() {
            self.lifecycle.wait_stopped();
            return Ok(());
        }

        let (response_tx, response_rx) = mpsc::sync_channel(1);
        if self
            .command_tx
            .send(RenderCommand::ReleaseTargets(images, response_tx))
            .is_err()
        {
            self.lifecycle.wait_stopped();
            return Ok(());
        }
        self.owner_thread.unpark();
        match response_rx.recv() {
            Ok(result) => result.map_err(MpvVulkanRenderWorkerError::Render),
            Err(_) => {
                self.lifecycle.wait_stopped();
                Ok(())
            }
        }
    }

    /// Revoke every render client and wait until the context is fully destroyed.
    ///
    /// This is the mandatory fallback when target unregistration fails during
    /// surface destruction or reconfiguration. Once this returns, the update
    /// callback is clear, the native context has been freed, and all cached
    /// target wrappers are gone, so the host may destroy its Vulkan images.
    /// The associated [`MpvVulkanRenderOwner`] or [`crate::MpvWorker`] still
    /// retains the join handle and must subsequently complete its normal
    /// shutdown before the mpv core is destroyed.
    ///
    /// This barrier is intentionally unbounded and idempotent: preserving the
    /// imported Vulkan graph is more important than returning a timeout while
    /// native work may still reference it.
    pub fn shutdown_render_context_blocking(
        &self,
    ) -> Result<(), MpvVulkanRenderWorkerError> {
        let _submission = self
            .submission_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match self.lifecycle.phase.compare_exchange(
            RENDER_RUNNING,
            RENDER_CLOSING,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {
                let (response_tx, _response_rx) = mpsc::sync_channel(1);
                if self
                    .command_tx
                    .send(RenderCommand::Shutdown(response_tx))
                    .is_ok()
                {
                    self.owner_thread.unpark();
                }
            }
            Err(RENDER_CLOSING | RENDER_STOPPED) => {}
            Err(_) => unreachable!("render lifecycle has only three phases"),
        }
        self.lifecycle.wait_stopped();
        Ok(())
    }

    /// Report that the previously submitted frame reached the host's swap point.
    pub fn report_swap(&self) -> Result<(), MpvVulkanRenderWorkerError> {
        self.request(RenderCommand::ReportSwap)
    }

    /// Whether the owner still accepts render commands.
    pub fn is_running(&self) -> bool {
        self.lifecycle.phase() == RENDER_RUNNING
    }

    fn request<T>(
        &self,
        make_command: impl FnOnce(RenderResponse<T>) -> RenderCommand,
    ) -> Result<T, MpvVulkanRenderWorkerError> {
        if !self.is_running() {
            return Err(MpvVulkanRenderWorkerError::CommandChannelClosed);
        }

        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.command_tx
            .send(make_command(response_tx))
            .map_err(|_| MpvVulkanRenderWorkerError::CommandChannelClosed)?;
        self.owner_thread.unpark();
        match response_rx.recv_timeout(self.request_timeout) {
            Ok(result) => result.map_err(MpvVulkanRenderWorkerError::Render),
            Err(RecvTimeoutError::Timeout) => {
                Err(MpvVulkanRenderWorkerError::RequestTimeout)
            }
            Err(RecvTimeoutError::Disconnected) => {
                Err(MpvVulkanRenderWorkerError::CommandChannelClosed)
            }
        }
    }

    /// Submit an operation whose borrowed native resources make completion a
    /// lifetime barrier. Once queued, this must not return on a wall-clock
    /// timeout: the caller cannot safely reuse or destroy those resources while
    /// the owner thread may still enter the native call.
    fn request_blocking<T>(
        &self,
        make_command: impl FnOnce(RenderResponse<T>) -> RenderCommand,
    ) -> Result<T, MpvVulkanRenderWorkerError> {
        if !self.is_running() {
            return Err(MpvVulkanRenderWorkerError::CommandChannelClosed);
        }

        let (response_tx, response_rx) = mpsc::sync_channel(1);
        self.command_tx
            .send(make_command(response_tx))
            .map_err(|_| MpvVulkanRenderWorkerError::CommandChannelClosed)?;
        self.owner_thread.unpark();
        match response_rx.recv() {
            Ok(result) => result.map_err(MpvVulkanRenderWorkerError::Render),
            Err(_) => {
                self.lifecycle.wait_stopped();
                Err(MpvVulkanRenderWorkerError::CommandChannelClosed)
            }
        }
    }
}

/// Lifecycle owner for one dedicated libmpv Vulkan render thread.
///
/// The owner is intentionally not cloneable. Its completion acknowledgement is
/// sent only after the update callback is cleared and the native render context
/// has been freed.
pub struct MpvVulkanRenderOwner {
    client: MpvVulkanRenderClient,
    join: Option<JoinHandle<()>>,
    shutdown_rx: Option<Receiver<()>>,
    config: MpvVulkanRenderWorkerConfig,
}

impl fmt::Debug for MpvVulkanRenderOwner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvVulkanRenderOwner")
            .field("client", &self.client)
            .field("has_join", &self.join.is_some())
            .field("shutdown_pending", &self.shutdown_rx.is_some())
            .field("config", &self.config)
            .finish()
    }
}

impl MpvVulkanRenderOwner {
    pub(crate) fn set_output_profile_control(
        &mut self,
        control: MpvOutputProfileControl,
    ) {
        self.client.output_profile_control = Some(control);
    }

    /// Obtain another revocable command client.
    pub fn client(&self) -> MpvVulkanRenderClient {
        self.client.clone()
    }

    /// Revoke clients and begin context destruction without waiting for it.
    pub fn begin_shutdown(&mut self) -> Result<(), MpvVulkanRenderWorkerError> {
        let submission_gate = Arc::clone(&self.client.submission_gate);
        let _submission = submission_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.join.is_none() || self.shutdown_rx.is_some() {
            return Ok(());
        }

        match self.client.lifecycle.phase.compare_exchange(
            RENDER_RUNNING,
            RENDER_CLOSING,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {}
            Err(RENDER_CLOSING) => return Ok(()),
            Err(RENDER_STOPPED) => return self.join_owner(),
            Err(_) => unreachable!("render lifecycle has only three phases"),
        }

        let (response_tx, response_rx) = mpsc::sync_channel(1);
        if self
            .client
            .command_tx
            .send(RenderCommand::Shutdown(response_tx))
            .is_err()
        {
            self.join_owner()?;
            return Err(MpvVulkanRenderWorkerError::CommandChannelClosed);
        }
        self.shutdown_rx = Some(response_rx);
        self.client.owner_thread.unpark();
        Ok(())
    }

    /// Poll context destruction and thread completion.
    pub fn try_finish_shutdown(
        &mut self,
    ) -> Result<bool, MpvVulkanRenderWorkerError> {
        if self.join.is_none() {
            return Ok(true);
        }
        let Some(response_rx) = self.shutdown_rx.as_ref() else {
            if self.client.lifecycle.phase() == RENDER_STOPPED {
                self.join_owner()?;
                return Ok(true);
            }
            return Ok(false);
        };
        match response_rx.try_recv() {
            Ok(()) => {
                self.shutdown_rx = None;
                self.join_owner()?;
                Ok(true)
            }
            Err(TryRecvError::Empty) => Ok(false),
            Err(TryRecvError::Disconnected) => {
                self.shutdown_rx = None;
                self.join_owner()?;
                Err(MpvVulkanRenderWorkerError::CommandChannelClosed)
            }
        }
    }

    /// Whether context destruction has started but not completed.
    pub fn shutdown_pending(&self) -> bool {
        self.shutdown_rx.is_some() && self.join.is_some()
    }

    /// Clear callbacks, free the context, and join the render thread.
    pub fn shutdown(&mut self) -> Result<(), MpvVulkanRenderWorkerError> {
        if self.join.is_none() {
            return Ok(());
        }
        self.begin_shutdown()?;
        let Some(response_rx) = self.shutdown_rx.as_ref() else {
            self.client.lifecycle.wait_stopped();
            return self.join_owner();
        };
        match response_rx.recv_timeout(self.config.shutdown_timeout) {
            Ok(()) => {
                self.shutdown_rx = None;
                self.join_owner()
            }
            Err(RecvTimeoutError::Timeout) => {
                Err(MpvVulkanRenderWorkerError::RequestTimeout)
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.shutdown_rx = None;
                self.join_owner()?;
                Err(MpvVulkanRenderWorkerError::CommandChannelClosed)
            }
        }
    }

    fn join_owner(&mut self) -> Result<(), MpvVulkanRenderWorkerError> {
        if let Some(join) = self.join.take() {
            let result = join.join();
            self.client.lifecycle.mark_stopped();
            result.map_err(|_| MpvVulkanRenderWorkerError::OwnerPanicked)?;
        }
        Ok(())
    }

    fn join_startup_abort(&mut self) -> Result<(), MpvVulkanRenderWorkerError> {
        self.join_owner()
    }
}

impl Drop for MpvVulkanRenderOwner {
    fn drop(&mut self) {
        if self.join.is_none() {
            return;
        }

        let _ = self.begin_shutdown();
        if let Some(response_rx) = self.shutdown_rx.take() {
            let _ = response_rx.recv();
        }
        let _ = self.join_owner();
    }
}

pub(crate) struct PendingMpvVulkanRenderOwner {
    context_tx: Option<SyncSender<MpvVulkanRenderContext>>,
    ready_rx: Receiver<()>,
    update_signal: Arc<MpvRenderUpdateSignal>,
    owner: Option<MpvVulkanRenderOwner>,
}

impl PendingMpvVulkanRenderOwner {
    pub(crate) fn prepare(
        config: MpvVulkanRenderWorkerConfig,
        frame_notifier: Option<SyncSender<()>>,
    ) -> Result<Self, MpvVulkanRenderWorkerError> {
        let (command_tx, command_rx) = mpsc::channel();
        let (context_tx, context_rx) = mpsc::sync_channel(1);
        let (signal_tx, signal_rx) = mpsc::sync_channel(1);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let lifecycle = Arc::new(RenderLifecycle::new());
        let thread_lifecycle = Arc::clone(&lifecycle);

        let join = thread::Builder::new()
            .name("ferrex-libmpv-render".into())
            .spawn(move || {
                let _stopped = RenderStoppedGuard(thread_lifecycle);
                let update_signal = MpvRenderUpdateSignal::for_current_thread();
                if signal_tx.send(Arc::clone(&update_signal)).is_err() {
                    return;
                }
                let Ok(context) = context_rx.recv() else {
                    return;
                };
                if ready_tx.send(()).is_err() {
                    drop(context);
                    return;
                }
                run_render_owner(
                    context,
                    command_rx,
                    update_signal,
                    frame_notifier,
                    config.recovery_wake_interval,
                );
            })
            .map_err(MpvVulkanRenderWorkerError::Spawn)?;

        let owner_thread = join.thread().clone();
        let update_signal = match signal_rx.recv_timeout(config.startup_timeout)
        {
            Ok(signal) => signal,
            Err(_) => {
                drop(context_tx);
                let _ = join.join();
                return Err(MpvVulkanRenderWorkerError::StartupTimeout);
            }
        };
        let client = MpvVulkanRenderClient {
            command_tx,
            owner_thread,
            lifecycle,
            request_timeout: config.request_timeout,
            output_profile_control: None,
            submission_gate: Arc::new(Mutex::new(None)),
        };

        Ok(Self {
            context_tx: Some(context_tx),
            ready_rx,
            update_signal,
            owner: Some(MpvVulkanRenderOwner {
                client,
                join: Some(join),
                shutdown_rx: None,
                config,
            }),
        })
    }

    pub(crate) fn update_signal(&self) -> Arc<MpvRenderUpdateSignal> {
        Arc::clone(&self.update_signal)
    }

    pub(crate) fn start(
        mut self,
        context: MpvVulkanRenderContext,
    ) -> Result<
        (MpvVulkanRenderOwner, MpvVulkanRenderClient),
        MpvVulkanRenderWorkerError,
    > {
        let context_tx = self
            .context_tx
            .take()
            .expect("pending render owner has one context sender");
        context_tx
            .send(context)
            .map_err(|_| MpvVulkanRenderWorkerError::CommandChannelClosed)?;

        let config = self
            .owner
            .as_ref()
            .expect("pending render owner retains lifecycle owner")
            .config;
        match self.ready_rx.recv_timeout(config.startup_timeout) {
            Ok(()) => {
                let owner = self
                    .owner
                    .take()
                    .expect("ready render thread retains lifecycle owner");
                let client = owner.client();
                Ok((owner, client))
            }
            Err(RecvTimeoutError::Timeout) => {
                Err(MpvVulkanRenderWorkerError::StartupTimeout)
            }
            Err(RecvTimeoutError::Disconnected) => {
                Err(MpvVulkanRenderWorkerError::CommandChannelClosed)
            }
        }
    }
}

impl Drop for PendingMpvVulkanRenderOwner {
    fn drop(&mut self) {
        if self.context_tx.take().is_some()
            && let Some(mut owner) = self.owner.take()
        {
            let _ = owner.join_startup_abort();
        }
    }
}

fn run_render_owner(
    mut context: MpvVulkanRenderContext,
    command_rx: Receiver<RenderCommand>,
    update_signal: Arc<MpvRenderUpdateSignal>,
    frame_notifier: Option<SyncSender<()>>,
    recovery_wake_interval: Duration,
) {
    'owner: loop {
        loop {
            match command_rx.try_recv() {
                Ok(RenderCommand::Update(response)) => {
                    let _ = response.send(Ok(context.update()));
                }
                Ok(RenderCommand::Render(mut target, response)) => {
                    // SAFETY: the public client method requires the caller to
                    // uphold the complete target and synchronization contract.
                    let result = unsafe { context.render(&mut target) };
                    let _ = response.send(result);
                }
                Ok(RenderCommand::ReleaseTargets(images, response)) => {
                    let mut result = Ok(());
                    for image in images {
                        // SAFETY: the public client method requires live, idle
                        // images and this thread serializes them with rendering.
                        result = unsafe { context.unregister_target(image) };
                        if result.is_err() {
                            break;
                        }
                    }
                    let _ = response.send(result);
                }
                Ok(RenderCommand::ReportSwap(response)) => {
                    context.report_swap();
                    let _ = response.send(Ok(()));
                }
                Ok(RenderCommand::Shutdown(response)) => {
                    drop(context);
                    let _ = response.send(());
                    break 'owner;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'owner,
            }
        }

        if update_signal.take_pending()
            && let Some(notifier) = frame_notifier.as_ref()
        {
            // A full channel already represents pending redraw work.
            let _ = notifier.try_send(());
        }
        thread::park_timeout(recovery_wake_interval);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::{c_int, c_void},
        ptr::{self, NonNull},
        sync::{Mutex, atomic::AtomicBool, mpsc},
        thread::ThreadId,
    };

    use ash::vk::Handle;

    use super::*;
    use crate::{
        MpvClientApiVersion,
        render::{
            MPV_RENDER_UPDATE_FRAME, MpvRenderParam, MpvVulkanQueue,
            VULKAN_RENDER_CLIENT_API,
        },
    };

    type InstalledCallback = (unsafe extern "C" fn(*mut c_void), usize);

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static EVENTS: Mutex<Vec<(&'static str, ThreadId)>> =
        Mutex::new(Vec::new());
    static CALLBACK: Mutex<Option<InstalledCallback>> = Mutex::new(None);
    static FAIL_UNREGISTER: AtomicBool = AtomicBool::new(false);
    static DELAY_RENDER: AtomicBool = AtomicBool::new(false);

    fn record(event: &'static str) {
        EVENTS.lock().unwrap().push((event, thread::current().id()));
    }

    unsafe extern "C" fn fake_create(
        result: *mut *mut c_void,
        _handle: *mut c_void,
        _params: *mut MpvRenderParam,
    ) -> c_int {
        record("create");
        // SAFETY: the test passes a valid output pointer.
        unsafe { *result = NonNull::<u8>::dangling().as_ptr().cast() };
        0
    }

    unsafe extern "C" fn fake_set_parameter(
        _context: *mut c_void,
        _parameter: MpvRenderParam,
    ) -> c_int {
        record("unregister");
        if FAIL_UNREGISTER.swap(false, Ordering::AcqRel) {
            -77
        } else {
            0
        }
    }

    unsafe extern "C" fn fake_set_update_callback(
        _context: *mut c_void,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        userdata: *mut c_void,
    ) {
        if let Some(callback) = callback {
            record("set_callback");
            *CALLBACK.lock().unwrap() = Some((callback, userdata as usize));
        } else {
            record("clear_callback");
            *CALLBACK.lock().unwrap() = None;
        }
    }

    unsafe extern "C" fn fake_update(_context: *mut c_void) -> u64 {
        record("update");
        MPV_RENDER_UPDATE_FRAME
    }

    unsafe extern "C" fn fake_render(
        _context: *mut c_void,
        _params: *mut MpvRenderParam,
    ) -> c_int {
        if DELAY_RENDER.swap(false, Ordering::AcqRel) {
            thread::sleep(Duration::from_millis(30));
        }
        record("render");
        0
    }

    unsafe extern "C" fn fake_report_swap(_context: *mut c_void) {
        record("report_swap");
    }

    unsafe extern "C" fn fake_free(_context: *mut c_void) {
        record("free");
    }

    fn fake_api() -> MpvRenderApi {
        // SAFETY: the fake functions implement their matching ABI.
        unsafe {
            MpvRenderApi::from_raw_parts(
                fake_create,
                fake_set_parameter,
                fake_set_update_callback,
                fake_update,
                fake_render,
                fake_report_swap,
                fake_free,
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

    fn target() -> MpvVulkanTarget {
        MpvVulkanTarget {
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

    fn reset() {
        EVENTS.lock().unwrap().clear();
        *CALLBACK.lock().unwrap() = None;
        FAIL_UNREGISTER.store(false, Ordering::Release);
        DELAY_RENDER.store(false, Ordering::Release);
    }

    fn start_fake_owner(
        notifier: Option<SyncSender<()>>,
    ) -> (MpvVulkanRenderOwner, MpvVulkanRenderClient) {
        start_fake_owner_with_config(
            notifier,
            MpvVulkanRenderWorkerConfig::default(),
        )
    }

    fn start_fake_owner_with_config(
        notifier: Option<SyncSender<()>>,
        config: MpvVulkanRenderWorkerConfig,
    ) -> (MpvVulkanRenderOwner, MpvVulkanRenderClient) {
        let (pending, context) = prepare_fake_owner(notifier, config);
        pending.start(context).unwrap()
    }

    fn prepare_fake_owner(
        notifier: Option<SyncSender<()>>,
        config: MpvVulkanRenderWorkerConfig,
    ) -> (PendingMpvVulkanRenderOwner, MpvVulkanRenderContext) {
        let pending =
            PendingMpvVulkanRenderOwner::prepare(config, notifier).unwrap();
        let signal = pending.update_signal();
        let mut init = dummy_init();
        // SAFETY: fake symbols ignore inert Vulkan values and the handle.
        let context = unsafe {
            MpvVulkanRenderContext::create(
                fake_api(),
                VULKAN_RENDER_CLIENT_API,
                NonNull::<u8>::dangling().cast(),
                &mut init,
                None,
                signal,
            )
        }
        .unwrap();
        (pending, context)
    }

    #[test]
    fn unsafe_render_waits_past_request_timeout_as_a_lifetime_barrier() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();
        let config = MpvVulkanRenderWorkerConfig {
            request_timeout: Duration::from_millis(1),
            ..MpvVulkanRenderWorkerConfig::default()
        };
        let (mut owner, client) = start_fake_owner_with_config(None, config);
        DELAY_RENDER.store(true, Ordering::Release);

        let started = std::time::Instant::now();
        // SAFETY: the inert test target remains live until this call returns.
        unsafe { client.render(target()) }.unwrap();
        assert!(started.elapsed() >= Duration::from_millis(20));

        owner.shutdown().unwrap();
    }

    #[test]
    fn render_api_calls_run_on_one_dedicated_thread_and_shutdown_revokes_clients()
     {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();
        let caller = thread::current().id();
        let (mut owner, client) = start_fake_owner(None);

        assert_eq!(client.update().unwrap(), MPV_RENDER_UPDATE_FRAME);
        unsafe { client.render(target()) }.unwrap();
        client.report_swap().unwrap();
        unsafe { client.unregister_target(vk::Image::from_raw(11)) }.unwrap();
        owner.shutdown().unwrap();

        assert!(!client.is_running());
        assert!(matches!(
            client.update(),
            Err(MpvVulkanRenderWorkerError::CommandChannelClosed)
        ));
        let events = EVENTS.lock().unwrap();
        let render_threads = events
            .iter()
            .filter(|(event, _)| {
                matches!(
                    *event,
                    "update"
                        | "render"
                        | "report_swap"
                        | "unregister"
                        | "clear_callback"
                        | "free"
                )
            })
            .map(|(_, thread)| *thread)
            .collect::<Vec<_>>();
        assert!(!render_threads.is_empty());
        assert!(render_threads.iter().all(|thread| *thread != caller));
        assert!(render_threads.windows(2).all(|pair| pair[0] == pair[1]));
        assert_eq!(
            events.iter().map(|(event, _)| *event).collect::<Vec<_>>(),
            [
                "create",
                "set_callback",
                "update",
                "render",
                "report_swap",
                "unregister",
                "clear_callback",
                "free",
            ]
        );
    }

    #[test]
    fn callback_storm_coalesces_into_bounded_redraw_notification() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();
        let (notifier_tx, notifier_rx) = mpsc::sync_channel(1);
        // Deliver a single burst before the owner can consume the pending bit.
        // Draining it during the burst legitimately schedules a second redraw.
        let (pending, context) = prepare_fake_owner(
            Some(notifier_tx),
            MpvVulkanRenderWorkerConfig::default(),
        );
        let (callback, userdata) = CALLBACK
            .lock()
            .unwrap()
            .expect("render context installs callback");

        for _ in 0..50 {
            // SAFETY: the live render context retains callback userdata.
            unsafe { callback(userdata as *mut c_void) };
        }
        assert_eq!(pending.update_signal().notification_count(), 50);
        let (mut owner, client) = pending.start(context).unwrap();
        notifier_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("callback wakes bounded redraw channel");
        assert!(notifier_rx.try_recv().is_err());
        assert_eq!(client.update().unwrap(), MPV_RENDER_UPDATE_FRAME);

        owner.shutdown().unwrap();
        assert!(CALLBACK.lock().unwrap().is_none());
    }

    #[test]
    fn grouped_target_release_unregisters_every_image_on_render_thread() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();
        let (mut owner, client) = start_fake_owner(None);
        let first = target();
        let mut second = target();
        second.image = vk::Image::from_raw(12);
        unsafe {
            client.render(first).unwrap();
            client.render(second).unwrap();
            client
                .release_targets_blocking([
                    vk::Image::from_raw(11),
                    vk::Image::from_raw(12),
                ])
                .unwrap();
        }
        owner.shutdown().unwrap();

        let events = EVENTS.lock().unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|(event, _)| *event == "unregister")
                .count(),
            2
        );
    }

    #[test]
    fn target_release_waits_for_full_context_stop_during_shutdown() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();
        let (mut owner, client) = start_fake_owner(None);
        unsafe { client.render(target()) }.unwrap();

        owner.begin_shutdown().unwrap();
        unsafe {
            client
                .release_targets_blocking([vk::Image::from_raw(11)])
                .unwrap();
        }
        assert!(!client.is_running());
        let events = EVENTS.lock().unwrap();
        assert!(events.iter().any(|(event, _)| *event == "free"));
        drop(events);
        owner.shutdown().unwrap();
    }

    #[test]
    fn forced_context_shutdown_makes_native_unregister_failure_safe() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();
        let (mut owner, client) = start_fake_owner(None);
        unsafe { client.render(target()) }.unwrap();
        FAIL_UNREGISTER.store(true, Ordering::Release);

        assert!(matches!(
            unsafe {
                client.release_targets_blocking([vk::Image::from_raw(11)])
            },
            Err(MpvVulkanRenderWorkerError::Render(
                MpvVulkanRenderError::NativeCall { code: -77, .. }
            ))
        ));
        client.shutdown_render_context_blocking().unwrap();
        assert!(!client.is_running());
        assert!(
            EVENTS
                .lock()
                .unwrap()
                .iter()
                .any(|(event, _)| *event == "free")
        );
        owner.shutdown().unwrap();
    }

    #[test]
    fn api_version_type_remains_available_to_startup_callers() {
        assert_eq!(MpvClientApiVersion::new(2, 6), VULKAN_RENDER_CLIENT_API);
    }
}
