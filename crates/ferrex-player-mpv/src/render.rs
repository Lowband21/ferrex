//! Feature-gated libmpv API 2.6 Vulkan render binding.
//!
//! This module owns the Vulkan render-context ABI and lifecycle without moving
//! an `mpv_handle` into application state. [`crate::MpvWorker`] borrows its
//! private handle for context creation, then transfers the owned context to a
//! dedicated render-only thread.

use std::{
    cell::Cell,
    collections::HashMap,
    ffi::{c_char, c_int, c_void},
    fmt,
    marker::PhantomData,
    ptr::{self, NonNull},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, Thread},
};

use ash::vk::{self, Handle};

use crate::MpvClientApiVersion;

/// First libmpv client API containing the public Vulkan render contract.
pub const VULKAN_RENDER_CLIENT_API: MpvClientApiVersion =
    MpvClientApiVersion::new(2, 6);

/// Selects the render backend during context creation.
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
/// Disables mpv's target-time wait when set to zero for a render call.
pub const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
/// Supplies the DRM render node used for hardware-frame interop.
pub const MPV_RENDER_PARAM_DRM_DISPLAY_V2: c_int = 16;
/// Imports the host's Vulkan instance, device, queues, and enabled features.
pub const MPV_RENDER_PARAM_VULKAN_INIT_PARAMS: c_int = 21;
/// Supplies one caller-owned Vulkan target and its semaphore handoff.
pub const MPV_RENDER_PARAM_VULKAN_TARGET: c_int = 22;
/// Releases mpv's cached wrapper for a caller-owned image.
pub const MPV_RENDER_PARAM_VULKAN_TARGET_UNREGISTER: c_int = 23;
/// Update bit indicating that a frame should be rendered.
pub const MPV_RENDER_UPDATE_FRAME: u64 = 1;

const VULKAN_RENDER_API_NAME: &[u8] = b"vulkan\0";

/// One entry in a terminated `mpv_render_param` array.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct MpvRenderParam {
    /// `MPV_RENDER_PARAM_*` discriminator, or zero to terminate an array.
    pub kind: c_int,
    /// Pointer whose type and lifetime are defined by `kind`.
    pub data: *mut c_void,
}

/// DRM display/render-node parameters shared by mpv's GPU render backends.
///
/// Vulkan composition uses `render_fd` for VAAPI/DRM PRIME import. The display
/// fields remain disabled because Ferrex owns presentation and never delegates
/// a DRM display or atomic request to mpv.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MpvDrmDisplayParamsV2 {
    /// Display DRM file descriptor, or `-1` when presentation is host-owned.
    pub fd: c_int,
    /// DRM CRTC identifier, or zero when presentation is host-owned.
    pub crtc_id: u32,
    /// DRM connector identifier, or zero when presentation is host-owned.
    pub connector_id: u32,
    /// Optional pointer to an mpv-owned atomic request.
    pub atomic_request_ptr: *mut c_void,
    /// DRM render-node file descriptor used for hardware-frame interop.
    pub render_fd: c_int,
}

impl MpvDrmDisplayParamsV2 {
    /// Describe a render-only DRM node while keeping presentation host-owned.
    pub const fn render_node(render_fd: c_int) -> Self {
        Self {
            fd: -1,
            crtc_id: 0,
            connector_id: 0,
            atomic_request_ptr: ptr::null_mut(),
            render_fd,
        }
    }
}

/// One queue family and the exact number of queues created in it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MpvVulkanQueue {
    /// Vulkan queue-family index.
    pub family_index: u32,
    /// Exact queue count supplied to `vkCreateDevice`; zero means absent.
    pub queue_count: u32,
}

/// Callback used to serialize mpv access to one imported Vulkan queue.
pub type MpvVulkanQueueLockFn = unsafe extern "C" fn(*mut c_void, u32, u32);

/// Host-owned Vulkan objects imported by one mpv render context.
///
/// The host must keep every Vulkan object and both optional queue callbacks
/// valid until the render context is freed. Supply both callbacks or neither.
/// Without callbacks, the host must externally serialize all queue access with
/// context creation, rendering, target unregistration, and destruction.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MpvVulkanInitParams {
    /// Host Vulkan instance.
    pub instance: vk::Instance,
    /// Exact Vulkan API version used to create `instance`.
    pub api_version: u32,
    /// Host physical device.
    pub physical_device: vk::PhysicalDevice,
    /// Host logical device.
    pub device: vk::Device,
    /// Vulkan loader entry point used by the imported renderer.
    pub get_instance_proc_addr: Option<vk::PFN_vkGetInstanceProcAddr>,
    /// Required graphics queue class.
    pub graphics_queue: MpvVulkanQueue,
    /// Optional compute queue class.
    pub compute_queue: MpvVulkanQueue,
    /// Optional transfer queue class.
    pub transfer_queue: MpvVulkanQueue,
    /// Every device extension enabled at logical-device creation.
    pub enabled_extensions: *const *const c_char,
    /// Number of pointers in `enabled_extensions`.
    pub num_enabled_extensions: u32,
    /// Truthful `VkPhysicalDeviceFeatures2` subset delegated to mpv.
    pub enabled_features: *const c_void,
    /// Optional callback called before mpv accesses an imported queue.
    pub lock_queue: Option<MpvVulkanQueueLockFn>,
    /// Optional callback called after mpv accesses an imported queue.
    pub unlock_queue: Option<MpvVulkanQueueLockFn>,
    /// Caller-owned userdata passed to both queue callbacks.
    pub queue_ctx: *mut c_void,
}

impl fmt::Debug for MpvVulkanInitParams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvVulkanInitParams")
            .field("instance", &self.instance)
            .field("api_version", &self.api_version)
            .field("physical_device", &self.physical_device)
            .field("device", &self.device)
            .field("graphics_queue", &self.graphics_queue)
            .field("compute_queue", &self.compute_queue)
            .field("transfer_queue", &self.transfer_queue)
            .field("num_enabled_extensions", &self.num_enabled_extensions)
            .field("has_enabled_features", &!self.enabled_features.is_null())
            .field("has_queue_callbacks", &self.lock_queue.is_some())
            .finish_non_exhaustive()
    }
}

/// Color contract of the caller-owned Vulkan target.
///
/// This is selected from the actual advertised surface format before libmpv
/// initializes. It prevents an SDR fallback swapchain from accidentally using
/// the scRGB renderer profile (or an HDR swapchain from inheriting SDR output
/// assumptions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MpvVulkanOutputMode {
    /// Standard 8-bit sRGB output with deterministic HDR-to-SDR mapping.
    SdrSrgb,
    /// Linear extended-range scRGB output.
    ScRgb,
}

/// Display target used by both the control owner and the presentation host.
///
/// scRGB always retains its fixed 80-nit linear encoding. Reference white and
/// peak describe the intended displayed content, not a different transfer
/// function or a change to the Vulkan image's color-space tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MpvVulkanOutputProfile {
    /// Pixel encoding expected by the presentation surface.
    pub mode: MpvVulkanOutputMode,
    /// SDR content white, shared with the host's UI composition policy.
    pub reference_white_nits: u32,
    /// Current output peak used for HDR tone mapping.
    pub target_peak_nits: u32,
}

impl MpvVulkanOutputProfile {
    /// Conservative startup profile before current output feedback is known.
    pub const fn for_mode(mode: MpvVulkanOutputMode) -> Self {
        let white = match mode {
            MpvVulkanOutputMode::SdrSrgb => 80,
            MpvVulkanOutputMode::ScRgb => 203,
        };
        Self {
            mode,
            reference_white_nits: white,
            target_peak_nits: white,
        }
    }

    /// Validate values before any portion of a profile reaches libmpv.
    pub fn validate(self) -> Result<Self, String> {
        if self.reference_white_nits == 0
            || self.reference_white_nits > self.target_peak_nits
            || self.target_peak_nits > 10_000
        {
            return Err("output profile requires 0 < reference white <= peak <= 10000 nits".into());
        }
        Ok(self)
    }

    pub(crate) fn options(self) -> Vec<crate::MpvOption> {
        let (trc, dither, gamut) = match self.mode {
            MpvVulkanOutputMode::SdrSrgb => ("srgb", "8", "bt.709"),
            MpvVulkanOutputMode::ScRgb => ("scrgb", "no", "bt.2020"),
        };
        vec![
            crate::MpvOption::new("target-trc", trc),
            crate::MpvOption::new("target-prim", "bt.709"),
            // scRGB uses a BT.709 coordinate basis but retains the extended
            // BT.2020 content gamut through negative/out-of-range channels.
            // Without this, libplacebo infers a BT.709 destination gamut.
            crate::MpvOption::new("target-gamut", gamut),
            crate::MpvOption::new(
                "target-peak",
                self.target_peak_nits.to_string(),
            ),
            crate::MpvOption::new(
                "hdr-reference-white",
                self.reference_white_nits.to_string(),
            ),
            crate::MpvOption::new("target-colorspace-hint", "no"),
            crate::MpvOption::new("dither-depth", dither),
            crate::MpvOption::new("hdr-compute-peak", "no"),
            crate::MpvOption::new("tone-mapping", "auto"),
            crate::MpvOption::new("gamut-mapping-mode", "auto"),
        ]
    }
}

/// One caller-owned Vulkan target and its asynchronous semaphore handoff.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MpvVulkanTarget {
    /// Target image created from the imported logical device.
    pub image: vk::Image,
    /// Image format, identical to its creation metadata.
    pub format: vk::Format,
    /// Image extent, identical to its creation metadata.
    pub extent: vk::Extent2D,
    /// Image usage, identical to its creation metadata.
    pub usage: vk::ImageUsageFlags,
    /// Layout mpv acquires before rendering.
    pub current_layout: vk::ImageLayout,
    /// Layout mpv releases after rendering.
    pub final_layout: vk::ImageLayout,
    /// Source queue family or `VK_QUEUE_FAMILY_IGNORED`.
    pub current_queue_family: u32,
    /// Destination queue family or `VK_QUEUE_FAMILY_IGNORED`.
    pub final_queue_family: u32,
    /// Semaphore mpv waits before accessing `image`.
    pub wait_semaphore: vk::Semaphore,
    /// Timeline wait value, or zero for a binary semaphore.
    pub wait_value: u64,
    /// Required semaphore signaled after mpv submits its work.
    pub signal_semaphore: vk::Semaphore,
    /// Timeline signal value, or zero for a binary semaphore.
    pub signal_value: u64,
}

/// Immutable image metadata cached by mpv after the first successful render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MpvVulkanTargetMetadata {
    /// Image format.
    pub format: vk::Format,
    /// Image extent.
    pub extent: vk::Extent2D,
    /// Image usage flags.
    pub usage: vk::ImageUsageFlags,
}

impl From<&MpvVulkanTarget> for MpvVulkanTargetMetadata {
    fn from(target: &MpvVulkanTarget) -> Self {
        Self {
            format: target.format,
            extent: target.extent,
            usage: target.usage,
        }
    }
}

/// Failure to create or operate an API 2.6 Vulkan render context.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MpvVulkanRenderError {
    /// The runtime predates the public Vulkan render API.
    #[error(
        "libmpv client API {runtime} cannot provide Vulkan rendering; API {required} is required"
    )]
    IncompatibleClientApi {
        /// Version reported by `mpv_client_api_version`.
        runtime: MpvClientApiVersion,
        /// First compatible version.
        required: MpvClientApiVersion,
    },
    /// Native creation succeeded without returning a context.
    #[error("mpv_render_context_create returned a null context")]
    NullContext,
    /// The caller attempted to render a null Vulkan image.
    #[error("a Vulkan render target must contain a non-null image")]
    NullTargetImage,
    /// Reuse of an image changed metadata that mpv caches immutably.
    #[error(
        "Vulkan image 0x{image:x} metadata changed from {expected:?} to {actual:?}"
    )]
    TargetMetadataMismatch {
        /// Raw `VkImage` value.
        image: u64,
        /// Metadata recorded after the first successful render.
        expected: MpvVulkanTargetMetadata,
        /// Metadata supplied by the rejected render.
        actual: MpvVulkanTargetMetadata,
    },
    /// Unregistration was requested for an image not tracked by this context.
    #[error(
        "Vulkan image 0x{image:x} is not registered with this render context"
    )]
    TargetNotRegistered {
        /// Raw `VkImage` value.
        image: u64,
    },
    /// A native render API operation returned a negative mpv error code.
    #[error("{operation} failed with libmpv error code {code}")]
    NativeCall {
        /// Native operation name.
        operation: &'static str,
        /// Native negative `mpv_error` value.
        code: i32,
    },
}

/// Validate that a runtime exposes the public Vulkan render contract.
pub fn require_vulkan_render_api(
    runtime: MpvClientApiVersion,
) -> Result<(), MpvVulkanRenderError> {
    if runtime.satisfies(VULKAN_RENDER_CLIENT_API) {
        Ok(())
    } else {
        Err(MpvVulkanRenderError::IncompatibleClientApi {
            runtime,
            required: VULKAN_RENDER_CLIENT_API,
        })
    }
}

/// Native render-context update callback.
pub type MpvRenderUpdateFn = Option<unsafe extern "C" fn(*mut c_void)>;
/// Native render-context creation function.
pub type MpvRenderContextCreateFn = unsafe extern "C" fn(
    *mut *mut c_void,
    *mut c_void,
    *mut MpvRenderParam,
) -> c_int;
/// Native render-context parameter mutation function.
pub type MpvRenderContextSetParameterFn =
    unsafe extern "C" fn(*mut c_void, MpvRenderParam) -> c_int;
/// Native update-callback registration function.
pub type MpvRenderContextSetUpdateCallbackFn =
    unsafe extern "C" fn(*mut c_void, MpvRenderUpdateFn, *mut c_void);
/// Native render-context update function.
pub type MpvRenderContextUpdateFn = unsafe extern "C" fn(*mut c_void) -> u64;
/// Native render submission function.
pub type MpvRenderContextRenderFn =
    unsafe extern "C" fn(*mut c_void, *mut MpvRenderParam) -> c_int;
/// Native swap-report function.
pub type MpvRenderContextReportSwapFn = unsafe extern "C" fn(*mut c_void);
/// Native render-context destructor.
pub type MpvRenderContextFreeFn = unsafe extern "C" fn(*mut c_void);

/// Fakeable table of generic libmpv render-context symbols.
#[derive(Clone, Copy)]
pub struct MpvRenderApi {
    create: MpvRenderContextCreateFn,
    set_parameter: MpvRenderContextSetParameterFn,
    set_update_callback: MpvRenderContextSetUpdateCallbackFn,
    update: MpvRenderContextUpdateFn,
    render: MpvRenderContextRenderFn,
    report_swap: MpvRenderContextReportSwapFn,
    free: MpvRenderContextFreeFn,
}

impl fmt::Debug for MpvRenderApi {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvRenderApi")
            .finish_non_exhaustive()
    }
}

impl MpvRenderApi {
    /// Construct a render table from trusted ABI-compatible symbols.
    ///
    /// # Safety
    ///
    /// All functions must implement the corresponding libmpv API, remain valid
    /// for every context made from this table, and originate from the same
    /// library instance as the `mpv_handle` passed to context creation.
    #[allow(clippy::too_many_arguments)]
    pub const unsafe fn from_raw_parts(
        create: MpvRenderContextCreateFn,
        set_parameter: MpvRenderContextSetParameterFn,
        set_update_callback: MpvRenderContextSetUpdateCallbackFn,
        update: MpvRenderContextUpdateFn,
        render: MpvRenderContextRenderFn,
        report_swap: MpvRenderContextReportSwapFn,
        free: MpvRenderContextFreeFn,
    ) -> Self {
        Self {
            create,
            set_parameter,
            set_update_callback,
            update,
            render,
            report_swap,
            free,
        }
    }

    /// Use the generic render symbols from the linked `libmpv2-sys` library.
    #[cfg(feature = "linked")]
    pub const fn linked() -> Self {
        Self {
            create: linked_render_context_create,
            set_parameter: linked_render_context_set_parameter,
            set_update_callback: linked_render_context_set_update_callback,
            update: linked_render_context_update,
            render: linked_render_context_render,
            report_swap: linked_render_context_report_swap,
            free: linked_render_context_free,
        }
    }
}

/// Coalescing, signal-only state for libmpv's render update callback.
///
/// The foreign callback performs only atomics and `Thread::unpark`; it never
/// calls libmpv, allocates, locks, blocks, or unwinds.
pub(crate) struct MpvRenderUpdateSignal {
    pending: AtomicBool,
    notifications: AtomicU64,
    owner: Thread,
}

impl fmt::Debug for MpvRenderUpdateSignal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvRenderUpdateSignal")
            .field("pending", &self.pending.load(Ordering::Relaxed))
            .field("notifications", &self.notification_count())
            .finish_non_exhaustive()
    }
}

impl MpvRenderUpdateSignal {
    /// Create a signal that wakes the current thread.
    pub(crate) fn for_current_thread() -> Arc<Self> {
        Arc::new(Self {
            pending: AtomicBool::new(false),
            notifications: AtomicU64::new(0),
            owner: thread::current(),
        })
    }

    /// Consume the current coalesced update bit.
    pub(crate) fn take_pending(&self) -> bool {
        self.pending.swap(false, Ordering::AcqRel)
    }

    /// Number of callback invocations, saturated on overflow.
    pub(crate) fn notification_count(&self) -> u64 {
        self.notifications.load(Ordering::Relaxed)
    }

    fn notify(&self) {
        let mut current = self.notifications.load(Ordering::Relaxed);
        loop {
            let next = current.saturating_add(1);
            match self.notifications.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => current = observed,
            }
        }
        if !self.pending.swap(true, Ordering::AcqRel) {
            self.owner.unpark();
        }
    }
}

unsafe extern "C" fn render_update_callback(userdata: *mut c_void) {
    let Some(signal) = NonNull::new(userdata.cast::<MpvRenderUpdateSignal>())
    else {
        return;
    };
    // SAFETY: the context retains an Arc until after callback removal and free.
    unsafe { signal.as_ref() }.notify();
}

/// RAII owner of one API 2.6 Vulkan `mpv_render_context`.
///
/// The context can move to a dedicated GPU thread but is deliberately `!Sync`.
/// Every native operation requires `&mut self`, serializing render API calls.
pub(crate) struct MpvVulkanRenderContext {
    raw: Option<NonNull<c_void>>,
    api: MpvRenderApi,
    update_signal: Arc<MpvRenderUpdateSignal>,
    targets: HashMap<u64, MpvVulkanTargetMetadata>,
    not_sync: PhantomData<Cell<()>>,
}

// SAFETY: libmpv API 2.6 permits a render context to move between threads. The
// wrapper is !Sync and every operation takes &mut self, so native calls cannot
// overlap through safe Rust references.
unsafe impl Send for MpvVulkanRenderContext {}

impl fmt::Debug for MpvVulkanRenderContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MpvVulkanRenderContext")
            .field("registered_targets", &self.targets.len())
            .field("update_signal", &self.update_signal)
            .finish_non_exhaustive()
    }
}

impl MpvVulkanRenderContext {
    /// Create a Vulkan render context and immediately install its update signal.
    ///
    /// The API 2.6 check occurs before any native creation call.
    ///
    /// # Safety
    ///
    /// `mpv_handle` must be a live initialized handle from the same libmpv
    /// instance as `api`, and its core must outlive the returned context. Every
    /// host Vulkan object, enabled-extension string, enabled-feature chain, and
    /// queue callback described by `init` must satisfy `render_vk.h`. Queue
    /// access must follow the callback or external-serialization contract.
    pub(crate) unsafe fn create(
        api: MpvRenderApi,
        runtime: MpvClientApiVersion,
        mpv_handle: NonNull<c_void>,
        init: &mut MpvVulkanInitParams,
        drm: Option<&mut MpvDrmDisplayParamsV2>,
        update_signal: Arc<MpvRenderUpdateSignal>,
    ) -> Result<Self, MpvVulkanRenderError> {
        require_vulkan_render_api(runtime)?;

        let mut raw = ptr::null_mut();
        let drm_param = drm
            .map(|drm| MpvRenderParam {
                kind: MPV_RENDER_PARAM_DRM_DISPLAY_V2,
                data: ptr::from_mut(drm).cast(),
            })
            .unwrap_or_default();
        let mut params = [
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_API_TYPE,
                data: VULKAN_RENDER_API_NAME.as_ptr().cast_mut().cast(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_VULKAN_INIT_PARAMS,
                data: ptr::from_mut(init).cast(),
            },
            drm_param,
            MpvRenderParam::default(),
        ];
        // SAFETY: the caller guarantees a matching live handle and init graph;
        // the parameter array and pointees remain live for this call.
        let code = unsafe {
            (api.create)(&mut raw, mpv_handle.as_ptr(), params.as_mut_ptr())
        };
        check_native("mpv_render_context_create", code)?;
        let raw = NonNull::new(raw).ok_or(MpvVulkanRenderError::NullContext)?;

        // Registration owns no separate allocation: `update_signal` remains in
        // the context through callback removal and native free in Drop.
        unsafe {
            (api.set_update_callback)(
                raw.as_ptr(),
                Some(render_update_callback),
                Arc::as_ptr(&update_signal).cast_mut().cast(),
            )
        };

        Ok(Self {
            raw: Some(raw),
            api,
            update_signal,
            targets: HashMap::new(),
            not_sync: PhantomData,
        })
    }

    /// Consume pending renderer work and return libmpv's update bitset.
    pub(crate) fn update(&mut self) -> u64 {
        // SAFETY: this owner contains the live context and &mut serializes calls.
        unsafe { (self.api.update)(self.raw_ptr()) }
    }

    /// Render into one caller-owned target and record its immutable metadata.
    ///
    /// Repeated renders of the same image reuse the tracked registration. A
    /// metadata change is rejected before entering libmpv.
    ///
    /// # Safety
    ///
    /// Every Vulkan handle and state transition in `target` must satisfy the
    /// API 2.6 `mpv_vulkan_target` contract. The host must not destroy or race
    /// the target and must wait for its signal semaphore before using it.
    pub(crate) unsafe fn render(
        &mut self,
        target: &mut MpvVulkanTarget,
    ) -> Result<(), MpvVulkanRenderError> {
        if target.image == vk::Image::null() {
            return Err(MpvVulkanRenderError::NullTargetImage);
        }

        let image = target.image.as_raw();
        let actual = MpvVulkanTargetMetadata::from(&*target);
        if let Some(expected) = self.targets.get(&image).copied()
            && expected != actual
        {
            return Err(MpvVulkanRenderError::TargetMetadataMismatch {
                image,
                expected,
                actual,
            });
        }

        // Conservatively retain the attempted target before entering native
        // code. libmpv may cache its wrapper before reporting a later render
        // failure; keeping the image registered guarantees that teardown will
        // either unregister it or destroy the complete render context before
        // the host can retire the swapchain image.
        self.targets.entry(image).or_insert(actual);

        let mut block_for_target_time: c_int = 0;
        let mut params = [
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_VULKAN_TARGET,
                data: ptr::from_mut(target).cast(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: ptr::from_mut(&mut block_for_target_time).cast(),
            },
            MpvRenderParam::default(),
        ];
        // SAFETY: the caller guarantees target validity and &mut serializes all
        // operations on this render context.
        let code =
            unsafe { (self.api.render)(self.raw_ptr(), params.as_mut_ptr()) };
        check_native("mpv_render_context_render", code)?;
        Ok(())
    }

    /// Explicitly release mpv's cached wrapper for a target image.
    ///
    /// # Safety
    ///
    /// `image` must still be live, must not race GPU or CPU rendering, and the
    /// host must separately complete its own rendering and presentation before
    /// destroying the image or its swapchain.
    pub(crate) unsafe fn unregister_target(
        &mut self,
        mut image: vk::Image,
    ) -> Result<(), MpvVulkanRenderError> {
        let key = image.as_raw();
        if !self.targets.contains_key(&key) {
            return Err(MpvVulkanRenderError::TargetNotRegistered {
                image: key,
            });
        }

        let parameter = MpvRenderParam {
            kind: MPV_RENDER_PARAM_VULKAN_TARGET_UNREGISTER,
            data: ptr::from_mut(&mut image).cast(),
        };
        // SAFETY: the caller guarantees image lifetime and &mut prevents a
        // concurrent render/unregister through this wrapper.
        let code =
            unsafe { (self.api.set_parameter)(self.raw_ptr(), parameter) };
        check_native(
            "mpv_render_context_set_parameter(VULKAN_TARGET_UNREGISTER)",
            code,
        )?;
        self.targets.remove(&key);
        Ok(())
    }

    /// Report that the most recently rendered frame was presented.
    pub(crate) fn report_swap(&mut self) {
        // SAFETY: this owner contains the live context and &mut serializes calls.
        unsafe { (self.api.report_swap)(self.raw_ptr()) };
    }

    /// Number of image wrappers currently tracked by this context.
    #[cfg(test)]
    pub(crate) fn registered_target_count(&self) -> usize {
        self.targets.len()
    }

    fn raw_ptr(&self) -> *mut c_void {
        self.raw
            .expect("live render context must retain its native pointer")
            .as_ptr()
    }
}

impl Drop for MpvVulkanRenderContext {
    fn drop(&mut self) {
        let Some(raw) = self.raw.take() else {
            return;
        };

        // SAFETY: clearing the callback prevents future userdata access. Keep
        // the signal and all target metadata alive through native free, which
        // also releases any target wrappers not explicitly unregistered.
        unsafe {
            (self.api.set_update_callback)(raw.as_ptr(), None, ptr::null_mut());
            (self.api.free)(raw.as_ptr());
        }
        self.targets.clear();
    }
}

fn check_native(
    operation: &'static str,
    code: c_int,
) -> Result<(), MpvVulkanRenderError> {
    if code >= 0 {
        Ok(())
    } else {
        Err(MpvVulkanRenderError::NativeCall { operation, code })
    }
}

#[cfg(feature = "linked")]
unsafe extern "C" fn linked_render_context_create(
    result: *mut *mut c_void,
    handle: *mut c_void,
    params: *mut MpvRenderParam,
) -> c_int {
    // SAFETY: raw layouts are asserted below and pointers retain their identity.
    unsafe {
        libmpv2_sys::mpv_render_context_create(
            result.cast(),
            handle.cast(),
            params.cast(),
        )
    }
}

#[cfg(feature = "linked")]
unsafe extern "C" fn linked_render_context_set_parameter(
    context: *mut c_void,
    parameter: MpvRenderParam,
) -> c_int {
    let parameter = libmpv2_sys::mpv_render_param {
        type_: parameter.kind as _,
        data: parameter.data,
    };
    // SAFETY: context and parameter follow the generic libmpv render ABI.
    unsafe {
        libmpv2_sys::mpv_render_context_set_parameter(context.cast(), parameter)
    }
}

#[cfg(feature = "linked")]
unsafe extern "C" fn linked_render_context_set_update_callback(
    context: *mut c_void,
    callback: MpvRenderUpdateFn,
    userdata: *mut c_void,
) {
    // SAFETY: callback signatures are identical and userdata is caller-owned.
    unsafe {
        libmpv2_sys::mpv_render_context_set_update_callback(
            context.cast(),
            callback,
            userdata,
        )
    };
}

#[cfg(feature = "linked")]
unsafe extern "C" fn linked_render_context_update(context: *mut c_void) -> u64 {
    // SAFETY: context is a live libmpv render context.
    unsafe { libmpv2_sys::mpv_render_context_update(context.cast()) }
}

#[cfg(feature = "linked")]
unsafe extern "C" fn linked_render_context_render(
    context: *mut c_void,
    params: *mut MpvRenderParam,
) -> c_int {
    // SAFETY: raw parameter layout is asserted below.
    unsafe {
        libmpv2_sys::mpv_render_context_render(context.cast(), params.cast())
    }
}

#[cfg(feature = "linked")]
unsafe extern "C" fn linked_render_context_report_swap(context: *mut c_void) {
    // SAFETY: context is a live libmpv render context.
    unsafe { libmpv2_sys::mpv_render_context_report_swap(context.cast()) };
}

#[cfg(feature = "linked")]
unsafe extern "C" fn linked_render_context_free(context: *mut c_void) {
    // SAFETY: context is exclusively owned and will not be used again.
    unsafe { libmpv2_sys::mpv_render_context_free(context.cast()) };
}

#[cfg(feature = "linked")]
const _: () = {
    use std::mem::{align_of, offset_of, size_of};

    assert!(
        size_of::<MpvRenderParam>()
            == size_of::<libmpv2_sys::mpv_render_param>()
    );
    assert!(
        align_of::<MpvRenderParam>()
            == align_of::<libmpv2_sys::mpv_render_param>()
    );
    assert!(
        offset_of!(MpvRenderParam, kind)
            == offset_of!(libmpv2_sys::mpv_render_param, type_)
    );
    assert!(
        offset_of!(MpvRenderParam, data)
            == offset_of!(libmpv2_sys::mpv_render_param, data)
    );
};

#[cfg(test)]
mod tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicI32, AtomicUsize, Ordering},
    };

    use super::*;

    type InstalledCallback = (unsafe extern "C" fn(*mut c_void), usize);

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    static CALLBACK: Mutex<Option<InstalledCallback>> = Mutex::new(None);
    static CREATE_PARAM_KINDS: Mutex<Vec<c_int>> = Mutex::new(Vec::new());
    static CREATE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static RENDER_COUNT: AtomicUsize = AtomicUsize::new(0);
    static RENDER_RESULT: AtomicI32 = AtomicI32::new(0);
    static UNREGISTER_COUNT: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn fake_create(
        result: *mut *mut c_void,
        _handle: *mut c_void,
        params: *mut MpvRenderParam,
    ) -> c_int {
        CREATE_COUNT.fetch_add(1, Ordering::SeqCst);
        EVENTS.lock().unwrap().push("create");
        let mut kinds = CREATE_PARAM_KINDS.lock().unwrap();
        for index in 0..8 {
            // SAFETY: binding tests pass a terminated native parameter array.
            let kind = unsafe { (*params.add(index)).kind };
            kinds.push(kind);
            if kind == 0 {
                break;
            }
        }
        // SAFETY: tests pass a valid output pointer for this call.
        unsafe {
            *result = NonNull::<u8>::dangling().as_ptr().cast();
        }
        0
    }

    unsafe extern "C" fn fake_set_parameter(
        _context: *mut c_void,
        parameter: MpvRenderParam,
    ) -> c_int {
        if parameter.kind == MPV_RENDER_PARAM_VULKAN_TARGET_UNREGISTER {
            UNREGISTER_COUNT.fetch_add(1, Ordering::SeqCst);
            EVENTS.lock().unwrap().push("unregister");
        }
        0
    }

    unsafe extern "C" fn fake_set_update_callback(
        _context: *mut c_void,
        callback: MpvRenderUpdateFn,
        userdata: *mut c_void,
    ) {
        let mut installed = CALLBACK.lock().unwrap();
        if let Some(callback) = callback {
            EVENTS.lock().unwrap().push("set_callback");
            *installed = Some((callback, userdata as usize));
        } else {
            EVENTS.lock().unwrap().push("clear_callback");
            *installed = None;
        }
    }

    unsafe extern "C" fn fake_update(_context: *mut c_void) -> u64 {
        MPV_RENDER_UPDATE_FRAME
    }

    unsafe extern "C" fn fake_render(
        _context: *mut c_void,
        _params: *mut MpvRenderParam,
    ) -> c_int {
        RENDER_COUNT.fetch_add(1, Ordering::SeqCst);
        EVENTS.lock().unwrap().push("render");
        RENDER_RESULT.load(Ordering::SeqCst)
    }

    unsafe extern "C" fn fake_report_swap(_context: *mut c_void) {
        EVENTS.lock().unwrap().push("report_swap");
    }

    unsafe extern "C" fn fake_free(_context: *mut c_void) {
        EVENTS.lock().unwrap().push("free");
    }

    fn fake_api() -> MpvRenderApi {
        // SAFETY: every fake implements its matching ABI for test sentinels.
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

    fn reset() {
        EVENTS.lock().unwrap().clear();
        *CALLBACK.lock().unwrap() = None;
        CREATE_PARAM_KINDS.lock().unwrap().clear();
        CREATE_COUNT.store(0, Ordering::SeqCst);
        RENDER_COUNT.store(0, Ordering::SeqCst);
        RENDER_RESULT.store(0, Ordering::SeqCst);
        UNREGISTER_COUNT.store(0, Ordering::SeqCst);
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

    unsafe fn create_context(
        runtime: MpvClientApiVersion,
    ) -> Result<
        (MpvVulkanRenderContext, Arc<MpvRenderUpdateSignal>),
        MpvVulkanRenderError,
    > {
        let signal = MpvRenderUpdateSignal::for_current_thread();
        let mut init = dummy_init();
        // SAFETY: fake symbols accept the non-null sentinel and do not inspect
        // the deliberately inert Vulkan test values.
        let context = unsafe {
            MpvVulkanRenderContext::create(
                fake_api(),
                runtime,
                NonNull::<u8>::dangling().cast(),
                &mut init,
                None,
                Arc::clone(&signal),
            )
        }?;
        Ok((context, signal))
    }

    fn target(image: u64) -> MpvVulkanTarget {
        MpvVulkanTarget {
            image: vk::Image::from_raw(image),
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
    fn api_2_5_is_rejected_before_native_creation() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();

        let error = unsafe { create_context(MpvClientApiVersion::new(2, 5)) }
            .unwrap_err();
        assert_eq!(
            error,
            MpvVulkanRenderError::IncompatibleClientApi {
                runtime: MpvClientApiVersion::new(2, 5),
                required: VULKAN_RENDER_CLIENT_API,
            }
        );
        assert_eq!(CREATE_COUNT.load(Ordering::SeqCst), 0);
        assert!(EVENTS.lock().unwrap().is_empty());
    }

    #[test]
    fn api_2_6_installs_coalesces_and_clears_callback_before_free() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();

        let (mut context, signal) =
            unsafe { create_context(VULKAN_RENDER_CLIENT_API) }.unwrap();
        assert_eq!(context.update(), MPV_RENDER_UPDATE_FRAME);
        assert_send::<MpvVulkanRenderContext>();

        let (callback, userdata) = CALLBACK
            .lock()
            .unwrap()
            .expect("creation installs the update callback");
        for _ in 0..50 {
            // SAFETY: context retains callback userdata for this test.
            unsafe { callback(userdata as *mut c_void) };
        }
        assert_eq!(signal.notification_count(), 50);
        assert!(signal.take_pending());
        assert!(!signal.take_pending());

        drop(context);
        assert_eq!(
            *EVENTS.lock().unwrap(),
            ["create", "set_callback", "clear_callback", "free"]
        );
        assert!(CALLBACK.lock().unwrap().is_none());
    }

    #[test]
    fn drm_render_node_is_passed_during_context_creation() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();

        let signal = MpvRenderUpdateSignal::for_current_thread();
        let mut init = dummy_init();
        let mut drm = MpvDrmDisplayParamsV2::render_node(17);
        let context = unsafe {
            MpvVulkanRenderContext::create(
                fake_api(),
                VULKAN_RENDER_CLIENT_API,
                NonNull::<u8>::dangling().cast(),
                &mut init,
                Some(&mut drm),
                signal,
            )
        }
        .unwrap();

        assert_eq!(
            *CREATE_PARAM_KINDS.lock().unwrap(),
            [
                MPV_RENDER_PARAM_API_TYPE,
                MPV_RENDER_PARAM_VULKAN_INIT_PARAMS,
                MPV_RENDER_PARAM_DRM_DISPLAY_V2,
                0,
            ]
        );
        drop(context);
    }

    #[test]
    fn target_reuse_rejects_drift_and_requires_explicit_unregister() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();

        let (mut context, _signal) =
            unsafe { create_context(VULKAN_RENDER_CLIENT_API) }.unwrap();
        let mut first = target(11);
        unsafe { context.render(&mut first) }.unwrap();
        first.wait_value = 1;
        first.signal_value = 2;
        unsafe { context.render(&mut first) }.unwrap();
        assert_eq!(context.registered_target_count(), 1);
        assert_eq!(RENDER_COUNT.load(Ordering::SeqCst), 2);

        let mut drifted = first;
        drifted.extent.width += 1;
        assert!(matches!(
            unsafe { context.render(&mut drifted) },
            Err(MpvVulkanRenderError::TargetMetadataMismatch { image: 11, .. })
        ));
        assert_eq!(RENDER_COUNT.load(Ordering::SeqCst), 2);

        unsafe { context.unregister_target(first.image) }.unwrap();
        assert_eq!(context.registered_target_count(), 0);
        assert_eq!(UNREGISTER_COUNT.load(Ordering::SeqCst), 1);
        assert_eq!(
            unsafe { context.unregister_target(first.image) },
            Err(MpvVulkanRenderError::TargetNotRegistered { image: 11 })
        );
        assert_eq!(UNREGISTER_COUNT.load(Ordering::SeqCst), 1);

        unsafe { context.render(&mut first) }.unwrap();
        assert_eq!(context.registered_target_count(), 1);
        assert_eq!(RENDER_COUNT.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn failed_native_render_retains_target_until_explicit_unregister() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset();

        let (mut context, _signal) =
            unsafe { create_context(VULKAN_RENDER_CLIENT_API) }.unwrap();
        let mut attempted = target(17);
        RENDER_RESULT.store(-91, Ordering::SeqCst);

        assert!(matches!(
            unsafe { context.render(&mut attempted) },
            Err(MpvVulkanRenderError::NativeCall {
                operation: "mpv_render_context_render",
                code: -91,
            })
        ));
        assert_eq!(context.registered_target_count(), 1);

        RENDER_RESULT.store(0, Ordering::SeqCst);
        unsafe { context.unregister_target(attempted.image) }.unwrap();
        assert_eq!(context.registered_target_count(), 0);
        assert_eq!(UNREGISTER_COUNT.load(Ordering::SeqCst), 1);
        assert_eq!(
            *EVENTS.lock().unwrap(),
            ["create", "set_callback", "render", "unregister",]
        );
    }

    #[test]
    fn public_vulkan_abi_layout_matches_render_vk_header() {
        #[cfg(any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64")
        ))]
        {
            use std::mem::{align_of, offset_of, size_of};

            assert_eq!(
                (size_of::<MpvRenderParam>(), align_of::<MpvRenderParam>()),
                (16, 8)
            );
            assert_eq!(offset_of!(MpvRenderParam, data), 8);
            assert_eq!(
                (
                    size_of::<MpvDrmDisplayParamsV2>(),
                    align_of::<MpvDrmDisplayParamsV2>()
                ),
                (32, 8)
            );
            assert_eq!(offset_of!(MpvDrmDisplayParamsV2, fd), 0);
            assert_eq!(offset_of!(MpvDrmDisplayParamsV2, crtc_id), 4);
            assert_eq!(offset_of!(MpvDrmDisplayParamsV2, connector_id), 8);
            assert_eq!(
                offset_of!(MpvDrmDisplayParamsV2, atomic_request_ptr),
                16
            );
            assert_eq!(offset_of!(MpvDrmDisplayParamsV2, render_fd), 24);
            assert_eq!(
                (size_of::<MpvVulkanQueue>(), align_of::<MpvVulkanQueue>()),
                (8, 4)
            );
            assert_eq!(offset_of!(MpvVulkanQueue, queue_count), 4);
            assert_eq!(
                (
                    size_of::<MpvVulkanInitParams>(),
                    align_of::<MpvVulkanInitParams>()
                ),
                (112, 8)
            );
            assert_eq!(offset_of!(MpvVulkanInitParams, api_version), 8);
            assert_eq!(offset_of!(MpvVulkanInitParams, graphics_queue), 40);
            assert_eq!(offset_of!(MpvVulkanInitParams, enabled_extensions), 64);
            assert_eq!(offset_of!(MpvVulkanInitParams, enabled_features), 80);
            assert_eq!(offset_of!(MpvVulkanInitParams, lock_queue), 88);
            assert_eq!(offset_of!(MpvVulkanInitParams, queue_ctx), 104);
            assert_eq!(
                (size_of::<MpvVulkanTarget>(), align_of::<MpvVulkanTarget>()),
                (72, 8)
            );
            assert_eq!(offset_of!(MpvVulkanTarget, extent), 12);
            assert_eq!(offset_of!(MpvVulkanTarget, wait_semaphore), 40);
            assert_eq!(offset_of!(MpvVulkanTarget, signal_value), 64);
        }

        assert_eq!(MPV_RENDER_PARAM_DRM_DISPLAY_V2, 16);
        assert_eq!(MPV_RENDER_PARAM_VULKAN_INIT_PARAMS, 21);
        assert_eq!(MPV_RENDER_PARAM_VULKAN_TARGET, 22);
        assert_eq!(MPV_RENDER_PARAM_VULKAN_TARGET_UNREGISTER, 23);
    }

    fn assert_send<T: Send>() {}
}
