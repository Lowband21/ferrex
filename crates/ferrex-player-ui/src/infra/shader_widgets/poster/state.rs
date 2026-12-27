use crate::domains::ui::views::virtual_carousel::types::CarouselKey;
use iced::Point;
use std::time::Instant;
use uuid::Uuid;

/// Uniquely identifies a poster widget instance in the UI.
/// A single media item can have multiple PosterInstanceKeys when displayed
/// in multiple carousels simultaneously (e.g., same movie in "Continue Watching"
/// and "Recently Added") or repeated within the same rail.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PosterInstanceKey {
    /// The underlying media UUID (for operations like Play, Details)
    pub media_id: Uuid,
    /// Which carousel this instance belongs to (None for non-carousel contexts)
    pub carousel_key: Option<CarouselKey>,
    /// Optional caller-provided item identity for duplicate media/image entries
    /// inside one rail or non-carousel surface.
    pub item_identity: Option<String>,
}

impl PosterInstanceKey {
    pub fn new(media_id: Uuid, carousel_key: Option<CarouselKey>) -> Self {
        Self {
            media_id,
            carousel_key,
            item_identity: None,
        }
    }

    /// Attach caller-scoped item identity without changing the media target.
    pub fn with_item_identity(mut self, item_identity: Option<String>) -> Self {
        self.item_identity = item_identity;
        self
    }

    /// Create a key for a poster not in a carousel (detail pages, grids, etc.)
    pub fn standalone(media_id: Uuid) -> Self {
        Self {
            media_id,
            carousel_key: None,
            item_identity: None,
        }
    }
}

/// State for tracking mouse position within the shader widget
#[derive(Debug, Clone, Default)]
pub struct PosterState {
    /// Current mouse position relative to widget bounds
    pub mouse_position: Option<Point>,
    /// Whether mouse is over the widget
    pub is_hovered: bool,
    /// Whether the primary button was pressed inside this widget
    pub pressed_inside: bool,
    /// A drag across two menu rows must not trigger the release target.
    pub(crate) pressed_action: Option<crate::domains::ui::menu::MenuButton>,
    /// When a press on a sign turned the poster to its back.
    pub(crate) turned_at: Option<Instant>,
    /// Whether the right button was pressed inside this widget
    pub right_pressed_inside: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PosterFace {
    Front,
    Back,
}

impl PosterFace {
    /// Get face opposite of current
    pub fn opposite(self) -> Self {
        match self {
            Self::Front => Self::Back,
            Self::Back => Self::Front,
        }
    }
}
