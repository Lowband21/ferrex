use crate::domains::ui::views::virtual_carousel::types::CarouselKey;
use iced::Point;
use std::time::Instant;
use uuid::Uuid;

/// Which presentation can authorize actions on this occurrence. Widget IDs
/// are opaque and changing their spelling must never change dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PosterOwner {
    Local,
    LibraryGrid,
    Home,
    Browse,
    Collection,
    Catalog,
}

/// Uniquely identifies a poster widget instance in the UI.
/// A single media item can have multiple PosterInstanceKeys when displayed
/// in multiple carousels simultaneously (e.g., same movie in "Continue Watching"
/// and "Recently Added") or repeated within the same rail.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PosterInstanceKey {
    pub(crate) owner: PosterOwner,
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
            owner: PosterOwner::Local,
            media_id,
            carousel_key,
            item_identity: None,
        }
    }

    pub(crate) fn with_owner(mut self, owner: PosterOwner) -> Self {
        self.owner = owner;
        self
    }

    /// Attach caller-scoped item identity without changing the media target.
    pub fn with_item_identity(mut self, item_identity: Option<String>) -> Self {
        self.item_identity = item_identity;
        self
    }

    /// The local library grid and a detail page can show the same UUID.
    /// Their menus belong to different widgets even without a carousel.
    pub fn library_grid(media_id: Uuid) -> Self {
        Self::standalone(media_id).with_owner(PosterOwner::LibraryGrid)
    }

    /// Create a key for a poster outside a carousel.
    pub fn standalone(media_id: Uuid) -> Self {
        Self::new(media_id, None)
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
