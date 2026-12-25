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
    use ferrex_player_kit::{action, failed};
    if error(state).is_none()
        && card_summaries::capability_error(state).is_none()
    {
        return super::super::placeholders::library(state);
    }
    let kit = &state.domains.ui.state.size_provider.kit();
    let again = LibraryUiMessage::CatalogueBootstrap(Message::Retry);
    failed(
        kit,
        "The titles did not load",
        "Check the connection to the server and try again.",
    )
    .action(
        action(kit, "Try again")
            .id("library-retry-details")
            .on_press(again.into()),
    )
    .into()
}
