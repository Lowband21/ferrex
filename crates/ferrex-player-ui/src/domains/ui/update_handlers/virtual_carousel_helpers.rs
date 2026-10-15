//! Helpers for initializing and maintaining virtual carousels across views

use crate::{
    domains::{
        metadata::demand_planner::DemandSnapshot,
        ui::{
            messages::UiMessage,
            views::virtual_carousel::{planner, types::CarouselKey},
        },
    },
    state::State,
};

use ferrex_core::player_prelude::PosterSize;
use iced::{
    Task,
    widget::{operation::scroll_to, scrollable::AbsoluteOffset},
};
use std::time::Instant;
use uuid::Uuid;

/// Emit a snapshot for a carousel's current visible window.
///
/// - Uses planner::snapshot_for_visible when measurements are available.
/// - Falls back to a small head window when visible_range is empty.
/// - Debounced using the registry's `should_emit_snapshot` to reduce chatter.
pub fn emit_snapshot_for_carousel_simple<F>(
    state: &State,
    key: &CarouselKey,
    total: usize,
    ids_fn: F,
    poster_size: PosterSize,
) where
    F: Fn(usize) -> Option<Uuid> + Copy,
{
    let Some(handle) = state.domains.metadata.state.planner_handle.as_ref()
    else {
        return;
    };
    let Some(vc) = state.domains.ui.state.carousel_registry.get(key) else {
        return;
    };

    let snap = if vc.visible_range.start == vc.visible_range.end && total > 0 {
        // Head window fallback when no measurements yet
        let head = usize::min(total, 10);
        let visible_ids: Vec<_> = (0..head).filter_map(&ids_fn).collect();
        DemandSnapshot {
            visible_ids,
            prefetch_ids: Vec::new(),
            background_ids: Vec::new(),
            timestamp: Instant::now(),
            context: None,
            poster_size,
        }
    } else {
        planner::snapshot_for_visible(
            vc,
            total,
            ids_fn,
            poster_size,
            None,
            &state.runtime_config,
        )
    };

    handle.send(snap);
}

/// Restore saved horizontal scroll positions for all All-tab carousels.
/// Returns a Task that batches scroll_to operations for each carousel with saved state.
pub fn restore_all_tab_carousel_scroll_positions(
    state: &mut State,
) -> Task<UiMessage> {
    let mut tasks: Vec<Task<UiMessage>> = Vec::new();

    // Use the ordered list of carousels currently in the All view to avoid touching unrelated keys
    let keys = crate::domains::ui::tabs::ordered_keys_for_home(state);
    for key in keys {
        // Skip if no state or no saved position
        let Some(vc) = state.domains.ui.state.carousel_registry.get_mut(&key)
        else {
            continue;
        };
        let Some(saved) = state
            .domains
            .ui
            .state
            .scroll_manager
            .get_carousel_scroll(&key)
        else {
            continue;
        };

        // Apply saved index position to state (authoritative index → scroll_x)
        vc.set_index_position(saved.index_position);
        vc.set_reference_index(saved.reference_index);

        // Schedule a scroll_to to apply the visual viewport position
        let id = vc.scrollable_id.clone();
        let x = vc.scroll_x;
        tasks.push(scroll_to::<UiMessage>(id, AbsoluteOffset { x, y: 0.0 }));
    }

    if tasks.is_empty() {
        Task::none()
    } else {
        Task::batch(tasks)
    }
}
