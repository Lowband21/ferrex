//! Pure presentation controllers shared by the Ferrex desktop and mobile hosts.
//!
//! The crate performs no I/O and reads no clock, thread, randomness or global
//! state; `scripts/check-presentation-purity.sh` enforces that boundary.
//! Desktop uses it as a plain Rust dependency. Mobile hosts reach it through
//! `ferrex-presentation-ffi` with the `uniffi` feature enabled.

pub mod access_lease;
pub mod catalog;
pub mod collection_save;
pub mod connection_lifecycle;
pub mod core;
pub mod couch_detail;
pub mod detail_page;
pub mod dialogue;
pub mod navigation;
pub mod play_intent;
pub mod playback_engine;
pub mod queue;
pub mod selection;
pub mod shell_envelope;
pub mod spectrum;
pub mod track_selection;
pub mod watch_actions;
pub mod watch_bar;

pub use crate::core::{
    AccountKey, Authority, Availability, Controller, CopyText, MAX_WINDOW, Now,
    OpId, ServerKey, StatusText, Step,
};

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();
