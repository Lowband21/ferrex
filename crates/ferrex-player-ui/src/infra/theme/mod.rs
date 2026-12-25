//! Shared theme infra for accent colors
//!
//! This module provides the accent color system used by both the UI and Player domains.
//! It enables user-configurable accent colors with live updates.
//!
//! # Architecture
//!
//! - `accent.rs`: Atomic accent color storage, from the shared kit
//!
//! # Usage
//!
//! ```rust,ignore
//! use crate::infra::theme::{accent, set_accent};
//!
//! // Read current accent (lock-free atomic read)
//! let color = accent();
//!
//! // Set new accent color (from settings)
//! set_accent(Color::from_rgb8(0x00, 0x80, 0xFF));
//! ```

pub mod accent;
pub mod media_theme_color;

// Re-export primary types and functions
pub use accent::{
    DEFAULT_ACCENT, DEFAULT_ACCENT_GLOW, accent, reset_accent, set_accent,
};
pub use ferrex_player_kit::{color::with_alpha, typeface};
pub use media_theme_color::fallback_theme_color_for;
