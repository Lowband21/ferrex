//! Home orchestration uses the shared server projection and native carousels.
pub use crate::domains::ui::update_handlers::virtual_carousel_helpers::restore_all_tab_carousel_scroll_positions;
use crate::state::State;
pub fn init_all_tab_view(state: &mut State) {
    super::super::home_rows::runtime::initialize(state);
}
pub fn emit_initial_all_tab_snapshots_combined(state: &mut State) {
    super::super::home_rows::runtime::prefetch(state);
}

pub fn invalidate_home_rows(state: &mut State) {
    super::super::home_rows::runtime::invalidate(state);
}
