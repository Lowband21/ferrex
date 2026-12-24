pub mod access;
pub mod browse;
pub mod channels;
pub mod collections;
pub mod components;
pub mod detail;
pub mod discovery;
pub mod home;
pub mod player_overlay;
pub mod search;
pub mod settings;

pub use crate::domains::ui::shell_ui::tenfoot::{EditorTarget, Message};

use crate::{
    domains::ui::{shell_ui::Scope, types::ViewState},
    state::State,
};
use ferrex_core::{
    api::types::collections::CollectionId, player_prelude::LibraryId,
};

/// Derived presentation route; retained shell/domain state remains authoritative.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Home,
    Browse(LibraryId),
    Collections,
    Collection(CollectionId),
    Channels,
    Search,
    Detail,
    Settings,
    Management(EditorTarget),
    Playback,
}

pub fn route(state: &State) -> Option<Route> {
    if !state.interface_mode.is_tenfoot() || !state.is_authenticated {
        return None;
    }
    Some(match state.domains.ui.state.view {
        ViewState::Library => match state.domains.ui.state.scope {
            Scope::Home => Route::Home,
            Scope::Library(id) => Route::Browse(id),
            Scope::Collections => Route::Collections,
            Scope::BrowseAll => {
                crate::domains::ui::shell_ui::destinations::browse_destination(
                    state,
                )
                .and_then(|destination| match destination {
                    crate::domains::ui::shell_ui::Destination::Browse(id) => {
                        Some(Route::Browse(id))
                    }
                    crate::domains::ui::shell_ui::Destination::BrowseAll => {
                        crate::domains::ui::catalog::libraries(state)
                            .next()
                            .map(|(id, _)| Route::Browse(id))
                    }
                    _ => None,
                })
                .unwrap_or(Route::Home)
            }
        },
        ViewState::Channels => Route::Channels,
        ViewState::Search(_) => Route::Search,
        ViewState::CollectionDetail { collection_id } => {
            Route::Collection(collection_id)
        }
        ViewState::MovieDetail { .. }
        | ViewState::SeriesDetail { .. }
        | ViewState::SeasonDetail { .. }
        | ViewState::EpisodeDetail { .. } => Route::Detail,
        ViewState::UserSettings => Route::Settings,
        ViewState::LibraryManagement => {
            Route::Management(EditorTarget::Libraries)
        }
        ViewState::AdminDashboard => {
            Route::Management(EditorTarget::Administration)
        }
        ViewState::AdminUsers => Route::Management(EditorTarget::Users),
        ViewState::Player
        | ViewState::LoadingVideo { .. }
        | ViewState::VideoError { .. } => Route::Playback,
    })
}

pub fn is_home(state: &State) -> bool {
    route(state) == Some(Route::Home)
}

pub fn header_wraps(_state: &State) -> bool {
    false
}
pub fn header_collapsed(_state: &State) -> bool {
    false
}

pub(crate) fn sidebar_visible(state: &State) -> bool {
    state.interface_mode.is_tenfoot()
        && state.is_authenticated
        && state.domains.ui.state.view.has_header()
}

pub(crate) fn sidebar_width(state: &State) -> f32 {
    let sizes = &state.domains.ui.state.size_provider;
    sizes.scale(72.0).min(state.window_size.width * 0.16)
}

pub(crate) fn sidebar_item_height(state: &State) -> f32 {
    use crate::domains::ui::shell_ui::tenfoot::HEADER_TARGETS;
    state
        .domains
        .ui
        .state
        .size_provider
        .scale(55.0)
        .min(state.window_size.height / (HEADER_TARGETS.len() as f32 + 1.0))
}

pub(crate) fn content_width(state: &State) -> f32 {
    (state.window_size.width - sidebar_width(state)).max(1.0)
}

pub(crate) fn library_surface_id(
    state: &State,
) -> Option<super::library_surface::SurfaceId> {
    use super::library_surface::SurfaceId;
    match route(state) {
        Some(Route::Browse(id)) => Some(SurfaceId::Library(id)),
        Some(Route::Collections) => Some(SurfaceId::Collections),
        Some(Route::Collection(id)) => Some(SurfaceId::Collection(id)),
        _ => None,
    }
}
pub(crate) fn prepare_library(
    state: &mut State,
) -> iced::Task<crate::common::messages::DomainMessage> {
    if let Some(id) = library_surface_id(state) {
        super::library_surface::retained_mut(state).surface_mut(id);
    }
    components::navigation::prepare(state)
}

#[cfg(test)]
mod detail_tests {
    use super::detail::{
        bounded_panel_window_start, bounded_two_row_window_start,
        visible_panel_columns_for_width,
    };
    use crate::{
        domains::ui::views::detail::{
            DetailInterfaceMode, DetailLayoutPlan,
            solve_detail_layout_from_runtime,
        },
        infra::{
            constants::layout::{calculations::ScaledLayout, grid},
            design_tokens::{ScalingContext, SizeProvider},
        },
    };

    fn layout_plan(width: f32, height: f32, scale: f32) -> DetailLayoutPlan {
        let sizes =
            SizeProvider::new(ScalingContext::new().with_user_scale(scale));
        let layout = ScaledLayout::new(sizes.scale, grid::EFFECTIVE_SPACING);
        solve_detail_layout_from_runtime(
            width,
            height,
            0.0,
            DetailInterfaceMode::TenFoot,
            &sizes,
            &layout,
        )
    }

    #[test]
    fn detail_panel_window_tracks_focus_for_solved_row_counts() {
        assert_eq!(bounded_two_row_window_start(0, Some(0), 20, 4), 0);
        assert_eq!(bounded_two_row_window_start(0, Some(7), 20, 4), 0);
        assert_eq!(bounded_two_row_window_start(0, Some(8), 20, 4), 4);
        assert_eq!(bounded_two_row_window_start(4, Some(3), 20, 4), 0);
        assert_eq!(bounded_two_row_window_start(100, Some(19), 20, 4), 12);

        assert_eq!(bounded_panel_window_start(0, Some(3), 20, 3, 1), 3);
        assert_eq!(bounded_panel_window_start(3, Some(2), 20, 3, 1), 0);
        assert_eq!(bounded_panel_window_start(99, Some(19), 20, 3, 1), 17);
    }

    #[test]
    fn detail_visible_columns_use_capped_tv_stage_widths() {
        let hd = layout_plan(1_280.0, 800.0, 1.0);
        let full_hd = layout_plan(1_920.0, 1_080.0, 1.0);
        let ultrawide = layout_plan(3_840.0, 1_600.0, 1.0);

        assert_eq!(visible_panel_columns_for_width(1_280.0, &hd), 3);
        assert_eq!(visible_panel_columns_for_width(1_920.0, &full_hd), 5);
        assert_eq!(visible_panel_columns_for_width(3_840.0, &ultrawide), 6);
        assert!(
            ultrawide.content_width
                < ultrawide.viewport_width - ultrawide.page_padding_x * 2.0
        );
    }
}
