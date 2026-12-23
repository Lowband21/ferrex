//! Run with XDG_CONFIG_HOME, XDG_DATA_HOME and XDG_CACHE_HOME set to fresh
//! directories below the system temporary directory before process startup.
//! State::new constructs real services; never run these against a user profile.
use ferrex_player_auth::messages::AuthMessage;
use ferrex_player_auth::security::secure_credential::SecureCredential;
use ferrex_player_auth::types::{AuthenticationFlow, SetupStep};
use ferrex_player_ui::common::messages::DomainMessage;
use ferrex_player_ui::domains::auth::update_handlers as handlers;
use ferrex_player_ui::domains::ui::views::auth::view_auth;
use ferrex_player_ui::infra::api_client::SetupStatus;
use ferrex_player_ui::state::State;
use futures::StreamExt;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

fn assert_isolated_process() {
    for name in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
        let path = std::path::PathBuf::from(std::env::var_os(name)
            .unwrap_or_else(|| panic!("Set {name} to a fresh temporary directory before launching this test")));
        assert!(
            path.is_absolute()
                && path.starts_with(std::env::temp_dir())
                && path != std::env::temp_dir(),
            "{name} must be an isolated directory beneath the system temporary directory"
        );
    }
}

/// The server services were replaced for the same server: the lifecycle's
/// pick starts a new epoch (D6), which fences every callback of the old one.
fn replace_services(state: &mut State) {
    use ferrex_player_ui::connection;
    let flow = state.domains.auth.state.auth_flow.clone();
    if state.connection.state().is_none() {
        connection::testing::signed_out(state);
    }
    let (opened, picked) = connection::open_picker(state);
    assert!(opened, "the lifecycle offers Change server");
    drop(connection::settle(state, picked));
    let chosen = connection::server_chosen(state);
    drop(connection::settle(state, chosen));
    state.domains.auth.state.auth_flow = flow;
}

fn ready_state(url: String) -> State {
    assert_isolated_process();
    let mut state = State::new(url);
    handlers::handle_setup_status(
        &mut state,
        &SetupStatus {
            needs_setup: true,
            ..Default::default()
        },
    );
    if let AuthenticationFlow::FirstRunSetup {
        current_step,
        username,
        display_name,
        password,
        confirm_password,
        claim_token,
        ..
    } = &mut state.domains.auth.state.auth_flow
    {
        *current_step = SetupStep::Complete;
        *username = "setup-regression".into();
        *display_name = "Setup Regression".into();
        *password = SecureCredential::new("fake-password-123".into());
        *confirm_password = SecureCredential::new("fake-password-123".into());
        *claim_token = Some("stale-test-claim".into());
    } else {
        panic!("expected first-run setup");
    }
    state
}

fn rejecting_server(
    status: u16,
    error: &'static str,
) -> (String, std::thread::JoinHandle<serde_json::Value>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    assert!(
                        Instant::now() < deadline,
                        "setup request never reached fake server"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("accept: {error}"),
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let body = loop {
            let mut chunk = [0; 4096];
            let count = socket.read(&mut chunk).unwrap();
            assert_ne!(count, 0);
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&bytes[..end]);
                assert_eq!(
                    head.lines().next().unwrap(),
                    format!(
                        "POST {} HTTP/1.1",
                        ferrex_core::api::routes::v1::setup::CREATE_ADMIN
                    )
                );
                let length: usize = head
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                    .unwrap()
                    .1
                    .trim()
                    .parse()
                    .unwrap();
                if bytes.len() >= end + 4 + length {
                    break serde_json::from_slice(
                        &bytes[end + 4..end + 4 + length],
                    )
                    .unwrap();
                }
            }
        };
        let response =
            serde_json::json!({"status":"error", "error":error}).to_string();
        write!(socket, "HTTP/1.1 {status} Rejected\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
        body
    });
    (url, task)
}

fn click(state: &State, label: &str) -> AuthMessage {
    match click_domain(state, label) {
        DomainMessage::Auth(message) => message,
        other => panic!("unexpected click message: {other:?}"),
    }
}

fn click_domain(state: &State, label: &str) -> DomainMessage {
    let mut ui = iced_test::simulator(view_auth(
        state,
        &state.domains.auth.state.auth_flow,
        None,
    ));
    ui.click(label).unwrap();
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(messages.len(), 1);
    messages.into_iter().next().unwrap()
}

fn login_state() -> State {
    assert_isolated_process();
    let mut state = State::new("http://127.0.0.1:39999".into());
    // Signed out on a server that answered the lifecycle's probe (D6).
    ferrex_player_ui::connection::testing::signed_out(&mut state);
    handlers::handle_setup_status(&mut state, &SetupStatus::default());
    if let AuthenticationFlow::PreAuthLogin {
        username, password, ..
    } = &mut state.domains.auth.state.auth_flow
    {
        *username = "login-draft".into();
        *password = SecureCredential::new("unsubmitted-fixture".into());
    } else {
        panic!("expected ordinary sign in");
    }
    state
}

#[tokio::test]
async fn healthy_login_server_selection_preserves_cancel_draft_and_fences_visits()
 {
    use ferrex_player_auth::messages::ServerRecoveryMessage as Server;
    use ferrex_player_ui::{
        common::focus::{FocusArea, ids},
        domains::auth::{server_recovery, update::update_auth},
    };

    let mut state = login_state();
    let mut ui = iced_test::simulator(view_auth(
        &state,
        &state.domains.auth.state.auth_flow,
        None,
    ));
    ui.find(format!("Server: {}", state.server_url).as_str())
        .expect("healthy Sign in identifies the current server");
    assert!(ui.find("Retry").is_err());
    drop(ui);
    state.focus.activate(FocusArea::AuthPreAuthLogin);
    assert!(
        state
            .focus
            .active_field_ids()
            .unwrap()
            .contains(&ids::auth_server_change()),
        "Change server participates in the existing Login traversal"
    );
    let open = click(&state, "Change server");
    drop(update_auth(&mut state, open.clone()));
    let first = server_recovery::current(&state).unwrap().visit;
    drop(update_auth(
        &mut state,
        AuthMessage::ServerRecovery(Server::Edit {
            visit: first,
            value: "http://127.0.0.1:3000".into(),
        }),
    ));
    let cancel = click(&state, "Cancel");
    let mut output =
        iced_runtime::task::into_stream(update_auth(&mut state, cancel).task)
            .unwrap();
    assert!(matches!(output.next().await,
        Some(iced_runtime::Action::Output(DomainMessage::Focus(
            ferrex_player_ui::common::focus::FocusMessage::Request { action:
                ferrex_player_ui::common::input_focus::Action::Focus { target, .. }, .. }
        ))) if target == ids::auth_server_change()));
    assert!(output.next().await.is_none());
    assert!(matches!(&state.domains.auth.state.auth_flow,
        AuthenticationFlow::PreAuthLogin { username, password, .. }
        if username == "login-draft" && password.as_str() == "unsubmitted-fixture"));

    drop(update_auth(&mut state, open.clone()));
    let current = server_recovery::current(&state).unwrap().visit;
    assert_ne!(current, first);
    for stale in [
        Server::Edit {
            visit: first,
            value: "http://retired.invalid".into(),
        },
        Server::Connect { visit: first },
        Server::Cancel { visit: first },
    ] {
        assert!(
            iced_runtime::task::into_stream(
                update_auth(&mut state, AuthMessage::ServerRecovery(stale))
                    .task
            )
            .is_none()
        );
    }
    assert_eq!(
        server_recovery::current(&state).unwrap().value,
        state.server_url
    );
    let cancel = click(&state, "Cancel");
    drop(update_auth(&mut state, cancel));

    if let AuthenticationFlow::PreAuthLogin { loading, .. } =
        &mut state.domains.auth.state.auth_flow
    {
        *loading = true;
    }
    drop(update_auth(&mut state, open.clone()));
    assert!(
        server_recovery::current(&state).is_none(),
        "in-flight sign in cannot open the editor"
    );
    if let AuthenticationFlow::PreAuthLogin { loading, .. } =
        &mut state.domains.auth.state.auth_flow
    {
        *loading = false;
    }
    replace_services(&mut state);
    drop(update_auth(&mut state, open));
    assert!(
        server_recovery::current(&state).is_none(),
        "retired endpoint cannot reopen the editor"
    );
}

#[tokio::test]
async fn server_selection_short_login_scroll_reaches_every_control_without_submitting()
 {
    use iced::{Event, mouse};
    fn fully_visible(target: &impl iced_test::selector::Bounded) -> bool {
        // Layout bounds stay in content coordinates; visible bounds include
        // scroll translation. Compare their extents, not their positions.
        let bounds = target.bounds();
        target.visible_bounds().is_some_and(|visible| {
            (bounds.width - visible.width).abs() < 0.01
                && (bounds.height - visible.height).abs() < 0.01
        })
    }
    let state = login_state();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings {
            default_font: iced::Font::with_name("Inter"),
            fonts: vec![
                include_bytes!("../../../design/assets/fonts/Inter.ttf")
                    .as_slice()
                    .into(),
            ],
            ..Default::default()
        },
        iced::Size::new(480.0, 270.0),
        view_auth(&state, &state.domains.auth.state.auth_flow, None),
    );
    let labels = [
        "Sign in to Ferrex",
        "Change server",
        "Show password",
        "Remember this device",
        "Sign in",
        "Clear sign-in data on this device",
    ];
    let mut seen = [false; 6];
    let mut username_seen = false;
    let mut password_seen = false;
    for _ in 0..20 {
        for (i, label) in labels.iter().enumerate() {
            let target = ui.find(*label).unwrap();
            seen[i] |= fully_visible(&target);
        }
        for (id, seen) in [
            (
                ferrex_player_ui::common::focus::ids::auth_pre_auth_username(),
                &mut username_seen,
            ),
            (
                ferrex_player_ui::common::focus::ids::auth_pre_auth_password(),
                &mut password_seen,
            ),
        ] {
            let target = ui.find(id).unwrap();
            *seen |= fully_visible(&target);
        }
        ui.point_at(iced::Point::new(240.0, 135.0));
        ui.simulate(std::iter::once(Event::Mouse(
            mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -60.0 },
            },
        )));
    }
    assert!(
        seen.into_iter().all(|seen| seen),
        "all intended labels must scroll fully into view: {seen:?}"
    );
    assert!(
        username_seen && password_seen,
        "both complete inputs remain reachable"
    );
    ui.click("Clear sign-in data on this device")
        .expect("bottom action is reachable after scrolling");
    assert!(matches!(
        ui.into_messages().collect::<Vec<_>>().as_slice(),
        [DomainMessage::Auth(AuthMessage::ResetLocalAuthState)]
    ));
    // The action is observed, never passed to the reducer or a real service.
}

#[tokio::test]
async fn server_recovery_connect_uses_endpoint_intent_and_existing_retry() {
    use ferrex_player_auth::messages::ServerRecoveryMessage as Server;
    use ferrex_player_ui::domains::auth::{
        server_recovery, update::update_auth,
    };
    use std::sync::Arc;

    assert_isolated_process();
    let mut state = State::new("http://127.0.0.1:39999".into());
    // No stored session and no answer to the lifecycle's probe: its
    // recovery card shows in place of the login flow (D6).
    ferrex_player_ui::connection::testing::unreachable(&mut state);
    let original = state.server_url.clone();
    let api = state.api_service.clone();
    let auth = state.domains.auth.state.auth_service.clone();
    let epoch = state.connection.epoch();
    let mut ui = iced_test::simulator(view_auth(
        &state,
        &state.domains.auth.state.auth_flow,
        None,
    ));
    ui.click(original.as_str())
        .expect("the failed address is visible");
    drop(ui);
    assert!(matches!(
        click_domain(&state, "Retry"),
        DomainMessage::Connection(ferrex_player_ui::connection::Message::Activate(
            ferrex_player_ui::connection::presentation::connection_lifecycle::ConnectionActionKind::Retry
        ))
    ));

    let open = click(&state, "Change server");
    drop(update_auth(&mut state, open));
    let visit = server_recovery::current(&state).unwrap().visit;
    assert_eq!(server_recovery::current(&state).unwrap().value, original);
    let destination = "http://127.0.0.1:3000";
    drop(update_auth(
        &mut state,
        AuthMessage::ServerRecovery(Server::Edit {
            visit,
            value: destination.into(),
        }),
    ));
    let connect = click(&state, "Connect");
    let task = update_auth(&mut state, connect).task;
    let mut output = iced_runtime::task::into_stream(task).unwrap();
    assert!(matches!(output.next().await,
        Some(iced_runtime::Action::Output(DomainMessage::Endpoint(
            ferrex_player_ui::endpoint::Message::Select(value)
        ))) if value == destination));
    assert!(output.next().await.is_none());
    assert_eq!(state.server_url, original);
    assert_eq!(state.connection.epoch(), epoch);
    assert!(Arc::ptr_eq(&state.api_service, &api));
    assert!(Arc::ptr_eq(&state.domains.auth.state.auth_service, &auth));
    assert!(
        server_recovery::current(&state).is_some(),
        "coordinator errors must remain editable"
    );

    state.endpoint.error = Some("Invalid server address".into());
    let mut ui = iced_test::simulator(view_auth(
        &state,
        &state.domains.auth.state.auth_flow,
        None,
    ));
    ui.click("Invalid server address")
        .expect("authoritative selection error stays visible");
    drop(ui);
    drop(update_auth(
        &mut state,
        AuthMessage::ServerRecovery(Server::Edit {
            visit,
            value: format!("{original}/"),
        }),
    ));
    // The current address again: no choice was made, and nothing is read
    // again; the lifecycle's own retry keeps checking it.
    let connect = click(&state, "Connect");
    let mut output =
        iced_runtime::task::into_stream(update_auth(&mut state, connect).task)
            .unwrap();
    while let Some(action) = output.next().await {
        assert!(
            matches!(
                action,
                iced_runtime::Action::Output(DomainMessage::Focus(_))
                    | iced_runtime::Action::Widget(_)
            ),
            "only the opener's focus returns"
        );
    }
    assert!(server_recovery::current(&state).is_none());
    assert!(!state.connection.picker_open());
    assert_eq!(state.server_url, original);
    assert!(Arc::ptr_eq(&state.api_service, &api));
}

#[tokio::test]
async fn server_recovery_cancel_preserves_draft_and_fences_retired_callbacks() {
    use ferrex_player_auth::messages::ServerRecoveryMessage as Server;
    use ferrex_player_ui::domains::auth::{
        server_recovery, update::update_auth,
    };

    let mut state = ready_state("http://127.0.0.1:39999".into());
    ferrex_player_ui::connection::testing::unreachable(&mut state);
    let original_epoch = state.connection.epoch();
    let open = click(&state, "Change server");
    drop(update_auth(&mut state, open.clone()));
    let old_visit = server_recovery::current(&state).unwrap().visit;
    drop(update_auth(
        &mut state,
        AuthMessage::ServerRecovery(Server::Edit {
            visit: old_visit,
            value: "http://draft.invalid".into(),
        }),
    ));
    let mut ui = iced_test::simulator(view_auth(
        &state,
        &state.domains.auth.state.auth_flow,
        None,
    ));
    ui.tap_key(iced::keyboard::key::Named::Escape);
    let mut messages = ui.into_messages();
    let DomainMessage::Auth(cancel) =
        messages.next().expect("Escape cancels the current editor")
    else {
        panic!("expected local cancellation")
    };
    assert!(messages.next().is_none());
    drop(messages);
    drop(update_auth(&mut state, cancel));
    assert!(server_recovery::current(&state).is_none());
    assert!(matches!(&state.domains.auth.state.auth_flow,
        AuthenticationFlow::FirstRunSetup { username, display_name, .. }
        if username == "setup-regression" && display_name == "Setup Regression"));
    assert!(ferrex_player_ui::domains::ui::views::auth::recovery_shown(
        &state
    ));

    drop(update_auth(&mut state, open.clone()));
    let visit = server_recovery::current(&state).unwrap().visit;
    assert_ne!(visit, old_visit);
    for stale in [
        Server::Edit {
            visit: old_visit,
            value: "http://retired.invalid".into(),
        },
        Server::Connect { visit: old_visit },
        Server::Cancel { visit: old_visit },
    ] {
        assert!(
            iced_runtime::task::into_stream(
                update_auth(&mut state, AuthMessage::ServerRecovery(stale))
                    .task
            )
            .is_none()
        );
    }
    assert_eq!(server_recovery::current(&state).unwrap().visit, visit);
    assert_eq!(
        server_recovery::current(&state).unwrap().value,
        state.server_url
    );
    let cancel = click(&state, "Cancel");
    drop(update_auth(&mut state, cancel));
    assert!(server_recovery::current(&state).is_none());
    replace_services(&mut state);
    assert_ne!(state.connection.epoch(), original_epoch);
    drop(update_auth(&mut state, open));
    assert!(
        server_recovery::current(&state).is_none(),
        "old endpoint's Open callback is fenced"
    );
}

#[tokio::test]
async fn rejected_setup_is_visible_and_retryable_without_losing_account_fields()
{
    for (status, error_text) in [
        (403, "Invalid claim token"),
        (429, "Too many setup attempts"),
    ] {
        let (url, server) = rejecting_server(status, error_text);
        let mut state = ready_state(url);
        assert!(matches!(
            click(&state, "Get Started"),
            AuthMessage::SubmitSetup
        ));
        let task = handlers::handle_submit_setup(&mut state);
        assert!(matches!(
            &state.domains.auth.state.auth_flow,
            AuthenticationFlow::FirstRunSetup { loading: true, .. }
        ));
        assert!(
            iced_runtime::task::into_stream(handlers::handle_submit_setup(
                &mut state
            ))
            .is_none(),
            "duplicate SubmitSetup while loading must not issue another request"
        );
        let mut stream =
            iced_runtime::task::into_stream(task).expect("setup request task");
        let result =
            tokio::time::timeout(Duration::from_secs(10), stream.next())
                .await
                .unwrap();
        let error = match result {
            Some(iced_runtime::Action::Output(AuthMessage::SetupError(
                error,
            ))) => error,
            _ => panic!("expected setup rejection"),
        };
        assert!(error.contains(error_text), "{error}");
        let body = server.join().unwrap();
        assert_eq!(body["username"], "setup-regression");
        assert_eq!(body["claim_token"], "stale-test-claim");
        let _ = handlers::handle_setup_error(&mut state, error.clone());
        match &state.domains.auth.state.auth_flow {
            AuthenticationFlow::FirstRunSetup {
                current_step,
                username,
                display_name,
                password,
                confirm_password,
                loading,
                error: stored_error,
                ..
            } => {
                assert!(matches!(current_step, SetupStep::Complete));
                assert!(!loading);
                assert_eq!(username, "setup-regression");
                assert_eq!(display_name, "Setup Regression");
                assert_eq!(password.as_str(), "fake-password-123");
                assert_eq!(confirm_password.as_str(), password.as_str());
                assert_eq!(stored_error.as_deref(), Some(error.as_str()));
            }
            _ => panic!("rejection must preserve setup form"),
        }
        let mut ui = iced_test::simulator(view_auth(
            &state,
            &state.domains.auth.state.auth_flow,
            None,
        ));
        assert!(
            ui.find(error.as_str()).is_ok(),
            "Complete must render the server rejection"
        );
        drop(ui);
        assert!(matches!(
            click(&state, "Get Started"),
            AuthMessage::SubmitSetup
        ));
        assert!(matches!(
            click(&state, "Back"),
            AuthMessage::SetupPreviousStep
        ));
        let _ = handlers::handle_setup_previous_step(&mut state);
        assert!(matches!(
            &state.domains.auth.state.auth_flow,
            AuthenticationFlow::FirstRunSetup {
                current_step: SetupStep::Pin,
                ..
            }
        ));
        let claim_task = handlers::handle_setup_previous_step(&mut state);
        assert!(matches!(
            &state.domains.auth.state.auth_flow,
            AuthenticationFlow::FirstRunSetup {
                current_step: SetupStep::DeviceClaim,
                ..
            }
        ));
        assert!(iced_runtime::task::into_stream(claim_task).is_none());
        let _ = handlers::handle_setup_animation_tick(&mut state, 1.0);
        assert!(matches!(
            click(&state, "Restart verification"),
            AuthMessage::StartSetupClaim
        ));
        // Construct, but deliberately do not poll, the fresh claim network task.
        let unpolled = handlers::handle_start_setup_claim(&mut state);
        assert!(matches!(
            &state.domains.auth.state.auth_flow,
            AuthenticationFlow::FirstRunSetup {
                claim_token: None,
                claim_loading: true,
                ..
            }
        ));
        drop(unpolled);
        let _ = handlers::handle_setup_next_step(&mut state);
        assert!(
            matches!(
                &state.domains.auth.state.auth_flow,
                AuthenticationFlow::FirstRunSetup {
                    current_step: SetupStep::DeviceClaim,
                    ..
                }
            ),
            "stale claim must not authorize advancing while replacement is pending"
        );
    }
}
