//! Reusable confirmation framing. The caller owns default focus, keyboard
//! isolation, backdrop dismissal and the actual mutation; this only composes
//! measured native controls and a body that can scroll without hiding actions.
use super::{ControlRole, ControlState, ControlStyle, PinnedPanel};
use crate::infra::design_tokens::SizeProvider;
use iced::{
    Color, Element, Length,
    widget::{self, Id, button, container, row, scrollable},
};
#[derive(Debug)]
pub struct ConfirmationAction<Message> {
    pub id: Id,
    pub label: String,
    pub message: Message,
    pub focused: bool,
}
pub fn confirmation_panel<'a, Message: Clone + 'a>(
    title: &'a str,
    description: &'a str,
    cancel: ConfirmationAction<Message>,
    confirm: ConfirmationAction<Message>,
    sizes: &SizeProvider,
) -> Element<'a, Message> {
    let scale = sizes.scale;
    let style = ControlStyle::new(sizes).contextual();
    let action = |a: ConfirmationAction<Message>, role| {
        container(
            button(
                widget::text(a.label)
                    .font(iced::Font::with_name("Inter"))
                    .size(16.0 * scale),
            )
            .padding([12.0 * scale, 20.0 * scale])
            .on_press(a.message)
            .style(style.button(
                role,
                ControlState {
                    focused: a.focused,
                    selected: false,
                },
            )),
        )
        .id(a.id)
    };
    let panel = PinnedPanel::new(
        scrollable(
            widget::text(description)
                .font(iced::Font::with_name("Inter"))
                .size(16.0 * scale),
        )
        .height(Length::Shrink),
        row![
            action(cancel, ControlRole::Secondary),
            action(confirm, ControlRole::Primary)
        ]
        .spacing(12.0 * scale)
        .wrap(),
    )
    .header(
        widget::text(title)
            .font(iced::Font::with_name("Inter"))
            .size(23.0 * scale),
    )
    .spacing(24.0 * scale);
    widget::opaque(
        container(panel)
            .padding(28.0 * scale)
            .width(480.0 * scale)
            .style(|_| container::Style {
                background: Some(Color::from_rgb8(17, 27, 35).into()),
                ..Default::default()
            }),
    )
    .into()
}
