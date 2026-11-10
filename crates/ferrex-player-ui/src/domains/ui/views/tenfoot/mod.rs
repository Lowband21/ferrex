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

pub fn header_wraps(state: &State) -> bool {
    !header_collapsed(state)
        && state.window_size.width
            < 900.0 * state.domains.ui.state.size_provider.scale
}

/// A selected destination with previous/next navigation retains the configured
/// reading scale when six labels or two rows would crowd out native content.
pub fn header_collapsed(state: &State) -> bool {
    let sizes = &state.domains.ui.state.size_provider;
    state.window_size.width < 560.0 * sizes.scale
        || (state.window_size.width < 900.0 * sizes.scale
            && header_row_height(state) * 2.0 > state.window_size.height * 0.45)
}

fn header_row_height(state: &State) -> f32 {
    let sizes = &state.domains.ui.state.size_provider;
    sizes
        .scale(72.0)
        .max(sizes.scale_font(24.0) + sizes.scale(32.0))
}

pub fn header_height(state: &State) -> f32 {
    header_row_height(state) * if header_wraps(state) { 2.0 } else { 1.0 }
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
        TenFootWatchInfo, bounded_panel_window_start,
        bounded_two_row_window_start, primary_label_for_watch_info,
        start_over_available_for_watch_info, visible_panel_columns_for_width,
    };
    use ferrex_presentation::play_intent::{ProgressFact, ProgressRow};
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

    #[test]
    fn detail_primary_label_resumes_only_for_in_progress_media() {
        assert_eq!(
            primary_label_for_watch_info(TenFootWatchInfo {
                has_watch_state: true,
                in_progress: true,
                progress: ProgressFact::Recorded {
                    row: ProgressRow::from_seconds(600.0, 1500.0, false, false),
                },
            }),
            "Resume"
        );
        assert_eq!(
            primary_label_for_watch_info(TenFootWatchInfo {
                has_watch_state: true,
                in_progress: false,
                progress: ProgressFact::Recorded {
                    row: ProgressRow::from_seconds(0.0, 0.0, true, false),
                },
            }),
            "Play"
        );
        assert_eq!(
            primary_label_for_watch_info(TenFootWatchInfo::default()),
            "Play"
        );
    }

    #[test]
    fn detail_start_over_requires_existing_watch_state() {
        assert!(start_over_available_for_watch_info(TenFootWatchInfo {
            has_watch_state: true,
            in_progress: false,
            progress: ProgressFact::Recorded {
                row: ProgressRow::from_seconds(0.0, 0.0, true, false),
            },
        }));
        assert!(!start_over_available_for_watch_info(
            TenFootWatchInfo::default()
        ));
    }
}
