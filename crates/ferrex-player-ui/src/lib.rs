//! Ferrex player UI and presentation library.
//!
//! This crate owns the desktop player's UI-facing library surfaces: design
//! tokens, theme helpers, shader widgets and WGSL assets, Iced views/widgets,
//! UI state/messages, window/focus helpers, and 10-foot surfaces.
//!
//! The `ferrex-player-app` crate owns the runtime shell and re-exports these
//! UI/domain surfaces for compatibility. The `ferrex-player` package keeps the
//! installed binary/facade.

/// Common UI messages, helpers, and presentation primitives.
/// Host time for content-access grants and presentation steps (D6).
pub(crate) use ferrex_player_api::content_access::now as host_now;

pub mod common;
pub mod companion_receiver_root;
/// The desktop host of the shared connection lifecycle (D6).
pub mod connection;
/// Fixtures that drive the real connection lifecycle (test support).
pub mod testing;
/// UI-facing domain modules and compatibility surfaces.
pub mod domains;
/// Single app endpoint lifetime and original receiver composition.
pub mod endpoint;
/// UI infrastructure such as shader widgets, testing helpers, and services.
pub mod infra;
pub mod live_target;
/// Transport-independent native input and operation owner.
pub mod playback_runtime;
/// Central UI state facade used by views and reducers.
pub mod state;
/// UI subscription helpers.
pub mod subscriptions;
/// UI update/routing helpers.
pub mod update;
/// Iced view modules and widgets.
pub mod view;

pub mod remote;
