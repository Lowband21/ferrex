//! Stateless action composition. Callers own stable identity, focus and messages.
use super::{ControlRole, ControlState, ControlStyle};
use crate::domains::ui::views::components::primitives::hint_tooltip;
use crate::{
    common::ui_utils::icon_text_with_size, infra::design_tokens::SizeProvider,
};
use ferrex_player_kit::{tone, word};
use iced::{
    Alignment, Element, Length,
    widget::{button, column, container, row, text, tooltip},
};
use lucide_icons::Icon;

/// A labelled desktop command, including its native keyboard target. Keep
/// selection, enablement and stable identity with the screen that owns it.
pub(crate) fn text_action<'a, M: Clone + 'static>(
    sizes: &SizeProvider,
    label: impl text::IntoFragment<'a>,
    id: impl Into<iced::widget::Id>,
    message: Option<M>,
    role: ControlRole,
) -> Element<'a, M> {
    let action = ferrex_player_kit::action(&sizes.kit(), label)
        .id(id)
        .on_press_maybe(message);
    match role {
        ControlRole::Primary => action.lead(),
        ControlRole::Secondary => action,
        ControlRole::Quiet => action.quiet(),
    }
    .into()
}

/// A labelled command on television. A page that moves the remote itself says
/// where it is, the others wrap this in a keyboard action.
pub(crate) fn couch_button<'a, M: Clone + 'a>(
    sizes: &SizeProvider,
    label: impl text::IntoFragment<'a>,
    message: Option<M>,
    focused: bool,
) -> button::Button<'a, M> {
    let look = ControlState {
        focused,
        ..Default::default()
    };
    button(text(label).size(sizes.scale_font(24.0)))
        .padding([sizes.scale(12.0), sizes.scale(18.0)])
        .on_press_maybe(message)
        .style(ControlStyle::couch(sizes).button(ControlRole::Secondary, look))
}

pub fn icon_action<'a, Message: Clone + 'static>(
    icon: Icon,
    label: impl Into<String>,
    id: impl Into<iced::advanced::widget::Id>,
    message: Option<Message>,
    state: ControlState,
    sizes: &SizeProvider,
) -> Element<'a, Message> {
    let s = sizes.scale;
    container(hint_tooltip(
        button(
            container(icon_text_with_size(icon, 20.0 * s))
                .center_x(44.0 * s)
                .center_y(44.0 * s),
        )
        .padding(0)
        .on_press_maybe(message)
        .style(ControlStyle::desktop(sizes).button(ControlRole::Quiet, state)),
        text(label.into()).size(13.0 * s),
        tooltip::Position::Bottom,
        s,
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
                .color(word::SOFT),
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
            .style(
                ControlStyle::desktop(sizes).button(ControlRole::Quiet, state),
            ),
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
        .style(|_| iced::widget::container::Style {
            border: iced::Border {
                color: tone::SEAM,
                width: 1.0,
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}
