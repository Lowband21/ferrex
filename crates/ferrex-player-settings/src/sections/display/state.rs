//! How posters and lists look on this device.

use ferrex_model::PosterSize;
use serde::{Deserialize, Serialize};

pub const DEFAULT_SCROLLBAR_SCROLLER_MIN_LENGTH_PX: f32 = 24.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayState {
    /// Keep desktop posters stationary, including during loading and menus.
    pub reduce_poster_motion: bool,
    /// Gap between poster columns in pixels (unscaled).
    ///
    /// This value is scaled by the application's effective scale at runtime.
    ///
    /// Backwards-compat: formerly stored as `grid_effective_spacing`.
    #[serde(alias = "grid_effective_spacing")]
    pub grid_poster_gap: f32,
    /// Poster quality for library and carousel views.
    pub library_poster_quality: PosterSize,
    /// Quality of the one poster on a detail page.
    pub detail_poster_quality: PosterSize,
    /// Minimum length (height/width) of scrollable scrollers in pixels.
    ///
    /// This applies globally to all scrollables at runtime.
    pub scrollbar_scroller_min_length_px: f32,
}

impl Default for DisplayState {
    fn default() -> Self {
        Self {
            reduce_poster_motion: false,
            grid_poster_gap: 15.0,
            library_poster_quality: PosterSize::W185,
            detail_poster_quality: PosterSize::W780,
            scrollbar_scroller_min_length_px:
                DEFAULT_SCROLLBAR_SCROLLER_MIN_LENGTH_PX,
        }
    }
}
