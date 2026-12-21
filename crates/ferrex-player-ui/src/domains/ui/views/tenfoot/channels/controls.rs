use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        channels::{
            ChannelsMessage,
            authoring::personal::{self, Message, PresentationContext},
        },
        widgets::keyboard_action::keyboard_action_with_id_and_focus_ring,
    },
};
use iced::{
    Border, Element, Length,
    widget::{button, container},
};

pub(super) fn message(message: Message) -> DomainMessage {
    DomainMessage::Ui(ChannelsMessage::Personal(message).into())
}

pub(super) fn action<'a>(
    c: PresentationContext<'a>,
    label: impl Into<String>,
    action: Message,
    enabled: bool,
    selected: bool,
) -> Element<'a, DomainMessage> {
    let id = personal::action_id(&action);
    domain_action(c, id, label, enabled.then(|| message(action)), selected)
}

pub(in crate::domains::ui) fn domain_action<'a>(
    c: PresentationContext<'a>,
    id: iced::widget::Id,
    label: impl Into<String>,
    action: Option<DomainMessage>,
    selected: bool,
) -> Element<'a, DomainMessage> {
    retained_domain_action(c, id, label, action, selected, false)
}

/// Keep a busy playback opener in the native focus tree. Its disabled button
/// sends no command; OK on the retained wrapper is the canonical NoOp.
pub(super) fn retained_domain_action<'a>(
    c: PresentationContext<'a>,
    id: iced::widget::Id,
    label: impl Into<String>,
    action: Option<DomainMessage>,
    selected: bool,
    retain_disabled_focus: bool,
) -> Element<'a, DomainMessage> {
    let p = c.palette;
    let enabled = action.is_some();
    let text = c.label(label.into(), 24.0).color(if enabled {
        p.ink
    } else {
        p.muted.scale_alpha(0.55)
    });
    let control = button(text)
        .on_press_maybe(action.clone())
        .padding([c.scale(12.0), c.scale(18.0)])
        .style(move |_, status| button::Style {
            background: Some(if selected { p.raised } else { p.panel }.into()),
            text_color: if status == button::Status::Disabled {
                p.muted.scale_alpha(0.5)
            } else {
                p.ink
            },
            border: Border {
                color: if selected && enabled {
                    p.accent.scale_alpha(0.72)
                } else if status == button::Status::Hovered {
                    p.muted
                } else {
                    p.line
                },
                width: if selected { 2.0 } else { 1.0 },
                radius: 10.0.into(),
            },
            ..Default::default()
        });
    let control = container(control).id(id.clone()).width(Length::Shrink);
    // Selection and remote focus are independent. The accent marks a
    // selected tab or primary action. A high-contrast inset marks only the
    // button that OK will activate, even on a previously selected row.
    if let Some(action) =
        action.or_else(|| retain_disabled_focus.then_some(DomainMessage::NoOp))
    {
        keyboard_action_with_id_and_focus_ring(
            control,
            action,
            c.scale(1.5),
            id,
            p.ink,
        )
    } else {
        control.into()
    }
}

pub(super) fn errors<'a>(
    state: &'a personal::PersonalState,
    c: PresentationContext<'a>,
) -> Element<'a, DomainMessage> {
    let mut content = iced::widget::column![].spacing(c.scale(12.0));
    if let Some(error) = &state.error {
        content = content.push(c.label(error, 24.0)).push(action(
            c,
            "Reload",
            Message::Refresh,
            true,
            false,
        ));
    }
    content.into()
}
