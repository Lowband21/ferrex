//! Presentation data only. Owners authorize records and supply all actions.
use ferrex_core::api::types::collections::CollectionId;
use ferrex_core::player_prelude::{LibraryId, MediaID};
use iced::widget::{Id, scrollable};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    Wide,
    Posters,
}
/// Inline title commands shared by desktop Home and Browse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WideAction {
    Play,
    Details,
    Save,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SurfaceId {
    BrowseAll,
    Collections,
    Library(LibraryId),
    Collection(CollectionId),
    Channels,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ItemKey(pub String);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MediaKey {
    pub library_id: LibraryId,
    pub media_id: MediaID,
}
#[derive(Debug, Clone)]
pub struct LibraryCard {
    pub key: ItemKey,
    /// Hydrated local media identity, not a server availability decision.
    pub media: Option<MediaKey>,
    pub title: String,
    /// Caller-owned metadata/status, including availability when relevant.
    pub metadata: String,
    /// Optional second row of technical facts in the fixed Wide heading.
    pub technical: Option<String>,
    pub synopsis: Option<String>,
    pub backdrop: Option<uuid::Uuid>,
}
#[derive(Debug, Clone)]
pub struct SurfaceState {
    pub scroll_id: Id,
    pub scroll_y: f32,
    pub viewport_height: f32,
    pub anchor: Option<ItemKey>,
    pub focused: Option<ItemKey>,
}
impl Default for SurfaceState {
    fn default() -> Self {
        Self {
            scroll_id: Id::unique(),
            scroll_y: 0.0,
            viewport_height: 800.0,
            anchor: None,
            focused: None,
        }
    }
}
impl SurfaceState {
    pub fn scrolled(&mut self, viewport: scrollable::Viewport) {
        self.scroll_y = viewport.absolute_offset().y;
        self.viewport_height = viewport.bounds().height;
    }
}
/// The last explicit listening view on this device. Keep this separate
/// from a recording's lyric language and offset, which follow its edition.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize,
)]
pub enum ListeningPanel {
    Artwork,
    #[default]
    UpNext,
    Lyrics,
    Visualizer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewPreferences {
    pub browse: ViewMode,
    pub libraries: HashMap<LibraryId, ViewMode>,
    pub collections: ViewMode,
    pub channels: ViewMode,
    pub listening: HashMap<String, ListeningPanel>,
    #[serde(default)]
    pub(crate) visualizers:
        HashMap<String, crate::domains::ui::catalog::audioviz::Preferences>,
}
impl Default for ViewPreferences {
    fn default() -> Self {
        Self {
            browse: ViewMode::Posters,
            libraries: HashMap::new(),
            collections: ViewMode::Posters,
            channels: ViewMode::Wide,
            listening: HashMap::new(),
            visualizers: HashMap::new(),
        }
    }
}
impl ViewPreferences {
    pub fn mode(&self, id: SurfaceId) -> ViewMode {
        match id {
            SurfaceId::BrowseAll => self.browse,
            SurfaceId::Library(id) => {
                self.libraries.get(&id).copied().unwrap_or(self.browse)
            }
            SurfaceId::Collections | SurfaceId::Collection(_) => {
                self.collections
            }
            SurfaceId::Channels => self.channels,
        }
    }
    pub fn set(&mut self, id: SurfaceId, mode: ViewMode) {
        match id {
            SurfaceId::BrowseAll => self.browse = mode,
            SurfaceId::Library(id) => {
                self.libraries.insert(id, mode);
            }
            SurfaceId::Collections | SurfaceId::Collection(_) => {
                self.collections = mode
            }
            SurfaceId::Channels => self.channels = mode,
        }
    }
}
#[derive(Debug, Default)]
pub enum PreferenceLoadState {
    #[default]
    Idle,
    Pending {
        request: uuid::Uuid,
        generation: u64,
    },
    Ready,
    Failed(String),
}
#[derive(Debug, Default)]
pub struct LibrarySurfaces {
    pub(crate) cursor: Option<super::cursor::Selection>,
    /// Last concrete Browse choice; each tab retains its own query and scroll.
    pub browse_library: Option<LibraryId>,
    pub browse_actions:
        crate::domains::ui::library_ui::browse_actions::StateData,
    pub bootstrap: super::catalogue_bootstrap::Policy,
    pub scoped_indices: HashMap<
        LibraryId,
        std::sync::Arc<
            crate::domains::ui::library_ui::all_libraries::AppliedIndex,
        >,
    >,
    pub card_summaries: super::card_summaries::Cache,
    pub(super) card_text: super::card_text::Cache,
    pub display_pixel_ratio: Option<f32>,
    pub display_pixel_ratio_request: u64,
    pub wide_image_demand_at: Option<std::time::Instant>,
    pub browse_controls: super::super::browse_controls::BarState,
    pub browse_all:
        crate::domains::ui::library_ui::all_libraries::BrowseAllState,
    pub preferences: ViewPreferences,
    pub surfaces: HashMap<SurfaceId, SurfaceState>,
    pub preference_load: PreferenceLoadState,
    pub preference_generation: u64,
    pub preference_error: Option<String>,
}
impl LibrarySurfaces {
    pub fn preferences_ready(&self) -> bool {
        // A failed local read retains the existing default presentation and
        // its error; it never masquerades as a successful file read.
        matches!(
            self.preference_load,
            PreferenceLoadState::Ready | PreferenceLoadState::Failed(_)
        )
    }

    pub fn surface_mut(&mut self, id: SurfaceId) -> &mut SurfaceState {
        self.surfaces.entry(id).or_default()
    }
}

/// Geometry is shared by rendering and anchor restoration, including short windows.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceGeometry {
    pub columns: usize,
    pub row_height: f32,
    pub card_width: f32,
    pub card_height: f32,
    pub gap: f32,
}
impl SurfaceGeometry {
    /// One heading or empty-row slot. Shared by layout, scroll anchors,
    /// image demand and visibility checks for All libraries.
    pub const SECTION_HEIGHT: f32 = 48.0;
    /// What stays free above the first row and below the last one.
    pub const PADDING: f32 = 8.0;

    pub fn new(
        mode: ViewMode,
        width: f32,
        scale: f32,
        poster_width: f32,
        poster_height: f32,
    ) -> Self {
        let gap = 16.0 * scale;
        let available = width.max(1.0);
        let minimum = match mode {
            ViewMode::Wide => 370.0 * scale,
            ViewMode::Posters => poster_width,
        };
        let columns =
            ((available + gap) / (minimum + gap)).floor().max(1.0) as usize;
        let card_width = match mode {
            ViewMode::Wide => {
                (available - gap * (columns - 1) as f32) / columns as f32
            }
            ViewMode::Posters => poster_width,
        };
        let card_height = match mode {
            ViewMode::Wide => {
                (card_width * 0.41).clamp(130.0 * scale, 220.0 * scale)
                    + 290.0 * scale
            }
            ViewMode::Posters => poster_height,
        };
        Self {
            columns,
            row_height: card_height + gap,
            card_width,
            card_height,
            gap,
        }
    }
    pub fn visible(
        &self,
        count: usize,
        state: &SurfaceState,
    ) -> std::ops::Range<usize> {
        let first =
            (state.scroll_y / self.row_height).floor().max(0.0) as usize;
        let rows =
            (state.viewport_height / self.row_height).ceil().max(1.0) as usize;
        (first.saturating_sub(1) * self.columns).min(count)
            ..((first + rows + 2) * self.columns).min(count)
    }
    /// Identical row window for section rendering and metadata demand.
    pub fn section_rows(
        &self,
        count: usize,
        top: f32,
        state: &SurfaceState,
    ) -> std::ops::Range<usize> {
        let rows = count.div_ceil(self.columns);
        let start =
            (((state.scroll_y - top).max(0.0) / self.row_height).floor()
                as usize)
                .saturating_sub(1)
                .min(rows);
        // Apply overscan before clamping to the section. Clamping a
        // negative bottom first always fetched two Series rows, even
        // thousands of movies before the Series heading.
        let end = ((state.scroll_y + state.viewport_height - top)
            / self.row_height)
            .ceil()
            + 2.0;
        start..(end.max(0.0) as usize).min(rows).max(start)
    }
    pub fn offset_for(
        &self,
        key: Option<&ItemKey>,
        items: &[LibraryCard],
    ) -> f32 {
        key.and_then(|key| items.iter().position(|i| &i.key == key))
            .map_or(0.0, |i| (i / self.columns) as f32 * self.row_height)
    }
}

impl SurfaceGeometry {
    pub fn section_anchor(
        &self,
        groups: &[&[LibraryCard]],
        offset: f32,
    ) -> Option<ItemKey> {
        let mut top = 0.0;
        for items in groups {
            top += SurfaceGeometry::SECTION_HEIGHT;
            let height = if items.is_empty() {
                SurfaceGeometry::SECTION_HEIGHT
            } else {
                items.len().div_ceil(self.columns) as f32 * self.row_height
            };
            if offset < top + height {
                let index =
                    (((offset - top).max(0.0) / self.row_height).floor()
                        as usize
                        * self.columns)
                        .min(items.len().saturating_sub(1));
                if let Some(card) = items.get(index) {
                    return Some(card.key.clone());
                }
            }
            top += height;
        }
        groups
            .iter()
            .rev()
            .find_map(|g| g.last().map(|i| i.key.clone()))
    }
    pub fn section_offset(
        &self,
        groups: &[&[LibraryCard]],
        key: Option<&ItemKey>,
    ) -> f32 {
        let Some(key) = key else {
            return 0.0;
        };
        let mut top = 0.0;
        for items in groups {
            top += SurfaceGeometry::SECTION_HEIGHT;
            if let Some(index) = items.iter().position(|i| &i.key == key) {
                return top + (index / self.columns) as f32 * self.row_height;
            }
            top += if items.is_empty() {
                SurfaceGeometry::SECTION_HEIGHT
            } else {
                items.len().div_ceil(self.columns) as f32 * self.row_height
            };
        }
        0.0
    }
}
