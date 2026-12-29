use super::Alert;
use crate::{
    domains::ui::{
        exploration,
        search_sessions::{self, Route},
        types::ViewState,
        views::components::search_workspace,
    },
    state::State,
};

pub(super) fn collect(state: &State, all: &mut Vec<Alert>, results: bool) {
    let ui = &state.domains.ui.state;
    let sessions = &ui.search_sessions;
    if sessions.asks() {
        return;
    }
    let answering = matches!(ui.view, ViewState::Search(Route::Results(id)) if id == sessions.active);
    if results || answering || state.interface_mode.is_tenfoot() {
        all.extend(search_workspace::problem(state));
    }
    if !results && !answering {
        all.extend(search_sessions::view::problem(state));
    }
    if sessions.workspace.builder()
        && !matches!(ui.view, ViewState::Search(Route::History))
    {
        exploration::view::alerts(state, all);
        if (results || answering || state.interface_mode.is_tenfoot())
            && let Some(proposal) = &state.domains.search.state.discovery
            && let Some(alert) =
                Alert::warnings("Collection suggestions", &proposal.notices)
        {
            all.push(alert.quietly());
        }
    }
}
