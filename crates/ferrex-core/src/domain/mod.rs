//! Domain layer entry modules.

/// Demo-mode helpers for quickly seeding fake media libraries.
#[cfg(feature = "demo")]
pub mod demo;
/// Provider-neutral intelligence runtime contracts.
pub mod intelligence;
pub mod media;
/// Scan domain entrypoint bundling orchestrator, filesystem watch, and helper modules.
#[cfg(feature = "scan-runtime")]
#[cfg_attr(docsrs, doc(cfg(feature = "scan-runtime")))]
pub mod scan;
/// Who changed what on this server.
pub mod server_changes;
/// First-run setup flows (claim codes, binding)
#[cfg(feature = "database")]
pub mod setup;
pub mod theater_plate;
pub mod users;
pub mod watch;

pub mod companion;
pub mod content_access;
pub mod home;
