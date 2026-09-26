//! Generation-scoped bridge between Ferrex's Vulkan host and libmpv.
//!
//! The desktop app owns the Vulkan graph while the playback adapter owns the
//! libmpv core and render-context lifecycle. This broker is the only shared
//! rendezvous: it never receives a playback source or credentials, and it
//! rejects work from a stale playback or device generation.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{Arc, Mutex, MutexGuard, mpsc::SyncSender},
};

use ash::vk::{self, Handle as _};
use ferrex_player_mpv::{
    MpvVulkanRenderClient, MpvVulkanRenderStartup,
    render::{MpvVulkanOutputMode, MpvVulkanTarget},
};

use crate::contract::{
    FallbackReason, FallbackReasonCode, PlaybackTarget, SessionGeneration,
};

/// Compositor and color-management contract selected for the Ferrex-owned
/// Vulkan surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "profile", content = "reason", rename_all = "snake_case")]
pub enum MpvVulkanSurfaceColorProfile {
    /// Gamescope's reviewed HDR/scRGB presentation path.
    GamescopeHdr,
    /// A regular Wayland fp16 surface whose
    /// `VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT` source description is applied
    /// by Vulkan WSI through `color-management-v1`.
    WaylandScRgb,
    /// The same composited path using an sRGB swapchain and deterministic mpv
    /// tone mapping because the HDR presentation gate was not satisfied.
    SdrFallback(MpvVulkanSdrFallbackReason),
}

impl MpvVulkanSurfaceColorProfile {
    /// Exact libmpv output contract for this surface profile.
    pub const fn output_mode(self) -> MpvVulkanOutputMode {
        match self {
            Self::GamescopeHdr | Self::WaylandScRgb => {
                MpvVulkanOutputMode::ScRgb
            }
            Self::SdrFallback(_) => MpvVulkanOutputMode::SdrSrgb,
        }
    }

    /// Structured same-target fallback exposed through playback diagnostics.
    pub fn fallback_reason(self) -> Option<FallbackReason> {
        let Self::SdrFallback(reason) = self else {
            return None;
        };

        Some(FallbackReason {
            code: reason.fallback_code(),
            from: Some(PlaybackTarget::MPV_VULKAN_COMPOSITED),
            to: PlaybackTarget::MPV_VULKAN_COMPOSITED,
            detail: reason.to_string(),
        })
    }
}

/// Capability or setup evidence that kept a composited Wayland surface on its
/// correctly tagged SDR presentation path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MpvVulkanSdrFallbackReason {
    /// Iced did not expose a native Wayland display/surface identity.
    MissingWaylandHandle,
    /// The active window system is not a reviewed Vulkan presentation target.
    UnsupportedWindowSystem,
    /// The compositor does not advertise `wp_color_manager_v1`.
    ColorManagementUnavailable,
    /// The Vulkan surface does not advertise the `Rgba16Float` capability that
    /// wgpu maps from fp16 plus `VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT`.
    Rgba16FloatUnavailable,
    /// The color-manager capability advertisement or preferred-description
    /// feedback session could not be established for the live Ferrex surface.
    ProtocolSetupFailed,
}

impl MpvVulkanSdrFallbackReason {
    const fn fallback_code(self) -> FallbackReasonCode {
        match self {
            Self::MissingWaylandHandle | Self::UnsupportedWindowSystem => {
                FallbackReasonCode::UnsupportedPlatform
            }
            Self::ColorManagementUnavailable | Self::Rgba16FloatUnavailable => {
                FallbackReasonCode::MissingCapability
            }
            Self::ProtocolSetupFailed => {
                FallbackReasonCode::InitializationFailed
            }
        }
    }
}

impl fmt::Display for MpvVulkanSdrFallbackReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MissingWaylandHandle => {
                "regular Wayland HDR unavailable: no native Wayland window handle was exposed"
            }
            Self::UnsupportedWindowSystem => {
                "HDR presentation unavailable on this window system"
            }
            Self::ColorManagementUnavailable => {
                "regular Wayland HDR unavailable: color-management-v1 is not advertised"
            }
            Self::Rgba16FloatUnavailable => {
                "HDR presentation unavailable: the Vulkan surface does not advertise R16G16B16A16_SFLOAT with VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT"
            }
            Self::ProtocolSetupFailed => {
                "regular Wayland HDR unavailable: color-management-v1 capability or preferred-feedback setup failed"
            }
        })
    }
}

/// Vulkan-device operations whose implementation remains owned by the app.
///
/// Implementations retain the complete native ownership graph referenced by
/// every returned [`MpvVulkanRenderStartup`] until all device and session
/// leases have been dropped.
pub trait MpvVulkanCompositorDevice: Send + Sync + 'static {
    /// Presentation and fallback contract selected from the compositor and the
    /// actual advertised Vulkan surface capabilities.
    fn surface_color_profile(&self) -> MpvVulkanSurfaceColorProfile;

    /// Color contract selected from the presentation profile.
    fn output_mode(&self) -> MpvVulkanOutputMode {
        self.surface_color_profile().output_mode()
    }

    /// Build a fresh render-context startup description for one mpv core.
    fn render_startup(
        &self,
        frame_notifier: SyncSender<()>,
    ) -> Result<MpvVulkanRenderStartup, MpvVulkanCompositorError>;

    /// Wait until host, mpv, Iced, and presentation work on this device is idle.
    ///
    /// This is used only at bounded lifetime boundaries: session detach,
    /// surface reconfiguration/drop, and device teardown.
    fn wait_idle(&self) -> Result<(), MpvVulkanCompositorError>;
}

#[cfg(test)]
pub(crate) struct ReadyTestDevice;

#[cfg(test)]
impl MpvVulkanCompositorDevice for ReadyTestDevice {
    fn surface_color_profile(&self) -> MpvVulkanSurfaceColorProfile {
        MpvVulkanSurfaceColorProfile::GamescopeHdr
    }

    fn render_startup(
        &self,
        _frame_notifier: SyncSender<()>,
    ) -> Result<MpvVulkanRenderStartup, MpvVulkanCompositorError> {
        unreachable!("host availability does not construct a render context")
    }

    fn wait_idle(&self) -> Result<(), MpvVulkanCompositorError> {
        Ok(())
    }
}

/// Typed failure at the app/playback Vulkan ownership seam.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MpvVulkanCompositorError {
    /// No validated GPU host has registered a device.
    #[error("the Ferrex Vulkan compositing device is not ready")]
    DeviceUnavailable,
    /// A different device or playback generation already owns the broker.
    #[error("the Ferrex Vulkan compositor is busy: {0}")]
    Busy(String),
    /// A reservation was superseded before it could attach its render client.
    #[error("the Ferrex Vulkan compositor reservation is stale")]
    StaleReservation,
    /// A frame or swap report belongs to a superseded playback generation.
    #[error("the Ferrex Vulkan compositor frame is stale")]
    StaleFrame,
    /// The app-owned Vulkan graph rejected a lifecycle operation.
    #[error("Vulkan host operation failed: {0}")]
    Device(String),
    /// The dedicated libmpv render owner rejected an operation.
    #[error("libmpv Vulkan render operation failed: {0}")]
    Render(String),
}

impl MpvVulkanCompositorError {
    /// Wrap an app-owned Vulkan failure without exposing source credentials.
    pub fn device(message: impl Into<String>) -> Self {
        Self::Device(message.into())
    }
}

/// Successful render identity carried from pre-Iced composition to present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MpvVulkanFrameTicket {
    generation: SessionGeneration,
    device_id: u64,
    surface_id: u64,
}

impl MpvVulkanFrameTicket {
    /// Playback generation that rendered this frame.
    pub const fn generation(self) -> SessionGeneration {
        self.generation
    }

    /// Hosted Iced surface that owns the acquired image.
    pub const fn surface_id(self) -> u64 {
        self.surface_id
    }
}

trait RenderClient: Send + Sync {
    fn update(&self) -> Result<u64, MpvVulkanCompositorError>;
    unsafe fn render(
        &self,
        target: MpvVulkanTarget,
    ) -> Result<(), MpvVulkanCompositorError>;
    unsafe fn release_targets(
        &self,
        images: Vec<vk::Image>,
    ) -> Result<(), MpvVulkanCompositorError>;
    fn shutdown_render_context(&self) -> Result<(), MpvVulkanCompositorError>;
    fn report_swap(&self) -> Result<(), MpvVulkanCompositorError>;
}

impl RenderClient for MpvVulkanRenderClient {
    fn update(&self) -> Result<u64, MpvVulkanCompositorError> {
        self.update().map_err(|error| {
            MpvVulkanCompositorError::Render(error.to_string())
        })
    }

    unsafe fn render(
        &self,
        target: MpvVulkanTarget,
    ) -> Result<(), MpvVulkanCompositorError> {
        // SAFETY: forwarded from the broker's public unsafe render contract.
        unsafe { self.render(target) }.map_err(|error| {
            MpvVulkanCompositorError::Render(error.to_string())
        })
    }

    unsafe fn release_targets(
        &self,
        images: Vec<vk::Image>,
    ) -> Result<(), MpvVulkanCompositorError> {
        // SAFETY: cleanup first idles the shared device and the image remains
        // owned by the live surface until this unbounded barrier returns.
        unsafe { self.release_targets_blocking(images) }.map_err(|error| {
            MpvVulkanCompositorError::Render(error.to_string())
        })
    }

    fn shutdown_render_context(&self) -> Result<(), MpvVulkanCompositorError> {
        self.shutdown_render_context_blocking().map_err(|error| {
            MpvVulkanCompositorError::Render(error.to_string())
        })
    }

    fn report_swap(&self) -> Result<(), MpvVulkanCompositorError> {
        self.report_swap().map_err(|error| {
            MpvVulkanCompositorError::Render(error.to_string())
        })
    }
}

struct RegisteredDevice {
    id: u64,
    device: Arc<dyn MpvVulkanCompositorDevice>,
}

struct ActiveSession {
    generation: SessionGeneration,
    device_id: u64,
    device: Arc<dyn MpvVulkanCompositorDevice>,
    client: Arc<dyn RenderClient>,
    notifier: SyncSender<()>,
    images: BTreeMap<u64, BTreeMap<u64, vk::Image>>,
    pending_swaps: BTreeSet<u64>,
    failure: Option<String>,
}

#[derive(Default)]
struct BrokerState {
    next_device_id: u64,
    device: Option<RegisteredDevice>,
    reservation: Option<(SessionGeneration, u64)>,
    active: Option<ActiveSession>,
}

/// Process-local, generation-scoped compositor rendezvous.
#[derive(Default)]
pub struct MpvVulkanCompositorBroker {
    state: Mutex<BrokerState>,
}

impl fmt::Debug for MpvVulkanCompositorBroker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.lock();
        formatter
            .debug_struct("MpvVulkanCompositorBroker")
            .field("device_ready", &state.device.is_some())
            .field("reservation", &state.reservation)
            .field(
                "active_generation",
                &state.active.as_ref().map(|active| active.generation),
            )
            .finish_non_exhaustive()
    }
}

impl MpvVulkanCompositorBroker {
    /// Construct an empty broker. Playback remains unavailable until a device
    /// lease is registered by the Iced GPU host.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a validated app-owned Vulkan graph is ready for a new session.
    pub fn is_ready(&self) -> bool {
        let state = self.lock();
        state.device.is_some()
            && state.reservation.is_none()
            && state.active.is_none()
    }

    /// Register the app-owned Vulkan graph used by future mpv sessions.
    pub fn register_device(
        self: &Arc<Self>,
        device: Arc<dyn MpvVulkanCompositorDevice>,
    ) -> Result<MpvVulkanDeviceLease, MpvVulkanCompositorError> {
        let mut state = self.lock();
        if state.device.is_some()
            || state.reservation.is_some()
            || state.active.is_some()
        {
            return Err(MpvVulkanCompositorError::Busy(
                "a device or playback generation is already registered".into(),
            ));
        }
        state.next_device_id =
            state.next_device_id.checked_add(1).ok_or_else(|| {
                MpvVulkanCompositorError::Device(
                    "Vulkan device generation space is exhausted".into(),
                )
            })?;
        let device_id = state.next_device_id;
        state.device = Some(RegisteredDevice {
            id: device_id,
            device,
        });

        Ok(MpvVulkanDeviceLease {
            broker: Arc::clone(self),
            device_id,
            attached: true,
        })
    }

    /// Reserve the current device for one playback generation.
    pub fn prepare_session(
        self: &Arc<Self>,
        generation: SessionGeneration,
        notifier: SyncSender<()>,
    ) -> Result<MpvVulkanSessionStart, MpvVulkanCompositorError> {
        let (device_id, device) = {
            let mut state = self.lock();
            if state.reservation.is_some() || state.active.is_some() {
                return Err(MpvVulkanCompositorError::Busy(
                    "another playback generation owns the compositor".into(),
                ));
            }
            let registered = state
                .device
                .as_ref()
                .ok_or(MpvVulkanCompositorError::DeviceUnavailable)?;
            let device_id = registered.id;
            let device = Arc::clone(&registered.device);
            state.reservation = Some((generation, device_id));
            (device_id, device)
        };

        let startup = match device.render_startup(notifier.clone()) {
            Ok(startup) => startup,
            Err(error) => {
                self.cancel_reservation(generation, device_id);
                return Err(error);
            }
        };

        Ok(MpvVulkanSessionStart {
            broker: Arc::clone(self),
            generation,
            device_id,
            device,
            notifier,
            startup: Some(startup),
            committed: false,
        })
    }

    /// Consume an acquired image through the active generation's render owner.
    ///
    /// `Ok(None)` means no composited playback generation is active and Iced
    /// should use its ordinary clear path.
    ///
    /// # Safety
    ///
    /// The target image, metadata, layouts, queue families, and timeline
    /// semaphore values must satisfy libmpv's API 2.6 Vulkan target contract.
    /// The image must remain live until its surface is unregistered.
    pub unsafe fn render(
        &self,
        surface_id: u64,
        target: MpvVulkanTarget,
    ) -> Result<Option<MpvVulkanFrameTicket>, MpvVulkanCompositorError> {
        let mut state = self.lock();
        let Some(active) = state.active.as_mut() else {
            return Ok(None);
        };
        if let Some(failure) = active.failure.as_ref() {
            return Err(MpvVulkanCompositorError::Render(format!(
                "the active render context already failed: {failure}"
            )));
        }

        let result: Result<MpvVulkanFrameTicket, MpvVulkanCompositorError> =
            (|| {
                let _updates = active.client.update()?;
                // Retain every image attempted by native rendering. libmpv may
                // cache a target before returning an error, so detach and
                // surface reconfiguration must still unregister this image or
                // stop the complete render context before destruction.
                active
                    .images
                    .entry(surface_id)
                    .or_default()
                    .insert(target.image.as_raw(), target.image);
                // SAFETY: upheld by this method's caller and serialized by the
                // broker mutex with render, unregister, report, and detach.
                unsafe { active.client.render(target) }?;
                active.pending_swaps.insert(surface_id);
                Ok(MpvVulkanFrameTicket {
                    generation: active.generation,
                    device_id: active.device_id,
                    surface_id,
                })
            })();

        if let Err(error) = &result {
            record_failure(active, error.to_string());
        }
        result.map(Some)
    }

    /// Report presentation for the exact generation that rendered a frame.
    pub fn report_swap(
        &self,
        ticket: MpvVulkanFrameTicket,
    ) -> Result<(), MpvVulkanCompositorError> {
        let mut state = self.lock();
        let active = state
            .active
            .as_mut()
            .ok_or(MpvVulkanCompositorError::StaleFrame)?;
        if active.generation != ticket.generation
            || active.device_id != ticket.device_id
            || !active.pending_swaps.remove(&ticket.surface_id)
        {
            return Err(MpvVulkanCompositorError::StaleFrame);
        }
        let result = active.client.report_swap();
        if let Err(error) = &result {
            record_failure(active, error.to_string());
        }
        result
    }

    /// Idle and unregister every mpv wrapper for one live surface generation.
    pub fn unregister_surface(
        &self,
        surface_id: u64,
    ) -> Result<(), MpvVulkanCompositorError> {
        let mut state = self.lock();
        let Some(active) = state.active.as_mut() else {
            return Ok(());
        };
        let Some(images) = active.images.remove(&surface_id) else {
            active.pending_swaps.remove(&surface_id);
            return Ok(());
        };
        active.pending_swaps.remove(&surface_id);
        let result = unregister_images(active, images.into_values());
        if let Err(error) = &result {
            record_failure(active, error.to_string());
        }
        result
    }

    /// Record a host-side frame failure against the current generation.
    pub fn record_host_failure(&self, message: impl Into<String>) {
        if let Some(active) = self.lock().active.as_mut() {
            record_failure(active, message.into());
        }
    }

    /// Consume the first host/render failure for one exact generation.
    pub fn take_failure(
        &self,
        generation: SessionGeneration,
    ) -> Option<String> {
        let mut state = self.lock();
        let active = state.active.as_mut()?;
        (active.generation == generation)
            .then(|| active.failure.take())
            .flatten()
    }

    fn commit_session(
        self: &Arc<Self>,
        mut start: MpvVulkanSessionStart,
        client: Arc<dyn RenderClient>,
    ) -> Result<MpvVulkanSessionLease, MpvVulkanCompositorError> {
        let mut state = self.lock();
        let current_device = state.device.as_ref().map(|device| device.id);
        if state.reservation != Some((start.generation, start.device_id))
            || current_device != Some(start.device_id)
            || state.active.is_some()
        {
            return Err(MpvVulkanCompositorError::StaleReservation);
        }
        state.reservation = None;
        state.active = Some(ActiveSession {
            generation: start.generation,
            device_id: start.device_id,
            device: Arc::clone(&start.device),
            client,
            notifier: start.notifier.clone(),
            images: BTreeMap::new(),
            pending_swaps: BTreeSet::new(),
            failure: None,
        });
        start.committed = true;

        Ok(MpvVulkanSessionLease {
            broker: Arc::clone(self),
            generation: start.generation,
            device_id: start.device_id,
            device: Arc::clone(&start.device),
            attached: true,
        })
    }

    fn detach_session(
        &self,
        generation: SessionGeneration,
        device_id: u64,
    ) -> Result<(), MpvVulkanCompositorError> {
        let mut state = self.lock();
        let Some(active) = state.active.as_mut() else {
            return Ok(());
        };
        if active.generation != generation || active.device_id != device_id {
            return Err(MpvVulkanCompositorError::StaleReservation);
        }

        let images = std::mem::take(&mut active.images)
            .into_values()
            .flat_map(BTreeMap::into_values)
            .collect::<Vec<_>>();
        active.pending_swaps.clear();
        let cleanup = unregister_images(active, images);
        state.active = None;
        cleanup
    }

    fn cancel_reservation(
        &self,
        generation: SessionGeneration,
        device_id: u64,
    ) {
        let mut state = self.lock();
        if state.reservation == Some((generation, device_id)) {
            state.reservation = None;
        }
    }

    fn unregister_device(&self, device_id: u64) {
        let mut state = self.lock();
        if state.device.as_ref().map(|device| device.id) == Some(device_id) {
            state.device = None;
            if let Some(active) = state.active.as_mut()
                && active.device_id == device_id
            {
                record_failure(
                    active,
                    "the Ferrex Vulkan device was revoked during playback",
                );
            }
        }
        if state
            .reservation
            .is_some_and(|(_, reserved_device)| reserved_device == device_id)
        {
            state.reservation = None;
        }
    }

    fn lock(&self) -> MutexGuard<'_, BrokerState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn unregister_images(
    active: &mut ActiveSession,
    images: impl IntoIterator<Item = vk::Image>,
) -> Result<(), MpvVulkanCompositorError> {
    let images = images.into_iter().collect::<Vec<_>>();
    if images.is_empty() {
        return Ok(());
    }
    if let Err(wait_error) = active.device.wait_idle() {
        // A lost device cannot prove image idleness. Destroying the imported
        // render context is the only safe ownership barrier left.
        active.client.shutdown_render_context()?;
        return Err(wait_error);
    }
    // SAFETY: wait_idle completed while every image-owning surface remains
    // live, and the broker mutex excludes render/report/detach races. The
    // render client does not return until all unregistrations finish or the
    // complete render context has stopped.
    match unsafe { active.client.release_targets(images) } {
        Ok(()) => Ok(()),
        Err(unregister_error) => {
            // Native unregistration failure is ambiguous until the complete
            // context is gone. Force that unbounded barrier before returning,
            // so the caller may safely reconfigure or destroy the surface.
            active.client.shutdown_render_context()?;
            Err(unregister_error)
        }
    }
}

fn record_failure(active: &mut ActiveSession, message: impl Into<String>) {
    if active.failure.is_none() {
        active.failure = Some(message.into());
    }
    // A full channel already represents pending application work.
    let _ = active.notifier.try_send(());
}

/// RAII registration for one app-owned Vulkan device generation.
pub struct MpvVulkanDeviceLease {
    broker: Arc<MpvVulkanCompositorBroker>,
    device_id: u64,
    attached: bool,
}

impl fmt::Debug for MpvVulkanDeviceLease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvVulkanDeviceLease")
            .field("device_id", &self.device_id)
            .field("attached", &self.attached)
            .finish()
    }
}

impl Drop for MpvVulkanDeviceLease {
    fn drop(&mut self) {
        if self.attached {
            self.broker.unregister_device(self.device_id);
            self.attached = false;
        }
    }
}

/// Reserved Vulkan startup that must be committed after render-owner startup.
pub struct MpvVulkanSessionStart {
    broker: Arc<MpvVulkanCompositorBroker>,
    generation: SessionGeneration,
    device_id: u64,
    device: Arc<dyn MpvVulkanCompositorDevice>,
    notifier: SyncSender<()>,
    startup: Option<MpvVulkanRenderStartup>,
    committed: bool,
}

impl fmt::Debug for MpvVulkanSessionStart {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvVulkanSessionStart")
            .field("generation", &self.generation)
            .field("device_id", &self.device_id)
            .field("startup_available", &self.startup.is_some())
            .field("committed", &self.committed)
            .finish()
    }
}

impl MpvVulkanSessionStart {
    /// Exact compositor/color-management profile selected by the app host.
    pub fn surface_color_profile(&self) -> MpvVulkanSurfaceColorProfile {
        self.device.surface_color_profile()
    }

    /// Exact output contract that must configure this libmpv core.
    pub fn output_mode(&self) -> MpvVulkanOutputMode {
        self.surface_color_profile().output_mode()
    }

    /// Take the one-shot render startup description.
    pub fn take_render_startup(
        &mut self,
    ) -> Result<MpvVulkanRenderStartup, MpvVulkanCompositorError> {
        self.startup.take().ok_or_else(|| {
            MpvVulkanCompositorError::Busy(
                "the render startup was already consumed".into(),
            )
        })
    }

    /// Attach the successfully started render owner to this generation.
    pub fn commit(
        self,
        client: MpvVulkanRenderClient,
    ) -> Result<MpvVulkanSessionLease, MpvVulkanCompositorError> {
        let broker = Arc::clone(&self.broker);
        broker.commit_session(self, Arc::new(client))
    }
}

impl Drop for MpvVulkanSessionStart {
    fn drop(&mut self) {
        if !self.committed {
            self.broker
                .cancel_reservation(self.generation, self.device_id);
        }
    }
}

/// RAII attachment for one active playback generation.
pub struct MpvVulkanSessionLease {
    broker: Arc<MpvVulkanCompositorBroker>,
    generation: SessionGeneration,
    device_id: u64,
    // Retain every raw-pointer backing allocation and public wgpu handle until
    // the adapter drops this lease after its render owner has stopped.
    device: Arc<dyn MpvVulkanCompositorDevice>,
    attached: bool,
}

impl fmt::Debug for MpvVulkanSessionLease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvVulkanSessionLease")
            .field("generation", &self.generation)
            .field("device_id", &self.device_id)
            .field("retains_device", &Arc::strong_count(&self.device))
            .field("attached", &self.attached)
            .finish()
    }
}

impl MpvVulkanSessionLease {
    /// Consume the first GPU-host failure for this exact playback generation.
    pub fn take_failure(&self) -> Option<String> {
        self.broker.take_failure(self.generation)
    }

    /// Idle and unregister every target before the libmpv owner is shut down.
    pub fn detach(&mut self) -> Result<(), MpvVulkanCompositorError> {
        if !self.attached {
            return Ok(());
        }
        let result =
            self.broker.detach_session(self.generation, self.device_id);
        self.attached = false;
        result
    }
}

impl Drop for MpvVulkanSessionLease {
    fn drop(&mut self) {
        let _ = self.detach();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    use ash::vk;

    use super::*;

    struct FakeDevice {
        dropped: Arc<AtomicBool>,
        fail_wait: AtomicBool,
        events: Arc<Mutex<Vec<&'static str>>>,
    }

    impl Drop for FakeDevice {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    impl MpvVulkanCompositorDevice for FakeDevice {
        fn surface_color_profile(&self) -> MpvVulkanSurfaceColorProfile {
            MpvVulkanSurfaceColorProfile::GamescopeHdr
        }

        fn render_startup(
            &self,
            _frame_notifier: SyncSender<()>,
        ) -> Result<MpvVulkanRenderStartup, MpvVulkanCompositorError> {
            unreachable!("unit tests commit an internal fake render client")
        }

        fn wait_idle(&self) -> Result<(), MpvVulkanCompositorError> {
            self.events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push("wait-idle");
            if self.fail_wait.load(Ordering::SeqCst) {
                Err(MpvVulkanCompositorError::device("fake wait failure"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn surface_profile_maps_hdr_and_structured_sdr_fallbacks() {
        assert_eq!(
            MpvVulkanSurfaceColorProfile::GamescopeHdr.output_mode(),
            MpvVulkanOutputMode::ScRgb
        );
        assert_eq!(
            MpvVulkanSurfaceColorProfile::WaylandScRgb.output_mode(),
            MpvVulkanOutputMode::ScRgb
        );

        let fallback = MpvVulkanSurfaceColorProfile::SdrFallback(
            MpvVulkanSdrFallbackReason::ColorManagementUnavailable,
        )
        .fallback_reason()
        .expect("SDR profile carries fallback evidence");
        assert_eq!(fallback.code, FallbackReasonCode::MissingCapability);
        assert_eq!(fallback.from, Some(PlaybackTarget::MPV_VULKAN_COMPOSITED));
        assert_eq!(fallback.to, PlaybackTarget::MPV_VULKAN_COMPOSITED);
        assert!(fallback.detail.contains("color-management-v1"));
    }

    struct FakeRenderClient {
        fail_render: bool,
        fail_release: bool,
        events: Arc<Mutex<Vec<&'static str>>>,
    }

    impl RenderClient for FakeRenderClient {
        fn update(&self) -> Result<u64, MpvVulkanCompositorError> {
            Ok(0)
        }

        unsafe fn render(
            &self,
            _target: MpvVulkanTarget,
        ) -> Result<(), MpvVulkanCompositorError> {
            if self.fail_render {
                self.events
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push("render-failed");
                Err(MpvVulkanCompositorError::Render(
                    "fake render failure".into(),
                ))
            } else {
                Ok(())
            }
        }

        unsafe fn release_targets(
            &self,
            _images: Vec<vk::Image>,
        ) -> Result<(), MpvVulkanCompositorError> {
            self.events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push("release-targets");
            if self.fail_release {
                Err(MpvVulkanCompositorError::Render(
                    "fake unregister failure".into(),
                ))
            } else {
                Ok(())
            }
        }

        fn shutdown_render_context(
            &self,
        ) -> Result<(), MpvVulkanCompositorError> {
            self.events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push("shutdown-render-context");
            Ok(())
        }

        fn report_swap(&self) -> Result<(), MpvVulkanCompositorError> {
            Ok(())
        }
    }

    fn committed_fake_session(
        fail_wait: bool,
        fail_render: bool,
        fail_release: bool,
    ) -> (
        Arc<MpvVulkanCompositorBroker>,
        MpvVulkanDeviceLease,
        MpvVulkanSessionLease,
        Arc<AtomicBool>,
        Arc<Mutex<Vec<&'static str>>>,
    ) {
        let broker = Arc::new(MpvVulkanCompositorBroker::new());
        let dropped = Arc::new(AtomicBool::new(false));
        let events = Arc::new(Mutex::new(Vec::new()));
        let concrete = Arc::new(FakeDevice {
            dropped: Arc::clone(&dropped),
            fail_wait: AtomicBool::new(fail_wait),
            events: Arc::clone(&events),
        });
        let device: Arc<dyn MpvVulkanCompositorDevice> = concrete;
        let device_lease = broker.register_device(Arc::clone(&device)).unwrap();
        let generation = SessionGeneration::new(7);
        let device_id = broker.lock().device.as_ref().unwrap().id;
        broker.lock().reservation = Some((generation, device_id));
        let (notifier, _notifications) = mpsc::sync_channel(1);
        let start = MpvVulkanSessionStart {
            broker: Arc::clone(&broker),
            generation,
            device_id,
            device,
            notifier,
            startup: None,
            committed: false,
        };
        let client: Arc<dyn RenderClient> = Arc::new(FakeRenderClient {
            fail_render,
            fail_release,
            events: Arc::clone(&events),
        });
        let session_lease = broker.commit_session(start, client).unwrap();
        (broker, device_lease, session_lease, dropped, events)
    }

    #[test]
    fn detached_session_lease_retains_device_until_render_owner_can_stop() {
        let (_broker, device_lease, mut session_lease, dropped, _events) =
            committed_fake_session(false, false, false);

        drop(device_lease);
        assert!(!dropped.load(Ordering::SeqCst));

        session_lease.detach().unwrap();
        assert!(!dropped.load(Ordering::SeqCst));

        drop(session_lease);
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn unregister_failure_forces_context_shutdown_before_detach_returns() {
        let (broker, device_lease, mut session_lease, _dropped, events) =
            committed_fake_session(false, false, true);
        let target = MpvVulkanTarget {
            image: vk::Image::from_raw(0x11),
            format: vk::Format::B8G8R8A8_SRGB,
            extent: vk::Extent2D {
                width: 1920,
                height: 1080,
            },
            usage: vk::ImageUsageFlags::COLOR_ATTACHMENT,
            current_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            final_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            current_queue_family: vk::QUEUE_FAMILY_IGNORED,
            final_queue_family: vk::QUEUE_FAMILY_IGNORED,
            wait_semaphore: vk::Semaphore::null(),
            wait_value: 1,
            signal_semaphore: vk::Semaphore::null(),
            signal_value: 1,
        };

        // SAFETY: the fake render client never dereferences the target.
        assert!(unsafe { broker.render(3, target) }.unwrap().is_some());
        let error = session_lease.detach().unwrap_err();
        assert!(error.to_string().contains("fake unregister failure"));
        assert_eq!(
            *events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            ["wait-idle", "release-targets", "shutdown-render-context"]
        );

        drop(session_lease);
        drop(device_lease);
    }

    #[test]
    fn render_failure_retains_attempted_target_until_detach_is_safe() {
        let (broker, device_lease, mut session_lease, _dropped, events) =
            committed_fake_session(false, true, false);
        let target = MpvVulkanTarget {
            image: vk::Image::from_raw(0x22),
            format: vk::Format::B8G8R8A8_SRGB,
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
            wait_value: 1,
            signal_semaphore: vk::Semaphore::null(),
            signal_value: 1,
        };

        // SAFETY: the fake render client never dereferences the target.
        let error = unsafe { broker.render(9, target) }.unwrap_err();
        assert!(error.to_string().contains("fake render failure"));

        // A failed context is quarantined; later acquired images cannot enter
        // native rendering while the application handles its failure signal.
        let repeated = unsafe { broker.render(9, target) }.unwrap_err();
        assert!(repeated.to_string().contains("already failed"));

        session_lease.detach().unwrap();
        assert_eq!(
            *events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            ["render-failed", "wait-idle", "release-targets"]
        );

        drop(session_lease);
        drop(device_lease);
    }
}
