//! What can change about posters and lists.

use ferrex_model::PosterSize;

#[derive(Debug, Clone)]
pub enum DisplayMessage {
    /// Whether posters stay still while they load and turn.
    SetReducePosterMotion(bool),
    /// The space between posters in a grid.
    SetGridPosterGap(f32),
    /// The posters in libraries and rows.
    SetLibraryPosterQuality(PosterSize),
    /// The poster on the page of a film or series.
    SetDetailPosterQuality(PosterSize),
    /// How short the block in a scroll bar can get.
    SetScrollbarScrollerMinLength(f32),
}

impl DisplayMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::SetReducePosterMotion(_) => "Display::SetReducePosterMotion",
            Self::SetGridPosterGap(_) => "Display::SetGridPosterGap",
            Self::SetLibraryPosterQuality(_) => {
                "Display::SetLibraryPosterQuality"
            }
            Self::SetDetailPosterQuality(_) => {
                "Display::SetDetailPosterQuality"
            }
            Self::SetScrollbarScrollerMinLength(_) => {
                "Display::SetScrollbarScrollerMinLength"
            }
        }
    }
}
