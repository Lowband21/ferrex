//! Scrolling of long forms.
use crate::infra::design_tokens::SizeProvider;

/// Keep the thumb beside long form content so fields and their focus rings
/// remain visible even in a short window.
pub(crate) fn form_scrollbar(
    sizes: &SizeProvider,
) -> iced::widget::scrollable::Direction {
    use iced::widget::scrollable::{Direction, Scrollbar};
    Direction::Vertical(
        Scrollbar::default()
            .width(sizes.scale(6.))
            .scroller_width(sizes.scale(6.))
            .spacing(sizes.spacing.sm),
    )
}
