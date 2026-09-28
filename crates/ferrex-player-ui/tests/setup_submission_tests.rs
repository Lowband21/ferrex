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

fn ready_state(url: String) -> State {
    assert_isolated_process();
    let mut state = State::new(url);
    let _ = handlers::handle_setup_status_checked(
        &mut state,
        SetupStatus {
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
    let mut ui = iced_test::simulator(view_auth(
        state,
        &state.domains.auth.state.auth_flow,
        None,
    ));
    ui.click(label).unwrap();
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(messages.len(), 1);
    match messages.into_iter().next().unwrap() {
        DomainMessage::Auth(message) => message,
        other => panic!("unexpected click message: {other:?}"),
    }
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
