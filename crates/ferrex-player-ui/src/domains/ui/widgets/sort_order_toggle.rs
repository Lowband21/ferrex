use super::library_menu::{direction_label, direction_summary, opposite_order};
use crate::domains::ui::{
    SortBy, SortOrder, library_ui::LibraryUiMessage, messages::UiMessage, theme,
};
use iced::{
    Element,
    widget::{button, text, tooltip},
};

/// A semantic direction control; its tooltip describes the reverse action.
pub fn sort_order_toggle<'a>(
    field: SortBy,
    order: SortOrder,
) -> Element<'a, UiMessage> {
    tooltip(
        button(text(direction_summary(field, order)))
            .on_press(LibraryUiMessage::ToggleSortOrder.into())
            .style(theme::Button::HeaderIcon.style()),
        text(format!(
            "Show {}",
            direction_label(field, opposite_order(order)).to_lowercase()
        )),
        tooltip::Position::Bottom,
    )
    .into()
}
