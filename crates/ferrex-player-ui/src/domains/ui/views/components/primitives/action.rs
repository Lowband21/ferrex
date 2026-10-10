//! Stateless action composition. Callers own stable identity, focus and messages.
use super::{ControlRole, ControlState, ControlStyle};
use crate::{
    common::ui_utils::icon_text_with_size, infra::design_tokens::SizeProvider,
};
use iced::{
    Alignment, Element, Length,
    widget::{button, column, container, row, text, tooltip},
};
use lucide_icons::Icon;

pub fn icon_action<'a, Message: Clone + 'static>(
    icon: Icon,
    label: impl Into<String>,
    id: impl Into<iced::advanced::widget::Id>,
    message: Option<Message>,
    state: ControlState,
    sizes: &SizeProvider,
) -> Element<'a, Message> {
    let s = sizes.scale;
    container(tooltip(
        button(
            container(icon_text_with_size(icon, 20.0 * s))
                .center_x(44.0 * s)
                .center_y(44.0 * s),
        )
        .padding(0)
        .on_press_maybe(message)
        .style(ControlStyle::new(sizes).button(ControlRole::Quiet, state)),
        text(label.into()).size(13.0 * s),
        tooltip::Position::Bottom,
    ))
    .id(id)
    .into()
}

/// Primary content and trailing action are siblings. No clickable ancestor can
/// turn a delete gesture into a reopen gesture. The caller supplies the material.
pub fn action_row<'a, Message: Clone + 'static>(
    title: impl Into<String>,
    subtitle: Option<String>,
    icon: Icon,
    id: impl Into<iced::advanced::widget::Id>,
    message: Option<Message>,
    trailing: Option<Element<'a, Message>>,
    state: ControlState,
    sizes: &SizeProvider,
) -> Element<'a, Message> {
    let s = sizes.scale;
    let vertical_padding = if subtitle.is_some() { 17.0 } else { 23.0 };
    let mut copy = column![
        text(title.into())
            .font(iced::Font::with_name("Inter"))
            .size(16.0 * s)
    ]
    .spacing(4.0 * s)
    .width(Length::Fill);
    if let Some(subtitle) = subtitle {
        copy = copy.push(
            text(subtitle)
                .font(iced::Font::with_name("Inter"))
                .size(12.0 * s)
                .color(iced::Color::from_rgb8(179, 192, 194)),
        );
    }
    let content = row![
        container(icon_text_with_size(icon, 24.0 * s)).width(40.0 * s),
        copy,
        icon_text_with_size(Icon::ChevronRight, 18.0 * s)
    ]
    .align_y(Alignment::Center)
    .spacing(0);
    let primary = container(
        button(content)
            .padding([vertical_padding * s, 22.0 * s])
            .width(Length::Fill)
            .on_press_maybe(message)
            .style(ControlStyle::new(sizes).button(ControlRole::Quiet, state)),
    )
    .id(id)
    .width(Length::Fill);
    let mut actions = row![primary].align_y(Alignment::Center);
    if let Some(trailing) = trailing {
        actions = actions.push(
            container(trailing).padding(iced::Padding::ZERO.right(12.0 * s)),
        );
    }
    container(actions)
        .width(Length::Fill)
        .style(move |_| iced::widget::container::Style {
            border: iced::Border {
                color: iced::Color::from_rgb8(41, 60, 68),
                width: s,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .into()
}
