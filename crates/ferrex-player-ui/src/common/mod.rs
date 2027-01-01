//! Common module containing shared utilities and types
//!
//! This module provides common functionality used across multiple domains

pub mod controller_input;
pub(crate) mod file_dialog;
pub mod focus;
pub mod gamepad_transport;
pub mod messages;
pub mod prelude;
pub mod quit;
pub mod task;
pub mod ui_utils;

// Re-export commonly used items
pub use prelude::*;

pub mod editable_input;
pub mod input_focus;

// This fixture uses Iced's debug-only no-op renderer.
#[cfg(all(test, debug_assertions))]
mod input_tests;
