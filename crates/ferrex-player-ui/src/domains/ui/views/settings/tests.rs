//! The pages of the settings, in the hands of somebody without a pointer.
use super::*;
use crate::{
    common::messages::DomainMessage,
    domains::{
        auth::server_recovery,
        settings::{
            story,
            workspace::{Action, DeviceChange, Loaded, Route},
        },
        ui::types::ViewState,
    },
    testing::{connection, tour::Tour},
};
use ferrex_player_auth::messages::ServerRecoveryMessage;
use serde_json::json;
use uuid::Uuid;

/// Somebody who is signed in, on their own page.
fn signed_in() -> State {
    let mut state = State::new("http://127.0.0.1:9".into());
    connection::sign_in(&mut state);
    state.domains.ui.state.view = ViewState::UserSettings;
    state.domains.settings.workspace.loaded = Loaded {
        data: json!({"username": "anna", "display_name": "Anna"}),
        ..Default::default()
    };
    state
}

/// More devices than fit into a small window.
fn devices() -> Loaded {
    let names = [
        "Studio",
        "Living room",
        "Phone",
        "Tablet",
        "Laptop",
        "Kitchen",
        "Office",
        "Attic",
        "Guest room",
    ];
    let row = |(at, name)| {
        json!({
            "id": device(at),
            "name": name,
            "platform": "linux",
            "status": "active",
            "last_activity": "2026-01-02T03:04:05Z",
        })
    };
    Loaded {
        data: names.into_iter().enumerate().map(row).collect(),
        trusted: vec![json!({"device_id": device(1)})],
        current_device_session_id: Some(device(0)),
    }
}

/// The number of a device.
fn device(at: usize) -> Uuid {
    Uuid::from_u128(at as u128 + 1)
}

/// The page without the header of the app.
fn page(state: &State) -> Element<'_, DomainMessage> {
    view(state).map(DomainMessage::Ui)
}

#[tokio::test]
async fn every_page_can_be_used_with_the_keyboard_alone() {
    let mut state = signed_in();
    let mut tour = Tour::new();
    let pages = [
        (SettingsSection::Profile, "Log out"),
        (SettingsSection::Security, "Forget saved sign-ins"),
        (SettingsSection::Connection, "Another server"),
        (SettingsSection::Playback, "Subtitles"),
        (SettingsSection::Theme, "Surprise me"),
        (SettingsSection::Display, "Reduce poster motion"),
        (SettingsSection::Performance, "Show the fine tuning"),
    ];
    for (section, words) in pages {
        state.domains.settings.current_section = section;
        tour.visit(&mut state, words);
    }
    state.domains.settings.fine_tuning = true;
    tour.visit(&mut state, "Hide the fine tuning");
    tour.end();
}

#[tokio::test]
async fn story_can_be_turned_off_with_the_keyboard_alone() {
    let (mut state, _, _) =
        crate::domains::player::story::tests::fixture().await;
    state.domains.ui.state.view = ViewState::UserSettings;
    state.domains.settings.current_section = SettingsSection::Playback;
    let mut tour = Tour::new();
    tour.visit(&mut state, "Check Story status");
    story::answer_on(&mut state);
    tour.visit(&mut state, "Turn off Story…");
    let panel = story::panel(&state).expect("Story is on");
    let [(_, _, leave), ..] = panel.buttons[..] else {
        panic!("it can be turned off");
    };
    drop(crate::update::update(&mut state, story::message(leave)));
    tour.visit_only(&mut state, "Turn off and delete", page);
    tour.end();
}

#[tokio::test]
async fn the_forms_and_devices_can_be_used_with_the_keyboard_alone() {
    let mut state = signed_in();
    let mut tour = Tour::new();
    let settings = &mut state.domains.settings;
    settings.current_section = SettingsSection::Security;
    settings.security.showing_password_change = true;
    settings.security.showing_pin_change = true;
    settings.security.has_pin = true;
    tour.visit(&mut state, "Change it and sign out");

    state.domains.settings.current_section = SettingsSection::Connection;
    let epoch = state.connection.epoch();
    let open = server_recovery::message(ServerRecoveryMessage::Open { epoch });
    drop(crate::update::update(&mut state, open));
    tour.visit(&mut state, "Connect to");

    let settings = &mut state.domains.settings;
    settings.current_section = SettingsSection::Devices;
    settings.workspace.route = Route::Devices;
    settings.workspace.loaded = devices();
    tour.visit(&mut state, "Living room");
    state.domains.settings.workspace.chosen = Some(device(1));
    tour.visit(&mut state, "Rename");
    let end = Action::ChangeDevice(device(1), DeviceChange::Remove);
    state.domains.settings.workspace.confirm = Some(end);
    tour.visit_only(&mut state, "Remove this device?", page);

    let workspace = &mut state.domains.settings.workspace;
    workspace.confirm = None;
    workspace.route = Route::Sessions;
    workspace.loaded.data = json!([{
        "id": device(0),
        "device_name": "Studio",
        "ip_address": "192.0.2.7",
        "last_active": 1_767_000_000,
    }]);
    tour.visit(&mut state, "Sign out");
    tour.end();
}
