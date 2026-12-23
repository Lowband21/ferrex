//! The connection lifecycle's recovery view and the desktop's local server
//! form.
use super::components::{auth_card, auth_container, error_message};
use crate::{
    common::{
        focus::{FocusMessage, ids},
        messages::DomainMessage,
    },
    domains::{
        auth::server_recovery::{current, message},
        ui::widgets::{
            keyboard_action::keyboard_action_with_id,
            modal_scope::optional_modal_scope,
        },
    },
    state::State,
};
use ferrex_player_auth::messages::ServerRecoveryMessage;
use iced::{
    Element, Length,
    keyboard::{Key, key::Named},
    widget::{Space, button, column, row, text, text_input},
};

/// The lifecycle's view (D6): its status, the server, and each listed
/// recovery action, enabled exactly when the view says.
pub(super) fn status(state: &State) -> Element<'_, DomainMessage> {
    use ferrex_presentation::{
        Availability, connection_lifecycle::ConnectionActionKind as Kind,
    };
    let sizes = &state.domains.ui.state.size_provider;
    let Some(view) = state.connection.view() else {
        return Space::new().into();
    };
    let open = message(ServerRecoveryMessage::Open {
        epoch: state.connection.epoch(),
    });
    let mut actions = row![].spacing(sizes.spacing.md);
    let mut reasons = column![].spacing(sizes.spacing.xs);
    for action in &view.actions {
        let label = text(action.label.en.as_str()).size(sizes.font.body);
        let id = match action.kind {
            Kind::Retry => ids::auth_server_retry(),
            Kind::SignOut => ids::auth_server_sign_out(),
            Kind::ChangeServer => ids::auth_server_change(),
            Kind::Quit => ids::auth_server_quit(),
            // Not offered on the desktop (`connection::capabilities`).
            _ => continue,
        };
        actions = actions.push(match &action.availability {
            Availability::Enabled => {
                let press = crate::connection::action_message(
                    action.kind,
                    open.clone(),
                );
                keyboard_action_with_id(
                    button(label).on_press(press.clone()),
                    press,
                    sizes.scale,
                    id,
                )
            }
            Availability::Disabled { reason } => {
                reasons = reasons
                    .push(text(reason.en.as_str()).size(sizes.font.caption));
                button(label).into()
            }
        });
    }
    column![
        text(view.status.short.as_str()).size(sizes.font.body_lg),
        text(
            state
                .connection_problem()
                .unwrap_or(view.status.detail.as_str())
        )
        .size(sizes.font.body),
        text(state.connection_label())
            .size(sizes.font.caption)
            .wrapping(text::Wrapping::WordOrGlyph),
        actions,
        reasons,
    ]
    .spacing(sizes.spacing.md)
    .width(Length::Fill)
    .into()
}

pub(super) fn login_server(
    state: &State,
    loading: bool,
) -> Element<'_, DomainMessage> {
    if state.interface_mode.is_tenfoot() {
        return Space::new().into();
    }
    let sizes = &state.domains.ui.state.size_provider;
    let change = message(ServerRecoveryMessage::Open {
        epoch: state.connection.epoch(),
    });
    let change_button = button(text("Change server").size(sizes.font.caption))
        .padding([sizes.spacing.sm, sizes.spacing.sm])
        .style(crate::domains::ui::views::components::primitives::ControlStyle::desktop(sizes).button(
            crate::domains::ui::views::components::primitives::ControlRole::Quiet,
            Default::default()
        ))
        .on_press_maybe((!loading).then_some(change.clone()));
    let change: Element<'_, DomainMessage> = if loading {
        change_button.into()
    } else {
        keyboard_action_with_id(
            change_button,
            change,
            sizes.scale,
            ids::auth_server_change(),
        )
    };
    row![
        text(format!("Server: {}", state.connection_label()))
            .size(sizes.font.caption)
            .width(Length::Fill)
            .wrapping(text::Wrapping::WordOrGlyph),
        change,
    ]
    .align_y(iced::Alignment::Center)
    .spacing(sizes.spacing.sm)
    .width(Length::Fill)
    .into()
}

pub(super) fn with_editor<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let draft = current(state);
    let visit = draft.map(|draft| draft.visit);
    let sizes = &state.domains.ui.state.size_provider;
    let editor = draft.map(|draft| {
        let visit = draft.visit;
        let connect = message(ServerRecoveryMessage::Connect { visit });
        let cancel = message(ServerRecoveryMessage::Cancel { visit });
        let actions = row![
            keyboard_action_with_id(
                button(
                    text(if draft.lookup.is_some() {
                        "Looking up…"
                    } else {
                        "Connect"
                    })
                    .size(sizes.font.body)
                )
                .on_press_maybe(
                    draft.lookup.is_none().then(|| connect.clone())
                ),
                connect.clone(),
                sizes.scale,
                ids::auth_server_connect(),
            ),
            keyboard_action_with_id(
                button(text("Cancel").size(sizes.font.body))
                    .on_press(cancel.clone()),
                cancel,
                sizes.scale,
                ids::auth_server_cancel(),
            ),
        ]
        .spacing(sizes.spacing.md);
        let error: Element<'_, DomainMessage> = draft
            .submitted
            .then_some(state.endpoint.error.as_deref())
            .flatten()
            .map(|error| error_message(error, sizes.font.caption).into())
            .unwrap_or_else(|| Space::new().into());
        auth_container(
            auth_card(
                column![
                    text("Connect to a server").size(sizes.font.title_lg),
                    text_input(
                        "Server address or connection link",
                        &draft.value
                    )
                    .id(ids::auth_server_address())
                    .size(sizes.font.body)
                    .padding(sizes.spacing.sm)
                    .on_input(move |value| message(
                        ServerRecoveryMessage::Edit { visit, value }
                    ))
                    .on_submit(connect),
                    actions,
                    error,
                ]
                .spacing(sizes.spacing.md),
                sizes,
            ),
            sizes,
        )
        .into()
    });
    optional_modal_scope(
        content,
        editor,
        move |key, modifiers, repeat, composing| {
            let visit = visit?;
            if repeat
                || composing
                || modifiers.control()
                || modifiers.alt()
                || modifiers.logo()
            {
                return None;
            }
            match key {
                Key::Named(Named::Escape) => {
                    Some(message(ServerRecoveryMessage::Cancel { visit }))
                }
                Key::Named(Named::Tab) => {
                    Some(DomainMessage::Focus(FocusMessage::Traverse {
                        backwards: modifiers.shift(),
                    }))
                }
                _ => None,
            }
        },
    )
}
