//! Sans-IO decoding of Ferrex API responses for the native clients.
//!
//! Hosts own transport, byte budgets, caches and clocks. They pass a
//! response's HTTP status, its `Retry-After` header and its body in and read
//! projections back. The server serialises the same `ferrex-api-types` values
//! this crate decodes, so a shape change is a compile error here rather than
//! drift between hand-written Swift and Kotlin decoders.
//!
//! Projections, never the serde types, cross to native code: UUIDs as
//! canonical lowercase strings, times as `i64` milliseconds, and collections
//! in windows of at most [`WINDOW_MAX`] items. ferrex-connect-ffi declares them
//! for UniFFI; its library carries this crate on Android and iOS.

pub mod account;
pub mod catalog;
pub mod catalog_index;
pub mod channels;
pub mod collections;
pub mod feature;
pub mod home;
pub mod play_order;
pub mod playback;
pub mod references;
pub mod response;
pub mod search;
#[cfg(test)]
mod server;
pub mod watch;
#[cfg(test)]
mod wire_contract;

pub use response::ResponseError;

/// The most items one crossing carries (I3, as ferrex-presentation's
/// `MAX_WINDOW`): hosts read longer collections as successive windows.
pub const WINDOW_MAX: usize = 256;
