use crate::{
    domains::ui::{messages::UiMessage, tabs::TabState},
    state::State,
};

use iced::{Task, widget::scrollable::Viewport};
use std::time::Instant;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn handle_detail_view_scrolled(
    state: &mut State,
    viewport: Viewport,
) -> Task<UiMessage> {
    // Update scroll offset for fixed backdrop
    let scroll_offset = viewport.absolute_offset().y;
    if !state.interface_mode.is_tenfoot() {
        use crate::domains::ui::scroll_manager::{ScrollState, ViewIdentifier};
        let ui = &mut state.domains.ui.state;
        let key = ui.view.scroll_key(ui.scope.lib_id().map(|id| id.to_uuid()));
        ui.scroll_manager
            .save_state(key, ScrollState::from_viewport(viewport));
    }

    log::debug!(
        "DetailViewScrolled: Updating background shader scroll offset to {}",
        scroll_offset
    );
    state
        .domains
        .ui
        .state
        .background_shader_state
        .set_horizontal_scroll_px(0.0);
    state
        .domains
        .ui
        .state
        .background_shader_state
        .set_vertical_scroll_px(scroll_offset);

    // TODO: This is cumbersome, fix it
    let uuid = state
        .domains
        .ui
        .state
        .scope
        .lib_id()
        .map(|library_id| library_id.to_uuid());

    // Update depth lines to move with the scrolled content
    state
        .domains
        .ui
        .state
        .background_shader_state
        .update_depth_lines(
            &state.domains.ui.state.view,
            state.window_size.width,
            state.window_size.height,
            uuid,
        );

    Task::none()
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn handle_tab_grid_scrolled(
    state: &mut State,
    viewport: Viewport,
) -> Task<UiMessage> {
    // Keep the background shader visually attached to the scrolled grid content.
    // This prevents a “static wallpaper” effect under fast scrolling.
    let scroll_y = viewport.absolute_offset().y;
    state
        .domains
        .ui
        .state
        .background_shader_state
        .set_horizontal_scroll_px(0.0);
    state
        .domains
        .ui
        .state
        .background_shader_state
        .set_vertical_scroll_px(scroll_y);
    log::trace!("TabGridScrolled: background scroll_offset={scroll_y}");

    // Get the active tab and update its scroll state
    let active_tab_id = state.tab_manager.active_tab_id();

    // Update scroll position in the active tab's grid state (for virtual scrolling)
    if let Some(tab) = state.tab_manager.get_tab_mut(active_tab_id) {
        match tab {
            TabState::Library(lib_state) => {
                // Update the grid state for virtual scrolling calculations
                lib_state.update_scroll(viewport);
            }
            TabState::Home(_) | TabState::Collections(_) => {
                // Home and Collections tabs do not use the library virtual grid.
            }
        }
    }

    // Abort kinetic motion when reaching scroll bounds
    if state.domains.ui.state.motion_controller.is_active()
        && let Some(TabState::Library(lib_state)) =
            state.tab_manager.get_tab(active_tab_id)
    {
        let grid = &lib_state.grid_state;
        let scroll_y = viewport.absolute_offset().y;

        // Compute max scroll
        let total_rows = grid.total_items.div_ceil(grid.columns.max(1));
        let content_height = total_rows as f32 * grid.row_height;
        let viewport_h = viewport.bounds().height.max(1.0);
        let max_scroll = if content_height > viewport_h {
            content_height - viewport_h
        } else {
            0.0
        };

        let at_top = scroll_y <= 0.5;
        let at_bottom = scroll_y >= max_scroll - 0.5;
        let dir = state.domains.ui.state.motion_controller.direction();

        // Stop motion if scrolling into a bound
        if (at_top && dir < 0) || (at_bottom && dir > 0) {
            state.domains.ui.state.motion_controller.abort();
        }
    }

    // Save scroll position to ScrollPositionManager for persistence
    let scroll_state =
        crate::domains::ui::scroll_manager::ScrollState::from_viewport(
            viewport,
        );
    state
        .domains
        .ui
        .state
        .scroll_manager
        .save_tab_scroll(&active_tab_id, scroll_state);

    log::trace!(
        "Tab {:?} scroll saved to manager at position {}",
        active_tab_id,
        viewport.absolute_offset().y
    );

    crate::domains::ui::update_handlers::scroll_prefetch::maybe_run_grid_scroll_prefetch(
        state,
        Instant::now(),
    );

    Task::none()
}

/// Set the ordinary detail widget and backdrop to the same retained offset.
/// Forward navigation starts a fresh visit; Back restores the parent visit.
pub fn desktop_detail_scroll(
    state: &mut State,
    fresh_visit: bool,
) -> Task<UiMessage> {
    use crate::domains::ui::{
        scroll_manager::{ScrollState, ViewIdentifier},
        types::ViewState,
        views::detail::desktop_detail_scrollable_id,
    };
    if state.interface_mode.is_tenfoot()
        || !matches!(
            state.domains.ui.state.view,
            ViewState::MovieDetail { .. }
                | ViewState::SeriesDetail { .. }
                | ViewState::SeasonDetail { .. }
                | ViewState::EpisodeDetail { .. }
        )
    {
        return Task::none();
    }
    let ui = &mut state.domains.ui.state;
    let key = ui.view.scroll_key(ui.scope.lib_id().map(|id| id.to_uuid()));
    let y = if fresh_visit {
        ui.scroll_manager
            .save_state(key, ScrollState::from_position(0.0));
        0.0
    } else {
        ui.scroll_manager
            .get_state(&key)
            .map_or(0.0, |saved| saved.position)
    };
    ui.background_shader_state.set_vertical_scroll_px(y);
    iced::widget::operation::scroll_to(
        desktop_detail_scrollable_id(),
        iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
    )
}

#[cfg(test)]
mod detail_scroll_tests {
    use super::*;
    use crate::domains::ui::{
        scroll_manager::{ScrollState, ViewIdentifier},
        types::ViewState,
        views::detail::desktop_detail_scrollable_id,
    };
    use ferrex_core::player_prelude::{EpisodeID, SeasonID, SeriesID};
    use futures::StreamExt;
    use iced::widget::scrollable::{AbsoluteOffset, RelativeOffset};
    use iced::{Rectangle, Vector, advanced::widget::operation::Scrollable};
    use uuid::Uuid;

    #[derive(Default)]
    struct Receiver(Vec<AbsoluteOffset<Option<f32>>>);
    impl Scrollable for Receiver {
        fn snap_to(&mut self, _: RelativeOffset<Option<f32>>) {
            panic!("absolute restoration required");
        }
        fn scroll_to(&mut self, offset: AbsoluteOffset<Option<f32>>) {
            self.0.push(offset);
        }
        fn scroll_by(&mut self, _: AbsoluteOffset, _: Rectangle, _: Rectangle) {
            panic!("absolute restoration required");
        }
    }
    async fn assert_widget_offset(task: Task<UiMessage>, expected: f32) {
        let mut stream = iced_runtime::task::into_stream(task)
            .expect("native widget operation");
        let mut target = Receiver::default();
        let mut other = Receiver::default();
        while let Some(action) = stream.next().await {
            let iced_runtime::Action::Widget(mut operation) = action else {
                panic!("only scroll expected");
            };
            operation.scrollable(
                Some(&iced::widget::Id::new("other")),
                Rectangle::default(),
                Rectangle::default(),
                Vector::ZERO,
                &mut other,
            );
            operation.scrollable(
                Some(&desktop_detail_scrollable_id()),
                Rectangle::default(),
                Rectangle::default(),
                Vector::ZERO,
                &mut target,
            );
        }
        assert!(other.0.is_empty());
        assert_eq!(
            target.0,
            vec![AbsoluteOffset {
                x: Some(0.0),
                y: Some(expected)
            }]
        );
    }
    #[tokio::test]
    async fn desktop_detail_scroll_starts_children_at_top_and_restores_each_parent()
     {
        let mut state = State::new("http://127.0.0.1:9".into());
        let series_id = SeriesID(Uuid::new_v4());
        let series = ViewState::SeriesDetail {
            series_id,
            backdrop_handle: None,
        };
        let season = ViewState::SeasonDetail {
            series_id,
            season_id: SeasonID(Uuid::new_v4()),
            backdrop_handle: None,
        };
        let episode = ViewState::EpisodeDetail {
            episode_id: EpisodeID(Uuid::new_v4()),
            backdrop_handle: None,
        };
        // Home-origin details have no library scope and must retain positions too.
        state.domains.ui.state.scroll_manager.save_state(
            series.scroll_key(None),
            ScrollState::from_position(540.0),
        );
        state.domains.ui.state.view = season.clone();
        assert_widget_offset(desktop_detail_scroll(&mut state, true), 0.0)
            .await;
        state.domains.ui.state.scroll_manager.save_state(
            season.scroll_key(None),
            ScrollState::from_position(180.0),
        );
        state.domains.ui.state.view = episode;
        assert_widget_offset(desktop_detail_scroll(&mut state, true), 0.0)
            .await;
        state.domains.ui.state.view = season;
        assert_widget_offset(desktop_detail_scroll(&mut state, false), 180.0)
            .await;
        assert_eq!(
            state.domains.ui.state.background_shader_state.scroll_offset,
            180.0
        );
        state.domains.ui.state.view = series;
        assert_widget_offset(desktop_detail_scroll(&mut state, false), 540.0)
            .await;
        assert_eq!(
            state.domains.ui.state.background_shader_state.scroll_offset,
            540.0
        );
    }
}
