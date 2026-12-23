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
        use crate::domains::ui::{
            messages::UiMessage,
            views::components::primitives::{recovery_action, status_panel},
        };
        let sizes = &state.domains.ui.state.size_provider;
        let retry = UiMessage::from(LibraryUiMessage::CatalogueBootstrap(
            Message::Retry,
        ));
        return status_panel(
            sizes,
            "Couldn’t load title details",
            "Check the connection to your server and try again.",
            Some(recovery_action(
                sizes,
                "Retry loading titles",
                retry,
                "library-retry-details",
            )),
        );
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
