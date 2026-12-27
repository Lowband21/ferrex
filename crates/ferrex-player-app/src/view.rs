//! Root-level view composition for the Ferrex player app shell.

use iced::{Element, Theme};

use ferrex_player_ui::{common::messages::DomainMessage, state::State};

/// Render the app shell for the given window.
pub fn view(
    state: &State,
    window_id: iced::window::Id,
) -> Element<'_, DomainMessage, Theme, iced::Renderer> {
    let content = ferrex_player_ui::view::view(state, window_id);
    if state.design_preview.is_some()
        && state
            .windows
            .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
            == Some(window_id)
    {
        crate::design_preview::view(state, content)
    } else {
        content
    }
}

/// Get the lucide font used by player UI surfaces.
pub fn lucide_font() -> iced::Font {
    ferrex_player_ui::view::lucide_font()
}
