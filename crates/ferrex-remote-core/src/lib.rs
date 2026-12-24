//! Deterministic remote coordination. The caller supplies authenticated identity,
//! link identity, boot identity and time; this crate has no transport or store.
pub mod client;
pub mod controller;
pub mod devices;
pub mod follow;
pub mod hub;
pub mod party;
pub mod party_client;
pub mod timeline;
pub mod wire;
pub use hub::{Effect, Event, HubCore, LinkId, Now};

#[cfg(feature = "uniffi")]
pub mod foreign;

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();
