//! The colors that the views and the player share.
//!
//! They come from one color that somebody picks, see
//! [`ferrex_design::palette`]. Views read them from the kit each time they are
//! built: surfaces from [`ferrex_player_kit::tone`], words from
//! [`ferrex_player_kit::word`]. So new colors show everywhere with the next
//! frame.
//!
//! ```rust,ignore
//! use crate::infra::theme::{accent, use_palette};
//!
//! use_palette(Palette::from(colors));
//! let first = accent();
//! ```

pub mod accent;
pub mod media_theme_color;

// Re-export primary types and functions
pub use accent::{
    DEFAULT_ACCENT, accent, amount_on_slate, reset_accent, set_accent,
    use_palette,
};
pub use ferrex_player_kit::{color::with_alpha, typeface};
pub use media_theme_color::fallback_theme_color_for;
