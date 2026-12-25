//! Native hover hints share an opaque reading surface and scaled spacing.
use crate::domains::ui::theme;
use iced::{Element, widget::Tooltip, widget::tooltip::Position};

pub fn hint_tooltip<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    hint: impl Into<Element<'a, Message>>,
    position: Position,
    scale: f32,
) -> Tooltip<'a, Message> {
    Tooltip::new(content, hint, position)
        .padding(8.0 * scale)
        .gap(4.0 * scale)
        .style(theme::Container::Raised.style())
}
