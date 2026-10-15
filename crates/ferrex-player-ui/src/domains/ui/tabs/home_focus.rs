use iced::widget::Id;

use crate::domains::ui::views::virtual_carousel::animator::SnapAnimator;
use crate::domains::ui::views::virtual_carousel::types::CarouselKey;
use crate::infra::constants::virtual_carousel::layout as vcl;
use crate::state::State;

/// Focus and vertical snap state for the Home view
#[derive(Debug, Clone)]
pub struct HomeFocusState {
    pub channel_focus:
        Option<crate::domains::ui::home_rows::presentation::ChannelFocus>,
    pub channel_viewport:
        Option<crate::domains::ui::home_rows::presentation::ChannelViewport>,
    pub(crate) channel_native_focus:
        Option<crate::domains::ui::home_rows::presentation::ChannelFocus>,
    pub scrollable_id: Id,
    pub active_carousel: Option<CarouselKey>,
    pub ordered_keys: Vec<CarouselKey>,
    pub vertical_animator: SnapAnimator,
    pub viewport_height: f32,
    pub scroll_y: f32,
    /// Current native Home row geometry; retained with the exact return.
    pub section_geometry: Vec<crate::domains::ui::home_rows::geometry::Section>,
}

impl Default for HomeFocusState {
    fn default() -> Self {
        Self {
            channel_focus: None,
            channel_viewport: None,
            channel_native_focus: None,
            scrollable_id: Id::unique(),
            active_carousel: None,
            ordered_keys: Vec::new(),
            vertical_animator: SnapAnimator::new(),
            viewport_height: 0.0,
            scroll_y: 0.0,
            section_geometry: Vec::new(),
        }
    }
}

impl HomeFocusState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild the display order of all carousels shown in Home view
    pub fn rebuild_ordered_keys(&mut self, state: &State) {
        self.ordered_keys = ordered_keys_for_home(state);
    }

    pub fn next_key(&self) -> Option<CarouselKey> {
        let Some(active) = &self.active_carousel else {
            return self.ordered_keys.first().cloned();
        };
        let idx = self.ordered_keys.iter().position(|k| k == active)?;
        if idx + 1 < self.ordered_keys.len() {
            Some(self.ordered_keys[idx + 1].clone())
        } else {
            // Clamp (no wrap)
            Some(self.ordered_keys[idx].clone())
        }
    }

    pub fn prev_key(&self) -> Option<CarouselKey> {
        let Some(active) = &self.active_carousel else {
            return self.ordered_keys.first().cloned();
        };
        let idx = self.ordered_keys.iter().position(|k| k == active)?;
        if idx > 0 {
            Some(self.ordered_keys[idx - 1].clone())
        } else {
            // Clamp (no wrap)
            Some(self.ordered_keys[0].clone())
        }
    }

    /// Current measured section height, including compact native statuses.
    pub fn section_height(&self, key: &CarouselKey) -> Option<f32> {
        self.section_geometry
            .iter()
            .find(|s| &s.descriptor.key.carousel == key)
            .map(|s| s.height)
    }

    /// Shared section offset; legacy Home retains its constant-step fallback.
    pub fn section_top_y(&self, key: &CarouselKey) -> Option<f32> {
        if let Some(section) = self
            .section_geometry
            .iter()
            .find(|s| &s.descriptor.key.carousel == key)
        {
            return Some(section.top);
        }
        let idx = self.ordered_keys.iter().position(|k| k == key)? as f32;
        let padding_top = 20.0; // view_all_content uses .padding(20)
        let section_height = vcl::HEADER_HEIGHT_EST
            + vcl::HEADER_SCROLL_SPACING
            + vcl::SCROLL_HEIGHT
            + vcl::SECTION_GAP;
        Some(padding_top + idx * section_height)
    }
}

/// Compute the ordered list of carousel keys shown in the Home view without
/// borrowing the Home tab mutably. This avoids borrow checker conflicts when
/// assigning into `HomeFocusState` later.
pub fn ordered_keys_for_home(state: &State) -> Vec<CarouselKey> {
    super::super::home_rows::runtime::specs(state)
        .into_iter()
        .map(|spec| spec.key.carousel)
        .collect()
}
