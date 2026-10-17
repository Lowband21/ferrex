//! Compatibility route; the account workspace owns this presentation.
use crate::{domains::ui::messages::UiMessage, state::State};
pub fn view_admin_dashboard(state: &State) -> iced::Element<'_, UiMessage> {
    crate::domains::ui::views::settings::view_unified_settings(state)
}
