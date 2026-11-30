//! Playback state, controls, video provider integration, and update wiring for Ferrex player clients.
//!
//! The crate is intentionally independent of the desktop app's final state facade.
//! Callers provide app-shell adapters for watch-progress persistence, navigation,
//! and view/window side effects while this crate owns the playback state machine,
//! track selection, diagnostics, and optional UI overlay helpers.

mod automatic_tracks;
/// Explicit channel engine binding and controller command port.
pub mod channel_mode;
/// Mode-independent companion execution and factual engine readback.
pub mod companion_receiver;
/// Playback constants shared by controls, shortcuts, and update logic.
pub mod constants;
/// Backend-neutral playback commands, events, snapshots, and selection policy.
pub mod contract;
/// UI controls for playback overlays.
#[cfg(feature = "ui")]
pub mod controls;
mod diagnostics;
/// External MPV process integration for HDR passthrough.
pub mod external_mpv;
/// macOS AppKit native-root presenter capability and fallback gate.
///
/// Normal builds compile this only on macOS. Unit tests compile its pure
/// evidence model on every host so conservative fallback remains display-free.
#[cfg(any(target_os = "macos", test))]
pub mod macos_presenter;
/// Playback message and subscription DTOs.
pub mod messages;
#[cfg(feature = "mpv")]
mod mpv_adapter;
/// Event-loop-local orchestration between native slots and platform
/// presenters. It is compiled only where an integrated presenter exists.
#[cfg(all(
    feature = "mpv",
    feature = "ui",
    any(target_os = "windows", target_os = "macos", test)
))]
mod native_presentation;
/// Renderer-neutral Iced slot and raw host capture for native presentation.
#[cfg(feature = "ui")]
pub mod native_video_slot;
/// Platform-neutral native presenter lifecycle and geometry model.
pub mod presenter;
/// Backend-neutral active playback session handle.
pub mod session;
/// Playback state container and notification DTOs.
pub mod state;
mod subwave_adapter;
/// Playback UI theme helpers.
#[cfg(feature = "ui")]
pub mod theme;
/// Audio/subtitle track selection helpers.
pub mod track_selection;
/// UI-agnostic playback reducer logic.
pub mod update;
/// Video backend wiring and stream URL handling.
pub mod video;
/// Playback overlay views.
#[cfg(feature = "ui")]
pub mod view;
/// Generation-scoped ownership bridge between the Iced GPU host and libmpv.
#[cfg(feature = "mpv-vulkan-composited")]
pub mod vulkan_compositor;
/// Windows native-root/transparent-overlay presenter spike.
///
/// The module is target-gated in normal builds. Unit tests compile its pure
/// relationship and capability model on every host so fallback behavior does
/// not require a Windows desktop.
#[cfg(any(target_os = "windows", test))]
pub mod windows_presenter;

use ferrex_core::player_prelude::LibraryId;
use ferrex_player_api::services::api::ApiService;
use iced::Task;
use std::sync::Arc;

/// Redact sensitive playback URLs for diagnostics.
pub use diagnostics::redact_playback_url;
/// Serializable playback diagnostics and native-output observations.
pub use diagnostics::{
    MpvClientApiDiagnostics, MpvConfigurationDiagnostics,
    MpvConfigurationPolicy, MpvLogVerbosity,
    PLAYBACK_DIAGNOSTIC_SCHEMA_VERSION, PlaybackBackendLifecycle,
    PlaybackDiagnosticSnapshot, PlaybackDiagnosticSummary,
    PlaybackFrameDiagnostics, PlaybackOutputDiagnostics,
    PlaybackVersionDiagnostics,
};
/// Playback message type.
pub use messages::PlayerMessage;
/// Playback state and track-notification DTOs.
pub use state::{PlayerDomainState, SeekAmounts, TrackNotification};

/// Cross-domain event view needed by the playback data domain.
pub trait PlaybackExternalEvent {
    /// The current authenticated session ended; invalidate pending source work immediately.
    fn session_ended(&self) -> bool {
        false
    }

    /// Library selection changed.
    fn library_changed(&self) -> Option<LibraryId> {
        None
    }
}

/// Playback domain wrapper used by app shells to route cross-domain events.
#[derive(Debug)]
pub struct PlayerDomain {
    /// Mutable playback state machine.
    pub state: PlayerDomainState,
    /// Current library id used for stream/watch-state context.
    pub current_library_id: Option<LibraryId>,
    /// Optional API service used for server-backed playback operations.
    pub api_service: Option<Arc<dyn ApiService>>,
}

impl Default for PlayerDomain {
    fn default() -> Self {
        Self::new(None)
    }
}

impl PlayerDomain {
    /// Build a playback domain with optional API access.
    pub fn new(api_service: Option<Arc<dyn ApiService>>) -> Self {
        Self {
            state: PlayerDomainState::default(),
            current_library_id: None,
            api_service,
        }
    }

    /// Handle cross-domain events such as selected-library changes.
    pub fn handle_event<E>(&mut self, event: &E) -> Task<PlayerMessage>
    where
        E: PlaybackExternalEvent,
    {
        if event.session_ended() {
            self.state.reset();
        }
        if let Some(library_id) = event.library_changed() {
            self.current_library_id = Some(library_id);
        }
        Task::none()
    }
}

#[cfg(feature = "ui")]
pub mod ui_support {
    //! Small UI helpers kept in this crate so playback overlay rendering does not
    //! depend on the desktop player's helper modules.

    use iced::{Font, widget::text};
    pub use lucide_icons::Icon;

    /// Helper function to create icon text with the default size (20px).
    pub fn icon_text(icon: Icon) -> text::Text<'static> {
        icon_text_with_size(icon, 20.0)
    }

    /// Helper function to create icon text with a custom size.
    pub fn icon_text_with_size(icon: Icon, size: f32) -> text::Text<'static> {
        text(icon.unicode()).font(lucide_font()).size(size)
    }

    /// Get the lucide font.
    pub fn lucide_font() -> Font {
        Font::with_name("lucide")
    }
}

/// Configured desktop PCM output discovery for automatic track selection.
pub mod audio_output;
