//! Shared compact dropdown surface and full-width menu items.
use super::keyboard_action::keyboard_action_with_id;
use crate::domains::ui::{messages::UiMessage, theme::MediaServerTheme};
use iced::{
    Element, Length,
    widget::{Space, button, container, row, text},
};
use lucide_icons::Icon;

pub fn item<'a>(
    label: impl Into<String>,
    selected: bool,
    id: impl Into<iced::advanced::widget::Id>,
    message: UiMessage,
    scale: f32,
) -> Element<'a, UiMessage> {
    let mark: Element<'a, UiMessage> = if selected {
        crate::common::ui_utils::icon_text_with_size(Icon::Check, 16.0 * scale)
            .into()
    } else {
        Space::new().into()
    };
    let content = row![
        container(mark).width(16.0 * scale).center_y(Length::Fill),
        text(label.into()).size(14.0 * scale)
    ]
    .spacing(10.0 * scale)
    .align_y(iced::Alignment::Center);
    keyboard_action_with_id(
        button(container(content).center_y(Length::Fill))
            .width(Length::Fill)
            .height(40.0 * scale)
            .padding([0.0, 12.0 * scale])
            .style(move |_, status| button::Style {
                background: Some(
                    if matches!(
                        status,
                        button::Status::Hovered | button::Status::Pressed
                    ) {
                        iced::Color::from_rgba8(64, 89, 99, 0.55)
                    } else if selected {
                        iced::Color::from_rgba8(50, 77, 87, 0.4)
                    } else {
                        iced::Color::TRANSPARENT
                    }
                    .into(),
                ),
                text_color: MediaServerTheme::TEXT_PRIMARY,
                ..Default::default()
            })
            .on_press(message.clone()),
        message,
        scale,
        id,
    )
    .into()
}

pub fn panel<'a>(
    content: impl Into<Element<'a, UiMessage>>,
    width: f32,
    scale: f32,
) -> Element<'a, UiMessage> {
    container(content)
        .padding(4.0 * scale)
        .width(width)
        .max_height(520.0 * scale)
        .style(move |_| container::Style {
            background: Some(iced::Color::from_rgba8(17, 29, 37, 0.92).into()),
            border: iced::Border {
                color: iced::Color::from_rgba8(85, 112, 123, 0.65),
                width: 1.0,
                radius: (8.0 * scale).into(),
            },
            ..Default::default()
        })
        .into()
}
