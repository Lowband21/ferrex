//! Ferrex desktop player application shell.
//!
//! This crate owns the runtime shell around the extracted player UI and domain
//! crates: boot configuration, state construction, cross-domain update/view/
//! subscription composition, Iced application/daemon wiring, runtime presets,
//! and logger/profiling startup hooks.

/// Iced application boot/runtime composition.
pub mod app;
mod atmosphere_preview;
mod collection_continuation_preview;
mod curation_preview;
/// Opt-in native design preview session and validated reload bridge.
pub mod design_preview;
/// Private opt-in transport through the signed-in player's existing API service.
#[cfg(all(target_os = "linux", feature = "discovery-diagnostics"))]
pub mod evaluation_transport;
mod pair_preview;
/// Screenshot capture helpers used by QA and tooling.
pub mod screenshot;
/// App-shell subscription composition.
pub mod subscriptions;
/// App-shell update routing across domains.
pub mod update;
/// App-shell view composition.
pub mod view;

#[cfg(all(feature = "webos", target_os = "linux"))]
pub use ferrex_player_auth::webos::initialize as initialize_webos;

#[cfg(all(feature = "webos", feature = "tv-shell-qa", target_os = "linux"))]
pub mod webos_check;

pub use app::{
    AppConfig, application, application_with_presets, init_runtime_hooks, run,
    run_with_config,
};

/// Result type returned by the Ferrex Iced runtime.
pub type Result = iced::Result;
