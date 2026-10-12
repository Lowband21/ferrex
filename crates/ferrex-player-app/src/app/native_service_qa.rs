//! Explicit coordinator QA; ordinary boot, transport, actions and rendering.
//!
//! Merely compiling this module never selects the probe. No fixture API or
//! playback source is installed. Inputs and receipts remain in the owned run.

#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod capture;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod gates;
pub(crate) mod home;
pub(crate) mod inputs;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod native_epoch;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod native_geometry;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
mod probe;

#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
pub(crate) use probe::{Probe, SharedProbe, TICK_INTERVAL};

pub(crate) const SWITCH: &str = "FERREX_NATIVE_SERVICE_PROBE";

pub(crate) fn requested() -> bool {
    std::env::var_os(SWITCH).is_some()
}
