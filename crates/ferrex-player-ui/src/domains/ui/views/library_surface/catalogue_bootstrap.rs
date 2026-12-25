//! Presentation adapter for the library startup owner.
use super::card_summaries;
#[cfg(test)]
pub(crate) use crate::domains::library::startup::reconcile;
pub(crate) use crate::domains::library::startup::update;
pub use crate::domains::library::startup::{
    LibraryStartup as Policy, Message, error, poster_ready, rich_ready,
};
use crate::{domains::ui::library_ui::LibraryUiMessage, state::State};

/// Full consumers retain an honest loading/retry state while metadata is usable.
pub(crate) fn loading(
    state: &State,
) -> iced::Element<'_, crate::domains::ui::messages::UiMessage> {
    use iced::widget::{button, column, text};
    let error =
        error(state).or_else(|| card_summaries::capability_error(state));
    if !state.interface_mode.is_tenfoot() && error.is_some() {
        use ferrex_player_kit::{action, failed};
        let kit = &state.domains.ui.state.size_provider.kit();
        let again = LibraryUiMessage::CatalogueBootstrap(Message::Retry);
        return failed(
            kit,
            "The titles did not load",
            "Check the connection to the server and try again.",
        )
        .action(
            action(kit, "Try again")
                .id("library-retry-details")
                .on_press(again.into()),
        )
        .into();
    }
    if let Some(error) = error {
        column![
            text(error),
            button("Retry loading titles").on_press(
                LibraryUiMessage::CatalogueBootstrap(Message::Retry).into()
            )
        ]
        .spacing(12)
        .into()
    } else {
        super::super::placeholders::library(state)
    }
}
