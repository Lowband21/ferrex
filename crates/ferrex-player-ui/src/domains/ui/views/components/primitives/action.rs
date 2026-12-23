//! Stateless action composition. Callers own stable identity, focus and messages.
use super::{ControlRole, ControlState, ControlStyle};
use crate::domains::ui::views::components::primitives::hint_tooltip;
use crate::{
    common::ui_utils::icon_text_with_size, infra::design_tokens::SizeProvider,
};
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
    labelled_action(sizes, label, id, message, role, Length::Shrink)
}

pub(crate) fn labelled_action<'a, M: Clone + 'static>(
    sizes: &SizeProvider,
    label: impl text::IntoFragment<'a>,
    id: impl Into<iced::widget::Id>,
    message: Option<M>,
    role: ControlRole,
    width: Length,
) -> Element<'a, M> {
    use crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id_and_focus_ring;
    let form = width == Length::Fill;
    let control = button(
        text(label)
            .size(if form {
                sizes.font.body
            } else {
                sizes.font.caption
            })
            .shaping(text::Shaping::Advanced)
            .font(iced::Font {
                weight: iced::font::Weight::Medium,
                ..iced::Font::with_name("Inter")
            })
            .width(width)
            .center(),
    )
    .width(width)
    .padding([sizes.scale(if form { 11. } else { 10. }), sizes.spacing.md])
    .style(ControlStyle::desktop(sizes).button(role, ControlState::default()));
    let Some(message) = message else {
        return control.into();
    };
    let control = control.on_press(message.clone());
    let stroke = if matches!(role, ControlRole::Primary) {
        use super::control::{action_foreground, desktop_primary};
        action_foreground(desktop_primary(sizes))
    } else {
        use crate::infra::theme::accent::{accent, focus_on_slate};
        focus_on_slate(accent())
    };
    keyboard_action_with_id_and_focus_ring(
        control,
        message,
        sizes.scale,
        id,
        stroke,
    )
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
        .style(ControlStyle::new(sizes).button(ControlRole::Quiet, state)),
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

impl ControlStyle {
    /// Opt-in selection check. Native button remains the sole input target.
    pub fn quiet_choice<'a, Message: Clone + 'static>(
        label: impl Into<String>,
        id: impl Into<iced::advanced::widget::Id>,
        message: Option<Message>,
        state: ControlState,
        sizes: &SizeProvider,
        accent: iced::Color,
    ) -> Element<'a, Message> {
        quiet_marked_action(
            label.into(),
            id.into(),
            message,
            state,
            sizes,
            accent,
            true,
        )
    }

    /// Opt-in label-width destination underline, independent of focus.
    pub fn quiet_navigation<'a, Message: Clone + 'static>(
        label: impl Into<String>,
        id: impl Into<iced::advanced::widget::Id>,
        message: Option<Message>,
        state: ControlState,
        sizes: &SizeProvider,
        accent: iced::Color,
    ) -> Element<'a, Message> {
        quiet_marked_action(
            label.into(),
            id.into(),
            message,
            state,
            sizes,
            accent,
            false,
        )
    }
}

fn quiet_marked_action<'a, Message: Clone + 'static>(
    label: String,
    id: iced::advanced::widget::Id,
    message: Option<Message>,
    state: ControlState,
    sizes: &SizeProvider,
    accent: iced::Color,
    check: bool,
) -> Element<'a, Message> {
    let scale = sizes.scale;
    let marker = if state.selected && message.is_some() {
        accent
    } else {
        iced::Color::TRANSPARENT
    };
    let label = text(label)
        .font(iced::Font::with_name("Inter"))
        .size(sizes.font.body);
    let content: Element<'a, Message> = if check {
        row![
            container(icon_text_with_size(Icon::Check, 18.0 * scale))
                .style(move |_| container::Style {
                    text_color: Some(marker),
                    ..Default::default()
                })
                .width(24.0 * scale),
            label
        ]
        .align_y(Alignment::Center)
        .spacing(4.0 * scale)
        .into()
    } else {
        column![
            label,
            container(iced::widget::Space::new().height(2.0 * scale))
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(marker.into()),
                    ..Default::default()
                })
        ]
        .spacing(4.0 * scale)
        .width(Length::Shrink)
        .into()
    };
    container(
        button(content)
            .padding([12.0 * scale, 16.0 * scale])
            .on_press_maybe(message)
            .style(ControlStyle::new(sizes).quiet_marker(state, accent)),
    )
    .id(id)
    .into()
}
