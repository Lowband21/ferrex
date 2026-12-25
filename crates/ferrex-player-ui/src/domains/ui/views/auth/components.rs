//! Shared components for authentication views

use crate::common::messages::DomainMessage;
use iced::{
    Element, Length, Theme,
    widget::{Button, Container, Space, button, container, text},
};

/// Center guided forms within the actual remaining window bounds.
pub fn auth_container<'a>(
    content: impl Into<Element<'a, DomainMessage>>,
    sizes: &crate::infra::design_tokens::SizeProvider,
) -> Container<'a, DomainMessage> {
    container(content)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding(sizes.spacing.md)
}

/// Short-window fallback for ordinary entry forms. The same scrolling tree is
/// used at every width/height so resizing does not replace input or scroll state.
pub fn auth_card<'a>(
    content: impl Into<Element<'a, DomainMessage>>,
    sizes: &crate::infra::design_tokens::SizeProvider,
) -> Container<'a, DomainMessage> {
    super::super::components::primitives::form_surface(
        iced::widget::scrollable(content)
            .id("auth-form-body")
            .height(Length::Shrink),
        sizes,
    )
}

/// Login uses the same readable width and scrolling behavior as guided entry.
pub fn login_card<'a>(
    content: impl Into<Element<'a, DomainMessage>>,
    sizes: &crate::infra::design_tokens::SizeProvider,
) -> Container<'a, DomainMessage> {
    auth_card(content, sizes)
}

/// Native focus must follow the visible editor when a short window scrolls.
pub(super) fn entry_card<'a>(
    content: impl Into<Element<'a, DomainMessage>>,
    state: &crate::state::State,
) -> Container<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    if state.interface_mode.is_tenfoot() {
        return auth_card(content, sizes);
    }
    use super::super::components::primitives::{form_scrollbar, form_surface};
    let body = iced::widget::scrollable(content)
        .id("auth-form-body")
        .direction(form_scrollbar(sizes))
        .height(Length::Shrink);
    form_surface(
        super::setup_wizard::native_body::observe(body.into(), None),
        sizes,
    )
}

/// Desktop authentication and guided setup share full-width keyboard
/// actions. The TV access overlay keeps its separate input and button style.
pub(super) fn form_action<'a>(
    state: &crate::state::State,
    label: &'static str,
    action: Option<crate::domains::auth::messages::AuthMessage>,
    role: super::super::components::primitives::ControlRole,
    id: &'static str,
) -> Element<'a, DomainMessage> {
    use super::super::components::primitives::{ControlRole, labelled_action};
    let sizes = &state.domains.ui.state.size_provider;
    let message = action.map(DomainMessage::Auth);
    if state.interface_mode.is_tenfoot() {
        let control = if matches!(role, ControlRole::Primary) {
            primary_button(label, sizes.font.body)
        } else {
            secondary_button(label, sizes.font.body)
        };
        return control.on_press_maybe(message).into();
    }
    if matches!(role, ControlRole::Quiet) {
        return iced::widget::container(
            super::super::components::primitives::text_action(
                sizes, label, id, message, role,
            ),
        )
        .center_x(Length::Fill)
        .into();
    }
    labelled_action(sizes, label, id, message, role, Length::Fill)
}

pub(super) fn form_option(
    state: &crate::state::State,
    label: &'static str,
    id: &'static str,
    checked: bool,
    action: crate::domains::auth::messages::AuthMessage,
) -> Element<'static, DomainMessage> {
    use crate::domains::ui::{
        theme, widgets::keyboard_action::keyboard_action_with_id,
    };
    use iced::widget::checkbox;
    let sizes = &state.domains.ui.state.size_provider;
    let message = DomainMessage::Auth(action);
    let pointer = message.clone();
    let option = checkbox(checked)
        .label(label)
        .on_toggle(move |_| pointer.clone())
        .text_size(sizes.font.caption);
    if state.interface_mode.is_tenfoot() {
        return option.style(theme::Checkbox::style()).size(16).into();
    }
    let option = option
        .size(sizes.scale(18.))
        .spacing(sizes.spacing.sm)
        .style(|theme, status| {
            let mut style = theme::Checkbox::style()(theme, status);
            if let iced::Background::Color(fill) = style.background {
                style.icon_color = theme::accent_foreground(fill);
            }
            if matches!(status, checkbox::Status::Active { is_checked: false })
            {
                style.border.color = iced::Color::from_rgb8(120, 146, 150);
            }
            style
        });
    keyboard_action_with_id(
        container(option).padding(sizes.spacing.xs),
        message,
        sizes.scale,
        id,
    )
}

/// Creates a primary button with consistent styling
pub fn primary_button<'a>(
    label: &'a str,
    font_size: f32,
) -> Button<'a, DomainMessage> {
    button(
        text(label)
            .size(font_size)
            .align_x(iced::alignment::Horizontal::Center),
    )
    .width(Length::Fill)
    .padding([12, 24])
    .style(|theme: &Theme, status| {
        let palette = theme.extended_palette();
        match status {
            button::Status::Active => button::Style {
                background: Some(palette.primary.base.color.into()),
                text_color: palette.primary.base.text,
                border: iced::Border {
                    radius: 0.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(palette.primary.strong.color.into()),
                text_color: palette.primary.strong.text,
                border: iced::Border {
                    radius: 0.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(palette.primary.weak.color.into()),
                text_color: palette.primary.weak.text,
                border: iced::Border {
                    radius: 0.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(palette.background.strong.color.into()),
                text_color: palette.background.strong.text,
                border: iced::Border {
                    radius: 0.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        }
    })
}

/// Creates a secondary button with consistent styling
pub fn secondary_button<'a>(
    label: &'a str,
    font_size: f32,
) -> Button<'a, DomainMessage> {
    button(
        text(label)
            .size(font_size)
            .align_x(iced::alignment::Horizontal::Center),
    )
    .width(Length::Fill)
    .padding([12, 24])
    .style(|theme: &Theme, status| {
        let palette = theme.extended_palette();
        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: palette.primary.base.color,
                border: iced::Border {
                    color: palette.primary.base.color,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(palette.primary.weak.color.into()),
                text_color: palette.primary.base.color,
                border: iced::Border {
                    color: palette.primary.base.color,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(palette.primary.base.color.into()),
                text_color: palette.primary.base.text,
                border: iced::Border {
                    color: palette.primary.base.color,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: palette.background.strong.text,
                border: iced::Border {
                    color: palette.background.strong.color,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            },
        }
    })
}

/// Creates an error message display
pub fn error_message<'a>(
    error: &'a str,
    font_size: f32,
) -> Container<'a, DomainMessage> {
    container(
        text(error)
            .size(font_size)
            .style(|theme: &Theme| text::Style {
                color: Some(theme.extended_palette().danger.weak.text),
            }),
    )
    .width(Length::Fill)
    .padding([8, 12])
    .style(|theme: &Theme| {
        let danger = theme.extended_palette().danger.weak;
        container::Style {
            background: Some(danger.color.into()),
            border: iced::Border {
                color: theme.extended_palette().danger.base.color,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        }
    })
}

/// Creates a title text element
pub fn title<'a>(
    text_content: &'a str,
    font_size: f32,
) -> Element<'a, DomainMessage> {
    text(text_content)
        .size(font_size)
        .font(iced::Font {
            weight: iced::font::Weight::Semibold,
            ..iced::Font::with_name("Inter")
        })
        .width(Length::Fill)
        .shaping(text::Shaping::Advanced)
        .align_x(iced::alignment::Horizontal::Center)
        .into()
}

/// Creates a subtitle text element
pub fn subtitle<'a>(
    text_content: &'a str,
    font_size: f32,
) -> Element<'a, DomainMessage> {
    text(text_content)
        .size(font_size)
        .style(|theme: &Theme| text::Style {
            color: Some(theme.extended_palette().background.strong.text),
        })
        .align_x(iced::alignment::Horizontal::Center)
        .into()
}

/// Creates consistent vertical spacing
pub fn spacing() -> Space {
    Space::new().height(Length::Fixed(20.0))
}

pub(crate) const CLEAR_SIGN_IN: &str = "Clear sign-in data on this device";
