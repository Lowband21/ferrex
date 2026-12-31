//! Feature-gated Vulkan device ownership for composited libmpv playback.
//!
//! Ferrex adopts the Vulkan device Iced uses, imports that exact ownership
//! graph into libmpv, and serializes timeline-semaphore handoffs around Iced's
//! rendering and presentation of rotating swapchain images.

mod mini;
use mini::Placement;

use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, c_char, c_void};
use std::fmt;
#[cfg(target_os = "linux")]
use std::fs::{File, OpenOptions};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd as _;
#[cfg(target_os = "linux")]
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::ptr;
#[cfg(target_os = "linux")]
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc::SyncSender};

use ash::vk;
use ash::vk::Handle as _;
#[cfg(any(target_os = "linux", test))]
use ash::{ext, khr};
use ferrex_player_mpv::MpvVulkanRenderStartup;
#[cfg(target_os = "linux")]
use ferrex_player_mpv::render::MpvDrmDisplayParamsV2;
use ferrex_player_mpv::render::{
    MpvRenderApi, MpvVulkanInitParams, MpvVulkanOutputMode,
    MpvVulkanOutputProfile, MpvVulkanQueue, MpvVulkanTarget,
};
use ferrex_player_playback::vulkan_compositor::{
    MpvVulkanCompositorBroker, MpvVulkanCompositorDevice,
    MpvVulkanCompositorError, MpvVulkanDeviceLease, MpvVulkanFrameTicket,
    MpvVulkanOutputPreparation, MpvVulkanSdrFallbackReason,
    MpvVulkanSurfaceColorProfile,
};
use iced_wgpu::core::Color;
use iced_wgpu::graphics::{self, Shell, Viewport, color, compositor, error};
use iced_wgpu::settings::{self, Settings};
use iced_wgpu::wgpu::{
    self,
    hal::api::Vulkan,
    rwh::{
        HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
    },
};
use iced_wgpu::{Engine, Renderer};

use super::cut_frame;
use super::hdr_overlay::{HDR_TARGET_FORMAT, HdrOverlaySurface, SDR_UI_FORMAT};

use super::output_color::{ColorSelection, ColorSession, OutputColorTarget};

#[cfg(target_os = "macos")]
const REQUIRED_VULKAN_VERSION: u32 = vk::API_VERSION_1_2;
#[cfg(target_os = "windows")]
const REQUIRED_VULKAN_VERSION: u32 = vk::API_VERSION_1_3;
#[cfg(target_os = "linux")]
const REQUIRED_VULKAN_VERSION: u32 = vk::API_VERSION_1_3;
#[cfg(target_os = "linux")]
const FIRST_SUPPORTED_PCI_VENDOR_ID: u32 = 0x1002;
#[cfg(target_os = "linux")]
const IMPORT_EXTENSIONS: [&CStr; 3] = [
    khr::external_memory_fd::NAME,
    ext::external_memory_dma_buf::NAME,
    ext::image_drm_format_modifier::NAME,
];
#[cfg(target_os = "linux")]
const DRM_RENDER_DIRECTORY: &str = "/dev/dri";

/// Error produced by Ferrex's compositor integration.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct GpuHostError {
    message: String,
}

impl GpuHostError {
    /// Creates a GPU host error with the given diagnostic message.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// Inputs for application-owned device creation.
///
/// A factory may use `wgpu` HAL interop to create a device with native
/// features or extensions and then return the adopted public [`wgpu::Device`]
/// and [`wgpu::Queue`] in a [`GpuHostDevice`]. The returned device must belong
/// to `adapter` and be compatible with `descriptor`.
#[derive(Clone, Copy)]
pub struct GpuHostDeviceRequest<'a> {
    /// The instance selected by the Iced compositor.
    pub instance: &'a wgpu::Instance,
    /// The adapter selected for the compatible window surface.
    pub adapter: &'a wgpu::Adapter,
    /// The device requirements Iced would otherwise request itself.
    pub descriptor: &'a wgpu::DeviceDescriptor<'static>,
    /// The base swapchain format selected for native surface images.
    pub surface_format: wgpu::TextureFormat,
    /// Windowing notifier that can be cloned by a host redraw bridge.
    pub shell: &'a Shell,
}

/// Inputs for application-owned surface policy selection.
///
/// The capabilities come from the window-compatible surface that Iced uses to
/// select `adapter`. A host must choose values from these advertised
/// capabilities; Iced validates the returned policy before creating a device.
#[derive(Clone)]
#[cfg_attr(any(target_os = "linux", target_os = "windows"), derive(Copy))]
pub struct GpuHostSurfacePolicyRequest<'a> {
    /// The instance selected by the Iced compositor.
    pub instance: &'a wgpu::Instance,
    /// The adapter selected for the compatible window surface.
    pub adapter: &'a wgpu::Adapter,
    /// Capabilities advertised for the compatible surface and adapter.
    pub capabilities: &'a wgpu::SurfaceCapabilities,
    /// Native identity of the compatible window, when it is a reviewed target.
    ///
    /// Wayland handles borrow the live window. AppKit retains its NSView
    /// on the event loop until surface feedback is dropped.
    pub window: Option<GpuHostWindowHandle>,
}

/// Reviewed native window identities exposed to a GPU host during policy
/// selection.
#[derive(Debug, Clone)]
#[cfg_attr(
    any(target_os = "linux", target_os = "windows"),
    derive(Copy, PartialEq, Eq)
)]
#[non_exhaustive]
pub enum GpuHostWindowHandle {
    #[cfg(target_os = "linux")]
    /// A native Wayland display and its Ferrex-owned `wl_surface`.
    Wayland(GpuHostWaylandWindow),
    /// The NSView of the Ferrex window that wgpu presents to, retained
    /// and accessed only on the AppKit event thread.
    #[cfg(target_os = "macos")]
    AppKit(objc2::rc::Retained<objc2_app_kit::NSView>),
    /// The `HWND` of the Ferrex window that wgpu presents to.
    #[cfg(target_os = "windows")]
    Win32(GpuHostWin32Window),
    /// A window system without native color feedback.
    Unsupported,
}

impl GpuHostWindowHandle {
    pub(crate) fn from_window<W>(window: &W) -> Option<Self>
    where
        W: HasWindowHandle + HasDisplayHandle,
    {
        let window_handle = window.window_handle().ok()?.as_raw();
        let display_handle = window.display_handle().ok()?.as_raw();

        match (window_handle, display_handle) {
            #[cfg(target_os = "macos")]
            (RawWindowHandle::AppKit(window), RawDisplayHandle::AppKit(_)) => {
                let _main = objc2::MainThreadMarker::new()?;
                // SAFETY: the borrowed AppKit handle identifies a live NSView
                // on this thread. Retain it before the borrow ends.
                let view = unsafe {
                    objc2::rc::Retained::retain(window.ns_view.as_ptr().cast())
                }?;
                Some(Self::AppKit(view))
            }
            #[cfg(target_os = "windows")]
            (RawWindowHandle::Win32(window), RawDisplayHandle::Windows(_)) => {
                Some(Self::Win32(GpuHostWin32Window { hwnd: window.hwnd }))
            }
            #[cfg(target_os = "linux")]
            (
                RawWindowHandle::Wayland(window),
                RawDisplayHandle::Wayland(display),
            ) => Some(Self::Wayland(GpuHostWaylandWindow {
                display: display.display,
                surface: window.surface,
            })),
            _ => Some(Self::Unsupported),
        }
    }
}

#[cfg(target_os = "windows")]
/// Native identity of the compatible Iced window on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuHostWin32Window {
    hwnd: std::num::NonZeroIsize,
}

#[cfg(target_os = "windows")]
impl GpuHostWin32Window {
    /// The window's `HWND`.
    pub const fn hwnd(self) -> isize {
        self.hwnd.get()
    }
}

#[cfg(target_os = "linux")]
/// Borrowed native Wayland identity for the compatible Iced window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuHostWaylandWindow {
    display: NonNull<c_void>,
    surface: NonNull<c_void>,
}

#[cfg(target_os = "linux")]
impl GpuHostWaylandWindow {
    /// Borrow the native `wl_display` pointer.
    pub const fn display(self) -> *mut c_void {
        self.display.as_ptr()
    }

    /// Borrow the native `wl_surface` pointer owned by the window.
    pub const fn surface(self) -> *mut c_void {
        self.surface.as_ptr()
    }
}

/// Host-selected configuration shared by renderer and surface creation.
///
/// `desired_maximum_frame_latency` must be either 2 or 3. This keeps the host
/// path explicitly rotating while the normal Iced path retains its existing
/// latency of 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuHostSurfacePolicy {
    /// Advertised base texture format used by the swapchain and GPU host.
    pub format: wgpu::TextureFormat,
    /// Optional compatible format used by Iced's render target view.
    ///
    /// This may only differ from `format` in sRGB-ness. The base swapchain
    /// texture and native image metadata exposed to the GPU host retain
    /// `format`.
    pub view_format: Option<wgpu::TextureFormat>,
    /// Advertised presentation mode.
    pub present_mode: wgpu::PresentMode,
    /// Advertised compositor alpha mode.
    pub alpha_mode: wgpu::CompositeAlphaMode,
    /// Non-empty subset of advertised surface usages, including render attachment.
    pub usage: wgpu::TextureUsages,
    /// Desired rotating-frame depth. Must be 2 or 3.
    pub desired_maximum_frame_latency: u32,
}

impl GpuHostSurfacePolicy {
    /// Validates this host policy against advertised surface and adapter
    /// downlevel capabilities.
    pub fn validate(
        self,
        capabilities: &wgpu::SurfaceCapabilities,
        downlevel_capabilities: &wgpu::DownlevelCapabilities,
    ) -> Result<Self, GpuHostSurfacePolicyError> {
        if !capabilities.formats.contains(&self.format) {
            return Err(GpuHostSurfacePolicyError::FormatNotAdvertised(
                self.format,
            ));
        }

        if let Some(view_format) = self.view_format
            && view_format.remove_srgb_suffix()
                != self.format.remove_srgb_suffix()
        {
            return Err(GpuHostSurfacePolicyError::IncompatibleViewFormat {
                format: self.format,
                view_format,
            });
        }

        if let Some(view_format) = self.view_format
            && !downlevel_capabilities
                .flags
                .contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS)
        {
            return Err(
                GpuHostSurfacePolicyError::SurfaceViewFormatsUnsupported {
                    format: self.format,
                    view_format,
                },
            );
        }

        if !capabilities.present_modes.contains(&self.present_mode) {
            return Err(GpuHostSurfacePolicyError::PresentModeNotAdvertised(
                self.present_mode,
            ));
        }

        if !capabilities.alpha_modes.contains(&self.alpha_mode) {
            return Err(GpuHostSurfacePolicyError::AlphaModeNotAdvertised(
                self.alpha_mode,
            ));
        }

        if !self.usage.contains(wgpu::TextureUsages::RENDER_ATTACHMENT) {
            return Err(
                GpuHostSurfacePolicyError::RenderAttachmentUsageRequired(
                    self.usage,
                ),
            );
        }

        if !capabilities.usages.contains(self.usage) {
            return Err(GpuHostSurfacePolicyError::UsageNotAdvertised {
                requested: self.usage,
                advertised: capabilities.usages,
            });
        }

        if !matches!(self.desired_maximum_frame_latency, 2 | 3) {
            return Err(GpuHostSurfacePolicyError::InvalidFrameLatency(
                self.desired_maximum_frame_latency,
            ));
        }

        Ok(self)
    }
}

/// Validation failure for a host-selected surface policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GpuHostSurfacePolicyError {
    /// The selected format was not advertised by the surface.
    #[error("surface format {0:?} was not advertised")]
    FormatNotAdvertised(wgpu::TextureFormat),
    /// The view format is not compatible with the selected base format.
    #[error(
        "surface view format {view_format:?} is incompatible with base format {format:?}"
    )]
    IncompatibleViewFormat {
        /// Advertised base swapchain format.
        format: wgpu::TextureFormat,
        /// Requested Iced render-target view format.
        view_format: wgpu::TextureFormat,
    },
    /// The adapter cannot create alternate-format views of surface textures.
    #[error(
        "surface view format {view_format:?} for base format {format:?} requires SURFACE_VIEW_FORMATS adapter support"
    )]
    SurfaceViewFormatsUnsupported {
        /// Advertised base swapchain format.
        format: wgpu::TextureFormat,
        /// Requested Iced render-target view format.
        view_format: wgpu::TextureFormat,
    },
    /// The selected presentation mode was not advertised by the surface.
    #[error("present mode {0:?} was not advertised")]
    PresentModeNotAdvertised(wgpu::PresentMode),
    /// The selected alpha mode was not advertised by the surface.
    #[error("alpha mode {0:?} was not advertised")]
    AlphaModeNotAdvertised(wgpu::CompositeAlphaMode),
    /// Iced rendering requires render-attachment usage.
    #[error("surface usage {0:?} does not include RENDER_ATTACHMENT")]
    RenderAttachmentUsageRequired(wgpu::TextureUsages),
    /// The requested usage was not a subset of advertised usages.
    #[error(
        "surface usage {requested:?} is not a subset of advertised usage {advertised:?}"
    )]
    UsageNotAdvertised {
        /// Usage requested by the host.
        requested: wgpu::TextureUsages,
        /// Usage supported by the surface.
        advertised: wgpu::TextureUsages,
    },
    /// The host path only supports rotating frame depths of two or three.
    #[error("desired maximum frame latency must be 2 or 3, got {0}")]
    InvalidFrameLatency(u32),
}

/// Device, queue, and concrete frame host created by Ferrex.
struct GpuHostDevice {
    // Keep the host first so its destructor runs while direct instances of this
    // transport type still retain the device and queue.
    host: VulkanCompositingHost,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl GpuHostDevice {
    /// Creates a hosted device from application-owned parts.
    fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        host: VulkanCompositingHost,
    ) -> Self {
        Self {
            host,
            device,
            queue,
        }
    }

    fn into_parts(self) -> (wgpu::Device, wgpu::Queue, VulkanCompositingHost) {
        (self.device, self.queue, self.host)
    }
}

impl fmt::Debug for GpuHostDevice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GpuHostDevice")
            .field("device", &self.device)
            .field("queue", &self.queue)
            .field("host", &"<gpu host>")
            .finish()
    }
}

/// Stable identity assigned to a compositor surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GpuHostSurfaceId(u64);

impl GpuHostSurfaceId {
    pub(crate) const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the process-local numeric identity.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Surface configuration about to replace the current swapchain generation.
#[derive(Debug, Clone, Copy)]
pub struct GpuHostSurfaceReconfigure<'a> {
    /// Stable identity of the surface being reconfigured.
    pub surface_id: GpuHostSurfaceId,
    /// Previous configuration, if the surface has already been configured.
    pub previous: Option<&'a wgpu::SurfaceConfiguration>,
    /// Configuration that will be installed after the callback returns.
    pub next: &'a wgpu::SurfaceConfiguration,
}

/// A surface that is about to be destroyed.
#[derive(Debug, Clone, Copy)]
pub struct GpuHostSurfaceDrop {
    /// Stable identity of the surface being destroyed.
    pub surface_id: GpuHostSurfaceId,
}

/// Acquired surface texture made available to a [`GpuHost`].
///
/// On native Vulkan, the host may call `texture.as_hal::<Vulkan>()` during the
/// callback to inspect the exact acquired `VkImage`. Native resources borrowed
/// through `as_hal` must obey wgpu's safety and lifetime requirements.
#[derive(Debug, Clone, Copy)]
pub struct GpuHostFrame<'a> {
    /// Stable identity of the surface that owns this texture.
    pub surface_id: GpuHostSurfaceId,
    /// Exact texture acquired from [`wgpu::Surface::get_current_texture`].
    pub texture: &'a wgpu::Texture,
    /// Actual render attachment view, which may be sRGB over an UNORM image.
    pub view_format: wgpu::TextureFormat,
    /// Iced viewport for the current redraw.
    pub viewport: &'a Viewport,
}

/// How Iced should initialize its output after the host callback.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum GpuHostLoadOp {
    /// Clear the target with the normal Iced window background.
    #[default]
    Clear,
    /// Preserve host pixels beneath Iced. Direct composition loads the acquired
    /// target; SDR-overlay composition clears its intermediate transparently.
    Load,
}

/// How Iced should compose its UI for a hosted frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum GpuHostFrameComposition {
    /// Render Iced directly into the acquired surface texture.
    #[default]
    Direct,
    /// Render UI into a stable sRGB intermediate, then composite it using
    /// the current output transfer function and reference white.
    SdrOverlay,
}

/// Per-frame rendering decision returned by [`GpuHost::before_iced`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct GpuHostFramePlan {
    /// Background or host-preserving initialization for Iced output.
    pub load_op: GpuHostLoadOp,
    /// Composition path for the Iced UI.
    pub composition: GpuHostFrameComposition,
}

impl GpuHostFramePlan {
    /// Creates a direct-rendering frame plan.
    pub const fn direct(load_op: GpuHostLoadOp) -> Self {
        Self {
            load_op,
            composition: GpuHostFrameComposition::Direct,
        }
    }

    /// Creates an output-adaptive UI composition frame plan.
    pub const fn sdr_overlay(load_op: GpuHostLoadOp) -> Self {
        Self {
            load_op,
            composition: GpuHostFrameComposition::SdrOverlay,
        }
    }
}

/// An Iced frame that has been submitted and presented.
#[derive(Debug, Clone, Copy)]
pub struct GpuHostPresentedFrame {
    /// Stable identity of the surface that was presented.
    pub surface_id: GpuHostSurfaceId,
}
struct SharedGpuHost {
    host: Mutex<VulkanCompositingHost>,
    _device: wgpu::Device,
    _queue: wgpu::Queue,
}

impl SharedGpuHost {
    fn new(
        host: VulkanCompositingHost,
        device: wgpu::Device,
        queue: wgpu::Queue,
    ) -> Self {
        Self {
            host: Mutex::new(host),
            _device: device,
            _queue: queue,
        }
    }

    fn lock(&self) -> MutexGuard<'_, VulkanCompositingHost> {
        self.host
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Drop for SharedGpuHost {
    fn drop(&mut self) {
        log::info!("FERREX_QUIT milestone=gpu_host_release_begin");
        self.host
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .shutdown();
        log::info!("FERREX_QUIT milestone=gpu_host_release_ready");
    }
}

/// Ferrex-local alias used by HDR overlay composition.
pub(crate) type LoadOp = GpuHostLoadOp;

/// Last coherent snapshot of the primary Iced surface's real Vulkan state.
///
/// The smoke harness reads this app-local telemetry to distinguish a logical
/// window resize notification from a newly configured, rotating swapchain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PrimarySurfaceTelemetry {
    pub(crate) generation: u64,
    pub(crate) extent: [u32; 2],
    pub(crate) distinct_images: usize,
    pub(crate) presented_frames: u64,
    pub(crate) color_generation: u64,
    pub(crate) hdr: bool,
    pub(crate) reference_white_nits: u32,
    pub(crate) peak_nits: u32,
}

static PRIMARY_SURFACE_TELEMETRY: Mutex<Option<PrimarySurfaceTelemetry>> =
    Mutex::new(None);

pub(crate) fn primary_surface_telemetry() -> Option<PrimarySurfaceTelemetry> {
    *PRIMARY_SURFACE_TELEMETRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn replace_primary_surface_telemetry(
    telemetry: Option<PrimarySurfaceTelemetry>,
) {
    let previous = {
        let mut current = PRIMARY_SURFACE_TELEMETRY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::replace(&mut *current, telemetry)
    };
    // The private smoke receipt is written by presentation itself. It lets
    // acceptance observe a paused output transition with every app timer and
    // subscription disabled, so the harness cannot accidentally cause redraws.
    if let Some(value) = telemetry
        && value.presented_frames > 0
        && (super::smoke_harness::SmokeHarness::quiet_requested()
            || previous.is_none_or(|old| {
                old.generation != value.generation
                    || old.color_generation != value.color_generation
                    || old.presented_frames == 0
            }))
        && let Some(directory) =
            std::env::var_os("FERREX_MPV_VULKAN_SMOKE_HDR_CONTROL_DIR")
    {
        let directory = std::path::PathBuf::from(directory);
        if directory.is_absolute() && directory.is_dir() {
            let receipt = serde_json::json!({
                "version": 1,
                "pid": std::process::id(),
                "surface": {
                "generation": value.generation,
                "color_generation": value.color_generation,
                "hdr": value.hdr,
                "reference_white_nits": value.reference_white_nits,
                "peak_nits": value.peak_nits,
                "extent": value.extent,
                "presented_frames": value.presented_frames,
                "distinct_images": value.distinct_images,
                },
            });
            let temporary = directory.join("color-state.json.tmp");
            if let Err(error) = std::fs::write(&temporary, receipt.to_string())
                .and_then(|()| {
                    std::fs::rename(
                        &temporary,
                        directory.join("color-state.json"),
                    )
                })
            {
                log::error!(
                    "Could not write HDR smoke presentation receipt: {error}"
                );
            }
        }
    }
}

/// Creates the broker shared by playback state and the explicit compositor.
pub(super) fn install() -> Arc<MpvVulkanCompositorBroker> {
    replace_primary_surface_telemetry(None);
    Arc::new(MpvVulkanCompositorBroker::new())
}

struct VulkanHostFactory {
    broker: Arc<MpvVulkanCompositorBroker>,
    pending_surface_color: Mutex<Option<PendingSurfaceColor>>,
    force_sdr: bool,
}

struct PendingSurfaceColor {
    profile: MpvVulkanSurfaceColorProfile,
    target: OutputColorTarget,
    feedback: Option<ColorSession>,
}

impl VulkanHostFactory {
    fn clear_pending_surface_selection(&self) {
        self.pending_surface_color
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}

impl VulkanHostFactory {
    fn select_surface_policy(
        &self,
        request: GpuHostSurfacePolicyRequest<'_>,
    ) -> Result<Option<GpuHostSurfacePolicy>, GpuHostError> {
        // A new selection attempt invalidates any previous window's borrowed
        // protocol state. In particular, an early capability decline must not
        // leave a stale accepted policy for `create_device` to consume.
        self.clear_pending_surface_selection();

        let adapter_info = match inspect_vulkan_host_support(
            request.instance,
            request.adapter,
        )? {
            VulkanHostSupport::Supported { adapter, .. } => adapter,
            VulkanHostSupport::Unsupported(reason) => return decline(reason),
        };

        let rgba16_float_advertised = request
            .capabilities
            .formats
            .contains(&wgpu::TextureFormat::Rgba16Float);
        let pacing = SurfacePacing::for_window(request.window.as_ref());
        let color_selection =
            ColorSelection::discover(request.window, rgba16_float_advertised);
        let decision = if self.force_sdr {
            MpvVulkanSurfaceColorProfile::SdrFallback(
                MpvVulkanSdrFallbackReason::ForcedSdr,
            )
        } else {
            color_selection.decision
        };
        let profile = decision;
        let use_sc_rgb = decision.output_mode() == MpvVulkanOutputMode::ScRgb;

        let surface_views = request
            .adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS);
        if cfg!(target_os = "linux") && !surface_views {
            return decline(
                "the composited SDR surface path requires SURFACE_VIEW_FORMATS adapter support",
            );
        }

        // Live HDR always needs a usable SDR destination on the same device.
        // Validate it before accepting the host, including HDR-first startup.
        let Some(sdr_policy) = select_advertised_surface_policy(
            request.capabilities,
            false,
            pacing,
            surface_views,
        ) else {
            return decline(
                "the composited output requires an advertised SDR fallback",
            );
        };
        if let Err(error) = sdr_policy.validate(
            request.capabilities,
            &request.adapter.get_downlevel_capabilities(),
        ) {
            return decline(error);
        }

        let Some(policy) = select_advertised_surface_policy(
            request.capabilities,
            use_sc_rgb,
            pacing,
            surface_views,
        ) else {
            return decline(
                "surface has no advertised render-attachment policy for the selected HDR/scRGB or SDR format",
            );
        };

        *self
            .pending_surface_color
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(PendingSurfaceColor {
                profile,
                target: effective_output_target(
                    color_selection.target,
                    use_sc_rgb,
                ),
                feedback: color_selection.session,
            });

        log::info!(
            "Ferrex selected Vulkan GPU host surface policy: adapter={:?}, \
             color_profile={:?}, format={:?}, view_format={:?}, present_mode={:?}, alpha_mode={:?}, usage={:?}, \
             desired_maximum_frame_latency={}",
            adapter_info.name,
            profile,
            policy.format,
            policy.view_format,
            policy.present_mode,
            policy.alpha_mode,
            policy.usage,
            policy.desired_maximum_frame_latency,
        );

        Ok(Some(policy))
    }

    fn create_device(
        &self,
        request: GpuHostDeviceRequest<'_>,
    ) -> Result<Option<GpuHostDevice>, GpuHostError> {
        // Move the foreign-surface protocol session out of the process-global
        // factory before any fallible device work. A failed attempt therefore
        // destroys the guest objects immediately instead of retaining them
        // past the borrowed window lifetime. A later downlevel retry keeps the
        // immutable profile but may proceed without optional feedback telemetry.
        let (surface_color_profile, color_target, _initial_feedback) = {
            let mut pending = self
                .pending_surface_color
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(selection) = pending.as_mut() else {
                return decline(
                    "no compatible GPU-host surface policy was selected",
                );
            };
            (
                selection.profile,
                selection.target,
                selection.feedback.take(),
            )
        };
        let (adapter_info, imports) = match inspect_vulkan_host_support(
            request.instance,
            request.adapter,
        )? {
            VulkanHostSupport::Supported { adapter, imports } => {
                (adapter, imports)
            }
            VulkanHostSupport::Unsupported(reason) => return decline(reason),
        };

        let mut created_queue_counts = Vec::new();
        let open_device = {
            // SAFETY: the backend was checked above. The returned guard is only
            // used within this scope, and no borrowed native resource is
            // retained or destroyed.
            let Some(hal_adapter) =
                (unsafe { request.adapter.as_hal::<Vulkan>() })
            else {
                return decline(
                    "the selected adapter exposes no Vulkan HAL handle",
                );
            };

            let mut enabled_host_query_reset =
                vk::PhysicalDeviceHostQueryResetFeatures::default()
                    .host_query_reset(true);
            // wgpu appends promoted per-feature structs after this callback.
            // VkDeviceCreateInfo may not combine those with a Vulkan 1.3
            // aggregate node, so enable sync2 through its dedicated node.
            let mut enabled_synchronization_2 =
                vk::PhysicalDeviceSynchronization2Features::default()
                    .synchronization2(true);
            let callback: Box<wgpu::hal::vulkan::CreateDeviceCallback<'_>> =
                Box::new(|args| {
                    for &required in &imports {
                        if !args.extensions.contains(&required) {
                            args.extensions.push(required);
                        }
                    }

                    created_queue_counts.extend(
                        args.queue_create_infos.iter().map(|queue| {
                            (queue.queue_family_index, queue.queue_count)
                        }),
                    );

                    let create_info = std::mem::take(args.create_info);
                    *args.create_info = create_info
                        .push_next(&mut enabled_host_query_reset)
                        .push_next(&mut enabled_synchronization_2);
                });

            // SAFETY: support for every added extension and feature was checked
            // above. The callback only adds capabilities and leaves all wgpu
            // device requirements and queue descriptions intact.
            unsafe {
                hal_adapter.open_with_callback(
                    request.descriptor.required_features,
                    &request.descriptor.memory_hints,
                    Some(callback),
                )
            }
            .map_err(|error| {
                host_error(
                    "could not create the hosted Vulkan HAL device",
                    error,
                )
            })?
        };

        // SAFETY: `open_device` was created by the exact adapter supplied to
        // this call. The unchanged Iced descriptor is used for adoption.
        let (device, queue) = unsafe {
            request.adapter.create_device_from_hal::<Vulkan>(
                open_device,
                request.descriptor,
            )
        }
        .map_err(|error| {
            host_error("wgpu could not adopt the hosted Vulkan device", error)
        })?;

        let graph = Arc::new(OwnedVulkanGraph::capture(
            request.instance,
            request.adapter,
            &device,
            &queue,
            request.shell,
            request.surface_format,
            &created_queue_counts,
            surface_color_profile,
            output_profile(color_target),
        )?);
        let device_lease = self
            .broker
            .register_device(
                Arc::clone(&graph) as Arc<dyn MpvVulkanCompositorDevice>
            )
            .map_err(|error| {
                GpuHostError::new(format!(
                    "could not register hosted Vulkan graph: {error}"
                ))
            })?;
        let _ = self
            .pending_surface_color
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();

        log::info!(
            "Ferrex adopted Vulkan GPU host device: adapter={:?}, api={}.{}, \
             queue_family={}, queue_index={}, queue_count={}, \
             enabled_extensions={}, surface_format={:?}",
            adapter_info.name,
            vk::api_version_major(graph.raw.instance_api_version),
            vk::api_version_minor(graph.raw.instance_api_version),
            graph.raw.queue_family_index,
            graph.raw.queue_index,
            graph.raw.queue_count,
            graph.raw.enabled_extensions.len(),
            graph.raw.surface_format,
        );
        #[cfg(target_os = "linux")]
        log::info!(
            "Ferrex imported DRM render node {} ({}:{})",
            graph.drm_render_node.path.display(),
            graph.drm_render_node.major,
            graph.drm_render_node.minor,
        );

        Ok(Some(GpuHostDevice::new(
            device,
            queue,
            VulkanCompositingHost {
                stills: cut_frame::Pipeline::new(&graph._device),
                graph,
                broker: Arc::clone(&self.broker),
                device_lease: Some(device_lease),
                primary_surface: None,
                surfaces: BTreeMap::new(),
                pending_swaps: BTreeMap::new(),
                next_timeline_value: 0,
                next_surface_generation: 0,
                queue_locked_for_iced: false,
                logged_first_frame: false,
                native_output_ready: false,
            },
        )))
    }
}

static NEXT_SURFACE_ID: AtomicU64 = AtomicU64::new(1);

/// Ferrex-owned compositor used by Iced's standard winit runtime.
pub(super) struct Compositor {
    force_sdr: bool,
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    surface_policy: GpuHostSurfacePolicy,
    engine: Engine,
    device: wgpu::Device,
    queue: wgpu::Queue,
    settings: Settings,
    host: Option<Arc<SharedGpuHost>>,
}

pub(super) struct Surface {
    // Destroy foreign color objects before the native surface/window.
    color: Option<SurfaceColor>,
    smoke_readback_generation: Option<u64>,
    #[cfg(not(target_os = "linux"))]
    resize_timing: Option<super::smoke_harness::ResizeTiming>,
    host: Option<Arc<SharedGpuHost>>,
    raw: wgpu::Surface<'static>,
    configuration: Option<wgpu::SurfaceConfiguration>,
    capabilities: wgpu::SurfaceCapabilities,
    pacing: SurfacePacing,
    hdr_overlay: HdrOverlaySurface,
    id: GpuHostSurfaceId,
}

impl Surface {
    fn new(
        raw: wgpu::Surface<'static>,
        host: Option<Arc<SharedGpuHost>>,
        selection: Option<ColorSelection>,
        capabilities: wgpu::SurfaceCapabilities,
        pacing: SurfacePacing,
    ) -> Self {
        Self {
            color: selection.map(SurfaceColor::new),
            smoke_readback_generation: None,
            #[cfg(not(target_os = "linux"))]
            resize_timing: None,
            host,
            raw,
            configuration: None,
            capabilities,
            pacing,
            hdr_overlay: HdrOverlaySurface::default(),
            id: GpuHostSurfaceId::new(
                NEXT_SURFACE_ID.fetch_add(1, Ordering::Relaxed),
            ),
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.color.take();
        if let Some(host) = self.host.as_ref() {
            host.lock().surface_dropped(GpuHostSurfaceDrop {
                surface_id: self.id,
            });
        }
    }
}

struct SurfaceColor {
    feedback: Option<ColorSession>,
    observed: OutputColorTarget,
    target: OutputColorTarget,
    decision: MpvVulkanSurfaceColorProfile,
    applied: Option<(MpvVulkanOutputProfile, u64)>,
    dirty: bool,
}

impl SurfaceColor {
    fn new(selection: ColorSelection) -> Self {
        Self {
            feedback: selection.session,
            observed: selection.target,
            target: effective_output_target(
                selection.target,
                selection.decision.output_mode() == MpvVulkanOutputMode::ScRgb,
            ),
            decision: selection.decision,
            applied: None,
            dirty: true,
        }
    }

    fn pump(&mut self, hdr_video: bool) -> bool {
        if let Some(feedback) = self.feedback.as_mut() {
            match feedback.poll(hdr_video) {
                Ok(Some(target)) => {
                    self.observed = target;
                    self.target = target;
                    self.decision = if target.hdr {
                        super::output_color::extended_profile()
                    } else {
                        MpvVulkanSurfaceColorProfile::SdrFallback(
                            if target.known {
                                MpvVulkanSdrFallbackReason::OutputSdr
                            } else {
                                MpvVulkanSdrFallbackReason::OutputUnknown
                            },
                        )
                    };
                    self.dirty = true;
                }
                Ok(None) => {}
                Err(error) => {
                    log::error!(
                        "Display feedback failed. Switching to SDR: {error}"
                    );
                    self.target.hdr = false;
                    self.target.known = false;
                    self.target.reference_white_nits = 80.0;
                    self.target.peak_nits = 80.0;
                    self.observed = self.target;
                    self.decision = MpvVulkanSurfaceColorProfile::SdrFallback(
                        MpvVulkanSdrFallbackReason::ProtocolSetupFailed,
                    );
                    self.feedback.take();
                    self.dirty = true;
                }
            }
        }
        self.dirty
    }
}

fn effective_output_target(
    mut observed: OutputColorTarget,
    hdr_transport: bool,
) -> OutputColorTarget {
    if !observed.hdr || !hdr_transport {
        // An sRGB surface has no HDR headroom. Monitor metadata can still
        // advertise a wide gamut or a high physical peak in SDR mode.
        observed.hdr = false;
        observed.reference_white_nits = 80.0;
        observed.peak_nits = 80.0;
        observed.headroom = 1.0;
    }
    observed
}

fn output_profile(target: OutputColorTarget) -> MpvVulkanOutputProfile {
    MpvVulkanOutputProfile {
        mode: if target.hdr {
            MpvVulkanOutputMode::ScRgb
        } else {
            MpvVulkanOutputMode::SdrSrgb
        },
        reference_white_nits: target
            .reference_white_nits
            .round()
            .clamp(1.0, 10_000.0) as u32,
        target_peak_nits: target.peak_nits.round().clamp(1.0, 10_000.0) as u32,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PreparedSurfaceOutput {
    generation: u64,
    native_ready: bool,
}

fn prepared_surface_output(
    preparation: MpvVulkanOutputPreparation,
    previous: Option<(MpvVulkanOutputProfile, u64)>,
    profile: MpvVulkanOutputProfile,
) -> PreparedSurfaceOutput {
    // This is the presentation generation, including UI-only output changes.
    // A fenced native renderer has no acknowledged generation for the new
    // profile; do not expose its old generation as that acknowledgment.
    let local = previous.map_or(1, |(old, generation)| {
        generation.saturating_add(u64::from(old != profile))
    });
    let (generation, native_ready) = match preparation {
        MpvVulkanOutputPreparation::Ready { color_generation } => {
            (local.max(color_generation), true)
        }
        MpvVulkanOutputPreparation::Inactive { color_generation } => {
            (local.max(color_generation), false)
        }
        MpvVulkanOutputPreparation::Fenced => (local, false),
    };
    PreparedSurfaceOutput {
        generation,
        native_ready,
    }
}

#[derive(Debug, thiserror::Error)]
enum CompositorError {
    #[error("the surface creation failed: {0}")]
    SurfaceCreationFailed(#[from] wgpu::CreateSurfaceError),
    #[error("the selected adapter is not compatible with the window surface")]
    IncompatibleSurface,
    #[error("no adapter was found for {0:?}")]
    NoAdapterFound(wgpu::RequestAdapterOptions<'static, 'static>),
    #[error("Ferrex could not select a surface policy: {0}")]
    SurfacePolicy(GpuHostError),
    #[error("Ferrex selected an invalid surface policy: {0}")]
    InvalidSurfacePolicy(GpuHostSurfacePolicyError),
    #[error("Ferrex could not create a compatible Vulkan device: {0:?}")]
    HostDevice(Vec<(wgpu::Limits, GpuHostError)>),
    #[error("wgpu could not create a compatible device: {0:?}")]
    Device(Vec<(wgpu::Limits, wgpu::RequestDeviceError)>),
}

impl From<CompositorError> for graphics::Error {
    fn from(error: CompositorError) -> Self {
        Self::GraphicsAdapterNotFound {
            backend: "wgpu",
            reason: error::Reason::RequestFailed(error.to_string()),
        }
    }
}

fn forced_sdr_value(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

impl Compositor {
    fn sdr_required(&self) -> bool {
        self.force_sdr
    }

    fn poll_color(&self, surface: &mut Surface) -> bool {
        let Some(color) = surface.color.as_mut() else {
            return false;
        };
        // Only the primary surface presents video. On Wayland the compositor's
        // preferred description governs the surface independently of playback.
        #[cfg(target_os = "linux")]
        let hdr_video = false;
        #[cfg(not(target_os = "linux"))]
        let hdr_video = !self.sdr_required()
            && surface.host.as_ref().is_some_and(|shared| {
                let host = shared.lock();
                host.primary_surface == Some(surface.id.get())
                    && host.broker.has_hdr_source()
            });
        color.pump(hdr_video)
    }

    fn prepare_output(
        &mut self,
        surface: &mut Surface,
    ) -> Result<(), GpuHostError> {
        let force_sdr = self.sdr_required();
        self.poll_color(surface);
        let Some(color) = surface.color.as_mut() else {
            return Ok(());
        };
        if color.dirty {
            // Mesa discovers color-management globals during capability queries.
            // Query only on creation, resize/recreation or output feedback.
            surface.capabilities = surface.raw.get_capabilities(&self.adapter);
        }
        let hdr_transport =
            surface.capabilities.formats.contains(&HDR_TARGET_FORMAT);
        color.target = effective_output_target(
            color.observed,
            hdr_transport && !force_sdr,
        );
        if force_sdr {
            color.decision = MpvVulkanSurfaceColorProfile::SdrFallback(
                MpvVulkanSdrFallbackReason::ForcedSdr,
            );
        } else if color.observed.hdr {
            color.decision = if hdr_transport {
                // Creation/reconfiguration or new output feedback refreshes
                // the surface's transport capabilities.
                if color.decision == MpvVulkanSurfaceColorProfile::GamescopeHdr
                {
                    MpvVulkanSurfaceColorProfile::GamescopeHdr
                } else {
                    super::output_color::extended_profile()
                }
            } else {
                MpvVulkanSurfaceColorProfile::SdrFallback(
                    MpvVulkanSdrFallbackReason::Rgba16FloatUnavailable,
                )
            };
        }
        let target = color.target;
        let profile = output_profile(target);
        let presentation = color.decision;
        let previous = color.applied;
        let policy = self.policy_for_surface(surface)?;
        let shared = surface.host.as_ref().expect("hosted color state").clone();
        let generation = {
            let mut host = shared.lock();
            host.unlock_queue_for_iced();
            if host.primary_surface == Some(surface.id.get()) {
                if previous.is_none_or(|(old, _)| old != profile) {
                    // Every previous acquired image was presented. Finish its
                    // GPU work before changing native render options.
                    host.graph.wait_idle_impl().map_err(|error| {
                        GpuHostError::new(error.to_string())
                    })?;
                }
                let preparation =
                    host.broker.prepare_output_profile(profile).map_err(
                        |error| GpuHostError::new(error.to_string()),
                    )?;
                let prepared =
                    prepared_surface_output(preparation, previous, profile);
                host.native_output_ready = prepared.native_ready;
                *host
                    .graph
                    .color_profile
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    (presentation, profile);
                prepared.generation
            } else {
                // Secondary surfaces have independent UI/output state; they
                // must not change the primary playback render contract.
                previous.map_or(1, |(old, generation)| {
                    generation + u64::from(old != profile)
                })
            }
        };
        if let Some(config) = surface.configuration.as_ref()
            && config.format != policy.format
        {
            let (width, height) = (config.width, config.height);
            self.configure_with_policy(surface, policy, width, height);
        }
        if previous != Some((profile, generation)) {
            log::info!(
                "FERREX_COLOR event=applied surface={} color_generation={} hdr={} reference_white_nits={} peak_nits={} format={:?} target_identity={:?} target_generation={} native_output_ready={}",
                surface.id.get(),
                generation,
                target.hdr,
                profile.reference_white_nits,
                profile.target_peak_nits,
                policy.format,
                target.identity,
                target.generation,
                shared.lock().native_output_ready,
            );
        }
        let mut host = shared.lock();
        if let Some(state) = host.surfaces.get_mut(&surface.id.get()) {
            if state.color != Some((profile, generation)) {
                state.presented_frames = 0;
            }
            state.color = Some((profile, generation));
        }
        host.publish_primary_surface_telemetry(surface.id.get());
        let color = surface.color.as_mut().expect("hosted color state");
        color.applied = Some((profile, generation));
        color.dirty = false;
        Ok(())
    }

    pub(super) async fn request<W>(
        graphics_settings: graphics::Settings,
        window: W,
        shell: Shell,
        broker: Arc<MpvVulkanCompositorBroker>,
    ) -> Result<Self, graphics::Error>
    where
        W: compositor::Window + Clone,
    {
        let mut settings = Settings::from(graphics_settings);
        #[cfg(target_os = "linux")]
        if let Some(backends) = wgpu::Backends::from_env() {
            settings.backends = backends;
        }
        if let Some(present_mode) = settings::present_mode_from_env() {
            settings.present_mode = present_mode;
        }

        #[cfg(target_os = "macos")]
        {
            // Playback always uses Vulkan. If even the Vulkan instance or
            // adapter fails, leave the broker empty and keep the error UI
            // available on the system Metal device.
            settings.backends = wgpu::Backends::VULKAN;
            match Self::request_device(
                settings.clone(),
                window.clone(),
                shell.clone(),
                broker.clone(),
            )
            .await
            {
                Ok(compositor) => return Ok(compositor),
                Err(error) => {
                    log::error!("Embedded Vulkan renderer unavailable: {error}")
                }
            }
            settings.backends = wgpu::Backends::METAL;
        }

        // Playback composites on Vulkan. `WGPU_BACKEND` still chooses a
        // backend for diagnostics; with none named, try Vulkan, and if its
        // instance, adapter or gate fails, open the UI on Direct3D 12 with
        // the broker empty so playback reports why it is unavailable.
        #[cfg(target_os = "windows")]
        match wgpu::Backends::from_env() {
            Some(backends) => settings.backends = backends,
            None => {
                settings.backends = wgpu::Backends::VULKAN;
                match Self::request_device(
                    settings,
                    window.clone(),
                    shell.clone(),
                    broker.clone(),
                )
                .await
                {
                    Ok(compositor) if compositor.host.is_some() => {
                        return Ok(compositor);
                    }
                    Ok(_) => log::error!(
                        "Embedded Vulkan renderer unavailable: the Vulkan device was declined; opening the UI on Direct3D 12"
                    ),
                    Err(error) => log::error!(
                        "Embedded Vulkan renderer unavailable: {error}; opening the UI on Direct3D 12"
                    ),
                }
                settings.backends = wgpu::Backends::DX12;
            }
        }
        Self::request_device(settings, window, shell, broker).await
    }

    async fn request_device<W>(
        settings: Settings,
        window: W,
        shell: Shell,
        broker: Arc<MpvVulkanCompositorBroker>,
    ) -> Result<Self, graphics::Error>
    where
        W: compositor::Window + Clone,
    {
        let desc = wgpu::InstanceDescriptor {
            backends: settings.backends,
            flags: wgpu::InstanceFlags::empty(),
            ..Default::default()
        };
        #[cfg(target_os = "linux")]
        let instance =
            wgpu::util::new_instance_with_webgpu_detection(&desc).await;
        #[cfg(target_os = "windows")]
        let instance = wgpu::Instance::new(&desc);
        #[cfg(target_os = "macos")]
        let instance = if settings.backends == wgpu::Backends::VULKAN {
            super::moltenvk::instance().map_err(|error| {
                graphics::Error::GraphicsAdapterNotFound {
                    backend: "Vulkan",
                    reason: error::Reason::RequestFailed(error.to_string()),
                }
            })?
        } else {
            wgpu::Instance::new(&desc)
        };
        let native_window = GpuHostWindowHandle::from_window(&window);
        let compatible_surface = instance
            .create_surface(window.clone())
            .map_err(CompositorError::SurfaceCreationFailed)?;
        let adapter_options = wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::from_env()
                .unwrap_or(wgpu::PowerPreference::HighPerformance),
            compatible_surface: Some(&compatible_surface),
            force_fallback_adapter: false,
        };
        let adapter = instance
            .request_adapter(&adapter_options)
            .await
            .map_err(|_| {
                CompositorError::NoAdapterFound(wgpu::RequestAdapterOptions {
                    power_preference: adapter_options.power_preference,
                    compatible_surface: None,
                    force_fallback_adapter: adapter_options
                        .force_fallback_adapter,
                })
            })?;
        let capabilities = compatible_surface.get_capabilities(&adapter);
        let default_policy =
            default_surface_policy(&capabilities, settings.present_mode);
        let force_sdr =
            forced_sdr_value(std::env::var("FERREX_FORCE_SDR").ok().as_deref());
        if force_sdr {
            log::info!("FERREX_COLOR event=forced_sdr source=environment");
        }
        let factory = VulkanHostFactory {
            force_sdr,
            broker,
            pending_surface_color: Mutex::new(None),
        };
        let selected_policy = factory
            .select_surface_policy(GpuHostSurfacePolicyRequest {
                instance: &instance,
                adapter: &adapter,
                capabilities: &capabilities,
                window: native_window,
            })
            .map_err(CompositorError::SurfacePolicy)?;
        let host_requested = selected_policy.is_some();
        let surface_policy = selected_policy
            .map(|policy| {
                policy
                    .validate(
                        &capabilities,
                        &adapter.get_downlevel_capabilities(),
                    )
                    .map_err(CompositorError::InvalidSurfacePolicy)
            })
            .transpose()?
            .or(default_policy)
            .ok_or(CompositorError::IncompatibleSurface)?;

        #[cfg(target_arch = "wasm32")]
        let limits = [wgpu::Limits::downlevel_webgl2_defaults()
            .using_resolution(adapter.limits())];
        #[cfg(not(target_arch = "wasm32"))]
        let limits =
            [wgpu::Limits::default(), wgpu::Limits::downlevel_defaults()];
        let limits = limits.into_iter().map(|limits| wgpu::Limits {
            max_bind_groups: 2,
            max_non_sampler_bindings: 2048,
            ..limits
        });
        let mut host_errors = Vec::new();
        let mut device_errors = Vec::new();

        for required_limits in limits {
            let descriptor: wgpu::DeviceDescriptor<'static> =
                wgpu::DeviceDescriptor {
                    label: Some("ferrex Vulkan compositor device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: required_limits.clone(),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                    experimental_features: wgpu::ExperimentalFeatures::disabled(
                    ),
                };

            if host_requested {
                match factory.create_device(GpuHostDeviceRequest {
                    instance: &instance,
                    adapter: &adapter,
                    descriptor: &descriptor,
                    surface_format: surface_policy.format,
                    shell: &shell,
                }) {
                    Ok(Some(hosted_device)) => {
                        let (device, queue, host) = hosted_device.into_parts();
                        let shared_host = Arc::new(SharedGpuHost::new(
                            host,
                            device.clone(),
                            queue.clone(),
                        ));
                        // Iced pipelines retain their creation format. Use an
                        // intermediate when an output needs a different view.
                        let render_format = SDR_UI_FORMAT;
                        let engine = Engine::new(
                            &adapter,
                            device.clone(),
                            queue.clone(),
                            render_format,
                            settings.antialiasing,
                            shell,
                        );

                        // The Iced image worker submits outside present(). It
                        // must never race libplacebo or consume the prepass's
                        // one-shot HAL timeline signal. Keep the graph live
                        // until the final asynchronous upload has returned.
                        #[cfg(not(target_os = "linux"))]
                        let engine = {
                            let graph = Arc::clone(&shared_host.lock().graph);
                            engine.with_image_submit(move |queue, command| {
                                let _guard = graph.queue_gate.guard();
                                log::debug!(
                                    "Ferrex Vulkan image worker submission"
                                );
                                queue.submit([command])
                            })
                        };

                        return Ok(Self {
                            force_sdr,
                            instance,
                            adapter,
                            surface_policy,
                            engine,
                            device,
                            queue,
                            settings,
                            host: Some(shared_host),
                        });
                    }
                    Ok(None) => {}
                    Err(error) => {
                        host_errors.push((required_limits, error));
                        continue;
                    }
                }
            }

            // A validated hosted policy can use an UNORM base with an sRGB
            // view even when the ordinary renderer has no compatible format.
            // Require its fallback only if we actually take the ordinary path.
            let default_policy =
                default_policy.ok_or(CompositorError::IncompatibleSurface)?;
            match adapter.request_device(&descriptor).await {
                Ok((device, queue)) => {
                    let engine = Engine::new(
                        &adapter,
                        device.clone(),
                        queue.clone(),
                        default_policy.format,
                        settings.antialiasing,
                        shell,
                    );

                    return Ok(Self {
                        force_sdr,
                        instance,
                        adapter,
                        surface_policy: default_policy,
                        engine,
                        device,
                        queue,
                        settings,
                        host: None,
                    });
                }
                Err(error) => device_errors.push((required_limits, error)),
            }
        }

        if host_requested && !host_errors.is_empty() {
            Err(CompositorError::HostDevice(host_errors).into())
        } else {
            Err(CompositorError::Device(device_errors).into())
        }
    }
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        _display: impl compositor::Display,
        compatible_window: impl compositor::Window + Clone,
        shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, graphics::Error> {
        match backend {
            None | Some("wgpu") => {
                Self::request(
                    settings,
                    compatible_window,
                    shell,
                    Arc::new(MpvVulkanCompositorBroker::new()),
                )
                .await
            }
            Some(backend) => Err(graphics::Error::GraphicsAdapterNotFound {
                backend: "wgpu",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.engine.clone(),
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let native = GpuHostWindowHandle::from_window(&window);
        let pacing = SurfacePacing::for_window(native.as_ref());
        let raw = self
            .instance
            .create_surface(window)
            .expect("create Ferrex presentation surface");
        let capabilities = raw.get_capabilities(&self.adapter);
        let selection = self.host.as_ref().map(|_| {
            ColorSelection::discover(
                native,
                capabilities.formats.contains(&HDR_TARGET_FORMAT),
            )
        });
        let mut surface = Surface::new(
            raw,
            self.host.clone(),
            selection,
            capabilities,
            pacing,
        );
        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }
        surface
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface.capabilities = surface.raw.get_capabilities(&self.adapter);
        let policy = self
            .policy_for_surface(surface)
            .expect("compatible presentation policy");
        self.configure_with_policy(surface, policy, width, height);
    }

    fn poll_surface(&mut self, surface: &mut Self::Surface) -> bool {
        self.poll_color(surface)
    }

    fn information(&self) -> compositor::Information {
        let information = self.adapter.get_info();
        compositor::Information {
            adapter: information.name,
            backend: format!("{:?}", information.backend),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        self.prepare_output(surface).map_err(|error| {
            log::error!("Output color transition failed: {error}");
            compositor::SurfaceError::Other
        })?;
        self.present_prepared(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
        )
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        #[cfg(not(target_os = "linux"))]
        let graph = self
            .host
            .as_ref()
            .map(|host| Arc::clone(&host.lock().graph));
        #[cfg(not(target_os = "linux"))]
        let _guard = graph.as_ref().map(|graph| graph.queue_gate.guard());
        renderer.screenshot(viewport, background_color)
    }
}

impl Compositor {
    fn policy_for_surface(
        &self,
        surface: &Surface,
    ) -> Result<GpuHostSurfacePolicy, GpuHostError> {
        let Some(color) = surface.color.as_ref() else {
            return Ok(self.surface_policy);
        };
        let capabilities = &surface.capabilities;
        let target = effective_output_target(
            color.observed,
            capabilities.formats.contains(&HDR_TARGET_FORMAT)
                && !self.sdr_required(),
        );
        let surface_views = self
            .adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS);
        select_advertised_surface_policy(
            capabilities,
            target.hdr,
            surface.pacing,
            surface_views,
        )
        .ok_or_else(|| {
            GpuHostError::new("output has no compatible SDR/HDR surface format")
        })?
        .validate(&capabilities, &self.adapter.get_downlevel_capabilities())
        .map_err(|error| GpuHostError::new(error.to_string()))
    }

    fn configure_with_policy(
        &mut self,
        surface: &mut Surface,
        policy: GpuHostSurfacePolicy,
        width: u32,
        height: u32,
    ) {
        #[cfg(not(target_os = "linux"))]
        {
            surface.resize_timing = super::smoke_harness::ResizeTiming::begin();
        }
        let configuration = surface_configuration(policy, width, height);
        if let Some(host) = surface.host.as_ref() {
            host.lock()
                .before_surface_reconfigure(GpuHostSurfaceReconfigure {
                    surface_id: surface.id,
                    previous: surface.configuration.as_ref(),
                    next: &configuration,
                });
        }
        surface.hdr_overlay.reset_target();
        // The Vulkan HAL can call vkDeviceWaitIdle while rebuilding a
        // swapchain. Unregister images first, then serialize that implicit
        // queue access with libplacebo on the imported MoltenVK device.
        #[cfg(not(target_os = "linux"))]
        let graph = surface
            .host
            .as_ref()
            .map(|host| Arc::clone(&host.lock().graph));
        #[cfg(not(target_os = "linux"))]
        let _queue = graph.as_ref().map(|graph| graph.queue_gate.guard());
        surface.raw.configure(&self.device, &configuration);
        surface.configuration = Some(configuration);
        #[cfg(not(target_os = "linux"))]
        if let Some(timing) = &mut surface.resize_timing {
            timing.configured();
        }
    }

    fn present_prepared(
        &mut self,
        renderer: &mut Renderer,
        surface: &mut Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        let frame = surface
            .raw
            .get_current_texture()
            .map_err(map_surface_error)?;
        let render_format = surface
            .configuration
            .as_ref()
            .and_then(|configuration| {
                configuration.view_formats.first().copied()
            })
            .unwrap_or_else(|| frame.texture.format());
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: (render_format != frame.texture.format())
                .then_some(render_format),
            ..Default::default()
        });
        let frame_context = GpuHostFrame {
            surface_id: surface.id,
            texture: &frame.texture,
            view_format: render_format,
            viewport,
        };

        let mut video_rendered = false;
        let _submission = if let Some(host) = surface.host.as_ref() {
            let mut host = host.lock();
            let plan = host.before_iced(frame_context).map_err(|error| {
                log::error!(
                    "Ferrex compositor rejected acquired frame: {error}"
                );
                compositor::SurfaceError::Other
            })?;
            video_rendered = matches!(plan.load_op, GpuHostLoadOp::Load);
            #[cfg(not(target_os = "linux"))]
            if let Some(timing) = &mut surface.resize_timing {
                timing.video(plan.composition);
            }
            let submission = match plan.composition {
                GpuHostFrameComposition::Direct => renderer.present(
                    direct_clear_color(plan.load_op, background_color),
                    render_format,
                    &view,
                    viewport,
                ),
                GpuHostFrameComposition::SdrOverlay => {
                    surface.hdr_overlay.ensure(
                        &self.device,
                        frame.texture.size(),
                        render_format,
                        surface.color.as_ref().map_or(1.0, |color| {
                            if color.target.hdr {
                                color.target.reference_white_nits / 80.0
                            } else {
                                1.0
                            }
                        }),
                    );
                    let _iced_submission = renderer.present(
                        Some(overlay_clear_color(
                            plan.load_op,
                            background_color,
                        )),
                        SDR_UI_FORMAT,
                        surface.hdr_overlay.view(),
                        viewport,
                    );
                    let mut encoder = self.device.create_command_encoder(
                        &wgpu::CommandEncoderDescriptor {
                            label: Some("ferrex HDR overlay compositor"),
                        },
                    );
                    surface.hdr_overlay.encode_composite(
                        &mut encoder,
                        &view,
                        plan.load_op,
                    );
                    self.queue.submit([encoder.finish()])
                }
            };
            submission
        } else {
            renderer.present(
                Some(background_color),
                render_format,
                &view,
                viewport,
            )
        };

        if let Some((_, generation)) =
            surface.color.as_ref().and_then(|color| color.applied)
            && video_rendered
            && surface.smoke_readback_generation != Some(generation)
            && let Some(directory) =
                std::env::var_os("FERREX_MPV_VULKAN_SMOKE_HDR_CONTROL_DIR")
        {
            let captured = super::hdr_smoke_readback::capture_row(
                &self.device,
                &self.queue,
                &frame.texture,
                generation,
                std::path::Path::new(&directory),
            )
            .map_err(|error| {
                log::error!("HDR smoke target readback failed: {error}");
                compositor::SurfaceError::Other
            })?;
            if captured {
                surface.smoke_readback_generation = Some(generation);
            }
        }
        on_pre_present();
        frame.present();
        #[cfg(not(target_os = "linux"))]
        if let Some(timing) = surface.resize_timing.take()
            && video_rendered
        {
            timing.presented(viewport.physical_size());
        }
        if let Some(host) = surface.host.as_ref() {
            host.lock().after_present(GpuHostPresentedFrame {
                surface_id: surface.id,
            });
        }
        Ok(())
    }
}

fn default_surface_policy(
    capabilities: &wgpu::SurfaceCapabilities,
    present_mode: wgpu::PresentMode,
) -> Option<GpuHostSurfacePolicy> {
    let mut formats = capabilities.formats.iter().copied().filter(|format| {
        matches!(
            format,
            wgpu::TextureFormat::Bgra8Unorm
                | wgpu::TextureFormat::Bgra8UnormSrgb
                | wgpu::TextureFormat::Rgba8Unorm
                | wgpu::TextureFormat::Rgba8UnormSrgb
        )
    });
    let format = if color::GAMMA_CORRECTION {
        formats.find(wgpu::TextureFormat::is_srgb)
    } else {
        formats.find(|format| !wgpu::TextureFormat::is_srgb(format))
    }?;
    let alpha_mode = if capabilities
        .alpha_modes
        .contains(&wgpu::CompositeAlphaMode::PostMultiplied)
    {
        wgpu::CompositeAlphaMode::PostMultiplied
    } else if capabilities
        .alpha_modes
        .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
    {
        wgpu::CompositeAlphaMode::PreMultiplied
    } else {
        wgpu::CompositeAlphaMode::Auto
    };

    Some(GpuHostSurfacePolicy {
        format,
        view_format: None,
        present_mode,
        alpha_mode,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        desired_maximum_frame_latency: 1,
    })
}

fn surface_configuration(
    policy: GpuHostSurfacePolicy,
    width: u32,
    height: u32,
) -> wgpu::SurfaceConfiguration {
    wgpu::SurfaceConfiguration {
        usage: policy.usage,
        format: policy.format,
        width,
        height,
        present_mode: policy.present_mode,
        alpha_mode: policy.alpha_mode,
        view_formats: policy.view_format.into_iter().collect(),
        desired_maximum_frame_latency: policy.desired_maximum_frame_latency,
    }
}

fn direct_clear_color(
    load_op: GpuHostLoadOp,
    background_color: Color,
) -> Option<Color> {
    match load_op {
        GpuHostLoadOp::Clear => Some(background_color),
        GpuHostLoadOp::Load => None,
    }
}

fn overlay_clear_color(
    load_op: GpuHostLoadOp,
    background_color: Color,
) -> Color {
    match load_op {
        GpuHostLoadOp::Clear => {
            let [r, g, b, a] = color::pack(background_color).components();
            if color::GAMMA_CORRECTION {
                Color::from_linear_rgba(r * a, g * a, b * a, a)
            } else {
                Color::from_rgba(r * a, g * a, b * a, a)
            }
        }
        GpuHostLoadOp::Load => Color::TRANSPARENT,
    }
}

fn map_surface_error(error: wgpu::SurfaceError) -> compositor::SurfaceError {
    match error {
        wgpu::SurfaceError::Timeout => compositor::SurfaceError::Timeout,
        wgpu::SurfaceError::Outdated => compositor::SurfaceError::Outdated,
        wgpu::SurfaceError::Lost => compositor::SurfaceError::Lost,
        wgpu::SurfaceError::OutOfMemory => {
            compositor::SurfaceError::OutOfMemory
        }
        wgpu::SurfaceError::Other => compositor::SurfaceError::Other,
    }
}

struct VulkanCompositingHost {
    graph: Arc<OwnedVulkanGraph>,
    broker: Arc<MpvVulkanCompositorBroker>,
    device_lease: Option<MpvVulkanDeviceLease>,
    primary_surface: Option<u64>,
    surfaces: BTreeMap<u64, SurfaceGeneration>,
    stills: cut_frame::Pipeline,
    pending_swaps:
        BTreeMap<u64, (MpvVulkanFrameTicket, Option<cut_frame::Pending>)>,
    next_timeline_value: u64,
    next_surface_generation: u64,
    queue_locked_for_iced: bool,
    logged_first_frame: bool,
    native_output_ready: bool,
}

struct SurfaceGeneration {
    id: u64,
    extent: [u32; 2],
    bridge_commands: HashMap<u64, vk::CommandBuffer>,
    // Keep a one-to-one mapping with acquired images until the broker has
    // synchronously unregistered every wrapped target for this generation.
    #[cfg(not(target_os = "linux"))]
    unorm_targets: HashMap<u64, wgpu::Texture>,
    // These attachments live as long as the registered swapchain generation.
    picture: Option<wgpu::Texture>,
    hidden: Option<wgpu::Texture>,
    presented_frames: u64,
    color: Option<(MpvVulkanOutputProfile, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrimarySurfaceDropOutcome {
    Unchanged,
    Cleared,
    Promoted(u64),
}

fn update_primary_after_surface_drop(
    primary_surface: &mut Option<u64>,
    dropped_surface: u64,
    configured_surfaces: &BTreeMap<u64, SurfaceGeneration>,
) -> PrimarySurfaceDropOutcome {
    if *primary_surface != Some(dropped_surface) {
        return PrimarySurfaceDropOutcome::Unchanged;
    }

    let replacement =
        configured_surfaces
            .iter()
            .find_map(|(&surface_id, surface)| {
                (surface.extent[0] > 0 && surface.extent[1] > 0)
                    .then_some(surface_id)
            });
    *primary_surface = replacement;

    replacement.map_or(
        PrimarySurfaceDropOutcome::Cleared,
        PrimarySurfaceDropOutcome::Promoted,
    )
}

impl VulkanCompositingHost {
    fn publish_primary_surface_telemetry(&self, surface_id: u64) {
        if self.primary_surface != Some(surface_id) {
            return;
        }
        let Some(surface) = self.surfaces.get(&surface_id) else {
            return;
        };
        replace_primary_surface_telemetry(Some(PrimarySurfaceTelemetry {
            generation: surface.id,
            extent: surface.extent,
            distinct_images: surface.bridge_commands.len(),
            presented_frames: surface.presented_frames,
            color_generation: surface
                .color
                .map_or(0, |(_, generation)| generation),
            hdr: surface.color.is_some_and(|(profile, _)| {
                profile.mode == MpvVulkanOutputMode::ScRgb
            }),
            reference_white_nits: surface
                .color
                .map_or(80, |(profile, _)| profile.reference_white_nits),
            peak_nits: surface
                .color
                .map_or(80, |(profile, _)| profile.target_peak_nits),
        }));
    }

    fn frame_plan(
        view_format: wgpu::TextureFormat,
        load_op: GpuHostLoadOp,
    ) -> GpuHostFramePlan {
        // A matching sRGB view performs linear blending in the attachment.
        // In particular, avoid allocating and sampling another full-size UI
        // texture on every AppKit resize. FP16 still needs the white transform.
        if !cfg!(target_os = "linux") && view_format == SDR_UI_FORMAT {
            return GpuHostFramePlan::direct(load_op);
        }
        GpuHostFramePlan::sdr_overlay(load_op)
    }

    fn lock_queue_for_iced(&mut self) {
        if !self.queue_locked_for_iced {
            self.graph.queue_gate.acquire();
            self.queue_locked_for_iced = true;
        }
    }

    fn unlock_queue_for_iced(&mut self) {
        if self.queue_locked_for_iced {
            self.graph.queue_gate.release();
            self.queue_locked_for_iced = false;
        }
    }

    fn cleanup_surface(&mut self, surface_id: u64) {
        self.unlock_queue_for_iced();
        self.pending_swaps.remove(&surface_id);

        let had_resources = self
            .surfaces
            .get(&surface_id)
            .is_some_and(|surface| !surface.bridge_commands.is_empty());
        if !had_resources {
            if let Err(error) = self.broker.unregister_surface(surface_id) {
                self.record_host_failure(format!(
                    "could not unregister libmpv targets for surface {surface_id}: {error}"
                ));
            }
            self.surfaces.remove(&surface_id);
            return;
        }

        if let Err(error) = self.graph.wait_idle_impl() {
            self.record_host_failure(format!(
                "could not idle Vulkan before releasing surface {surface_id}: {error}"
            ));
        }
        if let Err(error) = self.broker.unregister_surface(surface_id) {
            self.record_host_failure(format!(
                "could not unregister libmpv targets for surface {surface_id}: {error}"
            ));
        }

        if let Some(surface) = self.surfaces.remove(&surface_id) {
            let generation = surface.id;
            let image_count = surface.bridge_commands.len();
            let presented_frames = surface.presented_frames;
            log::info!(
                "Ferrex Vulkan swapchain generation retired: surface={surface_id}, \
                 generation={generation}, distinct_images={image_count}, \
                 presented_frames={presented_frames}"
            );
            if let Err(error) = self
                .graph
                .free_bridge_commands(surface.bridge_commands.into_values())
            {
                self.record_host_failure(format!(
                    "could not release Vulkan bridge commands for surface {surface_id}: {error}"
                ));
            }
        }
    }

    fn record_host_failure(&self, message: impl Into<String>) {
        let message = message.into();
        log::error!("Ferrex Vulkan composition failed: {message}");
        self.broker.record_host_failure(message);
    }

    fn clear_after_failure(
        &mut self,
        surface_id: u64,
        view_format: wgpu::TextureFormat,
        error: impl fmt::Display,
    ) -> GpuHostFramePlan {
        self.unlock_queue_for_iced();
        self.pending_swaps.remove(&surface_id);
        self.record_host_failure(error.to_string());
        if let Err(wait_error) = self.graph.wait_idle_impl() {
            self.record_host_failure(format!(
                "could not idle the Vulkan graph after frame failure: {wait_error}"
            ));
        }
        self.lock_queue_for_iced();
        Self::frame_plan(view_format, GpuHostLoadOp::Clear)
    }

    fn render_primary_frame(
        &mut self,
        frame: GpuHostFrame<'_>,
    ) -> Result<GpuHostFramePlan, MpvVulkanCompositorError> {
        let surface_id = frame.surface_id.get();
        let placement = Placement::for_frame(&frame);
        let surface_format = frame.texture.format();
        self.next_timeline_value =
            self.next_timeline_value.checked_add(1).ok_or_else(|| {
                MpvVulkanCompositorError::device(
                    "Vulkan frame timeline value space is exhausted",
                )
            })?;
        let timeline_value = self.next_timeline_value;

        let intermediate = match placement {
            Placement::Inset(_, size) => Some(self.picture_target(
                surface_id,
                size,
                surface_format.remove_srgb_suffix(),
                false,
            )?),
            // Even without a picture, consume and acknowledge frames to
            // keep mpv's clock moving, without writing to the window.
            Placement::Hidden => Some(self.picture_target(
                surface_id,
                wgpu::Extent3d {
                    width: 96,
                    height: 54,
                    depth_or_array_layers: 1,
                },
                surface_format.remove_srgb_suffix(),
                true,
            )?),
            #[cfg(not(target_os = "linux"))]
            Placement::Full if surface_format.is_srgb() => {
                let key = vulkan_image(frame.texture)?.as_raw();
                let generation =
                    self.surfaces.get_mut(&surface_id).ok_or_else(|| {
                        MpvVulkanCompositorError::device(
                            "missing surface generation",
                        )
                    })?;
                Some(generation.unorm_targets.entry(key).or_insert_with(|| {
                self.graph._device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("Ferrex UNORM video for native sRGB presentation"),
                    size: frame.texture.size(),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: surface_format.remove_srgb_suffix(),
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
            }).clone())
            }
            Placement::Full => None,
        };
        let texture = intermediate.as_ref().unwrap_or(frame.texture);
        let raw_image =
            self.graph.submit_host_prepass(texture, timeline_value)?;
        let size = texture.size();
        // wgpu ends submissions to WSI images in PRESENT. A private
        // render-attachment stays in COLOR_ATTACHMENT_OPTIMAL. Return the
        // same layout for wgpu's next transition in either case.
        let layout = if intermediate.is_some() {
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL
        } else {
            vk::ImageLayout::PRESENT_SRC_KHR
        };
        let target = MpvVulkanTarget {
            image: raw_image,
            format: texture_format_to_vulkan(texture.format())?,
            extent: vk::Extent2D {
                width: size.width,
                height: size.height,
            },
            usage: texture_usage_to_vulkan(texture.usage()),
            current_layout: layout,
            final_layout: layout,
            current_queue_family: vk::QUEUE_FAMILY_IGNORED,
            final_queue_family: vk::QUEUE_FAMILY_IGNORED,
            wait_semaphore: self.graph.native.host_to_mpv_semaphore,
            wait_value: timeline_value,
            signal_semaphore: self.graph.native.mpv_to_wgpu_semaphore,
            signal_value: timeline_value,
        };

        // SAFETY: the target image and its immutable metadata come from
        // wgpu's Vulkan HAL guard. Both timeline semaphores and the imported
        // device remain owned by `graph`, and the image remains live until the
        // surface lifecycle callback synchronously unregisters it.
        let Some(rendered) = (unsafe {
            self.broker.render_for_presentation(surface_id, target)
        })?
        else {
            self.lock_queue_for_iced();
            return Ok(Self::frame_plan(
                frame.view_format,
                GpuHostLoadOp::Clear,
            ));
        };

        let (command, new_image, generation, image_count) = {
            let surface = self.surfaces.get_mut(&surface_id).ok_or_else(|| {
                MpvVulkanCompositorError::device(format!(
                    "surface {surface_id} has no active swapchain generation"
                ))
            })?;
            if let Some(command) =
                surface.bridge_commands.get(&raw_image.as_raw()).copied()
            {
                (command, false, surface.id, surface.bridge_commands.len())
            } else {
                let command = self.graph.create_bridge_command()?;
                surface.bridge_commands.insert(raw_image.as_raw(), command);
                (command, true, surface.id, surface.bridge_commands.len())
            }
        };
        if new_image {
            log::info!(
                "Ferrex Vulkan swapchain image acquired: surface={surface_id}, \
                 generation={generation}, image=0x{:x}, distinct_images={image_count}",
                raw_image.as_raw(),
            );
            if image_count == 2 {
                log::info!(
                    "Ferrex Vulkan rotating swapchain verified: surface={surface_id}, \
                     generation={generation}, distinct_images={image_count}"
                );
            }
        }
        self.publish_primary_surface_telemetry(surface_id);

        self.lock_queue_for_iced();
        if let Err(error) =
            self.graph.submit_mpv_bridge_locked(command, timeline_value)
        {
            self.unlock_queue_for_iced();
            return Err(error);
        }
        // After native rendering and before the player draws any controls.
        // The prepass has cleared the entire target, including the bars.
        let still = rendered.still.and_then(|request| {
            self.stills.capture(
                &self.graph._device,
                &self.graph._queue,
                texture,
                request,
            )
        });
        if let Placement::Inset(origin, _) = placement {
            self.copy_picture(texture, frame.texture, origin);
        }
        #[cfg(not(target_os = "linux"))]
        if let Some(source) = intermediate
            && placement == Placement::Full
        {
            // This copy runs behind the same timeline wait as Iced. The
            // destination is fully initialized before the overlay loads it.
            let mut encoder = self.graph._device.create_command_encoder(
                &wgpu::CommandEncoderDescriptor {
                    label: Some("Ferrex native sRGB video copy"),
                },
            );
            encoder.copy_texture_to_texture(
                source.as_image_copy(),
                frame.texture.as_image_copy(),
                size,
            );
            self.graph._queue.submit([encoder.finish()]);
        }
        self.pending_swaps
            .insert(surface_id, (rendered.ticket, still));
        super::smoke_harness::picture::rendered(match placement {
            Placement::Full => 0,
            Placement::Inset(..) => 1,
            Placement::Hidden => 2,
        });

        Ok(match placement {
            Placement::Full => {
                Self::frame_plan(frame.view_format, GpuHostLoadOp::Load)
            }
            // UI is drawn to its own layer so only the inset exposes video.
            Placement::Inset(..) => {
                GpuHostFramePlan::sdr_overlay(GpuHostLoadOp::Load)
            }
            Placement::Hidden => {
                Self::frame_plan(frame.view_format, GpuHostLoadOp::Clear)
            }
        })
    }
}

impl VulkanCompositingHost {
    fn before_surface_reconfigure(
        &mut self,
        surface: GpuHostSurfaceReconfigure<'_>,
    ) {
        let surface_id = surface.surface_id.get();
        if self.primary_surface.is_none() {
            self.primary_surface = Some(surface_id);
        }
        if surface.previous.is_some() || self.surfaces.contains_key(&surface_id)
        {
            self.cleanup_surface(surface_id);
        }
        self.next_surface_generation =
            self.next_surface_generation.saturating_add(1);
        let generation = self.next_surface_generation;
        log::info!(
            "Ferrex Vulkan swapchain generation configured: surface={surface_id}, \
             generation={generation}, previous={}x{} {:?}, next={}x{} {:?}",
            surface.previous.map_or(0, |config| config.width),
            surface.previous.map_or(0, |config| config.height),
            surface.previous.map(|config| config.format),
            surface.next.width,
            surface.next.height,
            surface.next.format,
        );
        self.surfaces.insert(
            surface_id,
            SurfaceGeneration {
                id: generation,
                extent: [surface.next.width, surface.next.height],
                bridge_commands: HashMap::new(),
                #[cfg(not(target_os = "linux"))]
                unorm_targets: HashMap::new(),
                picture: None,
                hidden: None,
                presented_frames: 0,
                color: None,
            },
        );
        self.publish_primary_surface_telemetry(surface_id);
    }

    fn surface_dropped(&mut self, surface: GpuHostSurfaceDrop) {
        let surface_id = surface.surface_id.get();
        self.cleanup_surface(surface_id);
        match update_primary_after_surface_drop(
            &mut self.primary_surface,
            surface_id,
            &self.surfaces,
        ) {
            PrimarySurfaceDropOutcome::Unchanged => {}
            PrimarySurfaceDropOutcome::Cleared => {
                replace_primary_surface_telemetry(None);
            }
            PrimarySurfaceDropOutcome::Promoted(replacement) => {
                // Each surviving surface retains its own feedback and policy.
                replace_primary_surface_telemetry(None);
                self.publish_primary_surface_telemetry(replacement);
                self.graph._shell.request_redraw();
                log::info!(
                    "Ferrex Vulkan GPU host promoted configured surface \
                     {replacement} after primary surface {surface_id} was dropped"
                );
            }
        }
    }

    fn before_iced(
        &mut self,
        frame: GpuHostFrame<'_>,
    ) -> Result<GpuHostFramePlan, GpuHostError> {
        self.unlock_queue_for_iced();
        let surface_id = frame.surface_id.get();
        if self.primary_surface != Some(surface_id) || !self.native_output_ready
        {
            self.lock_queue_for_iced();
            return Ok(Self::frame_plan(
                frame.view_format,
                GpuHostLoadOp::Clear,
            ));
        }

        if !self.logged_first_frame {
            self.logged_first_frame = true;

            // SAFETY: the texture belongs to the hosted Vulkan device and the
            // HAL guard is dropped before this callback returns. Only the
            // numeric image handle is logged; it is not retained or accessed.
            let image = unsafe {
                frame
                    .texture
                    .as_hal::<Vulkan>()
                    .map(|texture| texture.raw_handle())
            };
            let size = frame.viewport.physical_size();

            if let Some(image) = image {
                log::info!(
                    "Ferrex Vulkan GPU host observed first acquired frame: \
                     surface={}, image=0x{:x}, size={}x{}, format={:?}, \
                     instance=0x{:x}, physical_device=0x{:x}, \
                     device=0x{:x}, queue=0x{:x}",
                    frame.surface_id.get(),
                    image.as_raw(),
                    size.width,
                    size.height,
                    frame.texture.format(),
                    self.graph.raw.instance.as_raw(),
                    self.graph.raw.physical_device.as_raw(),
                    self.graph.raw.device.as_raw(),
                    self.graph.raw.queue.as_raw(),
                );
            } else {
                log::warn!(
                    "Ferrex Vulkan GPU host could not inspect the first acquired \
                     frame for surface {}",
                    frame.surface_id.get()
                );
            }
        }

        Ok(match self.render_primary_frame(frame) {
            Ok(plan) => plan,
            Err(error) => {
                self.clear_after_failure(surface_id, frame.view_format, error)
            }
        })
    }

    fn after_present(&mut self, frame: GpuHostPresentedFrame) {
        self.unlock_queue_for_iced();
        let surface_id = frame.surface_id.get();
        if let Some((ticket, still)) = self.pending_swaps.remove(&surface_id) {
            if let Err(error) = self.broker.report_swap(ticket) {
                self.record_host_failure(format!(
                    "could not report swap for surface {surface_id}: {error}"
                ));
                return;
            }
            if let Some(still) = still {
                still.presented();
            }
        }
        if let Some(surface) = self.surfaces.get_mut(&surface_id) {
            surface.presented_frames =
                surface.presented_frames.saturating_add(1);
            if surface.presented_frames == 1
                || surface.presented_frames.is_multiple_of(120)
            {
                log::info!(
                    "Ferrex Vulkan composited presentation progress: \
                         surface={surface_id}, generation={}, presented_frames={}, \
                         distinct_images={}",
                    surface.id,
                    surface.presented_frames,
                    surface.bridge_commands.len(),
                );
            }
        }
        self.publish_primary_surface_telemetry(surface_id);
    }

    fn shutdown(&mut self) {
        self.unlock_queue_for_iced();
        let surface_ids = self.surfaces.keys().copied().collect::<Vec<_>>();
        for surface_id in surface_ids {
            self.cleanup_surface(surface_id);
        }
        if let Err(error) = self.graph.wait_idle_impl() {
            self.record_host_failure(format!(
                "could not idle hosted Vulkan device during shutdown: {error}"
            ));
        }
        self.primary_surface = None;
        replace_primary_surface_telemetry(None);
        self.device_lease.take();
    }
}

impl Drop for VulkanCompositingHost {
    fn drop(&mut self) {
        // `SharedGpuHost::drop` normally calls shutdown first. This is a final
        // ownership backstop for partial compositor construction/teardown.
        replace_primary_surface_telemetry(None);
    }
}

struct OwnedVulkanGraph {
    raw: RawVulkanGraph,
    color_profile:
        Mutex<(MpvVulkanSurfaceColorProfile, MpvVulkanOutputProfile)>,
    queue_gate: QueueGate,
    extension_pointers: ExtensionPointerStorage,
    feature_chain: MpvFeatureChain,
    native: NativeVulkanResources,
    #[cfg(target_os = "linux")]
    drm_render_node: DrmRenderNode,
    _shell: Shell,
    _queue: wgpu::Queue,
    _device: wgpu::Device,
    _adapter: wgpu::Adapter,
    _instance: wgpu::Instance,
}

impl OwnedVulkanGraph {
    #[allow(clippy::too_many_arguments)]
    fn capture(
        instance: &wgpu::Instance,
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shell: &Shell,
        surface_format: wgpu::TextureFormat,
        created_queue_counts: &[(u32, u32)],
        surface_color_profile: MpvVulkanSurfaceColorProfile,
        output_profile: MpvVulkanOutputProfile,
    ) -> Result<Self, GpuHostError> {
        // SAFETY: all public handles belong to the adopted Vulkan ownership
        // graph. Guards remain local, and only copyable native handles and
        // static extension-name references escape this block.
        let (raw, _ash_instance, ash_device) = unsafe {
            let hal_instance =
                instance.as_hal::<Vulkan>().ok_or_else(|| {
                    GpuHostError::new("hosted instance is not Vulkan")
                })?;
            let hal_adapter = adapter.as_hal::<Vulkan>().ok_or_else(|| {
                GpuHostError::new("hosted adapter is not Vulkan")
            })?;
            let hal_device = device.as_hal::<Vulkan>().ok_or_else(|| {
                GpuHostError::new("hosted device is not Vulkan")
            })?;
            let hal_queue = queue.as_hal::<Vulkan>().ok_or_else(|| {
                GpuHostError::new("hosted queue is not Vulkan")
            })?;

            let queue_family_index = hal_device.queue_family_index();
            let queue_index = hal_device.queue_index();
            let queue_count = created_queue_counts
                .iter()
                .find_map(|&(family, count)| {
                    (family == queue_family_index).then_some(count)
                })
                .ok_or_else(|| {
                    GpuHostError::new(
                        "Vulkan device callback did not describe the adopted queue family",
                    )
                })?;
            if queue_count <= queue_index {
                return Err(GpuHostError::new(format!(
                    "adopted Vulkan queue index {queue_index} exceeds created queue count {queue_count}"
                )));
            }

            let shared_instance = hal_instance.shared_instance();
            let raw = RawVulkanGraph {
                instance: shared_instance.raw_instance().handle(),
                physical_device: hal_adapter.raw_physical_device(),
                device: hal_device.raw_device().handle(),
                queue: hal_queue.as_raw(),
                #[cfg(target_os = "linux")]
                instance_api_version: shared_instance.instance_api_version(),
                #[cfg(target_os = "macos")]
                instance_api_version: super::moltenvk::INSTANCE_API,
                #[cfg(target_os = "windows")]
                instance_api_version: super::windows_vulkan::INSTANCE_API,
                _get_instance_proc_addr: shared_instance
                    .entry()
                    .static_fn()
                    .get_instance_proc_addr,
                queue_family_index,
                queue_index,
                queue_count,
                enabled_extensions: hal_device
                    .enabled_device_extensions()
                    .to_vec(),
                surface_format,
            };
            (
                raw,
                shared_instance.raw_instance().clone(),
                hal_device.raw_device().clone(),
            )
        };

        if raw.instance.is_null()
            || raw.physical_device.is_null()
            || raw.device.is_null()
            || raw.queue.is_null()
        {
            return Err(GpuHostError::new(
                "wgpu exposed a null handle in the hosted Vulkan ownership graph",
            ));
        }

        #[cfg(target_os = "linux")]
        let drm_render_node =
            open_matching_drm_render_node(&_ash_instance, raw.physical_device)
                .map_err(GpuHostError::new)?;
        let extension_pointers =
            ExtensionPointerStorage::new(&raw.enabled_extensions)?;
        let feature_chain = MpvFeatureChain::new();
        let native =
            NativeVulkanResources::create(ash_device, raw.queue_family_index)?;

        Ok(Self {
            raw,
            color_profile: Mutex::new((surface_color_profile, output_profile)),
            queue_gate: QueueGate::default(),
            extension_pointers,
            feature_chain,
            native,
            #[cfg(target_os = "linux")]
            drm_render_node,
            _shell: shell.clone(),
            _queue: queue.clone(),
            _device: device.clone(),
            _adapter: adapter.clone(),
            _instance: instance.clone(),
        })
    }

    fn submit_host_prepass(
        &self,
        texture: &wgpu::Texture,
        timeline_value: u64,
    ) -> Result<vk::Image, MpvVulkanCompositorError> {
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self._device.create_command_encoder(
            &wgpu::CommandEncoderDescriptor {
                label: Some("Ferrex host-to-mpv Vulkan pre-pass"),
            },
        );
        {
            let _pass =
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Ferrex host-to-mpv image-layout handoff"),
                    color_attachments: &[Some(
                        wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        },
                    )],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
        }

        let raw_image = vulkan_image(texture)?;

        let _queue_guard = self.queue_gate.guard();
        let hal_queue =
            unsafe { self._queue.as_hal::<Vulkan>() }.ok_or_else(|| {
                MpvVulkanCompositorError::device(
                    "wgpu did not expose its Vulkan queue for host handoff",
                )
            })?;
        hal_queue.add_signal_semaphore(
            self.native.host_to_mpv_semaphore,
            Some(timeline_value),
        );
        drop(hal_queue);
        self._queue.submit([encoder.finish()]);
        Ok(raw_image)
    }

    fn create_bridge_command(
        &self,
    ) -> Result<vk::CommandBuffer, MpvVulkanCompositorError> {
        let _queue_guard = self.queue_gate.guard();
        let allocate = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.native.bridge_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command =
            unsafe { self.native.device.allocate_command_buffers(&allocate) }
                .map_err(|error| {
                MpvVulkanCompositorError::device(format!(
                    "could not allocate mpv-to-wgpu bridge command: {error:?}"
                ))
            })?[0];
        let record = (|| {
            let begin = vk::CommandBufferBeginInfo::default();
            unsafe { self.native.device.begin_command_buffer(command, &begin) }
                .map_err(|error| {
                    MpvVulkanCompositorError::device(format!(
                        "could not begin mpv-to-wgpu bridge command: {error:?}"
                    ))
                })?;
            let barrier = vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
                .dst_access_mask(
                    vk::AccessFlags::MEMORY_READ
                        | vk::AccessFlags::MEMORY_WRITE,
                );
            unsafe {
                self.native.device.cmd_pipeline_barrier(
                    command,
                    vk::PipelineStageFlags::ALL_COMMANDS,
                    vk::PipelineStageFlags::ALL_COMMANDS,
                    vk::DependencyFlags::empty(),
                    &[barrier],
                    &[],
                    &[],
                );
                self.native.device.end_command_buffer(command)
            }
            .map_err(|error| {
                MpvVulkanCompositorError::device(format!(
                    "could not finish mpv-to-wgpu bridge command: {error:?}"
                ))
            })
        })();
        if let Err(error) = record {
            unsafe {
                self.native
                    .device
                    .free_command_buffers(self.native.bridge_pool, &[command]);
            }
            return Err(error);
        }
        Ok(command)
    }

    fn submit_mpv_bridge_locked(
        &self,
        command: vk::CommandBuffer,
        timeline_value: u64,
    ) -> Result<(), MpvVulkanCompositorError> {
        let wait_semaphores = [self.native.mpv_to_wgpu_semaphore];
        let wait_values = [timeline_value];
        let wait_stages = [vk::PipelineStageFlags::ALL_COMMANDS];
        let command_buffers = [command];
        let mut timeline = vk::TimelineSemaphoreSubmitInfo::default()
            .wait_semaphore_values(&wait_values);
        let submit = vk::SubmitInfo::default()
            .wait_semaphores(&wait_semaphores)
            .wait_dst_stage_mask(&wait_stages)
            .command_buffers(&command_buffers)
            .push_next(&mut timeline);
        unsafe {
            self.native.device.queue_submit(
                self.raw.queue,
                &[submit],
                vk::Fence::null(),
            )
        }
        .map_err(|error| {
            MpvVulkanCompositorError::device(format!(
                "raw Vulkan mpv-to-wgpu bridge submit failed: {error:?}"
            ))
        })
    }

    fn free_bridge_commands(
        &self,
        commands: impl IntoIterator<Item = vk::CommandBuffer>,
    ) -> Result<(), MpvVulkanCompositorError> {
        let commands = commands.into_iter().collect::<Vec<_>>();
        if commands.is_empty() {
            return Ok(());
        }
        self.wait_idle_impl()?;
        let _queue_guard = self.queue_gate.guard();
        unsafe {
            self.native
                .device
                .free_command_buffers(self.native.bridge_pool, &commands);
        }
        Ok(())
    }

    fn wait_idle_impl(&self) -> Result<(), MpvVulkanCompositorError> {
        let _queue_guard = self.queue_gate.guard();
        unsafe { self.native.device.device_wait_idle() }.map_err(|error| {
            MpvVulkanCompositorError::device(format!(
                "vkDeviceWaitIdle failed: {error:?}"
            ))
        })
    }
}

struct RawVulkanGraph {
    instance: vk::Instance,
    physical_device: vk::PhysicalDevice,
    device: vk::Device,
    queue: vk::Queue,
    instance_api_version: u32,
    _get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr,
    queue_family_index: u32,
    queue_index: u32,
    queue_count: u32,
    enabled_extensions: Vec<&'static CStr>,
    surface_format: wgpu::TextureFormat,
}

struct NativeVulkanResources {
    device: ash::Device,
    host_to_mpv_semaphore: vk::Semaphore,
    mpv_to_wgpu_semaphore: vk::Semaphore,
    bridge_pool: vk::CommandPool,
}

impl NativeVulkanResources {
    fn create(
        device: ash::Device,
        queue_family_index: u32,
    ) -> Result<Self, GpuHostError> {
        let mut host_timeline = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(0);
        let host_info =
            vk::SemaphoreCreateInfo::default().push_next(&mut host_timeline);
        let host_to_mpv_semaphore =
            unsafe { device.create_semaphore(&host_info, None) }.map_err(
                |error| {
                    host_error(
                        "could not create host-to-mpv timeline semaphore",
                        error,
                    )
                },
            )?;

        let mut mpv_timeline = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(0);
        let mpv_info =
            vk::SemaphoreCreateInfo::default().push_next(&mut mpv_timeline);
        let mpv_to_wgpu_semaphore =
            match unsafe { device.create_semaphore(&mpv_info, None) } {
                Ok(semaphore) => semaphore,
                Err(error) => {
                    unsafe {
                        device.destroy_semaphore(host_to_mpv_semaphore, None)
                    };
                    return Err(host_error(
                        "could not create mpv-to-wgpu timeline semaphore",
                        error,
                    ));
                }
            };

        let pool_info = vk::CommandPoolCreateInfo::default()
            .flags(vk::CommandPoolCreateFlags::TRANSIENT)
            .queue_family_index(queue_family_index);
        let bridge_pool =
            match unsafe { device.create_command_pool(&pool_info, None) } {
                Ok(pool) => pool,
                Err(error) => {
                    unsafe {
                        device.destroy_semaphore(mpv_to_wgpu_semaphore, None);
                        device.destroy_semaphore(host_to_mpv_semaphore, None);
                    }
                    return Err(host_error(
                        "could not create mpv-to-wgpu bridge command pool",
                        error,
                    ));
                }
            };

        Ok(Self {
            device,
            host_to_mpv_semaphore,
            mpv_to_wgpu_semaphore,
            bridge_pool,
        })
    }
}

impl Drop for NativeVulkanResources {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_command_pool(self.bridge_pool, None);
            self.device
                .destroy_semaphore(self.mpv_to_wgpu_semaphore, None);
            self.device
                .destroy_semaphore(self.host_to_mpv_semaphore, None);
        }
    }
}

#[derive(Default)]
struct QueueGate {
    locked: Mutex<bool>,
    available: Condvar,
}

impl QueueGate {
    fn acquire(&self) {
        let mut locked = self
            .locked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *locked {
            locked = self
                .available
                .wait(locked)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *locked = true;
    }

    fn release(&self) {
        let mut locked = self
            .locked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !*locked {
            return;
        }
        *locked = false;
        self.available.notify_one();
    }

    fn guard(&self) -> QueueGateGuard<'_> {
        self.acquire();
        QueueGateGuard { gate: self }
    }
}

struct QueueGateGuard<'a> {
    gate: &'a QueueGate,
}

impl Drop for QueueGateGuard<'_> {
    fn drop(&mut self) {
        self.gate.release();
    }
}

unsafe extern "C" fn lock_imported_queue(
    context: *mut c_void,
    _family_index: u32,
    _queue_index: u32,
) {
    if let Some(gate) = unsafe { (context as *const QueueGate).as_ref() } {
        gate.acquire();
    }
}

unsafe extern "C" fn unlock_imported_queue(
    context: *mut c_void,
    _family_index: u32,
    _queue_index: u32,
) {
    if let Some(gate) = unsafe { (context as *const QueueGate).as_ref() } {
        gate.release();
    }
}

struct ExtensionPointerStorage {
    pointers: Box<[*const c_char]>,
}

impl ExtensionPointerStorage {
    fn new(extensions: &[&'static CStr]) -> Result<Self, GpuHostError> {
        let _: u32 = extensions.len().try_into().map_err(|_| {
            GpuHostError::new(
                "enabled Vulkan extension count exceeds the libmpv ABI",
            )
        })?;
        Ok(Self {
            pointers: extensions
                .iter()
                .map(|extension| extension.as_ptr())
                .collect(),
        })
    }
}

// SAFETY: every pointer refers to a process-static Vulkan extension name.
unsafe impl Send for ExtensionPointerStorage {}
// SAFETY: the boxed pointer list is immutable after construction.
unsafe impl Sync for ExtensionPointerStorage {}

struct MpvFeatureChain {
    features2: Box<vk::PhysicalDeviceFeatures2<'static>>,
    _vulkan12: Box<vk::PhysicalDeviceVulkan12Features<'static>>,
    _synchronization2: Box<vk::PhysicalDeviceSynchronization2Features<'static>>,
}

impl MpvFeatureChain {
    fn new() -> Self {
        let mut vulkan12 = Box::new(
            vk::PhysicalDeviceVulkan12Features::default()
                .host_query_reset(true)
                .timeline_semaphore(true),
        );
        let mut synchronization2 = Box::new(
            vk::PhysicalDeviceSynchronization2Features::default()
                .synchronization2(true),
        );
        vulkan12.p_next = ptr::from_mut(synchronization2.as_mut()).cast();
        let mut features2 = Box::new(vk::PhysicalDeviceFeatures2::default());
        features2.p_next = ptr::from_mut(vulkan12.as_mut()).cast();
        Self {
            features2,
            _vulkan12: vulkan12,
            _synchronization2: synchronization2,
        }
    }

    fn as_ptr(&self) -> *const c_void {
        ptr::from_ref(self.features2.as_ref()).cast()
    }
}

// SAFETY: the chain is fixed after construction and only read by libmpv.
unsafe impl Send for MpvFeatureChain {}
// SAFETY: every allocation in the feature chain remains stable and immutable
// for the graph lifetime.
unsafe impl Sync for MpvFeatureChain {}

#[cfg(target_os = "linux")]
struct DrmRenderNode {
    path: PathBuf,
    file: File,
    major: u32,
    minor: u32,
}

impl MpvVulkanCompositorDevice for OwnedVulkanGraph {
    fn surface_color_profile(&self) -> MpvVulkanSurfaceColorProfile {
        self.color_profile
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0
    }

    fn output_profile(&self) -> MpvVulkanOutputProfile {
        self.color_profile
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .1
    }

    fn render_startup(
        &self,
        frame_notifier: SyncSender<()>,
    ) -> Result<MpvVulkanRenderStartup, MpvVulkanCompositorError> {
        let extension_count =
            self.extension_pointers.pointers.len().try_into().map_err(
                |_| {
                    MpvVulkanCompositorError::device(
                        "enabled Vulkan extension count exceeds the libmpv ABI",
                    )
                },
            )?;
        let init = MpvVulkanInitParams {
            instance: self.raw.instance,
            api_version: self.raw.instance_api_version,
            physical_device: self.raw.physical_device,
            device: self.raw.device,
            get_instance_proc_addr: Some(self.raw._get_instance_proc_addr),
            graphics_queue: MpvVulkanQueue {
                family_index: self.raw.queue_family_index,
                queue_count: self.raw.queue_count,
            },
            compute_queue: MpvVulkanQueue {
                family_index: self.raw.queue_family_index,
                queue_count: 0,
            },
            transfer_queue: MpvVulkanQueue {
                family_index: self.raw.queue_family_index,
                queue_count: 0,
            },
            enabled_extensions: self.extension_pointers.pointers.as_ptr(),
            num_enabled_extensions: extension_count,
            enabled_features: self.feature_chain.as_ptr(),
            lock_queue: Some(lock_imported_queue),
            unlock_queue: Some(unlock_imported_queue),
            queue_ctx: ptr::from_ref(&self.queue_gate).cast_mut().cast(),
        };
        #[cfg(target_os = "linux")]
        let drm = Some(MpvDrmDisplayParamsV2::render_node(
            self.drm_render_node.file.as_raw_fd(),
        ));
        #[cfg(not(target_os = "linux"))]
        let drm = None;

        // SAFETY: every pointer and native object reachable from `init` is
        // retained by this graph. The broker retains the graph through render
        // owner teardown, and the linked render table matches the linked mpv
        // control API used by the playback adapter.
        Ok(unsafe {
            MpvVulkanRenderStartup::new(MpvRenderApi::linked(), init, drm)
        }
        .with_frame_notifier(frame_notifier))
    }

    fn wait_idle(&self) -> Result<(), MpvVulkanCompositorError> {
        self.wait_idle_impl()
    }
}

#[cfg(target_os = "linux")]
fn open_matching_drm_render_node(
    instance: &ash::Instance,
    physical_device: vk::PhysicalDevice,
) -> Result<DrmRenderNode, String> {
    let (render_major, render_minor) =
        query_vulkan_drm_identity(instance, physical_device)?;
    let entries = std::fs::read_dir(DRM_RENDER_DIRECTORY).map_err(|error| {
        format!("could not inspect {DRM_RENDER_DIRECTORY}: {error}")
    })?;

    let mut candidates = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("renderD"))
        })
        .collect::<Vec<_>>();
    candidates.sort();

    for path in candidates {
        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) if metadata.file_type().is_char_device() => metadata,
            _ => continue,
        };
        let (major, minor) = linux_device_numbers(metadata.rdev());
        if (major, minor) != (render_major, render_minor) {
            continue;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| {
                format!(
                    "could not open matching DRM render node {}: {error}",
                    path.display()
                )
            })?;
        return Ok(DrmRenderNode {
            path,
            file,
            major,
            minor,
        });
    }

    Err(format!(
        "no accessible DRM render node matches Vulkan device {render_major}:{render_minor}"
    ))
}

#[cfg(target_os = "linux")]
fn query_vulkan_drm_identity(
    instance: &ash::Instance,
    physical_device: vk::PhysicalDevice,
) -> Result<(u32, u32), String> {
    let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
    let mut properties =
        vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
    unsafe {
        instance
            .get_physical_device_properties2(physical_device, &mut properties)
    };
    if drm.has_render != vk::TRUE {
        return Err(
            "Vulkan physical device exposes no DRM render-node identity".into(),
        );
    }
    let major = drm
        .render_major
        .try_into()
        .map_err(|_| "Vulkan returned a negative DRM render major")?;
    let minor = drm
        .render_minor
        .try_into()
        .map_err(|_| "Vulkan returned a negative DRM render minor")?;
    Ok((major, minor))
}

#[cfg(target_os = "linux")]
fn linux_device_numbers(device: u64) -> (u32, u32) {
    let major = ((device >> 8) & 0x0fff) | ((device >> 32) & 0xffff_f000);
    let minor = (device & 0x00ff) | ((device >> 12) & 0xffff_ff00);
    (major as u32, minor as u32)
}

fn vulkan_image(
    texture: &wgpu::Texture,
) -> Result<vk::Image, MpvVulkanCompositorError> {
    // SAFETY: the Vulkan device owns the texture throughout the handoff.
    // This returns a borrowed handle, never a new owner.
    unsafe {
        texture
            .as_hal::<Vulkan>()
            .map(|texture| texture.raw_handle())
    }
    .filter(|image| !image.is_null())
    .ok_or_else(|| {
        MpvVulkanCompositorError::device("wgpu did not expose the Vulkan image")
    })
}

fn texture_format_to_vulkan(
    format: wgpu::TextureFormat,
) -> Result<vk::Format, MpvVulkanCompositorError> {
    match format {
        wgpu::TextureFormat::Rgba16Float => Ok(vk::Format::R16G16B16A16_SFLOAT),
        wgpu::TextureFormat::Bgra8Unorm => Ok(vk::Format::B8G8R8A8_UNORM),
        wgpu::TextureFormat::Rgba8Unorm => Ok(vk::Format::R8G8B8A8_UNORM),
        unsupported => Err(MpvVulkanCompositorError::device(format!(
            "surface format {unsupported:?} has no reviewed libmpv Vulkan mapping"
        ))),
    }
}

fn texture_usage_to_vulkan(usage: wgpu::TextureUsages) -> vk::ImageUsageFlags {
    let mut flags = vk::ImageUsageFlags::empty();
    if usage.contains(wgpu::TextureUsages::RENDER_ATTACHMENT) {
        flags |= vk::ImageUsageFlags::COLOR_ATTACHMENT;
    }
    if usage.contains(wgpu::TextureUsages::COPY_SRC) {
        flags |= vk::ImageUsageFlags::TRANSFER_SRC;
    }
    if usage.contains(wgpu::TextureUsages::COPY_DST) {
        flags |= vk::ImageUsageFlags::TRANSFER_DST;
    }
    if usage.contains(wgpu::TextureUsages::TEXTURE_BINDING) {
        flags |= vk::ImageUsageFlags::SAMPLED;
    }
    if usage.contains(wgpu::TextureUsages::STORAGE_BINDING) {
        flags |= vk::ImageUsageFlags::STORAGE;
    }
    flags
}

enum VulkanHostSupport {
    Supported {
        adapter: wgpu::AdapterInfo,
        imports: Vec<&'static CStr>,
    },
    Unsupported(String),
}

fn inspect_vulkan_host_support(
    instance: &wgpu::Instance,
    adapter: &wgpu::Adapter,
) -> Result<VulkanHostSupport, GpuHostError> {
    let adapter_info = adapter.get_info();
    if let Some(reason) = unsupported_adapter_reason(&adapter_info) {
        return Ok(VulkanHostSupport::Unsupported(reason));
    }

    // SAFETY: the guard is used only to confirm that the public instance has
    // the Vulkan backend required by the host. It is dropped immediately.
    if unsafe { instance.as_hal::<Vulkan>() }.is_none() {
        return Ok(VulkanHostSupport::Unsupported(
            "the selected instance exposes no Vulkan HAL handle".into(),
        ));
    }

    // SAFETY: the adapter backend was checked above. The guard remains local,
    // and no native resource borrowed from it escapes this function.
    let Some(hal_adapter) = (unsafe { adapter.as_hal::<Vulkan>() }) else {
        return Ok(VulkanHostSupport::Unsupported(
            "the selected adapter exposes no Vulkan HAL handle".into(),
        ));
    };

    let shared_instance = hal_adapter.shared_instance();
    let instance_api_version = shared_instance.instance_api_version();
    if instance_api_version < REQUIRED_VULKAN_VERSION {
        return Ok(VulkanHostSupport::Unsupported(format!(
            "Vulkan instance API {}.{} is below the required {}.{}",
            vk::api_version_major(instance_api_version),
            vk::api_version_minor(instance_api_version),
            vk::api_version_major(REQUIRED_VULKAN_VERSION),
            vk::api_version_minor(REQUIRED_VULKAN_VERSION)
        )));
    }

    let raw_instance = shared_instance.raw_instance();
    let physical_device = hal_adapter.raw_physical_device();

    // SAFETY: `physical_device` belongs to `raw_instance`, and both remain
    // borrowed from the live adapter guard.
    let physical_properties =
        unsafe { raw_instance.get_physical_device_properties(physical_device) };
    if physical_properties.api_version < REQUIRED_VULKAN_VERSION {
        return Ok(VulkanHostSupport::Unsupported(format!(
            "Vulkan physical-device API {}.{} is below the required {}.{}",
            vk::api_version_major(physical_properties.api_version),
            vk::api_version_minor(physical_properties.api_version),
            vk::api_version_major(REQUIRED_VULKAN_VERSION),
            vk::api_version_minor(REQUIRED_VULKAN_VERSION)
        )));
    }

    // SAFETY: the physical device belongs to the borrowed instance.
    let supported_extensions = unsafe {
        raw_instance.enumerate_device_extension_properties(physical_device)
    }
    .map_err(|error| {
        host_error("could not enumerate Vulkan device extensions", error)
    })?;

    #[cfg(target_os = "linux")]
    let imports = IMPORT_EXTENSIONS.to_vec();
    #[cfg(target_os = "macos")]
    let imports = {
        let mut driver = vk::PhysicalDeviceDriverProperties::default();
        let mut properties =
            vk::PhysicalDeviceProperties2::default().push_next(&mut driver);
        // SAFETY: driver properties are core in Vulkan 1.2. The live adapter
        // owns the physical device and the driver node is borrowed for this call.
        unsafe {
            raw_instance.get_physical_device_properties2(
                physical_device,
                &mut properties,
            )
        };
        if driver.driver_id != vk::DriverId::MOLTENVK {
            return Ok(VulkanHostSupport::Unsupported(format!(
                "Vulkan playback on macOS requires MoltenVK, found {:?}",
                driver.driver_id
            )));
        }
        super::moltenvk::device_imports(
            physical_properties.api_version,
            &supported_extensions,
        )
    };
    #[cfg(target_os = "windows")]
    let imports: Vec<&'static CStr> = {
        let mut driver = vk::PhysicalDeviceDriverProperties::default();
        let mut properties =
            vk::PhysicalDeviceProperties2::default().push_next(&mut driver);
        // SAFETY: driver properties are core in Vulkan 1.2. The live adapter
        // owns the physical device and the driver node is borrowed for this call.
        unsafe {
            raw_instance.get_physical_device_properties2(
                physical_device,
                &mut properties,
            )
        };
        if let Err(reason) =
            super::windows_vulkan::driver_gate(driver.driver_id)
        {
            return Ok(VulkanHostSupport::Unsupported(reason));
        }
        log::info!(
            "FERREX_VULKAN event=windows_device name={:?} driver={:?} driver_info={:?} device_type={:?}",
            adapter_info.name,
            driver.driver_id,
            adapter_info.driver_info,
            adapter_info.device_type,
        );
        Vec::new()
    };
    for &required in &imports {
        if !extension_properties_contain(&supported_extensions, required) {
            return Ok(VulkanHostSupport::Unsupported(format!(
                "Vulkan device lacks required import extension {}",
                required.to_string_lossy()
            )));
        }
    }
    #[cfg(target_os = "linux")]
    if !extension_properties_contain(
        &supported_extensions,
        ext::physical_device_drm::NAME,
    ) {
        return Ok(VulkanHostSupport::Unsupported(
            "Vulkan device lacks VK_EXT_physical_device_drm".into(),
        ));
    }
    #[cfg(target_os = "linux")]
    if let Err(reason) =
        open_matching_drm_render_node(raw_instance, physical_device)
    {
        return Ok(VulkanHostSupport::Unsupported(reason));
    }

    let mut supported_vulkan_1_2 =
        vk::PhysicalDeviceVulkan12Features::default();
    let mut supported_synchronization_2 =
        vk::PhysicalDeviceSynchronization2Features::default();
    let mut supported_features = vk::PhysicalDeviceFeatures2::default()
        .push_next(&mut supported_vulkan_1_2)
        .push_next(&mut supported_synchronization_2);

    // SAFETY: the feature output chain is valid for this call, and the
    // physical device belongs to the borrowed instance.
    unsafe {
        raw_instance.get_physical_device_features2(
            physical_device,
            &mut supported_features,
        );
    }

    if supported_vulkan_1_2.host_query_reset != vk::TRUE {
        return Ok(VulkanHostSupport::Unsupported(
            "Vulkan device lacks hostQueryReset".into(),
        ));
    }
    if supported_vulkan_1_2.timeline_semaphore != vk::TRUE {
        return Ok(VulkanHostSupport::Unsupported(
            "Vulkan device lacks timelineSemaphore".into(),
        ));
    }
    if supported_synchronization_2.synchronization2 != vk::TRUE {
        return Ok(VulkanHostSupport::Unsupported(
            "Vulkan device lacks synchronization2".into(),
        ));
    }

    Ok(VulkanHostSupport::Supported {
        adapter: adapter_info,
        imports,
    })
}

fn unsupported_adapter_reason(
    adapter_info: &wgpu::AdapterInfo,
) -> Option<String> {
    if adapter_info.backend != wgpu::Backend::Vulkan {
        return Some(format!(
            "selected backend is {:?}, not Vulkan",
            adapter_info.backend
        ));
    }
    #[cfg(target_os = "linux")]
    if adapter_info.vendor != FIRST_SUPPORTED_PCI_VENDOR_ID {
        return Some(format!(
            "Vulkan adapter vendor 0x{:04x} is not in the initial AMD/RADV support gate",
            adapter_info.vendor
        ));
    }
    #[cfg(target_os = "linux")]
    if !adapter_info.driver.to_ascii_lowercase().contains("radv") {
        return Some(format!(
            "AMD Vulkan driver {:?} is not the validated RADV path",
            adapter_info.driver
        ));
    }

    None
}

/// How the composited window paces its presents.
///
/// On Wayland, Mesa's Vulkan FIFO swapchain commits every frame behind a
/// `wp_fifo_v1` barrier and a `wp_commit_timing_v1` target, and the compositor
/// holds that commit until it next presents the output. Hyprland releases the
/// hold only when the monitor presents, so a fullscreen player on a monitor
/// with nothing else to redraw (the cursor is elsewhere) can stop on its last
/// frame while audio continues, until other damage such as the cursor makes
/// that monitor present again. MAILBOX uses neither protocol: each frame
/// commits at once and its damage schedules the next output frame. Redraws
/// stay one per compositor frame because Iced calls `pre_present_notify`, and
/// winit then waits for the surface's frame callback before redrawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SurfacePacing {
    /// Wayland frame callbacks pace redraws; present in MAILBOX when offered.
    FrameCallbacks,
    /// Other window systems keep FIFO vsync.
    Fifo,
}

impl SurfacePacing {
    fn for_window(window: Option<&GpuHostWindowHandle>) -> Self {
        match window {
            #[cfg(target_os = "linux")]
            Some(GpuHostWindowHandle::Wayland(_)) => Self::FrameCallbacks,
            #[cfg(target_os = "macos")]
            Some(GpuHostWindowHandle::AppKit(_)) => Self::Fifo,
            #[cfg(target_os = "windows")]
            Some(GpuHostWindowHandle::Win32(_)) => Self::Fifo,
            Some(GpuHostWindowHandle::Unsupported) | None => Self::Fifo,
        }
    }

    fn present_mode(
        self,
        advertised: &[wgpu::PresentMode],
    ) -> Option<wgpu::PresentMode> {
        let preferred: &[wgpu::PresentMode] = match self {
            Self::FrameCallbacks => {
                &[wgpu::PresentMode::Mailbox, wgpu::PresentMode::Fifo]
            }
            Self::Fifo => &[wgpu::PresentMode::Fifo],
        };
        preferred
            .iter()
            .copied()
            .find(|mode| advertised.contains(mode))
            .or_else(|| advertised.first().copied())
    }
}

fn select_advertised_surface_policy(
    capabilities: &wgpu::SurfaceCapabilities,
    use_sc_rgb: bool,
    pacing: SurfacePacing,
    surface_views: bool,
) -> Option<GpuHostSurfacePolicy> {
    // gpu-next's libplacebo target contract requires both raster rendering and
    // destination blits. `pl_vulkan_wrap` derives `renderable` from
    // COLOR_ATTACHMENT and `blit_dst` from TRANSFER_DST, so selecting a
    // render-only swapchain would pass an unusable target to libmpv.
    let mut usage =
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST;
    if std::env::var_os("FERREX_MPV_VULKAN_SMOKE_HDR_CONTROL_DIR").is_some() {
        usage |= wgpu::TextureUsages::COPY_SRC;
    }
    if !capabilities.usages.contains(usage) {
        return None;
    }

    let (format, view_format) = if use_sc_rgb {
        let format = capabilities
            .formats
            .contains(&wgpu::TextureFormat::Rgba16Float)
            .then_some(wgpu::TextureFormat::Rgba16Float)?;
        (format, None)
    } else if !surface_views
        || (!cfg!(target_os = "linux")
            && !capabilities.formats.iter().any(|format| {
                matches!(
                    format,
                    wgpu::TextureFormat::Bgra8Unorm
                        | wgpu::TextureFormat::Rgba8Unorm
                )
            }))
    {
        // MoltenVK may offer only a native sRGB swapchain or lack mutable
        // views. Its matching UNORM mpv target is copied byte for byte.
        let format = capabilities.formats.iter().copied().find(|format| {
            matches!(
                format,
                wgpu::TextureFormat::Bgra8UnormSrgb
                    | wgpu::TextureFormat::Rgba8UnormSrgb
            )
        })?;
        (format, None)
    } else {
        // libplacebo's Vulkan target wrapper accepts the UNORM image formats,
        // while Iced needs an sRGB render-target view for correct UI blending
        // and encoding. Surface view formats may differ from the base format
        // only in sRGB-ness, so retain UNORM for the swapchain/native image and
        // opt the renderer into its compatible sRGB view. Windows takes
        // BGRA whenever it is offered: it is what DWM composites, Iced's
        // pipelines use it there, and lavapipe presents its RGBA swapchain
        // with red and blue exchanged.
        let windows_bgra = cfg!(target_os = "windows")
            && capabilities
                .formats
                .contains(&wgpu::TextureFormat::Bgra8Unorm);
        let format = if windows_bgra {
            Some(wgpu::TextureFormat::Bgra8Unorm)
        } else {
            capabilities.formats.iter().copied().find_map(|advertised| {
                match advertised {
                    wgpu::TextureFormat::Bgra8Unorm
                    | wgpu::TextureFormat::Bgra8UnormSrgb
                        if capabilities
                            .formats
                            .contains(&wgpu::TextureFormat::Bgra8Unorm) =>
                    {
                        Some(wgpu::TextureFormat::Bgra8Unorm)
                    }
                    wgpu::TextureFormat::Rgba8Unorm
                    | wgpu::TextureFormat::Rgba8UnormSrgb
                        if capabilities
                            .formats
                            .contains(&wgpu::TextureFormat::Rgba8Unorm) =>
                    {
                        Some(wgpu::TextureFormat::Rgba8Unorm)
                    }
                    _ => None,
                }
            })
        }?;
        (format, Some(format.add_srgb_suffix()))
    };

    // An unsupported surface must never cost the viewer playback. Native
    // sRGB surfaces use a private, sampleable UNORM target above.
    if !format.is_srgb() {
        usage |= capabilities.usages & wgpu::TextureUsages::TEXTURE_BINDING;
    }
    let present_mode = pacing.present_mode(&capabilities.present_modes)?;

    let alpha_mode = [
        wgpu::CompositeAlphaMode::Opaque,
        wgpu::CompositeAlphaMode::PostMultiplied,
        wgpu::CompositeAlphaMode::PreMultiplied,
        wgpu::CompositeAlphaMode::Inherit,
        wgpu::CompositeAlphaMode::Auto,
    ]
    .into_iter()
    .find(|mode| capabilities.alpha_modes.contains(mode))?;

    Some(GpuHostSurfacePolicy {
        format,
        view_format,
        present_mode,
        alpha_mode,
        usage,
        desired_maximum_frame_latency: 2,
    })
}

fn extension_properties_contain(
    properties: &[vk::ExtensionProperties],
    wanted: &CStr,
) -> bool {
    properties.iter().any(|property| {
        property
            .extension_name_as_c_str()
            .is_ok_and(|name| name == wanted)
    })
}

fn decline<T>(reason: impl fmt::Display) -> Result<Option<T>, GpuHostError> {
    log::info!(
        "Ferrex Vulkan GPU host unavailable ({reason}); using the normal Iced GPU path"
    );
    Ok(None)
}

fn host_error(context: &str, error: impl fmt::Debug) -> GpuHostError {
    GpuHostError::new(format!("{context}: {error:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_mpv::render::MpvVulkanOutputMode;

    #[test]
    fn fenced_native_profile_keeps_current_output_ui_presentable() {
        let hdr = MpvVulkanOutputProfile {
            mode: MpvVulkanOutputMode::ScRgb,
            reference_white_nits: 203,
            target_peak_nits: 800,
        };
        let sdr =
            MpvVulkanOutputProfile::for_mode(MpvVulkanOutputMode::SdrSrgb);
        let prepared = prepared_surface_output(
            MpvVulkanOutputPreparation::Fenced,
            Some((hdr, 9)),
            sdr,
        );
        assert!(!prepared.native_ready);
        assert_eq!(prepared.generation, 10);
        let policy = select_advertised_surface_policy(
            &capabilities(vec![wgpu::TextureFormat::Bgra8Unorm]),
            false,
            SurfacePacing::FrameCallbacks,
            true,
        )
        .unwrap();
        assert_eq!(
            policy.view_format,
            Some(wgpu::TextureFormat::Bgra8UnormSrgb)
        );
        let plan = VulkanCompositingHost::frame_plan(
            policy.format,
            GpuHostLoadOp::Clear,
        );
        assert_eq!(plan.load_op, GpuHostLoadOp::Clear);
        assert_eq!(plan.composition, GpuHostFrameComposition::SdrOverlay);
        assert_eq!(
            prepared_surface_output(
                MpvVulkanOutputPreparation::Fenced,
                Some((sdr, prepared.generation)),
                sdr,
            ),
            prepared,
            "a retained failed lease must not create perpetual color changes"
        );
        let recovered = prepared_surface_output(
            MpvVulkanOutputPreparation::Ready {
                color_generation: 5,
            },
            Some((sdr, prepared.generation)),
            sdr,
        );
        assert!(recovered.native_ready);
        assert_eq!(recovered.generation, prepared.generation);
    }

    #[cfg(target_os = "linux")]
    fn radv_adapter_info() -> wgpu::AdapterInfo {
        wgpu::AdapterInfo {
            name: "AMD Radeon test adapter".into(),
            vendor: FIRST_SUPPORTED_PCI_VENDOR_ID,
            device: 0,
            device_type: wgpu::DeviceType::IntegratedGpu,
            driver: "radv".into(),
            driver_info: "Mesa test driver".into(),
            backend: wgpu::Backend::Vulkan,
        }
    }

    fn capabilities(
        formats: Vec<wgpu::TextureFormat>,
    ) -> wgpu::SurfaceCapabilities {
        wgpu::SurfaceCapabilities {
            formats,
            present_modes: vec![
                wgpu::PresentMode::Mailbox,
                wgpu::PresentMode::Fifo,
            ],
            alpha_modes: vec![
                wgpu::CompositeAlphaMode::PreMultiplied,
                wgpu::CompositeAlphaMode::Opaque,
            ],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
        }
    }

    fn compatible_downlevel_capabilities() -> wgpu::DownlevelCapabilities {
        let mut capabilities = wgpu::DownlevelCapabilities::default();
        capabilities
            .flags
            .insert(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS);
        capabilities
    }

    fn surface_generation(id: u64, extent: [u32; 2]) -> SurfaceGeneration {
        SurfaceGeneration {
            id,
            extent,
            bridge_commands: HashMap::new(),
            #[cfg(not(target_os = "linux"))]
            unorm_targets: HashMap::new(),
            picture: None,
            hidden: None,
            presented_frames: 0,
            color: None,
        }
    }

    #[test]
    fn dropping_primary_promotes_each_remaining_configured_surface() {
        let mut primary = Some(7);
        let mut surfaces = BTreeMap::from([
            (29, surface_generation(2, [1920, 1080])),
            (17, surface_generation(1, [1280, 720])),
        ]);

        assert_eq!(
            update_primary_after_surface_drop(&mut primary, 7, &surfaces),
            PrimarySurfaceDropOutcome::Promoted(17)
        );
        assert_eq!(primary, Some(17));

        surfaces.remove(&17);
        assert_eq!(
            update_primary_after_surface_drop(&mut primary, 17, &surfaces),
            PrimarySurfaceDropOutcome::Promoted(29)
        );
        assert_eq!(primary, Some(29));

        surfaces.remove(&29);
        assert_eq!(
            update_primary_after_surface_drop(&mut primary, 29, &surfaces),
            PrimarySurfaceDropOutcome::Cleared
        );
        assert_eq!(primary, None);
    }

    #[test]
    fn surface_drop_never_promotes_unconfigured_or_non_primary_surface() {
        let mut primary = Some(7);
        let zero_sized_surfaces = BTreeMap::from([
            (17, surface_generation(1, [0, 720])),
            (29, surface_generation(2, [1920, 0])),
        ]);

        assert_eq!(
            update_primary_after_surface_drop(
                &mut primary,
                11,
                &zero_sized_surfaces,
            ),
            PrimarySurfaceDropOutcome::Unchanged
        );
        assert_eq!(primary, Some(7));
        assert_eq!(
            update_primary_after_surface_drop(
                &mut primary,
                7,
                &zero_sized_surfaces,
            ),
            PrimarySurfaceDropOutcome::Cleared
        );
        assert_eq!(primary, None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn adapter_gate_accepts_only_vulkan_amd_radv() {
        let supported = radv_adapter_info();
        assert_eq!(unsupported_adapter_reason(&supported), None);

        let mut non_vulkan = supported.clone();
        non_vulkan.backend = wgpu::Backend::Dx12;
        assert!(
            unsupported_adapter_reason(&non_vulkan)
                .is_some_and(|reason| reason.contains("not Vulkan"))
        );

        let mut non_amd = supported.clone();
        non_amd.vendor = 0x10de;
        assert!(
            unsupported_adapter_reason(&non_amd)
                .is_some_and(|reason| reason.contains("AMD/RADV"))
        );

        let mut non_radv = supported;
        non_radv.driver = "AMD proprietary".into();
        assert!(
            unsupported_adapter_reason(&non_radv)
                .is_some_and(|reason| reason.contains("validated RADV"))
        );
    }

    #[test]
    fn advertised_hdr_format_selects_rotating_hdr_policy() {
        let capabilities = capabilities(vec![
            wgpu::TextureFormat::Bgra8UnormSrgb,
            wgpu::TextureFormat::Rgba16Float,
        ]);

        let policy = select_advertised_surface_policy(
            &capabilities,
            true,
            SurfacePacing::FrameCallbacks,
            true,
        )
        .expect("advertised HDR policy");

        assert_eq!(policy.format, wgpu::TextureFormat::Rgba16Float);
        assert_eq!(policy.view_format, None);
        assert_eq!(policy.present_mode, wgpu::PresentMode::Mailbox);
        assert_eq!(policy.alpha_mode, wgpu::CompositeAlphaMode::Opaque);
        assert_eq!(
            policy.usage,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_DST
        );
        assert_eq!(policy.desired_maximum_frame_latency, 2);
        assert_eq!(
            policy
                .validate(&capabilities, &compatible_downlevel_capabilities()),
            Ok(policy)
        );
    }

    #[test]
    fn native_srgb_works_without_mutable_views_and_never_relabels_unorm() {
        let caps = capabilities(vec![
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        ]);
        let policy = select_advertised_surface_policy(
            &caps,
            false,
            SurfacePacing::Fifo,
            false,
        )
        .unwrap();
        assert_eq!(policy.present_mode, wgpu::PresentMode::Fifo);
        assert_eq!(policy.format, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert_eq!(policy.view_format, None);
        let mut downlevel = compatible_downlevel_capabilities();
        downlevel
            .flags
            .remove(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS);
        assert!(policy.validate(&caps, &downlevel).is_ok());
        #[cfg(target_os = "macos")]
        {
            // Both the native sRGB image and a mutable view over an UNORM
            // image can receive Iced directly, including on video frames.
            let mutable = select_advertised_surface_policy(
                &caps,
                false,
                SurfacePacing::Fifo,
                true,
            )
            .unwrap();
            for selected in [policy, mutable] {
                let view = selected.view_format.unwrap_or(selected.format);
                assert_eq!(
                    VulkanCompositingHost::frame_plan(
                        view,
                        GpuHostLoadOp::Load
                    ),
                    GpuHostFramePlan::direct(GpuHostLoadOp::Load)
                );
            }
            let only_srgb =
                capabilities(vec![wgpu::TextureFormat::Bgra8UnormSrgb]);
            assert_eq!(
                select_advertised_surface_policy(
                    &only_srgb,
                    false,
                    SurfacePacing::Fifo,
                    true
                ),
                Some(policy)
            );
        }
        let unorm = capabilities(vec![wgpu::TextureFormat::Bgra8Unorm]);
        assert!(
            select_advertised_surface_policy(
                &unorm,
                false,
                SurfacePacing::Fifo,
                false
            )
            .is_none()
        );
    }

    #[test]
    fn missing_hdr_format_selects_first_unorm_base_and_srgb_view() {
        let capabilities = capabilities(vec![
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        ]);

        let policy = select_advertised_surface_policy(
            &capabilities,
            false,
            SurfacePacing::FrameCallbacks,
            true,
        )
        .expect("advertised SDR policy");

        assert_eq!(policy.format, wgpu::TextureFormat::Rgba8Unorm);
        assert_eq!(
            policy.view_format,
            Some(wgpu::TextureFormat::Rgba8UnormSrgb)
        );
        assert!(capabilities.formats.contains(&policy.format));
        assert!(!policy.format.is_srgb());
        assert_eq!(
            policy
                .validate(&capabilities, &compatible_downlevel_capabilities()),
            Ok(policy)
        );
    }

    #[test]
    fn sdr_fallback_selects_srgb_even_when_float_is_advertised() {
        let capabilities = capabilities(vec![
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            wgpu::TextureFormat::Bgra8Unorm,
        ]);

        let policy = select_advertised_surface_policy(
            &capabilities,
            false,
            SurfacePacing::FrameCallbacks,
            true,
        )
        .expect("advertised SDR fallback policy");

        assert_eq!(policy.format, wgpu::TextureFormat::Bgra8Unorm);
        assert_eq!(
            policy.view_format,
            Some(wgpu::TextureFormat::Bgra8UnormSrgb)
        );
        assert_eq!(
            policy
                .validate(&capabilities, &compatible_downlevel_capabilities()),
            Ok(policy)
        );
    }

    #[test]
    fn still_capture_uses_only_advertised_surface_usage() {
        let mut caps = capabilities(vec![wgpu::TextureFormat::Bgra8Unorm]);
        for available in [false, true] {
            caps.usages
                .set(wgpu::TextureUsages::TEXTURE_BINDING, available);
            let policy = select_advertised_surface_policy(
                &caps,
                false,
                SurfacePacing::Fifo,
                true,
            )
            .unwrap();
            assert_eq!(
                policy.usage.contains(wgpu::TextureUsages::TEXTURE_BINDING),
                available
            );
            assert!(
                policy
                    .validate(&caps, &compatible_downlevel_capabilities())
                    .is_ok()
            );
        }
    }

    #[test]
    fn surface_policy_uses_only_advertised_present_and_alpha_modes() {
        let mut capabilities = capabilities(vec![
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Rgba8Unorm,
        ]);
        capabilities.present_modes = vec![wgpu::PresentMode::Immediate];
        capabilities.alpha_modes = vec![wgpu::CompositeAlphaMode::Inherit];

        for pacing in [SurfacePacing::FrameCallbacks, SurfacePacing::Fifo] {
            let policy = select_advertised_surface_policy(
                &capabilities,
                false,
                pacing,
                true,
            )
            .expect("advertised fallback modes");

            assert_eq!(policy.present_mode, wgpu::PresentMode::Immediate);
            assert_eq!(policy.alpha_mode, wgpu::CompositeAlphaMode::Inherit);
            assert_eq!(
                policy.validate(
                    &capabilities,
                    &compatible_downlevel_capabilities()
                ),
                Ok(policy)
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_surfaces_present_in_mailbox_and_others_keep_fifo() {
        let wayland = SurfacePacing::for_window(Some(
            &GpuHostWindowHandle::Wayland(GpuHostWaylandWindow {
                display: NonNull::dangling(),
                surface: NonNull::dangling(),
            }),
        ));
        assert_eq!(wayland, SurfacePacing::FrameCallbacks);
        assert_eq!(
            SurfacePacing::for_window(Some(&GpuHostWindowHandle::Unsupported)),
            SurfacePacing::Fifo
        );
        assert_eq!(SurfacePacing::for_window(None), SurfacePacing::Fifo);

        // Mesa's Wayland swapchain advertises both; only MAILBOX keeps the
        // player's frames out of the compositor's FIFO and timing queues.
        let advertised = [wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox];
        assert_eq!(
            wayland.present_mode(&advertised),
            Some(wgpu::PresentMode::Mailbox)
        );
        assert_eq!(
            SurfacePacing::Fifo.present_mode(&advertised),
            Some(wgpu::PresentMode::Fifo)
        );
        assert_eq!(
            wayland.present_mode(&[
                wgpu::PresentMode::Immediate,
                wgpu::PresentMode::Fifo,
            ]),
            Some(wgpu::PresentMode::Fifo),
            "without MAILBOX a Wayland surface keeps vsync"
        );
    }

    #[test]
    fn surface_policy_declines_missing_required_capabilities() {
        let pacing = SurfacePacing::FrameCallbacks;
        let no_color_format =
            capabilities(vec![wgpu::TextureFormat::Rgba16Float]);
        assert_eq!(
            select_advertised_surface_policy(
                &no_color_format,
                false,
                pacing,
                true
            ),
            None
        );

        let mut no_required_usage = capabilities(vec![
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Rgba8Unorm,
        ]);
        no_required_usage.usages = wgpu::TextureUsages::COPY_SRC;
        assert_eq!(
            select_advertised_surface_policy(
                &no_required_usage,
                false,
                pacing,
                true
            ),
            None
        );

        let mut no_blit_destination = capabilities(vec![
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Rgba8Unorm,
        ]);
        no_blit_destination.usages = wgpu::TextureUsages::RENDER_ATTACHMENT;
        assert_eq!(
            select_advertised_surface_policy(
                &no_blit_destination,
                false,
                pacing,
                true,
            ),
            None
        );
    }

    #[test]
    fn clearing_surface_selection_removes_stale_pending_state() {
        let factory = VulkanHostFactory {
            force_sdr: false,
            broker: Arc::new(MpvVulkanCompositorBroker::new()),
            pending_surface_color: Mutex::new(Some(PendingSurfaceColor {
                profile: MpvVulkanSurfaceColorProfile::SdrFallback(
                    MpvVulkanSdrFallbackReason::MissingWaylandHandle,
                ),
                target: OutputColorTarget::unknown(),
                feedback: None,
            })),
        };

        factory.clear_pending_surface_selection();

        assert!(
            factory
                .pending_surface_color
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_none()
        );
    }

    #[test]
    fn hdr_metadata_cannot_leak_into_an_sdr_render_contract() {
        let hdr = OutputColorTarget {
            hdr: true,
            known: true,
            reference_white_nits: 203.0,
            peak_nits: 4000.0,
            headroom: 4000.0 / 203.0,
            ..OutputColorTarget::unknown()
        };
        assert_eq!(
            output_profile(effective_output_target(hdr, true)).target_peak_nits,
            4000
        );
        let sdr =
            MpvVulkanOutputProfile::for_mode(MpvVulkanOutputMode::SdrSrgb);
        assert_eq!(output_profile(effective_output_target(hdr, false)), sdr);
        assert_eq!(
            output_profile(effective_output_target(
                OutputColorTarget { hdr: false, ..hdr },
                true
            )),
            sdr
        );
    }

    #[test]
    fn default_renderer_never_accidentally_selects_hdr_storage() {
        let hdr_only = capabilities(vec![
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Rgb10a2Unorm,
        ]);
        assert!(
            default_surface_policy(&hdr_only, wgpu::PresentMode::Fifo)
                .is_none()
        );
        let with_sdr = capabilities(vec![
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            wgpu::TextureFormat::Bgra8Unorm,
        ]);
        let selected =
            default_surface_policy(&with_sdr, wgpu::PresentMode::Fifo).unwrap();
        assert_eq!(
            selected.format,
            if color::GAMMA_CORRECTION {
                wgpu::TextureFormat::Bgra8UnormSrgb
            } else {
                wgpu::TextureFormat::Bgra8Unorm
            }
        );
    }

    #[test]
    fn native_target_metadata_uses_reviewed_vulkan_values() {
        assert_eq!(
            VulkanCompositingHost::frame_plan(
                wgpu::TextureFormat::Rgba16Float,
                GpuHostLoadOp::Clear,
            ),
            GpuHostFramePlan::sdr_overlay(GpuHostLoadOp::Clear)
        );
        assert_eq!(
            VulkanCompositingHost::frame_plan(
                wgpu::TextureFormat::Bgra8Unorm,
                GpuHostLoadOp::Load,
            ),
            GpuHostFramePlan::sdr_overlay(GpuHostLoadOp::Load)
        );
        assert_eq!(
            texture_format_to_vulkan(wgpu::TextureFormat::Rgba16Float),
            Ok(vk::Format::R16G16B16A16_SFLOAT)
        );
        assert_eq!(
            texture_format_to_vulkan(wgpu::TextureFormat::Bgra8Unorm),
            Ok(vk::Format::B8G8R8A8_UNORM)
        );
        assert_eq!(
            texture_format_to_vulkan(wgpu::TextureFormat::Rgba8Unorm),
            Ok(vk::Format::R8G8B8A8_UNORM)
        );
        assert!(
            texture_format_to_vulkan(wgpu::TextureFormat::Bgra8UnormSrgb)
                .is_err()
        );

        let usage = texture_usage_to_vulkan(
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        assert_eq!(
            usage,
            vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::SAMPLED
        );
    }

    #[test]
    fn imported_pointer_storage_remains_owned_and_truthful() {
        let extensions = [
            khr::external_memory_fd::NAME,
            ext::external_memory_dma_buf::NAME,
        ];
        let pointers =
            ExtensionPointerStorage::new(&extensions).expect("pointer storage");
        assert_eq!(pointers.pointers.len(), extensions.len());
        for (pointer, expected) in
            pointers.pointers.iter().zip(extensions.iter())
        {
            assert_eq!(*pointer, expected.as_ptr());
        }

        let features = MpvFeatureChain::new();
        assert!(!features.as_ptr().is_null());
        assert!(!features.features2.p_next.is_null());
        assert_eq!(features._vulkan12.host_query_reset, vk::TRUE);
        assert_eq!(features._vulkan12.timeline_semaphore, vk::TRUE);
        assert_eq!(features._synchronization2.synchronization2, vk::TRUE);
        assert_eq!(
            features._vulkan12.p_next,
            ptr::from_ref(features._synchronization2.as_ref())
                .cast_mut()
                .cast()
        );
    }

    #[test]
    fn queue_gate_excludes_imported_queue_access() {
        let gate = Arc::new(QueueGate::default());
        gate.acquire();
        let contender = Arc::clone(&gate);
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _guard = contender.guard();
            sender.send(()).expect("notify acquired queue gate");
        });

        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_millis(20))
                .is_err()
        );
        gate.release();
        receiver
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("contender acquires released queue gate");
        worker.join().expect("queue gate test worker");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_device_number_split_handles_drm_render_nodes() {
        fn make_device(major: u64, minor: u64) -> u64 {
            ((major & 0x0fff) << 8)
                | (minor & 0x00ff)
                | ((minor & !0x00ff) << 12)
                | ((major & !0x0fff) << 32)
        }

        assert_eq!(linux_device_numbers(make_device(226, 128)), (226, 128));
        assert_eq!(
            linux_device_numbers(make_device(0x1abc, 0x23456)),
            (0x1abc, 0x23456)
        );
    }
}
