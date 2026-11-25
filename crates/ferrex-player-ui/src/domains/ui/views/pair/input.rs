//! Pair bindings for the shared preview keyboard scope.
use super::{Action, DomainMessage, message};
use iced::Element;
pub(super) fn scope<'a>(
    content: Element<'a, DomainMessage>,
    generation: u64,
    enabled: bool,
) -> Element<'a, DomainMessage> {
    crate::domains::ui::views::components::preview_input_scope::scope(
        content,
        generation,
        enabled,
        [
            message(Action::Traverse(true)),
            message(Action::Traverse(false)),
            message(Action::Activate),
            message(Action::Browse),
        ],
    )
}
