//! Wayland color-management capability selection for the hosted Vulkan surface.
//!
//! Initialization borrows Iced's live `wl_display` and `wl_surface`. A bounded
//! set of roundtrips is used before the first surface frame to discover globals,
//! finish the color-manager capability advertisement, and obtain the initial
//! preferred description. The Vulkan surface capability list is the source of
//! truth for the compatible fp16 + extended-linear-sRGB pairing. After
//! initialization, the guest connection never reads the Wayland socket:
//! compositor polling and frame preparation only dispatch events already read
//! by the host event loop and flush feedback requests.
//!
//! Ferrex deliberately does not create `wp_color_management_surface_v1`.
//! Vulkan WSI owns that unique per-`wl_surface` controller when it maps
//! `VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT`; a second controller would be a
//! fatal `surface_exists` protocol error. Preferred descriptions select the
//! current output target, including SDR fallback, without relabelling pixels
//! encoded for the WSI-owned source description.

use std::fmt;

use super::gpu_host::GpuHostWaylandWindow;
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::protocol::{
    wl_registry::{self, WlRegistry},
    wl_surface::WlSurface,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_surface_feedback_v1::{
        self, WpColorManagementSurfaceFeedbackV1,
    },
    wp_color_manager_v1::{self, WpColorManagerV1},
    wp_image_description_info_v1::{self, WpImageDescriptionInfoV1},
    wp_image_description_v1::{self, WpImageDescriptionV1},
};

const COLOR_MANAGER_INTERFACE: &str = "wp_color_manager_v1";
const GAMESCOPE_CONTROL_INTERFACE: &str = "gamescope_control";
const COLOR_MANAGER_MAX_VERSION: u32 = 2;

/// Typed result of the native Wayland color capability gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WaylandSurfaceColorDecision {
    /// Gamescope's existing Vulkan WSI HDR path is available.
    GamescopeHdr,
    /// Standard Wayland color-management-v1 and WSI scRGB are validated.
    WaylandScRgb,
    /// The hosted Vulkan path remains active with an advertised sRGB format.
    SdrFallback(WaylandSdrFallbackReason),
}

impl WaylandSurfaceColorDecision {
    pub(super) const fn uses_sc_rgb(self) -> bool {
        matches!(self, Self::GamescopeHdr | Self::WaylandScRgb)
    }
}

/// Structured reason that HDR/scRGB was not selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WaylandSdrFallbackReason {
    ForcedSdr,
    MissingWaylandHandle,
    UnsupportedWindowSystem,
    ColorManagementUnavailable,
    Rgba16FloatUnavailable,
    ProtocolSetupFailed,
    OutputSdr,
    OutputUnknown,
}

/// A complete compositor preference for this surface, not monitor EDID or a
/// Vulkan format capability. Unknown metadata conservatively selects SDR.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct OutputColorTarget {
    pub(super) hdr: bool,
    pub(super) known: bool,
    pub(super) reference_white_nits: f32,
    pub(super) peak_nits: f32,
    pub(super) headroom: f32,
    pub(super) generation: u64,
    pub(super) identity: Option<u64>,
    pub(super) transfer_function: Option<u32>,
}

impl OutputColorTarget {
    pub(super) const fn unknown() -> Self {
        Self {
            hdr: false,
            known: false,
            reference_white_nits: 80.0,
            peak_nits: 80.0,
            headroom: 1.0,
            generation: 0,
            identity: None,
            transfer_function: None,
        }
    }

    // Preserve the existing Gamescope WSI contract. This is capability-only
    // provenance, not a measured/preferred display peak; leave tone mapping to
    // Gamescope across the full scRGB signal range.
    const fn gamescope_capability() -> Self {
        Self {
            hdr: true,
            reference_white_nits: 203.0,
            peak_nits: 10000.0,
            headroom: 10000.0 / 203.0,
            ..Self::unknown()
        }
    }
}

impl Default for OutputColorTarget {
    fn default() -> Self {
        Self::unknown()
    }
}

/// Native selection retained between Iced policy and device creation.
pub(super) struct WaylandColorSelection {
    pub(super) decision: WaylandSurfaceColorDecision,
    pub(super) target: OutputColorTarget,
    pub(super) session: Option<WaylandColorSession>,
}

impl WaylandColorSelection {
    pub(super) const fn missing_window() -> Self {
        Self {
            decision: WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::MissingWaylandHandle,
            ),
            target: OutputColorTarget::unknown(),
            session: None,
        }
    }

    pub(super) const fn unsupported_window_system() -> Self {
        Self {
            decision: WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::UnsupportedWindowSystem,
            ),
            target: OutputColorTarget::unknown(),
            session: None,
        }
    }

    /// Inspect a foreign Wayland window and validate regular-Wayland scRGB.
    pub(super) fn discover(
        window: GpuHostWaylandWindow,
        rgba16_float_advertised: bool,
    ) -> Self {
        match Self::discover_inner(window, rgba16_float_advertised) {
            Ok(selection) => selection,
            Err(error) => {
                log::warn!(
                    "Wayland color-management setup failed; keeping the Vulkan host with an sRGB surface: {error}"
                );
                Self {
                    decision: WaylandSurfaceColorDecision::SdrFallback(
                        WaylandSdrFallbackReason::ProtocolSetupFailed,
                    ),
                    target: OutputColorTarget::unknown(),
                    session: None,
                }
            }
        }
    }

    fn discover_inner(
        window: GpuHostWaylandWindow,
        rgba16_float_advertised: bool,
    ) -> Result<Self, WaylandSetupError> {
        // SAFETY: Iced supplies the live foreign display and guarantees that a
        // retained GPU host is torn down before its window. The backend is in
        // guest mode and therefore never closes the borrowed connection.
        let backend =
            unsafe { Backend::from_foreign_display(window.display().cast()) };
        let connection = Connection::from_backend(backend);
        let mut event_queue = connection.new_event_queue();
        let queue_handle = event_queue.handle();
        let registry = connection.display().get_registry(&queue_handle, ());
        let mut state = WaylandColorState::default();

        event_queue.roundtrip(&mut state).map_err(|error| {
            WaylandSetupError::new("could not discover Wayland globals", error)
        })?;

        let gamescope_control = state
            .globals
            .iter()
            .any(|global| global.interface == GAMESCOPE_CONTROL_INTERFACE);
        let color_manager_global = state
            .globals
            .iter()
            .find(|global| global.interface == COLOR_MANAGER_INTERFACE)
            .cloned();

        if gamescope_control {
            event_queue.flush().map_err(|error| {
                WaylandSetupError::new(
                    "could not flush Gamescope capability probe cleanup",
                    error,
                )
            })?;
            return Ok(Self {
                decision: decide_surface_color(
                    WaylandColorCapabilities {
                        gamescope_control: true,
                        color_manager_v1: color_manager_global.is_some(),
                        rgba16_float: rgba16_float_advertised,
                    },
                    OutputColorTarget::gamescope_capability(),
                ),
                target: OutputColorTarget::gamescope_capability(),
                session: None,
            });
        }

        let Some(color_manager_global) = color_manager_global else {
            event_queue.flush().map_err(|error| {
                WaylandSetupError::new(
                    "could not flush Wayland capability probe cleanup",
                    error,
                )
            })?;
            return Ok(Self {
                decision: decide_surface_color(
                    WaylandColorCapabilities {
                        gamescope_control: false,
                        color_manager_v1: false,
                        rgba16_float: rgba16_float_advertised,
                    },
                    OutputColorTarget::unknown(),
                ),
                target: OutputColorTarget::unknown(),
                session: None,
            });
        };

        let manager: WpColorManagerV1 = registry.bind(
            color_manager_global.name,
            color_manager_global.version.min(COLOR_MANAGER_MAX_VERSION),
            &queue_handle,
            (),
        );
        event_queue.roundtrip(&mut state).map_err(|error| {
            WaylandSetupError::new(
                "could not receive Wayland color-manager capabilities",
                error,
            )
        })?;

        if !state.manager_done {
            manager.destroy();
            let _ = event_queue.flush();
            return Err(WaylandSetupError::message(
                "wp_color_manager_v1 capability advertisement did not finish with done",
            ));
        }

        if !state.perceptual_intent {
            manager.destroy();
            let _ = event_queue.flush();
            return Err(WaylandSetupError::message(
                "wp_color_manager_v1 did not advertise the mandatory perceptual rendering intent",
            ));
        }

        let capabilities = WaylandColorCapabilities {
            gamescope_control: false,
            color_manager_v1: true,
            rgba16_float: rgba16_float_advertised,
        };
        // SAFETY: this pointer is the live Ferrex-owned wl_surface paired with
        // the borrowed display. We create only a non-owning Rust proxy and
        // never send wl_surface.destroy.
        let surface_id = unsafe {
            ObjectId::from_ptr(WlSurface::interface(), window.surface().cast())
        }
        .map_err(|error| {
            WaylandSetupError::new(
                "could not identify the foreign Ferrex wl_surface",
                error,
            )
        })?;
        let surface = WlSurface::from_id(&connection, surface_id).map_err(
            |error| {
                WaylandSetupError::new(
                    "could not create a proxy for the foreign Ferrex wl_surface",
                    error,
                )
            },
        )?;

        let feedback =
            manager.get_surface_feedback(&surface, &queue_handle, ());
        state.preferred.parametric_supported = state.parametric_supported;
        state.preferred.request_initial(&feedback, &queue_handle);

        // ready -> get_information -> done requires two roundtrips. Allow one
        // replacement generation during startup, then continue asynchronously
        // in conservative SDR if the compositor has not finished yet.
        for _ in 0..3 {
            event_queue.roundtrip(&mut state).map_err(|error| {
                WaylandSetupError::new(
                    "could not receive the initial preferred image information",
                    error,
                )
            })?;
            if state.preferred.information_complete {
                break;
            }
        }

        event_queue.flush().map_err(|error| {
            WaylandSetupError::new(
                "could not flush Wayland color-management setup",
                error,
            )
        })?;

        let target = state.preferred.target;
        let decision = decide_surface_color(capabilities, target);
        state.preferred.changed_pending = false;
        if decision == WaylandSurfaceColorDecision::WaylandScRgb {
            log::info!(
                "Regular Wayland scRGB capability gate passed: active output metadata={target:?}; Vulkan WSI owns source tagging"
            );
        }
        log::info!(
            "Wayland output color selection: decision={decision:?}, target={target:?}; Vulkan WSI owns source tagging"
        );

        Ok(Self {
            decision,
            target,
            session: Some(WaylandColorSession {
                _connection: connection,
                event_queue,
                state,
                _registry: registry,
                manager: Some(manager),
                _surface: surface,
                feedback: Some(feedback),
                dispatch_failed: false,
            }),
        })
    }
}

/// Live protocol state tied to the exact foreign `wl_surface`.
pub(super) struct WaylandColorSession {
    _connection: Connection,
    event_queue: EventQueue<WaylandColorState>,
    state: WaylandColorState,
    // wl_registry has no destructor request; retain its proxy until the guest
    // backend is dropped so global events remain safely queue-owned.
    _registry: WlRegistry,
    manager: Option<WpColorManagerV1>,
    // A non-owning proxy. It is deliberately never destroyed by this module.
    _surface: WlSurface,
    feedback: Option<WpColorManagementSurfaceFeedbackV1>,
    dispatch_failed: bool,
}

impl WaylandColorSession {
    pub(super) fn target(&self) -> OutputColorTarget {
        self.state.preferred.target
    }

    /// Process only events the host event loop has already read.
    pub(super) fn pump_guest_queue(
        &mut self,
    ) -> Result<Option<OutputColorTarget>, String> {
        if self.dispatch_failed {
            return Ok(None);
        }

        if let Err(error) = self.event_queue.dispatch_pending(&mut self.state) {
            self.dispatch_failed = true;
            return Err(format!(
                "could not dispatch pending Wayland color events: {error}"
            ));
        }

        self.event_queue.flush().map_err(|error| {
            self.dispatch_failed = true;
            format!("could not flush Wayland color requests: {error}")
        })?;

        Ok(self.state.preferred.take_changed_pending().then(|| {
            let target = self.target();
            log::info!("Wayland output color target changed: {target:?}");
            target
        }))
    }

    fn destroy(&mut self) {
        if let Some(feedback) = self.feedback.take() {
            feedback.destroy();
        }
        self.state.preferred.destroy_description();
        if let Some(manager) = self.manager.take() {
            manager.destroy();
        }
        let _ = self.event_queue.flush();
    }
}

impl Drop for WaylandColorSession {
    fn drop(&mut self) {
        // All extension objects are explicitly destroyed while the borrowed
        // wl_surface is still live. The foreign surface itself remains owned
        // and destroyed by Iced/winit.
        self.destroy();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WaylandColorCapabilities {
    gamescope_control: bool,
    color_manager_v1: bool,
    rgba16_float: bool,
}

const fn decide_surface_color(
    capabilities: WaylandColorCapabilities,
    target: OutputColorTarget,
) -> WaylandSurfaceColorDecision {
    if capabilities.gamescope_control {
        return if capabilities.rgba16_float {
            WaylandSurfaceColorDecision::GamescopeHdr
        } else {
            WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::Rgba16FloatUnavailable,
            )
        };
    }
    if !capabilities.color_manager_v1 {
        return WaylandSurfaceColorDecision::SdrFallback(
            WaylandSdrFallbackReason::ColorManagementUnavailable,
        );
    }
    if !capabilities.rgba16_float {
        return WaylandSurfaceColorDecision::SdrFallback(
            WaylandSdrFallbackReason::Rgba16FloatUnavailable,
        );
    }
    if !target.known {
        return WaylandSurfaceColorDecision::SdrFallback(
            WaylandSdrFallbackReason::OutputUnknown,
        );
    }
    if !target.hdr {
        return WaylandSurfaceColorDecision::SdrFallback(
            WaylandSdrFallbackReason::OutputSdr,
        );
    }
    WaylandSurfaceColorDecision::WaylandScRgb
}

#[derive(Debug, Clone)]
struct AdvertisedGlobal {
    name: u32,
    interface: String,
    version: u32,
}

#[derive(Debug, Default)]
struct PreferredDescriptionState {
    parametric_supported: bool,
    generation: u64,
    advertised_identity: Option<u64>,
    ready_identity: Option<u64>,
    description: Option<WpImageDescriptionV1>,
    information: PreferredImageInformation,
    information_requested: bool,
    information_complete: bool,
    target: OutputColorTarget,
    changed_pending: bool,
}

#[derive(Debug, Clone, Copy)]
struct DescriptionGeneration(u64);

#[derive(Debug, Clone, Copy)]
struct InformationGeneration {
    generation: u64,
    identity: u64,
}

/// Accumulated only until the matching information object's done event.
/// No individual event is sufficient to enable HDR.
#[derive(Debug, Default)]
struct PreferredImageInformation {
    transfer_function: Option<wp_color_manager_v1::TransferFunction>,
    transfer_power: Option<u32>,
    unknown_transfer: bool,
    primaries: Option<[i32; 8]>,
    named_primaries: Option<u32>,
    luminances: Option<(u32, u32, u32)>,
    target_primaries: Option<[i32; 8]>,
    target_luminance: Option<(u32, u32)>,
    target_max_cll: Option<u32>,
    target_max_fall: Option<u32>,
    icc: bool,
}

impl PreferredImageInformation {
    fn target(
        &self,
        generation: u64,
        identity: Option<u64>,
    ) -> OutputColorTarget {
        let mut target = OutputColorTarget {
            generation,
            identity,
            transfer_function: self.transfer_function.map(|tf| tf as u32),
            ..OutputColorTarget::unknown()
        };
        let Some((minimum, maximum, reference)) = self.luminances else {
            return target;
        };
        let Some((target_minimum, target_maximum)) = self.target_luminance
        else {
            return target;
        };
        if self.icc
            || self.unknown_transfer
            || self.primaries.is_none()
            || self.target_primaries.is_none()
            || (self.transfer_function.is_none()
                && !self.transfer_power.is_some_and(|power| power > 0))
            || reference == 0
            || maximum == 0
            || target_maximum == 0
            || target_maximum < reference
            || u64::from(minimum) >= u64::from(maximum) * 10000
            || u64::from(minimum) >= u64::from(reference) * 10000
            || u64::from(target_minimum) >= u64::from(target_maximum) * 10000
        {
            return target;
        }

        target.known = true;
        target.reference_white_nits = reference as f32;
        target.peak_nits = target_maximum as f32;
        target.headroom = target.peak_nits / target.reference_white_nits;
        // Wide-gamut SDR/EDID metadata alone is not HDR. The preferred signal
        // must support HDR and its actual target volume must have headroom.
        use wp_color_manager_v1::TransferFunction as Tf;
        let hdr_encoding = matches!(
            self.transfer_function,
            Some(Tf::St2084Pq | Tf::Hlg | Tf::ExtLinear)
        ) || (self.transfer_function.is_none()
            && self.transfer_power == Some(10000));
        target.hdr = hdr_encoding && target.headroom > 1.0;
        target
    }
}

impl PreferredDescriptionState {
    fn request_initial(
        &mut self,
        feedback: &WpColorManagementSurfaceFeedbackV1,
        queue_handle: &QueueHandle<WaylandColorState>,
    ) {
        self.request_description(feedback, queue_handle, None);
    }

    fn request_description(
        &mut self,
        feedback: &WpColorManagementSurfaceFeedbackV1,
        queue_handle: &QueueHandle<WaylandColorState>,
        identity: Option<u64>,
    ) {
        self.begin_generation(identity);
        self.destroy_description();
        // Parametric feedback avoids trying to infer HDR from an opaque ICC
        // profile, while supporting this request from protocol version 1.
        let tag = DescriptionGeneration(self.generation);
        self.description = Some(if self.parametric_supported {
            feedback.get_preferred_parametric(queue_handle, tag)
        } else {
            feedback.get_preferred(queue_handle, tag)
        });
    }

    fn begin_generation(&mut self, identity: Option<u64>) {
        self.generation = self.generation.saturating_add(1);
        self.advertised_identity = identity;
        self.ready_identity = None;
        self.information = PreferredImageInformation::default();
        self.information_requested = false;
        self.information_complete = false;
        self.publish(OutputColorTarget {
            generation: self.generation,
            identity,
            ..OutputColorTarget::unknown()
        });
    }

    fn needs_replacement_for(&self, identity: u64) -> bool {
        self.ready_identity != Some(identity)
            && self.advertised_identity != Some(identity)
    }

    fn mark_ready(
        &mut self,
        proxy: &WpImageDescriptionV1,
        generation: u64,
        identity: u64,
    ) -> bool {
        if generation == self.generation
            && !self.information_requested
            && self
                .description
                .as_ref()
                .is_some_and(|description| description.id() == proxy.id())
        {
            self.ready_identity = Some(identity);
            self.information_requested = true;
            true
        } else {
            false
        }
    }

    fn mark_failed(
        &mut self,
        proxy: &WpImageDescriptionV1,
        generation: u64,
    ) -> bool {
        if generation == self.generation
            && self
                .description
                .as_ref()
                .is_some_and(|description| description.id() == proxy.id())
        {
            self.ready_identity = None;
            self.information_complete = true;
            self.publish(OutputColorTarget {
                generation: self.generation,
                identity: self.advertised_identity,
                ..OutputColorTarget::unknown()
            });
            true
        } else {
            false
        }
    }

    fn accepts_information(&self, tag: InformationGeneration) -> bool {
        !self.information_complete
            && self.generation == tag.generation
            && self.ready_identity == Some(tag.identity)
    }

    fn finish_information(&mut self, tag: InformationGeneration) -> bool {
        if !self.accepts_information(tag) {
            return false;
        }
        self.information_complete = true;
        self.publish(
            self.information
                .target(self.generation, self.ready_identity),
        );
        true
    }

    fn publish(&mut self, target: OutputColorTarget) {
        if self.target != target {
            self.target = target;
            self.changed_pending = true;
        }
    }

    fn destroy_description(&mut self) {
        if let Some(description) = self.description.take() {
            description.destroy();
        }
    }

    fn take_changed_pending(&mut self) -> bool {
        std::mem::take(&mut self.changed_pending)
    }
}

#[derive(Debug, Default)]
struct WaylandColorState {
    globals: Vec<AdvertisedGlobal>,
    parametric_supported: bool,
    perceptual_intent: bool,
    manager_done: bool,
    preferred: PreferredDescriptionState,
}

impl Dispatch<WlRegistry, ()> for WaylandColorState {
    fn event(
        state: &mut Self,
        _proxy: &WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => state.globals.push(AdvertisedGlobal {
                name,
                interface,
                version,
            }),
            wl_registry::Event::GlobalRemove { name } => {
                state.globals.retain(|global| global.name != name);
            }
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagerV1, ()> for WaylandColorState {
    fn event(
        state: &mut Self,
        _proxy: &WpColorManagerV1,
        event: wp_color_manager_v1::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        match event {
            wp_color_manager_v1::Event::SupportedFeature {
                feature: WEnum::Value(wp_color_manager_v1::Feature::Parametric),
            } => state.parametric_supported = true,
            wp_color_manager_v1::Event::SupportedIntent {
                render_intent:
                    WEnum::Value(wp_color_manager_v1::RenderIntent::Perceptual),
            } => state.perceptual_intent = true,
            wp_color_manager_v1::Event::Done => state.manager_done = true,
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementSurfaceFeedbackV1, ()> for WaylandColorState {
    fn event(
        state: &mut Self,
        proxy: &WpColorManagementSurfaceFeedbackV1,
        event: wp_color_management_surface_feedback_v1::Event,
        _data: &(),
        _connection: &Connection,
        queue_handle: &QueueHandle<Self>,
    ) {
        let identity = match event {
            wp_color_management_surface_feedback_v1::Event::PreferredChanged {
                identity,
            } => u64::from(identity),
            wp_color_management_surface_feedback_v1::Event::PreferredChanged2 {
                identity_hi,
                identity_lo,
            } => (u64::from(identity_hi) << 32) | u64::from(identity_lo),
            _ => return,
        };
        // A compositor may send an initial preferred_changed, but the protocol
        // does not require one. Reuse a description only when its ready identity
        // proves it is the advertised preference; otherwise fetch the current
        // description. This makes the first real output migration observable
        // without churning on duplicate same-identity notifications.
        if state.preferred.needs_replacement_for(identity) {
            log::info!(
                "Wayland preferred image description changed: identity={identity}"
            );
            state.preferred.request_description(
                proxy,
                queue_handle,
                Some(identity),
            );
        }
    }
}

impl Dispatch<WpImageDescriptionV1, DescriptionGeneration>
    for WaylandColorState
{
    fn event(
        state: &mut Self,
        proxy: &WpImageDescriptionV1,
        event: wp_image_description_v1::Event,
        data: &DescriptionGeneration,
        _connection: &Connection,
        queue_handle: &QueueHandle<Self>,
    ) {
        match event {
            wp_image_description_v1::Event::Ready { identity } => {
                state.preferred_description_ready(
                    proxy,
                    data.0,
                    u64::from(identity),
                    queue_handle,
                );
            }
            wp_image_description_v1::Event::Ready2 {
                identity_hi,
                identity_lo,
            } => state.preferred_description_ready(
                proxy,
                data.0,
                (u64::from(identity_hi) << 32) | u64::from(identity_lo),
                queue_handle,
            ),
            wp_image_description_v1::Event::Failed { cause, msg } => {
                if state.preferred.mark_failed(proxy, data.0) {
                    log::warn!(
                        "Wayland preferred image description failed: generation={}, advertised_identity={:?}, cause={cause:?}, message={msg}; using SDR until a new preference arrives",
                        state.preferred.generation,
                        state.preferred.advertised_identity,
                    );
                }
            }
            _ => {}
        }
    }
}

impl WaylandColorState {
    fn preferred_description_ready(
        &mut self,
        proxy: &WpImageDescriptionV1,
        generation: u64,
        identity: u64,
        queue_handle: &QueueHandle<Self>,
    ) {
        if self.preferred.mark_ready(proxy, generation, identity) {
            log::info!(
                "Wayland preferred image description ready: generation={generation}, identity={identity}"
            );
            // Unlike create_windows_scrgb, a compositor's preferred
            // description permits get_information after ready.
            proxy.get_information(
                queue_handle,
                InformationGeneration {
                    generation,
                    identity,
                },
            );
        }
    }
}

impl Dispatch<WpImageDescriptionInfoV1, InformationGeneration>
    for WaylandColorState
{
    fn event(
        state: &mut Self,
        _proxy: &WpImageDescriptionInfoV1,
        event: wp_image_description_info_v1::Event,
        data: &InformationGeneration,
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        if !state.preferred.accepts_information(*data) {
            return;
        }
        use wp_image_description_info_v1::Event;
        let info = &mut state.preferred.information;
        match event {
            Event::TfNamed {
                tf: WEnum::Value(tf),
            } => info.transfer_function = Some(tf),
            Event::TfNamed {
                tf: WEnum::Unknown(_),
            } => info.unknown_transfer = true,
            Event::TfPower { eexp } => info.transfer_power = Some(eexp),
            Event::Primaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                w_x,
                w_y,
            } => {
                info.primaries = Some([r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y]);
            }
            Event::PrimariesNamed { primaries } => {
                info.named_primaries = Some(primaries.into())
            }
            Event::Luminances {
                min_lum,
                max_lum,
                reference_lum,
            } => {
                info.luminances = Some((min_lum, max_lum, reference_lum));
            }
            Event::TargetPrimaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                w_x,
                w_y,
            } => {
                info.target_primaries =
                    Some([r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y]);
            }
            Event::TargetLuminance { min_lum, max_lum } => {
                info.target_luminance = Some((min_lum, max_lum));
            }
            Event::TargetMaxCll { max_cll } => {
                info.target_max_cll = Some(max_cll)
            }
            Event::TargetMaxFall { max_fall } => {
                info.target_max_fall = Some(max_fall)
            }
            Event::IccFile { .. } => info.icc = true,
            Event::Done => {
                if state.preferred.finish_information(*data) {
                    log::debug!(
                        "Wayland preferred information complete: target={:?}, metadata={:?}",
                        state.preferred.target,
                        state.preferred.information,
                    );
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug)]
struct WaylandSetupError(String);

impl WaylandSetupError {
    fn new(context: &str, error: impl fmt::Display) -> Self {
        Self(format!("{context}: {error}"))
    }

    fn message(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for WaylandSetupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capabilities() -> WaylandColorCapabilities {
        WaylandColorCapabilities {
            gamescope_control: false,
            color_manager_v1: true,
            rgba16_float: true,
        }
    }

    fn pq_information() -> PreferredImageInformation {
        PreferredImageInformation {
            transfer_function: Some(
                wp_color_manager_v1::TransferFunction::St2084Pq,
            ),
            primaries: Some([
                640000, 330000, 300000, 600000, 150000, 60000, 312700, 329000,
            ]),
            target_primaries: Some([
                640000, 330000, 300000, 600000, 150000, 60000, 312700, 329000,
            ]),
            luminances: Some((0, 10000, 203)),
            target_luminance: Some((5, 1000)),
            ..PreferredImageInformation::default()
        }
    }

    #[test]
    fn capability_without_current_output_information_is_sdr() {
        assert_eq!(
            decide_surface_color(capabilities(), OutputColorTarget::unknown()),
            WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::OutputUnknown
            ),
        );
    }

    #[test]
    fn current_pq_target_requires_float_transport_and_uses_target_peak() {
        let target = pq_information().target(1, Some(10));
        assert!(target.known && target.hdr);
        assert_eq!(target.reference_white_nits, 203.0);
        assert_eq!(target.peak_nits, 1000.0);
        assert_eq!(target.headroom, 1000.0 / 203.0);
        assert_eq!(
            decide_surface_color(capabilities(), target),
            WaylandSurfaceColorDecision::WaylandScRgb
        );
        let mut caps = capabilities();
        caps.rgba16_float = false;
        assert_eq!(
            decide_surface_color(caps, target),
            WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::Rgba16FloatUnavailable
            )
        );
    }

    #[test]
    fn hdr_signal_container_without_target_headroom_falls_back() {
        let mut info = pq_information();
        info.target_luminance = Some((0, 203));
        let target = info.target(1, Some(10));
        assert!(target.known);
        assert!(!target.hdr);
        assert_eq!(
            decide_surface_color(capabilities(), target),
            WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::OutputSdr
            )
        );
    }

    #[test]
    fn extended_linear_preference_uses_headroom_beyond_nominal_signal_range() {
        let mut info = pq_information();
        info.transfer_function =
            Some(wp_color_manager_v1::TransferFunction::ExtLinear);
        // Extended target volumes may put reference white above the primary
        // nominal 0..1 range: scRGB 1.0 is 80 nits, graphics white is 203.
        info.luminances = Some((0, 80, 203));
        let target = info.target(1, Some(10));
        assert!(target.known && target.hdr);
        assert_eq!(target.peak_nits, 1000.0);
    }

    #[test]
    fn target_below_reference_white_cannot_publish_a_render_contract() {
        let mut state = PreferredDescriptionState::default();
        state.begin_generation(Some(10));
        state.ready_identity = Some(10);
        state.information = pq_information();
        state.information.target_luminance = Some((0, 202));
        assert!(state.finish_information(InformationGeneration {
            generation: state.generation,
            identity: 10,
        }));
        assert!(!state.target.known && !state.target.hdr);
        assert_eq!(state.target.reference_white_nits, 80.0);
        assert_eq!(state.target.peak_nits, 80.0);
        assert_eq!(
            decide_surface_color(capabilities(), state.target),
            WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::OutputUnknown
            )
        );
    }

    #[test]
    fn sdr_encoding_cannot_gain_hdr_from_edid_peak() {
        let mut info = pq_information();
        info.transfer_function =
            Some(wp_color_manager_v1::TransferFunction::Gamma22);
        info.luminances = Some((2000, 80, 80));
        let target = info.target(1, Some(10));
        assert!(target.known);
        assert!(!target.hdr);
    }

    #[test]
    fn partial_or_invalid_information_cannot_enable_hdr() {
        let mut info = pq_information();
        info.target_luminance = None;
        assert!(!info.target(1, Some(10)).known);
        info.target_luminance = Some((5, 1000));
        info.luminances = Some((0, 10000, 0));
        assert!(!info.target(1, Some(10)).known);
        info.luminances = Some((0, 10000, 203));
        info.unknown_transfer = true;
        assert!(!info.target(1, Some(10)).known);
    }

    #[test]
    fn delayed_hdr_information_cannot_override_new_sdr_generation() {
        let mut state = PreferredDescriptionState::default();
        state.begin_generation(Some(10));
        state.ready_identity = Some(10);
        let old = InformationGeneration {
            generation: state.generation,
            identity: 10,
        };
        state.information = pq_information();

        state.begin_generation(Some(11));
        assert!(!state.target.hdr);
        assert!(!state.accepts_information(old));
        assert!(!state.finish_information(old));

        state.ready_identity = Some(11);
        state.information = pq_information();
        state.information.transfer_function =
            Some(wp_color_manager_v1::TransferFunction::Gamma22);
        state.information.luminances = Some((2000, 80, 80));
        state.information.target_luminance = Some((2000, 80));
        let current = InformationGeneration {
            generation: state.generation,
            identity: 11,
        };
        assert!(state.finish_information(current));
        assert!(state.target.known && !state.target.hdr);
        assert!(!state.finish_information(old));
        assert_eq!(state.target.identity, Some(11));
    }

    #[test]
    fn completed_information_publishes_once_and_duplicate_identity_does_not_invalidate()
     {
        let mut state = PreferredDescriptionState::default();
        state.begin_generation(Some(10));
        assert!(!state.needs_replacement_for(10));
        state.ready_identity = Some(10);
        state.information = pq_information();
        let current = InformationGeneration {
            generation: state.generation,
            identity: 10,
        };
        assert!(!state.target.hdr);
        assert!(state.finish_information(current));
        assert!(state.target.hdr);
        assert!(state.take_changed_pending());
        assert!(!state.take_changed_pending());
        assert!(!state.finish_information(current));
        assert!(!state.needs_replacement_for(10));
        assert!(state.needs_replacement_for(11));
        assert!(state.target.hdr);
    }

    #[test]
    fn gamescope_retains_capability_only_full_signal_range() {
        let mut caps = capabilities();
        caps.gamescope_control = true;
        caps.color_manager_v1 = false;
        let target = OutputColorTarget::gamescope_capability();
        assert!(!target.known);
        assert_eq!(target.peak_nits, 10000.0);
        assert_eq!(
            decide_surface_color(caps, target),
            WaylandSurfaceColorDecision::GamescopeHdr
        );
    }
}
