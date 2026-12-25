use crate::{
    domains::ui::tabs::{TabId, TabState},
    infra::constants::layout::header::HEIGHT,
    state::State,
};
use ferrex_core::player_prelude::LibraryId;
use ferrex_model::LibraryType;

/// Calculate the total height needed for header + controls bar
pub fn calculate_top_bars_height(has_library_selected: bool) -> f32 {
    if has_library_selected {
        HEIGHT * 2.0 // Header + controls bar
    } else {
        HEIGHT // Just header
    }
}

/// Constant-time accepted per-library count projection.
pub fn library_item_count(
    state: &State,
    lib_id: LibraryId,
    lib_type: &LibraryType,
) -> Option<String> {
    Some(match lib_type {
        LibraryType::Movies => {
            let movie_num = state
                .tab_manager
                .get_tab(TabId::Library(lib_id))
                .and_then(|tab| match tab {
                    TabState::Library(lib_state) => {
                        Some(lib_state.grid_state.total_items)
                    }
                    _ => None,
                })
                .unwrap_or(0);
            if movie_num == 1 {
                "1 Movie".into()
            } else {
                format!("{movie_num} Movies")
            }
        }
        LibraryType::Series => {
            let series_num = state
                .tab_manager
                .get_tab(TabId::Library(lib_id))
                .and_then(|tab| match tab {
                    TabState::Library(lib_state) => {
                        Some(lib_state.grid_state.total_items)
                    }
                    _ => None,
                })
                .unwrap_or(0);
            let episode_num = state
                .domains
                .ui
                .state
                .repo_accessor
                .episode_len(&lib_id)
                .ok()?;
            let noun = if episode_num == 1 {
                "Episode"
            } else {
                "Episodes"
            };
            format!("{series_num} Series · {episode_num} {noun}")
        }
    })
}
