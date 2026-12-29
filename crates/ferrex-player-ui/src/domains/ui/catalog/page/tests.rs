//! What the page of personal videos does with presses and with answers. The
//! answers are those of a server, written down here.
use super::*;
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        settings_ui::SettingsUiMessage,
        shell_ui::{UiShellMessage, navigation},
        update::update_ui,
        views::settings,
    },
    testing::{connection, tour::Tour},
};
use ferrex_core::player_prelude::UserPermissions;
use ferrex_player_api::{
    history::Delivery, testing::stubs::api::access_receipt,
};
use ferrex_player_kit::seam::Change;
use iced::{Settings, Size};
use iced_test::Simulator;
use serde_json::{Value, json};

const FAMILY: Uuid = Uuid::from_u128(3);
const CONCERTS: Uuid = Uuid::from_u128(4);
const HOLIDAYS: Uuid = Uuid::from_u128(5);

/// Somebody opened the page, and the server has not answered yet.
fn asking() -> State {
    let mut state = State::new("http://127.0.0.1:1".to_owned());
    let rights = ["libraries:create", "libraries:scan"];
    state.domains.auth.state.user_permissions = Some(UserPermissions {
        permissions: rights.map(|right| (right.to_owned(), true)).into(),
        ..Default::default()
    });
    let mut access = connection::snapshot_for(Uuid::nil());
    access.permitted_library_ids = vec![LibraryId(FAMILY), LibraryId(CONCERTS)];
    state.content_access = Some(access_receipt(access));
    connection::sign_in(&mut state);
    drop(navigation::open_settings(&mut state));
    state.domains.settings.current_section = SettingsSection::PersonalVideos;

    drop(synchronize(&mut state));
    state
}

/// Somebody with two libraries of their own, on the page for them.
fn signed_in() -> State {
    let mut state = asking();
    name_libraries(&mut state);
    state
}

/// A library as the server names it.
fn library(id: Uuid, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "family": "personal_videos",
        "enabled": true,
        "private": true,
    })
}

/// The server names every library that may be seen.
fn name_libraries(state: &mut State) {
    let access = state.content_access.as_deref().expect("some access");
    let all = [
        (FAMILY, "Family videos"),
        (CONCERTS, "Concerts"),
        (HOLIDAYS, "Holidays"),
    ];
    let named = all.into_iter().filter(|(id, _)| {
        access.permitted_library_ids.contains(&LibraryId(*id))
    });
    let (owned, libraries): (Vec<_>, Vec<_>) =
        named.map(|(id, name)| (id, library(id, name))).unzip();
    let directory = json!({
        "access": access,
        "libraries": libraries,
        "controls": {
            "create": true,
            "scan": true,
            "owned": owned,
        },
    });
    answer(state, None, directory);
}

/// The server answers this call, or else what the page asked last.
fn answer(state: &mut State, call: Option<CatalogCall>, value: Value) {
    let s = surface_of(state);
    let asked = call.or_else(|| s.previous.last().cloned());
    let data = json!({
        "version": "1",
        "scope": {
            "account_id": s.grant.account_id,
            "server_id": s.grant.server_id,
            "policy_revision": s.grant.policy_revision,
            "corpus_revision": s.grant.corpus_revision,
        },
        "value": value,
    });
    let body = json!({"status": "success", "data": data}).to_string();
    let answer = asked
        .expect("the page asked something")
        .decode(&s.grant, 1, 200, None, body.as_bytes())
        .expect("an answer that the app understands");
    let reply = Message::Reply(s.token(), Box::new(Ok(answer)));
    drop(update(state, reply).task);
}

/// What the page asked last does not work.
fn fails(state: &mut State) {
    let failed = HistoryError {
        failure: HistoryFailure::Unavailable,
        delivery: Delivery::ReadOnly,
        status: None,
        conflict: None,
    };
    let reply =
        Message::Reply(surface_of(state).token(), Box::new(Err(failed)));
    drop(update(state, reply).task);
}

fn nobody_answers(state: &mut State) {
    let people = json!({
        "result": "people",
        "library": FAMILY,
        "entries": [],
        "more": false,
    });
    answer(state, None, people);
}

fn surface_of(state: &State) -> &Surface {
    let surface = state.catalog.surface.as_ref();
    surface.expect("the server has a catalogue")
}

fn send(state: &mut State, action: Action) {
    let message = Message::Click(surface_of(state).token(), action);
    drop(update(state, message).task);
}

/// What presses on these words send to the catalogue.
fn pressed(state: &State, words: &[&str]) -> Vec<Message> {
    let kit = Kit::new(1.0);
    let details = details(state, &kit).map(|(details, _)| details);
    let view = Row::new().push(page(state, &kit)).push(details);
    let size = Size::new(900.0, 700.0);
    let mut ui = Simulator::with_size(Settings::default(), size, view);
    for word in words {
        assert!(ui.click(*word).is_ok(), "{word} is not there");
    }
    let sent = ui.into_messages();
    sent.filter_map(|message| match message {
        UiMessage::Catalog(message) => Some(message),
        _ => None,
    })
    .collect()
}

fn press(state: &mut State, word: &str) {
    for message in pressed(state, &[word]) {
        drop(update(state, message).task);
    }
}

fn open(state: &mut State, name: &str) {
    press(state, name);
    let chosen = surface_of(state).selected();
    assert_eq!(chosen.map(|folder| folder.name.as_str()), Some(name));
}

#[tokio::test]
async fn nobody_is_missed_before_somebody_was_looked_for() {
    let mut state = signed_in();
    open(&mut state, "Family videos");
    assert_eq!(nobody(surface_of(&state)), None);
    nobody_answers(&mut state);
    let none = Some(
        "Nobody else may watch yet. Enter the exact user name of somebody."
            .to_owned(),
    );
    assert_eq!(nobody(surface_of(&state)), none);

    send(&mut state, Action::Username("anna".into()));
    assert_eq!(nobody(surface_of(&state)), none);
    send(&mut state, Action::Find);
    nobody_answers(&mut state);
    let missed =
        Some("Nobody else on this server has the user name “anna”.".to_owned());
    assert_eq!(nobody(surface_of(&state)), missed);

    // What was not answered says nothing about anybody.
    send(&mut state, Action::Username("ben".into()));
    assert_eq!(nobody(surface_of(&state)), missed);
    send(&mut state, Action::Find);
    fails(&mut state);
    assert_eq!(nobody(surface_of(&state)), None);
}

#[tokio::test]
async fn whoever_got_no_answer_can_ask_again() {
    let shows = |state: &State, words: &str| {
        let size = Size::new(900.0, 700.0);
        let view = page(state, &Kit::new(1.0));
        let mut ui = Simulator::with_size(Settings::default(), size, view);
        assert!(ui.find(words).is_ok(), "{words}");
    };
    let mut state = asking();
    shows(&state, "Asking the server");
    // It fails the second time as well.
    for _ in 0..2 {
        fails(&mut state);
        shows(&state, "Your videos could not be read");
        assert!(has_page(&state), "the open page stays in the menu");
        press(&mut state, "Try again");
        shows(&state, "Asking the server");
    }
    name_libraries(&mut state);
    open(&mut state, "Concerts");
}

#[tokio::test]
async fn a_search_for_new_videos_keeps_its_page_until_it_is_done() {
    let mut state = signed_in();
    // Whoever goes on need not wait for what is only being read.
    open(&mut state, "Family videos");
    open(&mut state, "Concerts");
    open(&mut state, "Family videos");
    nobody_answers(&mut state);

    press(&mut state, "Look for new videos");
    let away = ["Add videos", "Concerts", "Family videos"];
    assert!(pressed(&state, &away).is_empty());

    let found = json!({
        "result": "scanned",
        "library": FAMILY,
        "report": ScanReport {
            inspected: 9,
            published: 3,
            unchanged: 6,
            ..ScanReport::default()
        },
    });
    let session = surface_of(&state).session().expect("a session");
    let scan = session.scan(&FAMILY.to_string()).expect("a scan");
    answer(&mut state, Some(scan), found);
    let toast = state.domains.ui.state.toast_manager.toasts.last().unwrap();
    assert_eq!(toast.message, "3 videos are new or changed.");
    open(&mut state, "Concerts");
}

#[tokio::test]
async fn a_new_library_is_searched_without_another_press() {
    let mut state = signed_in();
    press(&mut state, "Add videos");
    let folders = json!({
        "result": "folders",
        "parent": "",
        "entries": [{"name": "Camera", "selectable": true}],
        "more": false,
    });
    answer(&mut state, None, folders);
    send(&mut state, Action::Name("Holidays".into()));
    send(&mut state, Action::Choose("Camera".into()));
    send(&mut state, Action::Register);
    let session = surface_of(&state).session().expect("a session");
    let create = session.create("Holidays", vec!["Camera".into()]);
    let created = json!({
        "result": "created",
        "library": library(HOLIDAYS, "Holidays"),
    });
    answer(&mut state, Some(create.expect("a request")), created);

    // Only a new grant lets anybody see it.
    let access = state.content_access.as_deref().cloned();
    let mut access = access.expect("some access");
    access.permitted_library_ids.push(LibraryId(HOLIDAYS));
    access.corpus_revision += 1;
    drop(connection::reverify(&mut state, Ok(access)));
    drop(synchronize(&mut state));
    name_libraries(&mut state);
    let s = surface_of(&state);
    let chosen = s.selected().map(|folder| folder.name.as_str());
    assert_eq!(chosen, Some("Holidays"));
    assert!(s.occupied(), "the search is on its way");
}

#[tokio::test]
async fn back_closes_the_form_for_a_library_and_stays_in_the_settings() {
    let mut state = signed_in();
    press(&mut state, "Add videos");
    let kit = Kit::new(1.0);
    assert!(new_library(&state, &kit).is_some());

    let back = UiMessage::Shell(UiShellMessage::NavigateBack);
    drop(update_ui(&mut state, back).task);
    assert!(new_library(&state, &kit).is_none());
    assert!(on_page(&state));
}

#[tokio::test]
async fn the_page_can_be_used_with_the_keyboard_alone() {
    let mut state = signed_in();
    let mut tour = Tour::new();
    tour.visit(&mut state, "Concerts");

    open(&mut state, "Family videos");
    let people = json!({
        "result": "people",
        "library": FAMILY,
        "entries": [{
            "account_id": Uuid::from_u128(9),
            "username": "ben",
            "revision": 1,
            "shared": false,
            "eligible": true,
        }],
        "more": false,
    });
    answer(&mut state, None, people);
    tour.visit(&mut state, "ben");

    send(&mut state, Action::Back);
    press(&mut state, "Add videos");
    let folders = json!({
        "result": "folders",
        "parent": "",
        "entries": [{"name": "Camera", "selectable": true}],
        "more": false,
    });
    answer(&mut state, None, folders);
    tour.visit_only(&mut state, "Camera", |state| {
        settings::view(state).map(DomainMessage::Ui)
    });
    tour.end();
}

#[tokio::test]
async fn details_that_are_pushed_shut_stay_shut() {
    let mut state = signed_in();
    open(&mut state, "Family videos");
    let shut = SettingsUiMessage::Pane(Change {
        key: "inspector",
        pane: None,
        settled: false,
        shut: true,
    });
    drop(update_ui(&mut state, UiMessage::Settings(shut)).task);
    assert!(details(&state, &Kit::new(1.0)).is_none());
}

#[tokio::test]
async fn catalog_profile_browse_names_follow_the_selected_library() {
    let mut state = signed_in();
    state.domains.ui.state.view = ViewState::Library;
    drop(choose(&mut state, LibraryId(FAMILY)));
    let s = state.catalog.surface.as_mut().unwrap();
    assert_eq!(s.library_label(), "Personal Videos");
    let i = s
        .folders
        .iter()
        .position(|folder| folder.id == FAMILY.to_string())
        .unwrap();
    s.folders[i].is_private = false;
    for (kind, label) in [
        ("music", "Music"),
        ("mixed_video", "Anime"),
        ("tvshows", "Series"),
        ("movies", "Movies"),
    ] {
        s.folders[i].family = kind.to_owned();
        assert_eq!(s.library_label(), label);
    }
}

#[tokio::test]
async fn an_empty_library_leads_to_the_page_that_fills_it() {
    let mut state = signed_in();
    state.domains.ui.state.view = ViewState::Library;
    drop(choose(&mut state, LibraryId(FAMILY)));
    let titles = json!({
        "library": FAMILY,
        "revision": 1,
        "entries": [],
        "next": null,
    });
    answer(&mut state, None, titles);
    let size = Size::new(900.0, 700.0);
    let view = library_content(&state);
    let mut ui = Simulator::with_size(Settings::default(), size, view);
    let words =
        "No videos yet. Look for new ones in Settings under Personal videos.";
    assert!(ui.find(words).is_ok());
}

#[test]
fn a_search_for_new_videos_says_only_what_happened() {
    let report = |published, unavailable, quarantined| ScanReport {
        inspected: 9,
        published,
        unchanged: 9 - published,
        awaiting_review: 0,
        unavailable,
        quarantined,
        warnings: 0,
    };
    assert_eq!(said(&report(0, 0, 0)), "Nothing is new.");
    assert_eq!(
        said(&ScanReport {
            inspected: 3,
            awaiting_review: 3,
            ..Default::default()
        }),
        "Scan finished. 3 releases await approval in Review."
    );
    assert_eq!(
        said(&report(1, 1, 0)),
        "One video is new or changed. One is gone."
    );
    assert_eq!(
        said(&report(3, 0, 2)),
        "3 videos are new or changed. 2 could not be read."
    );
}
