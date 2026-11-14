//! Quit's final SDR frame must reach the compositor's presentation callback.
//!
//! Vulkan presentation only queues a buffer. Request feedback before WSI's
//! next surface commit, then let Iced keep reading the shared Wayland socket.
//! Runtime polling only dispatches our guest queue; it never blocks or reads.

use super::gpu_host::GpuHostWaylandWindow;
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::protocol::{
    wl_registry::{self, WlRegistry},
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::presentation_time::client::{
    wp_presentation::{self, WpPresentation},
    wp_presentation_feedback::{self, WpPresentationFeedback},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    #[default]
    Idle,
    Pending,
    Presented,
    Discarded,
}

#[derive(Default)]
struct PresentationState {
    global: Option<u32>,
    request: u64,
    outcome: Outcome,
}

impl PresentationState {
    fn begin(&mut self) -> Option<u64> {
        if matches!(self.outcome, Outcome::Pending | Outcome::Presented) {
            return None;
        }
        self.request = self.request.checked_add(1)?;
        self.outcome = Outcome::Pending;
        Some(self.request)
    }

    fn complete(&mut self, request: u64, outcome: Outcome) {
        if self.request == request && self.outcome == Outcome::Pending {
            self.outcome = outcome;
        }
    }
}

pub(super) struct WaylandPresentation {
    event_queue: EventQueue<PresentationState>,
    state: PresentationState,
    manager: WpPresentation,
    // Non-owning proxy: only Iced/winit may destroy the native wl_surface.
    surface: WlSurface,
    feedback: Option<WpPresentationFeedback>,
    failed: bool,
}

impl WaylandPresentation {
    pub(super) fn discover(
        window: GpuHostWaylandWindow,
    ) -> Result<Self, String> {
        // SAFETY: the Iced-owned window outlives this guest connection. Guest
        // mode neither closes the display nor owns its normal event dispatch.
        let backend =
            unsafe { Backend::from_foreign_display(window.display().cast()) };
        let connection = Connection::from_backend(backend);
        let mut event_queue = connection.new_event_queue();
        let queue = event_queue.handle();
        let registry = connection.display().get_registry(&queue, ());
        let mut state = PresentationState::default();
        // Discovery is before the first frame, never in the quit path.
        let discovered = event_queue.roundtrip(&mut state);
        let manager = state.global.map(|name| {
            registry.bind::<WpPresentation, _, _>(name, 1, &queue, ())
        });
        // wl_registry has no protocol destructor; destroy only our local
        // proxy, never the foreign display or window.
        let _ = connection.backend().destroy_object(&registry.id());
        discovered.map_err(|error| error.to_string())?;
        let manager = manager.ok_or("wp_presentation is unavailable")?;
        // SAFETY: this is the live borrowed surface paired with the display.
        // Constructing the Rust proxy does not transfer native ownership.
        let id = unsafe {
            ObjectId::from_ptr(WlSurface::interface(), window.surface().cast())
        }
        .map_err(|error| error.to_string())?;
        let surface = WlSurface::from_id(&connection, id)
            .map_err(|error| error.to_string())?;
        event_queue.flush().map_err(|error| error.to_string())?;
        Ok(Self {
            event_queue,
            state,
            manager,
            surface,
            feedback: None,
            failed: false,
        })
    }

    /// Associate feedback with the next SDR buffer commit, before WSI present.
    pub(super) fn request(&mut self) -> bool {
        if self.failed {
            return false;
        }
        let Some(request) = self.state.begin() else {
            return false;
        };
        self.feedback = Some(self.manager.feedback(
            &self.surface,
            &self.event_queue.handle(),
            request,
        ));
        true
    }

    pub(super) fn presented(&mut self) -> bool {
        if self.failed {
            return false;
        }
        if let Err(error) = self.event_queue.dispatch_pending(&mut self.state) {
            self.failed = true;
            log::error!("Wayland quit presentation feedback failed: {error}");
            return false;
        }
        self.state.outcome == Outcome::Presented
    }
}

impl Drop for WaylandPresentation {
    fn drop(&mut self) {
        // Feedback objects are destroyed by their presented/discarded event;
        // destroying this manager does not affect already requested feedback.
        self.manager.destroy();
        let _ = self.event_queue.flush();
    }
}

impl Dispatch<WlRegistry, ()> for PresentationState {
    fn event(
        state: &mut Self,
        _registry: &WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
            && interface == "wp_presentation"
        {
            state.global = Some(name);
        }
    }
}

impl Dispatch<WpPresentation, ()> for PresentationState {
    fn event(
        _state: &mut Self,
        _manager: &WpPresentation,
        _event: wp_presentation::Event,
        _data: &(),
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpPresentationFeedback, u64> for PresentationState {
    fn event(
        state: &mut Self,
        _feedback: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        request: &u64,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                seq_hi,
                seq_lo,
                ..
            } => {
                state.complete(*request, Outcome::Presented);
                log::info!(
                    "FERREX_QUIT milestone=presentation_feedback request={request} seconds={} nanoseconds={tv_nsec} sequence={}",
                    (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo),
                    (u64::from(seq_hi) << 32) | u64::from(seq_lo),
                );
            }
            wp_presentation_feedback::Event::Discarded => {
                state.complete(*request, Outcome::Discarded);
                log::info!(
                    "FERREX_QUIT milestone=sdr_frame_discarded request={request}"
                );
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submission_waits_for_its_presentation_event() {
        let mut state = PresentationState::default();
        let request = state.begin().unwrap();
        assert_eq!(state.outcome, Outcome::Pending);
        assert_eq!(state.begin(), None);
        state.complete(request, Outcome::Presented);
        assert_eq!(state.outcome, Outcome::Presented);
        assert_eq!(state.begin(), None);
    }

    #[test]
    fn discarded_frames_retry_without_accepting_an_old_receipt() {
        let mut state = PresentationState::default();
        let old = state.begin().unwrap();
        state.complete(old, Outcome::Discarded);
        assert_ne!(state.outcome, Outcome::Presented);
        let current = state.begin().unwrap();
        state.complete(old, Outcome::Presented);
        assert_eq!(state.outcome, Outcome::Pending);
        state.complete(current, Outcome::Presented);
        assert_eq!(state.outcome, Outcome::Presented);
    }
}
