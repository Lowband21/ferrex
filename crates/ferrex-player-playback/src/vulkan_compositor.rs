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
    MpvShutdownReport, MpvVulkanRenderClient, MpvVulkanRenderStartup,
    MpvWorker, MpvWorkerError,
    render::{MpvVulkanOutputMode, MpvVulkanOutputProfile, MpvVulkanTarget},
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
    /// MoltenVK presents extended linear sRGB on the active AppKit screen.
    MacOsEdr,
    /// A Windows fp16 swapchain in `VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT`
    /// (scRGB), which DWM composites on a display in HDR mode.
    WindowsScRgb,
    /// The same composited path using an sRGB swapchain and deterministic mpv
    /// tone mapping because the HDR presentation gate was not satisfied.
    SdrFallback(MpvVulkanSdrFallbackReason),
}

impl MpvVulkanSurfaceColorProfile {
    /// Exact libmpv output contract for this surface profile.
    pub const fn output_mode(self) -> MpvVulkanOutputMode {
        match self {
            Self::GamescopeHdr
            | Self::WaylandScRgb
            | Self::MacOsEdr
            | Self::WindowsScRgb => MpvVulkanOutputMode::ScRgb,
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

/// Capability or setup evidence that kept a composited surface on its
/// correctly tagged SDR presentation path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MpvVulkanSdrFallbackReason {
    /// The user or app-owned quit sequence requires an SDR surface.
    ForcedSdr,
    /// The current surface preference describes an SDR output.
    OutputSdr,
    /// Current output color information has not been established.
    OutputUnknown,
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
            Self::ColorManagementUnavailable
            | Self::ForcedSdr
            | Self::Rgba16FloatUnavailable
            | Self::OutputSdr
            | Self::OutputUnknown => FallbackReasonCode::MissingCapability,
            Self::ProtocolSetupFailed => {
                FallbackReasonCode::InitializationFailed
            }
        }
    }
}

impl fmt::Display for MpvVulkanSdrFallbackReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ForcedSdr => "SDR presentation was explicitly requested",
            Self::OutputSdr => "the current output is SDR",
            Self::OutputUnknown => "the current output color description is not yet known",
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
/// and construction leases have been dropped.
pub trait MpvVulkanCompositorDevice: Send + Sync + 'static {
    /// Presentation and fallback contract selected from the compositor and the
    /// actual advertised Vulkan surface capabilities.
    fn surface_color_profile(&self) -> MpvVulkanSurfaceColorProfile;

    /// Color contract selected from the presentation profile.
    fn output_mode(&self) -> MpvVulkanOutputMode {
        self.surface_color_profile().output_mode()
    }

    /// Current target parameters. Implementations may update these when the
    /// primary surface moves or its output changes mode.
    fn output_profile(&self) -> MpvVulkanOutputProfile {
        MpvVulkanOutputProfile::for_mode(self.output_mode())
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

/// A copy of one video frame on its way to the display. Never pass the
/// overlay or a window capture here. Drop unused requests on any failure.
#[derive(Debug)]
pub struct MpvVulkanStill {
    /// Shape of the unscaled video when centered and contained in the target.
    pub aspect: Option<f32>,
    /// Luminance of diffuse white on this surface, in nits.
    pub reference_white: f32,
    /// Reply with width, height and tightly packed, opaque sRGB RGBA8 bytes.
    pub reply: tokio::sync::oneshot::Sender<(u32, u32, Vec<u8>)>,
}

/// A rendered image and an optional one-shot request for that image.
#[derive(Debug)]
pub struct MpvVulkanPresentation {
    /// Only the host which presents the image can report this ticket.
    pub ticket: MpvVulkanFrameTicket,
    /// Deliver a picture only after successful swap acknowledgement.
    pub still: Option<MpvVulkanStill>,
}

/// Successful render identity carried from pre-Iced composition to present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MpvVulkanFrameTicket {
    generation: SessionGeneration,
    device_id: u64,
    surface_id: u64,
    color_generation: u64,
}

impl MpvVulkanFrameTicket {
    /// Output contract acknowledged before this frame was rendered.
    pub const fn color_generation(self) -> u64 {
        self.color_generation
    }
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
    fn apply_output_profile(
        &self,
        profile: MpvVulkanOutputProfile,
    ) -> Result<(), MpvVulkanCompositorError>;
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
    fn apply_output_profile(
        &self,
        profile: MpvVulkanOutputProfile,
    ) -> Result<(), MpvVulkanCompositorError> {
        self.apply_output_profile(profile).map_err(|error| {
            MpvVulkanCompositorError::Render(error.to_string())
        })
    }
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
    still: Option<MpvVulkanStill>,
    shown: u64,
    failure: Option<String>,
    failure_reported: bool,
    #[cfg(not(target_os = "linux"))]
    hdr_source: bool,
    output_profile: MpvVulkanOutputProfile,
    color_generation: u64,
}

#[derive(Default)]
struct BrokerState {
    app_shutdown: bool,
    retained_sessions: usize,
    next_device_id: u64,
    device: Option<RegisteredDevice>,
    reservation: Option<(SessionGeneration, u64)>,
    active: Option<ActiveSession>,
    output_profile: Option<MpvVulkanOutputProfile>,
    color_generation: u64,
}

/// Process-local, generation-scoped compositor rendezvous.
#[derive(Default)]
pub struct MpvVulkanCompositorBroker {
    state: Mutex<BrokerState>,
}

/// Result of preparing the native renderer for a surface's current output.
/// A fenced session retains its last acknowledged contract and failure; only
/// the host's UI may be presented until that session is detached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MpvVulkanOutputPreparation {
    Inactive { color_generation: u64 },
    Ready { color_generation: u64 },
    Fenced,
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

    /// Refuse new render owners for the remainder of this app lifetime.
    pub fn begin_app_shutdown(&self) {
        self.lock().app_shutdown = true;
    }

    /// Every retained session lease must outlive its native worker, including
    /// a failed blocking Drop, before the GPU graph may be released.
    pub fn shutdown_native_owners_released(&self) -> bool {
        let state = self.lock();
        state.reservation.is_none() && state.retained_sessions == 0
    }

    /// Whether a validated app-owned Vulkan graph is ready for a new session.
    pub fn is_ready(&self) -> bool {
        let state = self.lock();
        !state.app_shutdown
            && state.device.is_some()
            && state.reservation.is_none()
            && state.active.is_none()
    }

    /// Hold the renderer as an opening video does, or let it go again. The test
    /// devices have no Vulkan with which to open a real one.
    #[cfg(test)]
    pub(crate) fn hold_for_test(&self, held: bool) {
        let mut state = self.lock();
        let device = state.device.as_ref().expect("a registered device").id;
        state.reservation =
            held.then_some((SessionGeneration::INITIAL, device));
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
        state.output_profile = Some(device.output_profile());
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
        let (device_id, device, output_profile) = {
            let mut state = self.lock();
            if state.app_shutdown
                || state.reservation.is_some()
                || state.active.is_some()
            {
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
            let output_profile = state
                .output_profile
                .unwrap_or_else(|| device.output_profile());
            state.reservation = Some((generation, device_id));
            // Count construction before exposing any borrowed GPU pointers.
            // Failed native startup/commit retains this count through Drop.
            state.retained_sessions += 1;
            (device_id, device, output_profile)
        };

        let mut start = MpvVulkanSessionStart {
            broker: Arc::clone(self),
            generation,
            device_id,
            device,
            notifier,
            startup: None,
            output_profile,
            committed: false,
        };
        start.startup =
            Some(start.device.render_startup(start.notifier.clone())?);
        Ok(start)
    }

    /// Request extended range only during a live HDR session. Keeping a Mac
    /// in EDR, or a Windows swapchain in scRGB, while browsing or watching SDR
    /// costs power and bandwidth and can shift the desktop's brightness.
    #[cfg(not(target_os = "linux"))]
    pub fn has_hdr_source(&self) -> bool {
        self.lock()
            .active
            .as_ref()
            .is_some_and(|active| active.failure.is_none() && active.hdr_source)
    }

    /// Apply a display contract before acquiring or rendering the next image.
    ///
    /// The broker excludes render/report/detach while every native property
    /// reply is acknowledged. Failed or timed-out batches fence the session;
    /// the caller must not configure or present under the unacknowledged
    /// contract. With no session, this caches the profile for its next startup.
    pub fn ensure_output_profile(
        &self,
        profile: MpvVulkanOutputProfile,
    ) -> Result<u64, MpvVulkanCompositorError> {
        match self.prepare_output_profile(profile)? {
            MpvVulkanOutputPreparation::Inactive { color_generation }
            | MpvVulkanOutputPreparation::Ready { color_generation } => {
                Ok(color_generation)
            }
            MpvVulkanOutputPreparation::Fenced => {
                Err(MpvVulkanCompositorError::Render(
                    "the active render context is fenced after failure".into(),
                ))
            }
        }
    }

    /// Prepare native output without making a retained native failure fatal to
    /// UI presentation. `Fenced` never acknowledges the requested profile and
    /// never retries a partially applied native property batch.
    pub fn prepare_output_profile(
        &self,
        profile: MpvVulkanOutputProfile,
    ) -> Result<MpvVulkanOutputPreparation, MpvVulkanCompositorError> {
        profile
            .validate()
            .map_err(MpvVulkanCompositorError::Render)?;
        let mut state = self.lock();
        let generation = if state.output_profile != Some(profile) {
            state.color_generation.checked_add(1).ok_or_else(|| {
                MpvVulkanCompositorError::device(
                    "output color generation space is exhausted",
                )
            })?
        } else {
            state.color_generation
        };
        if let Some(active) = state.active.as_mut() {
            if active.failure.is_some() {
                return Ok(MpvVulkanOutputPreparation::Fenced);
            }
            if active.output_profile != profile {
                if let Err(error) = active.client.apply_output_profile(profile)
                {
                    record_failure(active, error.to_string());
                    return Ok(MpvVulkanOutputPreparation::Fenced);
                }
            }
        }
        state.color_generation = generation;
        state.output_profile = Some(profile);
        if let Some(active) = state.active.as_mut() {
            let changed = active.color_generation != generation;
            active.output_profile = profile;
            active.color_generation = generation;
            if changed {
                // Wake diagnostics and paused playback even when no decoded
                // frame or unrelated control event would otherwise arrive.
                let _ = active.notifier.try_send(());
            }
        }
        Ok(if state.active.is_some() {
            MpvVulkanOutputPreparation::Ready {
                color_generation: generation,
            }
        } else {
            MpvVulkanOutputPreparation::Inactive {
                color_generation: generation,
            }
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
        // SAFETY: both functions have the same target and lifetime contract.
        Ok(unsafe { self.render_for_presentation(surface_id, target) }?
            .map(|frame| frame.ticket))
    }

    /// Like [Self::render], returning any pending still with the frame under
    /// the very same lock, before the host takes the shared GPU queue.
    ///
    /// # Safety
    ///
    /// The caller must uphold the target and lifetime contract of [Self::render].
    pub unsafe fn render_for_presentation(
        &self,
        surface_id: u64,
        target: MpvVulkanTarget,
    ) -> Result<Option<MpvVulkanPresentation>, MpvVulkanCompositorError> {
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
                    color_generation: active.color_generation,
                })
            })();

        if let Err(error) = &result {
            record_failure(active, error.to_string());
        }
        result.map(|ticket| {
            let still =
                active.still.take().filter(|s| !s.reply.is_closed()).map(
                    |mut s| {
                        s.reference_white =
                            active.output_profile.reference_white_nits as f32;
                        s
                    },
                );
            Some(MpvVulkanPresentation { ticket, still })
        })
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
        if active.failure.is_some()
            || active.generation != ticket.generation
            || active.device_id != ticket.device_id
            || active.color_generation != ticket.color_generation
            || !active.pending_swaps.remove(&ticket.surface_id)
        {
            return Err(MpvVulkanCompositorError::StaleFrame);
        }
        let result = active.client.report_swap();
        if let Err(error) = &result {
            record_failure(active, error.to_string());
        }
        active.shown += 1;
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
        if active.generation != generation || active.failure_reported {
            return None;
        }
        let failure = active.failure.clone()?;
        active.failure_reported = true;
        Some(failure)
    }

    fn commit_session(
        self: &Arc<Self>,
        start: &mut MpvVulkanSessionStart,
        client: Arc<dyn RenderClient>,
    ) -> Result<MpvVulkanSessionLease, MpvVulkanCompositorError> {
        let mut state = self.lock();
        let current_device = state.device.as_ref().map(|device| device.id);
        if start.committed
            || state.app_shutdown
            || state.reservation != Some((start.generation, start.device_id))
            || current_device != Some(start.device_id)
            || state.active.is_some()
        {
            return Err(MpvVulkanCompositorError::StaleReservation);
        }
        state.reservation = None;
        let output_profile =
            state.output_profile.unwrap_or(start.output_profile);
        if output_profile != start.output_profile {
            client.apply_output_profile(output_profile)?;
        }
        let color_generation = state.color_generation;
        state.active = Some(ActiveSession {
            generation: start.generation,
            device_id: start.device_id,
            device: Arc::clone(&start.device),
            client,
            notifier: start.notifier.clone(),
            images: BTreeMap::new(),
            pending_swaps: BTreeSet::new(),
            still: None,
            failure: None,
            failure_reported: false,
            shown: 0,
            #[cfg(not(target_os = "linux"))]
            hdr_source: false,
            output_profile,
            color_generation,
        });
        start.committed = true;

        Ok(MpvVulkanSessionLease {
            broker: Arc::clone(self),
            generation: start.generation,
            device_id: start.device_id,
            device: Arc::clone(&start.device),
            parked: None,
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
        active.failure_reported = false;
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
    output_profile: MpvVulkanOutputProfile,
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
    /// Snapshot used to initialize mpv before attaching its render context.
    pub const fn output_profile(&self) -> MpvVulkanOutputProfile {
        self.output_profile
    }
    /// Exact compositor/color-management profile selected by the app host.
    pub fn surface_color_profile(&self) -> MpvVulkanSurfaceColorProfile {
        self.device.surface_color_profile()
    }

    /// Exact output contract that must configure this libmpv core.
    pub fn output_mode(&self) -> MpvVulkanOutputMode {
        self.output_profile.mode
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
    /// Failure leaves this counted construction lease intact. Carry it and
    /// the rejected worker in [`Self::rejected_worker`] until native teardown.
    pub fn commit(
        &mut self,
        client: MpvVulkanRenderClient,
    ) -> Result<MpvVulkanSessionLease, MpvVulkanCompositorError> {
        let broker = Arc::clone(&self.broker);
        broker.commit_session(self, Arc::new(client))
    }

    /// Keep the construction lease and its GPU graph until both explicit
    /// shutdown and the worker's deliberately blocking Drop have completed.
    /// In particular, an error/timeout is not a native-lifetime witness.
    pub fn rejected_worker(self, worker: MpvWorker) -> MpvVulkanRejectedWorker {
        MpvVulkanRejectedWorker {
            worker,
            _startup: self,
        }
    }
}

/// A rejected native startup still owns borrowed GPU handles. Field order
/// retains the counted startup/graph through the worker's blocking Drop even
/// after an explicit shutdown timeout or error.
#[derive(Debug)]
pub struct MpvVulkanRejectedWorker {
    worker: MpvWorker,
    _startup: MpvVulkanSessionStart,
}

impl MpvVulkanRejectedWorker {
    pub fn shutdown(&mut self) -> Result<MpvShutdownReport, MpvWorkerError> {
        self.worker.shutdown()
    }
}

impl Drop for MpvVulkanSessionStart {
    fn drop(&mut self) {
        if !self.committed {
            self.broker
                .cancel_reservation(self.generation, self.device_id);
            self.broker.lock().retained_sessions -= 1;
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
    // A paused renderer can temporarily relinquish all presentation
    // targets. Its counted native owner and device lease remain live.
    parked: Option<Box<ActiveSession>>,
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
    /// Yield exclusive presentation while retaining the paused decoder.
    /// Drain targets under the same GPU barrier and lock as a final detach.
    pub(crate) fn park(&mut self) -> Result<(), MpvVulkanCompositorError> {
        let mut state = self.broker.lock();
        if !self.attached || self.parked.is_some() || state.app_shutdown {
            return Err(MpvVulkanCompositorError::StaleReservation);
        }
        let active = state
            .active
            .as_mut()
            .filter(|session| {
                session.generation == self.generation
                    && session.device_id == self.device_id
                    && session.failure.is_none()
            })
            .ok_or(MpvVulkanCompositorError::StaleReservation)?;
        let images = std::mem::take(&mut active.images)
            .into_values()
            .flat_map(BTreeMap::into_values);
        active.pending_swaps.clear();
        active.still = None;
        if let Err(error) = unregister_images(active, images) {
            record_failure(active, error.to_string());
            return Err(error);
        }
        self.parked = state.active.take().map(Box::new);
        self.attached = false;
        Ok(())
    }

    /// Resume only on the original device after the temporary owner has
    /// relinquished it. A color profile may have changed in the meantime.
    pub(crate) fn unpark(&mut self) -> Result<(), MpvVulkanCompositorError> {
        let mut state = self.broker.lock();
        if self.attached
            || state.app_shutdown
            || state.active.is_some()
            || state.reservation.is_some()
            || state.device.as_ref().map(|device| device.id)
                != Some(self.device_id)
        {
            return Err(MpvVulkanCompositorError::StaleReservation);
        }
        let mut session = self
            .parked
            .take()
            .ok_or(MpvVulkanCompositorError::StaleReservation)?;
        if let Some(profile) = state.output_profile
            && session.output_profile != profile
        {
            session.client.apply_output_profile(profile)?;
            session.output_profile = profile;
        }
        // A delayed swap for the same surface on this same decoder must
        // not acknowledge its first picture after the detour.
        state.color_generation = state
            .color_generation
            .checked_add(1)
            .ok_or(MpvVulkanCompositorError::StaleReservation)?;
        session.color_generation = state.color_generation;
        let _ = session.notifier.try_send(());
        state.active = Some(*session);
        self.attached = true;
        Ok(())
    }

    /// Use the input transfer function. Wide primaries and peak metadata
    /// alone also occur on SDR sources. Never feed the VO's output back into
    /// selection, since it changes when the swapchain changes.
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn set_input_transfer(&self, transfer: Option<&str>) {
        if !self.attached {
            return;
        }
        let mut state = self.broker.lock();
        if let Some(active) = state.active.as_mut()
            && active.generation == self.generation
            && active.device_id == self.device_id
        {
            active.hdr_source = transfer.is_some_and(|trc| {
                ["pq", "smpte2084", "smpte-st-2084", "hlg", "arib-std-b67"]
                    .iter()
                    .any(|expected| trc.eq_ignore_ascii_case(expected))
            });
        }
    }

    /// Acknowledged output contract for this exact live playback attachment.
    /// Failed, detached, and replaced sessions have no usable output contract.
    pub fn output_profile(&self) -> Option<(MpvVulkanOutputProfile, u64)> {
        if !self.attached {
            return None;
        }
        let state = self.broker.lock();
        let active = state.active.as_ref()?;
        (active.generation == self.generation
            && active.device_id == self.device_id
            && active.failure.is_none())
        .then_some((active.output_profile, active.color_generation))
    }
    /// Consume the first GPU-host failure for this exact playback generation.
    pub fn take_failure(&self) -> Option<String> {
        self.broker.take_failure(self.generation)
    }

    /// Reserve at most one picture of this particular playback attachment.
    /// A busy, hidden or replaced host simply misses a sample.
    pub(crate) fn request_still(
        &self,
        aspect: Option<f32>,
    ) -> Option<tokio::sync::oneshot::Receiver<(u32, u32, Vec<u8>)>> {
        if !self.attached {
            return None;
        }
        let mut state = self.broker.state.try_lock().ok()?;
        let active = state.active.as_mut()?;
        if active.generation != self.generation
            || active.device_id != self.device_id
            || active.failure.is_some()
            || active.shown == 0
            || active.still.as_ref().is_some_and(|s| !s.reply.is_closed())
        {
            return None;
        }
        let (reply, receiver) = tokio::sync::oneshot::channel();
        active.still = Some(MpvVulkanStill {
            aspect,
            reference_white: active.output_profile.reference_white_nits as f32,
            reply,
        });
        Some(receiver)
    }

    /// How many of the pictures have come onto the screen. None do while the
    /// window is hidden.
    pub(crate) fn shown(&self) -> u64 {
        let state = self.broker.lock();
        let active = state.active.as_ref();
        active
            .filter(|active| active.generation == self.generation)
            .map_or(0, |active| active.shown)
    }

    /// Idle and unregister every target before the libmpv owner is shut down.
    pub fn detach(&mut self) -> Result<(), MpvVulkanCompositorError> {
        self.parked = None;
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
        self.broker.lock().retained_sessions -= 1;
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
        fail_profile: bool,
        events: Arc<Mutex<Vec<&'static str>>>,
    }

    impl RenderClient for FakeRenderClient {
        fn apply_output_profile(
            &self,
            _profile: MpvVulkanOutputProfile,
        ) -> Result<(), MpvVulkanCompositorError> {
            self.events.lock().unwrap().push("apply-output-profile");
            if self.fail_profile {
                return Err(MpvVulkanCompositorError::Render(
                    "profile acknowledgment failed".into(),
                ));
            }
            Ok(())
        }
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

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn edr_request_follows_the_attached_input_and_dies_with_it() {
        let (broker, _device, mut session, _, _) =
            committed_fake_session(false, false, false);
        assert!(!broker.has_hdr_source());
        session.set_input_transfer(Some("smpte2084"));
        assert!(broker.has_hdr_source());
        session.set_input_transfer(None);
        assert!(!broker.has_hdr_source());
        session.set_input_transfer(Some("PQ"));
        assert!(broker.has_hdr_source());
        session.set_input_transfer(Some("bt.1886"));
        assert!(!broker.has_hdr_source());
        session.set_input_transfer(Some("hlg"));
        assert!(broker.has_hdr_source());
        session.detach().unwrap();
        session.set_input_transfer(Some("pq"));
        assert!(!broker.has_hdr_source());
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
        broker.lock().retained_sessions += 1;
        let (notifier, _notifications) = mpsc::sync_channel(1);
        let mut start = MpvVulkanSessionStart {
            broker: Arc::clone(&broker),
            generation,
            device_id,
            output_profile: device.output_profile(),
            device,
            notifier,
            startup: None,
            committed: false,
        };
        let client: Arc<dyn RenderClient> = Arc::new(FakeRenderClient {
            fail_render,
            fail_release,
            fail_profile: false,
            events: Arc::clone(&events),
        });
        let session_lease = broker.commit_session(&mut start, client).unwrap();
        (broker, device_lease, session_lease, dropped, events)
    }

    #[test]
    fn a_pending_still_cannot_cross_an_interlude_or_detach() {
        let (broker, _device, mut session, _, _) =
            committed_fake_session(false, false, false);
        assert!(session.request_still(None).is_none());
        broker.lock().active.as_mut().unwrap().shown = 1;
        let first = session.request_still(None).unwrap();
        assert!(session.request_still(None).is_none());
        drop(first);
        let mut request = session.request_still(Some(1.5)).unwrap();
        session.park().unwrap();
        assert!(session.request_still(None).is_none());
        session.unpark().unwrap();
        assert!(matches!(
            request.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
        let mut next = session.request_still(None).unwrap();
        session.detach().unwrap();
        assert!(matches!(
            next.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
    }

    #[test]
    fn story_parking_releases_targets_and_rejects_pre_detour_swaps() {
        let (broker, _device, mut session, _, events) =
            committed_fake_session(false, false, false);
        let old = {
            let mut state = broker.lock();
            let active = state.active.as_mut().unwrap();
            active
                .images
                .entry(3)
                .or_default()
                .insert(7, vk::Image::from_raw(7));
            active.pending_swaps.insert(3);
            MpvVulkanFrameTicket {
                generation: active.generation,
                device_id: active.device_id,
                surface_id: 3,
                color_generation: active.color_generation,
            }
        };
        session.park().unwrap();
        assert!(broker.is_ready());
        assert!(!broker.shutdown_native_owners_released());
        assert!(events.lock().unwrap().contains(&"release-targets"));
        assert_eq!(session.output_profile(), None);
        // Another renderer may be opening. It owns the next presentation.
        broker.lock().reservation =
            Some((SessionGeneration::new(8), old.device_id));
        assert!(session.unpark().is_err());
        broker.lock().reservation = None;
        let changed =
            MpvVulkanOutputProfile::for_mode(MpvVulkanOutputMode::SdrSrgb);
        broker.ensure_output_profile(changed).unwrap();
        session.unpark().unwrap();
        assert!(!broker.is_ready());
        let (profile, color_generation) = session.output_profile().unwrap();
        assert_eq!(profile, changed);
        assert_ne!(color_generation, old.color_generation);
        assert!(events.lock().unwrap().contains(&"apply-output-profile"));
        broker
            .lock()
            .active
            .as_mut()
            .unwrap()
            .pending_swaps
            .insert(3);
        assert_eq!(
            broker.report_swap(old),
            Err(MpvVulkanCompositorError::StaleFrame)
        );
        broker
            .report_swap(MpvVulkanFrameTicket {
                color_generation,
                ..old
            })
            .unwrap();
    }

    #[test]
    fn story_cannot_revive_a_parked_session_after_shutdown_or_device_replacement()
     {
        for shutdown in [true, false] {
            let (broker, device, mut session, _, _) =
                committed_fake_session(false, false, false);
            session.park().unwrap();
            if shutdown {
                broker.begin_app_shutdown();
            } else {
                drop(device);
            }
            assert!(session.unpark().is_err());
            assert!(!broker.shutdown_native_owners_released());
            drop(session);
            assert!(broker.shutdown_native_owners_released());
        }
    }

    #[test]
    fn output_profile_change_invalidates_old_frame_tickets_without_replacing_session()
     {
        let (broker, _device, _session, _dropped, events) =
            committed_fake_session(false, false, false);
        let old = {
            let mut state = broker.lock();
            let active = state.active.as_mut().unwrap();
            active.pending_swaps.insert(3);
            MpvVulkanFrameTicket {
                generation: active.generation,
                device_id: active.device_id,
                surface_id: 3,
                color_generation: active.color_generation,
            }
        };
        let profile = MpvVulkanOutputProfile {
            mode: MpvVulkanOutputMode::ScRgb,
            reference_white_nits: 203,
            target_peak_nits: 4000,
        };
        let color_generation = broker.ensure_output_profile(profile).unwrap();
        assert_ne!(color_generation, old.color_generation);
        assert_eq!(
            broker.ensure_output_profile(profile).unwrap(),
            color_generation
        );
        assert_eq!(events.lock().unwrap().as_slice(), ["apply-output-profile"]);
        assert_eq!(
            broker.report_swap(old),
            Err(MpvVulkanCompositorError::StaleFrame)
        );
        assert_eq!(
            broker.lock().active.as_ref().unwrap().generation,
            old.generation
        );
        broker
            .report_swap(MpvVulkanFrameTicket {
                color_generation,
                ..old
            })
            .unwrap();
    }

    #[test]
    fn failed_profile_is_not_published_or_replayed() {
        let (broker, _device, session, _dropped, events) =
            committed_fake_session(false, false, false);
        let previous = broker.lock().output_profile.unwrap();
        let old = {
            let mut state = broker.lock();
            let active = state.active.as_mut().unwrap();
            active.pending_swaps.insert(3);
            MpvVulkanFrameTicket {
                generation: active.generation,
                device_id: active.device_id,
                surface_id: 3,
                color_generation: active.color_generation,
            }
        };
        broker.lock().active.as_mut().unwrap().client =
            Arc::new(FakeRenderClient {
                fail_render: false,
                fail_release: false,
                fail_profile: true,
                events: Arc::clone(&events),
            });
        let desired =
            MpvVulkanOutputProfile::for_mode(MpvVulkanOutputMode::SdrSrgb);
        assert_eq!(
            broker.prepare_output_profile(desired).unwrap(),
            MpvVulkanOutputPreparation::Fenced,
            "UI preparation must continue without acknowledging native output"
        );
        assert_eq!(session.output_profile(), None);
        assert_eq!(
            broker.report_swap(old),
            Err(MpvVulkanCompositorError::StaleFrame),
            "an old successful render cannot be reported after the fence"
        );
        let target = MpvVulkanTarget {
            image: vk::Image::null(),
            format: vk::Format::B8G8R8A8_UNORM,
            extent: vk::Extent2D {
                width: 1,
                height: 1,
            },
            usage: vk::ImageUsageFlags::COLOR_ATTACHMENT,
            current_layout: vk::ImageLayout::PRESENT_SRC_KHR,
            final_layout: vk::ImageLayout::PRESENT_SRC_KHR,
            current_queue_family: vk::QUEUE_FAMILY_IGNORED,
            final_queue_family: vk::QUEUE_FAMILY_IGNORED,
            wait_semaphore: vk::Semaphore::null(),
            wait_value: 0,
            signal_semaphore: vk::Semaphore::null(),
            signal_value: 0,
        };
        // SAFETY: the failed broker must reject this before touching the fake
        // client or target; the fake client never dereferences native handles.
        assert!(unsafe { broker.render(3, target) }.is_err());
        assert!(broker.ensure_output_profile(desired).is_err());
        assert!(broker.ensure_output_profile(previous).is_err());
        assert!(broker.take_failure(SessionGeneration::new(7)).is_some());
        assert!(broker.take_failure(SessionGeneration::new(7)).is_none());
        assert!(
            broker.ensure_output_profile(previous).is_err(),
            "consuming diagnostics must not clear the failure fence"
        );
        assert_eq!(broker.lock().output_profile, Some(previous));
        assert_eq!(events.lock().unwrap().as_slice(), ["apply-output-profile"]);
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
    fn app_quit_waits_for_detached_native_reaper_and_rejects_new_sessions() {
        let (broker, device_lease, mut session_lease, dropped, _) =
            committed_fake_session(false, false, false);
        broker.begin_app_shutdown();
        assert!(!broker.is_ready());
        session_lease.detach().unwrap();
        assert!(!broker.shutdown_native_owners_released());
        let (notify, _) = mpsc::sync_channel(1);
        assert!(
            broker
                .prepare_session(SessionGeneration::new(99), notify)
                .is_err()
        );
        drop(session_lease);
        assert!(broker.shutdown_native_owners_released());
        assert!(!dropped.load(Ordering::SeqCst));
        drop(device_lease);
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
