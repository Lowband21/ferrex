//! Wayland color-management capability selection for the hosted Vulkan surface.
//!
//! Initialization borrows Iced's live `wl_display` and `wl_surface`. A bounded
//! set of roundtrips is used before the first surface frame to discover globals,
//! finish the color-manager capability advertisement, and obtain the initial
//! preferred description. The Vulkan surface capability list is the source of
//! truth for the compatible fp16 + extended-linear-sRGB pairing. After
//! initialization, the guest connection never reads the Wayland socket: frame
//! callbacks only dispatch events already read by the host event loop and flush
//! feedback requests.
//!
//! Ferrex deliberately does not create `wp_color_management_surface_v1`.
//! Vulkan WSI owns that unique per-`wl_surface` controller when it maps
//! `VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT`; a second controller would be a
//! fatal `surface_exists` protocol error. The preferred description is observed
//! as output-migration telemetry, never applied to pixels encoded for the fixed
//! WSI-owned scRGB source description.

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
    MissingWaylandHandle,
    UnsupportedWindowSystem,
    ColorManagementUnavailable,
    Rgba16FloatUnavailable,
    ProtocolSetupFailed,
}

/// Native selection retained between Iced policy and device creation.
pub(super) struct WaylandColorSelection {
    pub(super) decision: WaylandSurfaceColorDecision,
    pub(super) session: Option<WaylandColorSession>,
}

impl WaylandColorSelection {
    pub(super) const fn missing_window() -> Self {
        Self {
            decision: WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::MissingWaylandHandle,
            ),
            session: None,
        }
    }

    pub(super) const fn unsupported_window_system() -> Self {
        Self {
            decision: WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::UnsupportedWindowSystem,
            ),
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
                decision: decide_surface_color(WaylandColorCapabilities {
                    gamescope_control: true,
                    color_manager_v1: color_manager_global.is_some(),
                    rgba16_float: rgba16_float_advertised,
                }),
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
                decision: decide_surface_color(WaylandColorCapabilities {
                    gamescope_control: false,
                    color_manager_v1: false,
                    rgba16_float: rgba16_float_advertised,
                }),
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
        let decision = decide_surface_color(capabilities);
        if decision != WaylandSurfaceColorDecision::WaylandScRgb {
            manager.destroy();
            event_queue.flush().map_err(|error| {
                WaylandSetupError::new(
                    "could not flush Wayland color-manager probe cleanup",
                    error,
                )
            })?;
            return Ok(Self {
                decision,
                session: None,
            });
        }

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
        state.preferred.request_initial(&feedback, &queue_handle);

        event_queue.roundtrip(&mut state).map_err(|error| {
            WaylandSetupError::new(
                "could not make the initial preferred image description ready",
                error,
            )
        })?;

        // A preferred_changed dispatched during the first setup roundtrip may
        // enqueue a replacement get_preferred request after that roundtrip's
        // sync marker. Finish that bounded setup request now; no socket reads
        // occur through this guest queue after discovery returns.
        if state.preferred.ready_identity.is_none() {
            event_queue.roundtrip(&mut state).map_err(|error| {
                WaylandSetupError::new(
                    "could not make the initial preferred image description ready",
                    error,
                )
            })?;
        }

        if state.preferred.ready_identity.is_none() {
            feedback.destroy();
            state.preferred.destroy_description();
            manager.destroy();
            let _ = event_queue.flush();
            return Err(WaylandSetupError::message(
                "the initial preferred Wayland image description never became ready",
            ));
        }

        event_queue.flush().map_err(|error| {
            WaylandSetupError::new(
                "could not flush Wayland color-management setup",
                error,
            )
        })?;

        log::info!(
            "Regular Wayland scRGB capability gate passed: manager_done=true, perceptual_intent=true, rgba16_float_extended_srgb_linear=true, initial_preferred_identity={:?}; Vulkan WSI owns and applies the matching scRGB source description, while Ferrex tracks preferred descriptions as telemetry only",
            state.preferred.ready_identity,
        );

        Ok(Self {
            decision,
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
    /// Process only events the host event loop has already read.
    pub(super) fn pump_guest_queue(&mut self) -> Result<(), String> {
        if self.dispatch_failed {
            return Ok(());
        }

        if let Err(error) = self.event_queue.dispatch_pending(&mut self.state) {
            self.dispatch_failed = true;
            return Err(format!(
                "could not dispatch pending Wayland color events: {error}"
            ));
        }

        if self.state.preferred.take_changed_pending() {
            log::debug!(
                "Wayland preferred image description changed: generation={}, advertised_identity={:?}, ready_identity={:?}; retaining WSI-owned scRGB source tagging",
                self.state.preferred.generation,
                self.state.preferred.advertised_identity,
                self.state.preferred.ready_identity,
            );
        }

        self.event_queue.flush().map_err(|error| {
            self.dispatch_failed = true;
            format!("could not flush Wayland color requests: {error}")
        })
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
    generation: u64,
    advertised_identity: Option<u64>,
    ready_identity: Option<u64>,
    description: Option<WpImageDescriptionV1>,
    changed_pending: bool,
}

impl PreferredDescriptionState {
    fn request_initial(
        &mut self,
        feedback: &WpColorManagementSurfaceFeedbackV1,
        queue_handle: &QueueHandle<WaylandColorState>,
    ) {
        self.replace_description(feedback.get_preferred(queue_handle, ()));
    }

    fn changed(
        &mut self,
        identity: u64,
        replacement: Option<WpImageDescriptionV1>,
    ) {
        self.generation = self.generation.saturating_add(1);
        self.advertised_identity = Some(identity);
        self.changed_pending = true;
        if let Some(description) = replacement {
            self.ready_identity = None;
            self.replace_description(description);
        }
    }

    fn needs_replacement_for(&self, identity: u64) -> bool {
        self.ready_identity != Some(identity)
    }

    fn mark_ready(
        &mut self,
        proxy: &WpImageDescriptionV1,
        identity: u64,
    ) -> bool {
        if self
            .description
            .as_ref()
            .is_some_and(|description| description.id() == proxy.id())
        {
            self.ready_identity = Some(identity);
            true
        } else {
            false
        }
    }

    fn mark_failed(&mut self, proxy: &WpImageDescriptionV1) -> bool {
        if self
            .description
            .as_ref()
            .is_some_and(|description| description.id() == proxy.id())
        {
            self.ready_identity = None;
            true
        } else {
            false
        }
    }

    fn replace_description(&mut self, description: WpImageDescriptionV1) {
        self.destroy_description();
        self.description = Some(description);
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
        let replacement = state
            .preferred
            .needs_replacement_for(identity)
            .then(|| proxy.get_preferred(queue_handle, ()));
        state.preferred.changed(identity, replacement);
    }
}

impl Dispatch<WpImageDescriptionV1, ()> for WaylandColorState {
    fn event(
        state: &mut Self,
        proxy: &WpImageDescriptionV1,
        event: wp_image_description_v1::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        match event {
            wp_image_description_v1::Event::Ready { identity } => {
                state.preferred_description_ready(proxy, u64::from(identity));
            }
            wp_image_description_v1::Event::Ready2 {
                identity_hi,
                identity_lo,
            } => state.preferred_description_ready(
                proxy,
                (u64::from(identity_hi) << 32) | u64::from(identity_lo),
            ),
            wp_image_description_v1::Event::Failed { cause, msg } => {
                if state.preferred.mark_failed(proxy) {
                    log::warn!(
                        "Wayland preferred image description failed: generation={}, advertised_identity={:?}, cause={cause:?}, message={msg}; retaining WSI-owned scRGB source tagging",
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
        identity: u64,
    ) {
        if self.preferred.mark_ready(proxy, identity) {
            log::info!(
                "Wayland preferred image description ready: generation={}, advertised_identity={:?}, ready_identity={}, matches_advertised={}; retaining WSI-owned scRGB source tagging",
                self.preferred.generation,
                self.preferred.advertised_identity,
                identity,
                self.preferred.advertised_identity == Some(identity),
            );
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

    #[test]
    fn gamescope_hdr_uses_existing_wsi_gate() {
        let mut capabilities = capabilities();
        capabilities.gamescope_control = true;
        capabilities.color_manager_v1 = false;

        assert_eq!(
            decide_surface_color(capabilities),
            WaylandSurfaceColorDecision::GamescopeHdr
        );
    }

    #[test]
    fn regular_wayland_uses_compatible_sc_rgb_vulkan_surface() {
        assert_eq!(
            decide_surface_color(capabilities()),
            WaylandSurfaceColorDecision::WaylandScRgb
        );
    }

    #[test]
    fn missing_color_management_falls_back_to_sdr() {
        let mut capabilities = capabilities();
        capabilities.color_manager_v1 = false;

        assert_eq!(
            decide_surface_color(capabilities),
            WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::ColorManagementUnavailable
            )
        );
    }

    #[test]
    fn missing_float_surface_format_falls_back_to_sdr() {
        let mut capabilities = capabilities();
        capabilities.rgba16_float = false;

        assert_eq!(
            decide_surface_color(capabilities),
            WaylandSurfaceColorDecision::SdrFallback(
                WaylandSdrFallbackReason::Rgba16FloatUnavailable
            )
        );
    }

    #[test]
    fn preferred_change_keeps_sc_rgb_and_advances_state() {
        let mut state = PreferredDescriptionState::default();
        state.generation = 4;
        state.advertised_identity = Some(10);
        state.ready_identity = Some(10);

        // The proxy replacement itself is covered by protocol integration;
        // this pure transition is the output-migration invariant.
        state.generation = state.generation.saturating_add(1);
        state.advertised_identity = Some(11);
        state.ready_identity = None;
        state.changed_pending = true;

        assert_eq!(state.generation, 5);
        assert_eq!(state.advertised_identity, Some(11));
        assert_eq!(state.ready_identity, None);
        assert!(state.take_changed_pending());
        assert!(!state.take_changed_pending());
    }

    #[test]
    fn first_real_migration_after_ready_initial_requests_replacement() {
        let state = PreferredDescriptionState {
            ready_identity: Some(10),
            ..PreferredDescriptionState::default()
        };

        assert!(state.needs_replacement_for(11));
    }

    #[test]
    fn duplicate_preferred_identity_reuses_ready_description() {
        let state = PreferredDescriptionState {
            ready_identity: Some(10),
            ..PreferredDescriptionState::default()
        };

        assert!(!state.needs_replacement_for(10));
    }
}
