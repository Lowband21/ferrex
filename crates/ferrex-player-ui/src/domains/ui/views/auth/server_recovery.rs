//! Current-address status and the desktop's local server form.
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
use ferrex_player_auth::messages::{AuthMessage, ServerRecoveryMessage};
use iced::{
    Element, Length,
    keyboard::{Key, key::Named},
    widget::{Space, button, column, row, text, text_input},
};

pub(super) fn status(state: &State) -> Element<'_, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    // The lifecycle's outage retries through the lifecycle; the login flow's
    // own status read retries itself.
    let retry = if matches!(
        state.connection.state(),
        Some(
            ferrex_presentation::connection_lifecycle::ConnectionState::Unavailable { .. }
        )
    ) {
        DomainMessage::Connection(crate::connection::Message::Activate(
            ferrex_presentation::connection_lifecycle::ConnectionActionKind::Retry,
        ))
    } else {
        DomainMessage::Auth(AuthMessage::CheckSetupStatus)
    };
    let change = message(ServerRecoveryMessage::Open {
        endpoint: state.endpoint.generation,
    });
    column![
        text("Could not check server.").size(sizes.font.body_lg),
        text(state.server_url.as_str())
            .size(sizes.font.body)
            .wrapping(text::Wrapping::WordOrGlyph),
        row![
            keyboard_action_with_id(
                button(text("Retry").size(sizes.font.body))
                    .on_press(retry.clone()),
                retry,
                sizes.scale,
                ids::auth_server_retry(),
            ),
            keyboard_action_with_id(
                button(text("Change server").size(sizes.font.body))
                    .on_press(change.clone()),
                change,
                sizes.scale,
                ids::auth_server_change(),
            ),
        ]
        .spacing(sizes.spacing.md),
    ]
    .spacing(sizes.spacing.md)
    .width(Length::Fill)
    .into()
}

pub(super) fn login_server(
    state: &State,
    loading: bool,
) -> Element<'_, DomainMessage> {
    if state.interface_mode.is_tenfoot()
        || state.domains.auth.state.setup_status_failed
    {
        return Space::new().into();
    }
    let sizes = &state.domains.ui.state.size_provider;
    let change = message(ServerRecoveryMessage::Open {
        endpoint: state.endpoint.generation,
    });
    let change_button = button(text("Change server").size(sizes.font.body))
        .style(button::text)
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
    column![
        text(format!("Server: {}", state.server_url))
            .size(sizes.font.caption)
            .wrapping(text::Wrapping::WordOrGlyph),
        change,
    ]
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
                button(text("Connect").size(sizes.font.body))
                    .on_press(connect.clone()),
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
                    text("Server address").size(sizes.font.title_lg),
                    text_input("http://server:3000", &draft.value)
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
