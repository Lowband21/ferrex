use std::time::Instant;

use iced::Task;
use iced::widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset};

use super::messages::{Direction, MotionMessage};
use crate::domains::ui::library_ui::scoped_indices;
use crate::domains::ui::messages::{UiMessage, subscriptions};
use crate::domains::ui::shell_ui::Scope;
use crate::domains::ui::tabs::TabState;
use crate::domains::ui::types::ViewState;
use crate::domains::ui::utils::bump_keep_alive;
use crate::domains::ui::views::library;
use crate::domains::ui::views::library_surface::{
    SurfaceGeometry, SurfaceId, ViewMode, card_summaries, retained,
};
use crate::infra::constants::layout::grid;
use crate::state::State;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn update(state: &mut State, msg: MotionMessage) -> Task<UiMessage> {
    match msg {
        MotionMessage::Start(dir) => handle_start(state, dir),
        MotionMessage::Stop(dir) => handle_stop(state, dir),
        MotionMessage::Tick(now) => handle_tick(state, now),
        MotionMessage::SetBoost(active) => handle_boost(state, active),
    }
}

/// The titles of the open library, as far as the arrow keys care.
struct Titles {
    list: Id,
    /// How tall a row of them is.
    row: f32,
    /// How far they are scrolled, and how far they can be.
    y: f32,
    end: f32,
}

/// None while the arrow keys belong to something else.
fn titles(state: &State) -> Option<Titles> {
    let ui = &state.domains.ui.state;
    let (Scope::Library(library), ViewState::Library) = (ui.scope, &ui.view)
    else {
        return None;
    };
    let TabState::Library(tab) = state.tab_manager.active_tab() else {
        return None;
    };
    let menu = ui.poster_menu_open.is_some()
        || retained(state).browse_controls.menu.is_some();
    if menu || subscriptions::covered(state) {
        return None;
    }
    let id = SurfaceId::Library(library);
    let mode = retained(state).preferences.mode(id);
    // A server from before the shared index has a list of its own.
    if mode == ViewMode::Posters && !card_summaries::indexed_browse(state) {
        let list = &tab.grid_state;
        let row = list.row_height.max(1.0);
        let rows = list.total_items.div_ceil(list.columns.max(1));
        let long = rows as f32 * row + grid::TOP_PADDING + grid::BOTTOM_PADDING;
        return Some(Titles {
            list: list.scrollable_id.clone(),
            row,
            y: list.scroll_position,
            end: (long - list.viewport_height).max(0.0),
        });
    }
    let list = retained(state).surfaces.get(&id)?;
    let geometry = library::geometry(state, mode, state.window_size.width);
    let count = scoped_indices::keys(state, library)
        .map_or(tab.cached_index_ids.len(), <[_]>::len);
    let rows = count.div_ceil(geometry.columns);
    let long =
        rows as f32 * geometry.row_height + 2.0 * SurfaceGeometry::PADDING;
    Some(Titles {
        list: list.scroll_id.clone(),
        row: geometry.row_height,
        y: list.scroll_y,
        end: (long - list.viewport_height).max(0.0),
    })
}

fn handle_start(state: &mut State, dir: Direction) -> Task<UiMessage> {
    let Some(titles) = titles(state) else {
        return Task::none();
    };

    // Apply current runtime config for grid scrolling
    let cfg = super::config::MotionControllerConfig::from_runtime_config(
        &state.runtime_config,
    );
    state.domains.ui.state.motion_controller.set_config(cfg);

    let d = match dir {
        Direction::Up => -1,
        Direction::Down => 1,
    };
    let motion = &mut state.domains.ui.state.motion_controller;
    motion.start_rows(d, titles.y);
    Task::none()
}

fn handle_stop(state: &mut State, dir: Direction) -> Task<UiMessage> {
    let d = match dir {
        Direction::Up => -1,
        Direction::Down => 1,
    };
    state.domains.ui.state.motion_controller.stop_holding(d);
    Task::none()
}

fn handle_boost(state: &mut State, active: bool) -> Task<UiMessage> {
    state.domains.ui.state.motion_controller.set_boost(active);
    Task::none()
}

fn handle_tick(state: &mut State, now: Instant) -> Task<UiMessage> {
    let titles = titles(state);
    let still = state.domains.settings.display.reduce_poster_motion;
    let motion = &mut state.domains.ui.state.motion_controller;
    let Some(titles) = titles.filter(|_| motion.is_active()) else {
        motion.abort();
        return Task::none();
    };
    let y = motion.tick_rows(now, titles.row, titles.end, still);
    // Posters that come into view fade in for a while.
    bump_keep_alive(state);
    // With the next frame the list reports where it is, as it does after the
    // wheel. Then the rows there load.
    scroll_to(titles.list, AbsoluteOffset { x: 0.0, y })
}
