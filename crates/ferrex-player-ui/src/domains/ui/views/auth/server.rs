//! A server that cannot be used right now, and the way to another one.

use super::parts::{BODY_ID, brand, kit, panel};
use crate::{
    common::{focus::ids, messages::DomainMessage},
    domains::auth::server_recovery::{current, message},
    state::State,
};
use ferrex_player_auth::messages::ServerRecoveryMessage;
use ferrex_player_kit::{Ink, Type, action, dialog, field, label, over, prose};
use ferrex_presentation::{
    Availability,
    connection_lifecycle::{
        ConnectionActionKind as Kind, ConnectionState as Connection,
    },
};
use iced::{Element, widget::Space};

/// The lifecycle's view (D6): its status, the server, and each listed
/// recovery action, enabled exactly when the view says.
pub(super) fn status(state: &State) -> Element<'_, DomainMessage> {
    let Some(view) = state.connection.view() else {
        return Space::new().into();
    };
    let kit = kit(state);
    let open = message(ServerRecoveryMessage::Open {
        epoch: state.connection.epoch(),
    });
    let detail = state
        .connection_problem()
        .unwrap_or(view.status.detail.as_str());
    let mut panel =
        panel(&kit, view.status.short.as_str(), brand(&kit)).say(detail);
    let chosen =
        !matches!(state.connection.state(), Some(Connection::NoServer { .. }));
    if chosen {
        let address = label(&kit, state.connection_label());
        panel = panel.push(address.strong().fill());
    }
    // The one that goes ahead comes last.
    let goes_ahead = if chosen {
        Kind::Retry
    } else {
        Kind::ChangeServer
    };
    let mut last = None;
    for offered in &view.actions {
        let id = match offered.kind {
            Kind::Retry => ids::auth_server_retry(),
            Kind::SignOut => ids::auth_server_sign_out(),
            Kind::ChangeServer => ids::auth_server_change(),
            Kind::Quit => ids::auth_server_quit(),
            // Not offered on the desktop (`connection::capabilities`).
            _ => continue,
        };
        let press = match &offered.availability {
            Availability::Enabled => Some(crate::connection::action_message(
                offered.kind,
                open.clone(),
            )),
            Availability::Disabled { reason } => {
                let reason = reason.en.as_str();
                let reason = prose(&kit, reason, Type::Small, Ink::Dim);
                panel = panel.push(reason);
                None
            }
        };
        let step = action(&kit, offered.label.en.as_str())
            .id(id)
            .on_press_maybe(press);
        if offered.kind == goes_ahead {
            last = Some(step.lead());
        } else {
            panel = panel.action(step);
        }
    }
    if let Some(last) = last {
        panel = panel.action(last);
    }
    panel.into()
}

/// Puts the form for another server over a step while it is open.
pub(super) fn with_editor<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let form = current(state).map(|draft| {
        let kit = kit(state);
        let visit = draft.visit;
        let connect = message(ServerRecoveryMessage::Connect { visit });
        let cancel = message(ServerRecoveryMessage::Cancel { visit });
        let address = field::text(&kit, &draft.value)
            .placeholder("Address or connection link")
            .id(ids::auth_server_address())
            .on_input(move |value| {
                message(ServerRecoveryMessage::Edit { visit, value })
            })
            .on_submit(connect.clone());
        let error = draft
            .submitted
            .then_some(state.endpoint.error.as_deref())
            .flatten();
        dialog(&kit, "Connect to a server", cancel.clone())
            .say(
                "Take the address that opens Ferrex in a browser, or paste \
                 a connection link from its owner.",
            )
            .push(field::named(&kit, "Server", address))
            .problem(error)
            .action(
                action(&kit, "Cancel")
                    .id(ids::auth_server_cancel())
                    .on_press(cancel),
            )
            .action(
                action(&kit, "Connect")
                    .lead()
                    .busy(draft.lookup.is_some())
                    .id(ids::auth_server_connect())
                    .on_press(connect),
            )
            .starts_on(ids::auth_server_address())
            .scrolls(BODY_ID)
    });
    over(content, form)
}
