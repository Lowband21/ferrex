//! What can change about the colors and the wallpaper.

use ferrex_design::palette::Colors;

#[derive(Debug, Clone)]
pub enum ThemeMessage {
    /// Draws the app in these colors while somebody still looks for them.
    Try(Colors),
    /// Draws the app in these colors from now on.
    Choose(Colors),
    /// Puts this wallpaper behind the pages from now on.
    Wallpaper(u32),
    /// Shows so many percent of it while somebody still looks for how much.
    WallpaperShows(f32),
    /// What was tried last stays.
    Keep,
}

impl ThemeMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Try(_) => "Theme::Try",
            Self::Choose(_) => "Theme::Choose",
            Self::Wallpaper(_) => "Theme::Wallpaper",
            Self::WallpaperShows(_) => "Theme::WallpaperShows",
            Self::Keep => "Theme::Keep",
        }
    }
}
