//! VirtualCarouselState: viewport-aware horizontal windowing state

use iced::widget::{Id as ScrollableId, scrollable};
use std::ops::Range;

use super::types::{CarouselConfig, OverscanPolicy, WrapMode};

#[derive(Debug, Clone)]
pub struct VirtualCarouselState {
    // Content
    pub total_items: usize,

    // Viewport + layout
    pub viewport_width: f32,
    pub item_width: f32,
    pub item_spacing: f32,
    pub items_per_page: usize,

    // Windowing
    pub overscan_before: usize,
    pub overscan_after: usize,
    overscan_policy: OverscanPolicy,
    pub visible_range: Range<usize>,

    // Scrolling
    /// Index-based position (single source of truth). Represents the start index
    /// of the left-aligned item under the viewport, except at the right-aligned end
    /// where it still maps to `max_scroll`.
    pub index_position: f32,
    /// Stable reference index for navigation decisions (page/step base).
    /// This is updated only on discrete commits (e.g., when a snap finishes),
    /// and is not modified during kinetic holds so that subsequent motions
    /// base off a clean aligned index.
    pub reference_index: f32,
    pub scroll_x: f32,
    pub max_scroll: f32,
    pub scrollable_id: ScrollableId,

    // Behavior
    pub wrap_mode: WrapMode,
}

impl VirtualCarouselState {
    /// Create a new VirtualCarouselState with defaults from a config preset.
    ///
    /// The `scale` parameter is used to scale card dimensions when `config.card_size`
    /// is provided. Pass `1.0` for unscaled, or use the effective scale from
    /// `ScalingContext` for user-preference-aware scaling.
    pub fn new(
        total_items: usize,
        viewport_width: f32,
        config: CarouselConfig,
        scale: f32,
    ) -> Self {
        let computed_item_width = config.effective_item_width(scale);
        let mut s = Self {
            total_items,
            viewport_width,
            item_width: computed_item_width,
            item_spacing: config.item_spacing,
            items_per_page: 1, // computed below
            overscan_before: config.overscan_items_before,
            overscan_after: config.overscan_items_after,
            overscan_policy: config.overscan_policy,
            visible_range: 0..0,
            index_position: 0.0,
            reference_index: 0.0,
            scroll_x: 0.0,
            max_scroll: 0.0,
            scrollable_id: ScrollableId::unique(),
            wrap_mode: config.wrap_mode,
        };
        s.recompute_metrics();
        s
    }

    /// Create a new VirtualCarouselState with default scale (1.0).
    /// Convenience method for backwards compatibility.
    pub fn new_unscaled(
        total_items: usize,
        viewport_width: f32,
        config: CarouselConfig,
    ) -> Self {
        Self::new(total_items, viewport_width, config, 1.0)
    }

    /// Set absolute horizontal scroll offset and update index + visible range.
    /// This should be used when the scrollable reports viewport changes, or when
    /// the animator drives pixel-based tweening.
    pub fn set_scroll_x(&mut self, x: f32) {
        let clamped = x.clamp(0.0, self.max_scroll);
        self.scroll_x = clamped;
        self.index_position = self.scroll_to_index(clamped);
        self.recompute_visible_range();
    }

    /// Set the index-based position and derive scroll_x for rendering.
    pub fn set_index_position(&mut self, index: f32) {
        let max_i = self.max_start_index() as f32;
        let clamped = index.clamp(0.0, max_i);
        self.index_position = clamped;
        self.scroll_x = self.index_to_scroll(clamped);
        self.recompute_visible_range();
    }

    /// Commit a new stable reference index without changing the current scroll.
    /// Use when a snap completes or when the app wants to re-base navigation.
    pub fn set_reference_index(&mut self, index: f32) {
        let max_i = self.max_start_index() as f32;
        self.reference_index = index.clamp(0.0, max_i);
    }

    /// Update total items and recompute visible ranges where needed.
    pub fn set_total_items(&mut self, total: usize) {
        self.total_items = total;
        self.recompute_metrics();
    }

    /// Update viewport width; recompute items/page and max scroll.
    /// Returns true when the visible window or page metrics changed.
    pub fn update_dimensions(&mut self, viewport_width: f32) -> bool {
        let previous_range = self.visible_range.clone();
        let previous_items_per_page = self.items_per_page;
        let previous_overscan = (self.overscan_before, self.overscan_after);
        self.viewport_width = viewport_width;
        self.recompute_metrics();
        self.visible_range != previous_range
            || self.items_per_page != previous_items_per_page
            || (self.overscan_before, self.overscan_after) != previous_overscan
    }

    /// Apply new layout metrics while preserving the current index position.
    pub fn apply_config(&mut self, config: CarouselConfig, scale: f32) -> bool {
        let previous_range = self.visible_range.clone();
        let previous_items_per_page = self.items_per_page;
        let previous_metrics = (
            self.item_width,
            self.item_spacing,
            self.overscan_before,
            self.overscan_after,
            self.overscan_policy,
            self.wrap_mode,
        );
        self.item_width = config.effective_item_width(scale);
        self.item_spacing = config.item_spacing;
        self.overscan_before = config.overscan_items_before;
        self.overscan_after = config.overscan_items_after;
        self.overscan_policy = config.overscan_policy;
        self.wrap_mode = config.wrap_mode;
        self.recompute_metrics();
        self.visible_range != previous_range
            || self.items_per_page != previous_items_per_page
            || previous_metrics
                != (
                    self.item_width,
                    self.item_spacing,
                    self.overscan_before,
                    self.overscan_after,
                    self.overscan_policy,
                    self.wrap_mode,
                )
    }

    /// Handle scroll viewport reporting (from Iced on_scroll viewport).
    pub fn update_scroll(&mut self, viewport: scrollable::Viewport) {
        let new_x = viewport.absolute_offset().x;
        let vw = viewport.bounds().width;
        // Apply the reported offset against the new extent. The previous
        // viewport may have had no overflow at all.
        if (vw - self.viewport_width).abs() > 0.5 {
            self.viewport_width = vw;
            self.recompute_metrics();
        }
        self.set_scroll_x(new_x);
    }

    /// Calculate the prefetch window (ahead of visible window).
    pub fn prefetch_range(&self, count: usize) -> Range<usize> {
        let start = self.visible_range.end.min(self.total_items);
        let end = (start + count).min(self.total_items);
        start..end
    }

    /// Additional background range beyond prefetch.
    pub fn background_range(
        &self,
        prefetch_count: usize,
        background_count: usize,
    ) -> Range<usize> {
        let prefetch_end =
            (self.visible_range.end + prefetch_count).min(self.total_items);
        let start = prefetch_end;
        let end = (start + background_count).min(self.total_items);
        start..end
    }

    /// Overlap one fully visible card when paging, if there is room.
    pub(crate) fn page_stride(&self) -> usize {
        self.items_per_page.saturating_sub(1).max(1)
    }

    /// A partial last step has its own index. Reversing a step from there
    /// goes back to the last fully aligned card.
    pub(crate) fn step_target(
        &self,
        from: f32,
        right: bool,
        count: usize,
    ) -> f32 {
        let distance = count as f32;
        let next = if right {
            from.floor() + distance
        } else {
            from.ceil() - distance
        };
        next.clamp(0., self.max_start_index() as f32)
    }

    pub fn page_right_index_target(&self) -> f32 {
        self.step_target(self.reference_index, true, self.page_stride())
    }

    pub fn page_left_index_target(&self) -> f32 {
        self.step_target(self.reference_index, false, self.page_stride())
    }

    pub fn step_right_index_target(&self) -> f32 {
        self.step_target(self.reference_index, true, 1)
    }

    pub fn step_left_index_target(&self) -> f32 {
        self.step_target(self.reference_index, false, 1)
    }

    /// Recompute items/page, overscan, visible range, and max scroll from current dimensions.
    fn recompute_metrics(&mut self) {
        let w = self.item_width.max(1.0);
        let s = self.item_spacing.max(0.0);
        let stride = (w + s).max(1.0);
        // Count of fully visible items: floor((viewport + s) / (w + s))
        let raw = ((self.viewport_width + s) / stride).floor() as usize;
        self.items_per_page = raw.max(1);
        self.recompute_overscan();
        self.recompute_max_scroll();
        self.recompute_visible_range();
    }

    fn recompute_overscan(&mut self) {
        match self.overscan_policy {
            OverscanPolicy::Fixed => {}
            OverscanPolicy::DetailRailAdaptive => {
                self.overscan_before = (self.items_per_page / 2).clamp(1, 4);
                self.overscan_after = self.items_per_page.clamp(2, 6);
            }
        }
    }

    fn recompute_visible_range(&mut self) {
        if self.total_items == 0 {
            self.visible_range = 0..0;
            return;
        }
        let stride = self.stride();
        let viewport_end = self.scroll_x + self.viewport_width;
        let first_start_idx = (self.scroll_x / stride).floor() as usize;
        // Items are included if their start < viewport_end (right-partial included)
        let last_start_idx = ((viewport_end - 1e-3) / stride).floor() as usize;
        let start = first_start_idx.saturating_sub(self.overscan_before);
        let end_base = last_start_idx.saturating_add(1);
        let end = (end_base + self.overscan_after).min(self.total_items);
        self.visible_range = start..end;
    }

    fn recompute_max_scroll(&mut self) {
        let content_width = self.content_width();
        let max = if content_width > self.viewport_width {
            content_width - self.viewport_width
        } else {
            0.0
        };
        self.max_scroll = max.max(0.0);
        // Clamp index first, then derive scroll
        let max_i = self.max_start_index() as f32;
        if self.index_position > max_i {
            self.index_position = max_i;
        }
        if self.reference_index > max_i {
            self.reference_index = max_i;
        }
        self.scroll_x = self.index_to_scroll(self.index_position);
    }

    #[inline]
    fn stride(&self) -> f32 {
        (self.item_width + self.item_spacing).max(1.0)
    }

    #[inline]
    fn content_width(&self) -> f32 {
        if self.total_items == 0 {
            return 0.0;
        }
        let w = self.item_width.max(0.0);
        let s = self.item_spacing.max(0.0);
        self.total_items as f32 * w
            + (self.total_items.saturating_sub(1)) as f32 * s
    }

    /// Last navigation stop. A clipped final card needs a separate stop
    /// even when the entire row overflows by less than one card.
    #[inline]
    pub fn max_start_index(&self) -> usize {
        (self.max_scroll / self.stride()).ceil() as usize
    }

    /// Right-most aligned scroll not exceeding max_scroll.
    #[inline]
    pub fn max_aligned_scroll(&self) -> f32 {
        let stride = self.stride();
        (self.max_scroll / stride).floor() * stride
    }

    // The last interval can be shorter than a stride. Keep its fraction
    // invertible for intermediate frames and restored scroll positions.
    fn last_interval(&self) -> (f32, f32) {
        let index = self.max_start_index().saturating_sub(1) as f32;
        (index, index * self.stride())
    }

    pub fn index_to_scroll(&self, index: f32) -> f32 {
        let (start, x) = self.last_interval();
        if index <= start {
            return index.max(0.) * self.stride();
        }
        x + (index - start).min(1.) * (self.max_scroll - x)
    }

    pub fn scroll_to_index(&self, scroll: f32) -> f32 {
        let (start, x) = self.last_interval();
        if scroll <= x || self.max_scroll <= x {
            return scroll.clamp(0., self.max_scroll) / self.stride();
        }
        start + (scroll.min(self.max_scroll) - x) / (self.max_scroll - x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detail_state(
        total_items: usize,
        viewport_width: f32,
    ) -> VirtualCarouselState {
        VirtualCarouselState::new_unscaled(
            total_items,
            viewport_width,
            CarouselConfig::detail_rail(100.0, 10.0),
        )
    }

    #[test]
    fn detail_rail_config_uses_layout_solved_metrics_without_second_scaling() {
        let state = VirtualCarouselState::new(
            5,
            500.0,
            CarouselConfig::detail_rail(180.0, 12.0),
            1.5,
        );

        assert_eq!(state.item_width, 180.0);
        assert_eq!(state.item_spacing, 12.0);
    }

    #[test]
    fn detail_rail_range_uses_viewport_and_adaptive_overscan() {
        let mut state = detail_state(20, 320.0);

        assert_eq!(state.items_per_page, 3);
        assert_eq!(state.overscan_before, 1);
        assert_eq!(state.overscan_after, 3);

        state.set_scroll_x(220.0);

        assert_eq!(state.visible_range, 1..8);
    }

    #[test]
    fn partial_rail_can_reach_both_edges_and_retrace_its_steps() {
        // Three cards of width 100 with two 10 px gaps.
        for (viewport, stops) in [
            (320., &[0.][..]),
            (317., &[0., 3.]),
            (225., &[0., 95.]),
            (210., &[0., 110.]),
            (178., &[0., 110., 142.]),
        ] {
            let mut rail = detail_state(3, viewport);
            assert_eq!(rail.scroll_x, 0.);
            for (i, &x) in stops.iter().enumerate().skip(1) {
                let next = rail.step_right_index_target();
                rail.set_index_position(next);
                assert_eq!(rail.scroll_x, x);
                rail.set_reference_index(next);
                let midpoint = (x + stops[i - 1]) / 2.;
                assert!(
                    (rail.index_to_scroll(rail.scroll_to_index(midpoint))
                        - midpoint)
                        .abs()
                        < 0.01
                );
            }
            assert_eq!(rail.scroll_x, rail.max_scroll);
            for &x in stops.iter().rev().skip(1) {
                let prev = rail.step_left_index_target();
                rail.set_index_position(prev);
                rail.set_reference_index(prev);
                assert_eq!(rail.scroll_x, x);
            }
            rail.update_dimensions(305.);
            assert_eq!(rail.scroll_x, 0.);
            rail.set_index_position(rail.page_right_index_target());
            assert_eq!(rail.scroll_x, 15.);
        }
    }

    #[test]
    fn detail_rail_end_alignment_keeps_last_item_visible() {
        let mut state = detail_state(10, 350.0);
        let max_index = state.max_start_index() as f32;

        state.set_index_position(max_index);

        assert_eq!(state.scroll_x, state.max_scroll);
        assert_eq!(state.visible_range.end, 10);
        assert!(state.visible_range.contains(&9));
    }

    #[test]
    fn detail_rail_resize_reports_range_and_overscan_changes() {
        let mut state = detail_state(30, 220.0);
        let original_range = state.visible_range.clone();

        let changed = state.update_dimensions(650.0);

        assert!(changed);
        assert_eq!(state.items_per_page, 6);
        assert_eq!(state.overscan_before, 3);
        assert_eq!(state.overscan_after, 6);
        assert_ne!(state.visible_range, original_range);
    }
}
