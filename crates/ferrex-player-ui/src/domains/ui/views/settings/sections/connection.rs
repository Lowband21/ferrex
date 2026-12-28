//! The server that the app talks to, and the way to another one.

use super::below_what_was_said;
use crate::{
    common::focus::ids,
    domains::{
        auth::server_recovery::{self, CHANGE_ID},
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage},
    },
    state::State,
};
use ferrex_player_auth::messages::ServerRecoveryMessage as Message;
use ferrex_player_kit::{
    Elide, Ink, Kit, Type, action, attention, field, label,
    paint::{Paint, Side},
    prose, setting, space, statement, surface, tone,
};
use iced::{
    Element, Length,
    widget::{Column, Row},
};

pub(in super::super) fn connection<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, UiMessage> {
    let view = state.connection.view();
    let status =
        view.map_or("Not connected", |view| view.status.short.as_str());
    let trouble = state
        .connection_problem()
        .map(|problem| attention(kit, "The server is hard to reach", problem));
    let address = label(kit, state.connection_label())
        .strong()
        .elide(Elide::Middle)
        .fill();
    let address = setting(kit, "Server", address)
        .help("The app talks to one server at a time.")
        .plain();
    let editor = server_recovery::current(state);
    let epoch = state.connection.epoch();
    let change = action(kit, "Change server")
        .id(CHANGE_ID)
        .on_press_maybe(editor.is_none().then(|| ask(Message::Open { epoch })));
    let change = setting(kit, "Another server", change)
        .help("You sign in there anew. Nothing on this one is lost.")
        .plain();
    let rows = Column::new()
        .push(statement(kit, "Connection").note(status, Ink::Dim))
        // It comes and goes while somebody types an address below.
        .push(Column::new().push(trouble))
        .push(address)
        .push(change)
        .push(editor.map(|editor| form(state, kit, editor)));
    let page = super::super::scrolls(state, kit, rows);
    below_what_was_said(kit, &state.domains.settings.workspace, page)
}

fn ask(message: Message) -> UiMessage {
    SettingsUiMessage::Connection(message).into()
}

fn form<'a>(
    state: &'a State,
    kit: &Kit,
    editor: &'a server_recovery::Draft,
) -> Element<'a, UiMessage> {
    let visit = editor.visit;
    let looking = editor.lookup.is_some();
    let address = field::text(kit, &editor.value)
        .placeholder("Address or connection link")
        .id(ids::auth_server_address())
        .on_input(move |value| ask(Message::Edit { visit, value }))
        .on_submit(ask(Message::Connect { visit }))
        .width(Length::Fill);
    let connect = action(kit, "Connect")
        .lead()
        .busy(looking)
        .id(ids::auth_server_connect())
        .on_press(ask(Message::Connect { visit }));
    let cancel = action(kit, "Cancel")
        .id(ids::auth_server_cancel())
        .on_press(ask(Message::Cancel { visit }));
    let error = editor
        .submitted
        .then_some(state.endpoint.error.as_deref())
        .flatten()
        .map(|error| prose(kit, error, Type::Small, Ink::Danger));
    let line = Row::new()
        .push(address)
        .push(connect)
        .push(cancel)
        .spacing(kit.px(space::SMALL));
    let content = Column::new()
        .push(label(kit, "Connect to").size(Type::Small).ink(Ink::Soft))
        .push(line)
        .push(error)
        .spacing(kit.px(space::SMALL))
        // An address needs no field across the whole page.
        .max_width(kit.px(640.0));
    surface(Paint::fill(tone::canvas()), content)
        .width(Length::Fill)
        .padding(kit.pad(18.0, space::EDGE))
        .edge(Side::Top, tone::seam())
        .into()
}
