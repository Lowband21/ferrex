//! Retained navigation for a return whose caller has validated its authority.

use super::Scope;
use crate::domains::ui::{
    UIDomainState,
    tabs::{TabId, TabManager},
    types::ViewState,
};

/// In-memory return data, not active routing state or permission to navigate.
/// The caller owns account/attempt checks and any focus or scroll restoration.
#[derive(Debug, Clone)]
pub(crate) struct NavigationReturnPoint {
    view: ViewState,
    history: Vec<ViewState>,
    scope: Scope,
    tab: TabId,
}

impl NavigationReturnPoint {
    pub(crate) fn capture(ui: &UIDomainState, tabs: &TabManager) -> Self {
        Self {
            view: ui.view.clone(),
            history: ui.navigation_history.clone(),
            scope: ui.scope,
            tab: tabs.active_tab_id(),
        }
    }

    pub(crate) fn restore(self, ui: &mut UIDomainState, tabs: &mut TabManager) {
        tabs.set_active_tab(self.tab);
        ui.view = self.view;
        ui.scope = self.scope;
        ui.navigation_history = self.history;
    }
}
