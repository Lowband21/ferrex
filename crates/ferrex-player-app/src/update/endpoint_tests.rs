//! Assembled staged app root with the actual absent-executor classifier and
//! disposable ordinary factories. No auth/network/native task is executed.
use super::*;
use ferrex_player_ui::{endpoint, state::InterfaceMode};
use iced::futures::StreamExt;
use std::sync::Arc;

fn isolated_root() {
    let root = std::env::var("FERREX_ENDPOINT_TEST_ROOT")
        .expect("fresh isolated endpoint root");
    for key in [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
    ] {
        assert!(
            std::path::Path::new(&std::env::var(key).unwrap())
                .starts_with(&root)
        );
    }
}
async fn select_idle(state: &mut State, destination: &str, lose_focus: bool) {
    // The server editor is the lifecycle's server picker (D6).
    let (opened, picker) = ferrex_player_ui::connection::open_picker(state);
    assert!(opened, "the lifecycle offers Change server");
    drop(ferrex_player_ui::connection::settle(state, picker));
    select_picked(state, destination, lose_focus).await;
}
/// Select `destination` in the lifecycle's open picker and drain to the
/// service swap through the actual root.
async fn select_picked(state: &mut State, destination: &str, lose_focus: bool) {
    let before = state.connection.epoch();
    let task = update(
        state,
        DomainMessage::Endpoint(endpoint::Message::Select(destination.into())),
    );
    assert!(
        state.endpoint.draining(),
        "actual original coordinator remains in staged State"
    );
    assert_eq!(state.connection.epoch(), before);
    assert_eq!(
        ferrex_player_ui::companion_receiver_root::endpoint_drain_status(state),
        endpoint::DrainStatus::NoExecutorJoined,
        "actual original no-executor classification, no controlled positive native status"
    );
    if lose_focus {
        let window = state.windows.focused.expect("actual focused main");
        drop(update(
            state,
            DomainMessage::WindowFocusObserved {
                window,
                focused: false,
            },
        ));
        assert!(
            state.windows.focused.is_none(),
            "native focus loss is retained while draining"
        );
    }
    let mut stream = iced_runtime::task::into_stream(task)
        .expect("real original publication barrier");
    let mut progress = 0;
    while let Some(action) = stream.next().await {
        let iced_runtime::Action::Output(message) = action else {
            panic!("unexpected pre-swap effect");
        };
        assert!(
            matches!(&message, DomainMessage::EndpointScoped { epoch, .. } if *epoch == before),
            "the drain's progress carries the drained services' epoch"
        );
        // The replacement reports ServerChosen to the lifecycle; the new
        // services' first requests are returned, never polled here.
        drop(update(state, message));
        progress += 1;
    }
    assert_eq!(progress, 1);
    assert!(!state.endpoint.draining());
    assert!(state.connection.epoch() > before);
    assert_eq!(state.server_url, destination);
}

/// D6, first run: nothing stored, so the lifecycle shows NoServer and offers
/// Choose server. The editor it opens is the lifecycle's picker, so its
/// Connect selects the address; the swap reports `ServerChosen`, the chosen
/// server is probed, and its login flow starts on the new State.
#[tokio::test]
#[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and fresh isolated XDG paths"]
async fn completion_first_run_choose_server_probes_it_and_starts_the_login_flow_on_the_new_state()
 {
    use ferrex_player_ui::{
        connection::{
            presentation::connection_lifecycle::{
                ConnectionActionKind, ConnectionState, NoServerReason,
            },
            testing,
        },
        domains::auth::{
            messages::{AuthMessage, ServerRecoveryMessage as Server},
            server_recovery,
            types::AuthenticationFlow,
        },
    };
    isolated_root();
    // The chosen address refuses connections: the login flow's own read
    // fails there, and no running service is used.
    let destination = "http://127.0.0.1:9";
    assert!(
        std::net::TcpStream::connect_timeout(
            &"127.0.0.1:9".parse().unwrap(),
            std::time::Duration::from_millis(200)
        )
        .is_err()
    );
    let mut state = Box::new(State::new("http://127.0.0.1:3030".into()));
    testing::no_server(&mut state);
    assert!(matches!(
        state.connection.state(),
        Some(ConnectionState::NoServer {
            reason: NoServerReason::FirstRun
        })
    ));
    let choose = state
        .connection
        .actions()
        .iter()
        .find(|action| action.kind == ConnectionActionKind::ChangeServer)
        .cloned()
        .expect("NoServer lists Choose server");
    assert_eq!(choose.label.en, "Choose server");
    assert!(state.connection.offers(ConnectionActionKind::ChangeServer));
    let original = state.api_service.clone();
    let epoch = state.connection.epoch();
    drop(update(
        &mut state,
        DomainMessage::Auth(AuthMessage::ServerRecovery(Server::Open {
            epoch,
        })),
    ));
    assert!(state.connection.picker_open());
    let visit = server_recovery::current(&state)
        .expect("the recovery card's Choose server opens the editor")
        .visit;
    drop(update(
        &mut state,
        DomainMessage::Auth(AuthMessage::ServerRecovery(Server::Edit {
            visit,
            value: destination.into(),
        })),
    ));
    let connect = update(
        &mut state,
        DomainMessage::Auth(AuthMessage::ServerRecovery(Server::Connect {
            visit,
        })),
    );
    let mut select = None;
    let mut stream = iced_runtime::task::into_stream(connect).unwrap();
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(message) = action
            && let Some(DomainMessage::Endpoint(endpoint::Message::Select(
                value,
            ))) = endpoint::admit(message, epoch)
        {
            select = Some(value);
        }
    }
    assert_eq!(select.as_deref(), Some(destination));
    select_picked(&mut state, destination, false).await;
    // New services, a new epoch, and the chosen server probed before any
    // login flow shows.
    assert!(!Arc::ptr_eq(&original, &state.api_service));
    assert!(state.connection.epoch() > epoch);
    assert_eq!(testing::requested(&state), Some("probe"));
    assert!(matches!(
        state.connection.state(),
        Some(ConnectionState::Connecting { server: Some(_) })
    ));
    let login = testing::answer_probe(
        &mut state,
        ferrex_player_ui::infra::api_client::SetupStatus::default(),
    );
    assert!(matches!(
        state.connection.state(),
        Some(ConnectionState::SignedOut { .. })
    ));
    assert!(state.connection.setup_status().is_some());
    assert!(matches!(
        state.domains.auth.state.auth_flow,
        AuthenticationFlow::LoadingUsers
    ));
    // The login flow runs on the new State: its account read finds nothing
    // at the refused address, so the probe's status shows the sign-in form.
    let mut stream = iced_runtime::task::into_stream(login)
        .expect("the login flow's account read");
    let mut loaded = false;
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(message) = action
            && let Some(message) =
                endpoint::admit(message, state.connection.epoch())
        {
            loaded |= matches!(
                message,
                DomainMessage::Auth(AuthMessage::UsersLoaded(_))
            );
            drop(update(&mut state, message));
        }
    }
    assert!(loaded);
    assert!(matches!(
        state.domains.auth.state.auth_flow,
        AuthenticationFlow::PreAuthLogin { .. }
    ));
}

#[tokio::test]
#[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and fresh isolated XDG paths"]
async fn completion_composed_endpoint_login_change_clears_password_and_rejects_old_editor()
 {
    use ferrex_player_ui::domains::auth::{
        messages::{AuthMessage, ServerRecoveryMessage as Server},
        security::secure_credential::SecureCredential,
        types::AuthenticationFlow,
    };
    isolated_root();
    let mut state = Box::new(State::new("http://127.0.0.1:3030".into()));
    ferrex_player_ui::connection::testing::signed_out(&mut state);
    state.domains.auth.state.auth_flow = AuthenticationFlow::PreAuthLogin {
        username: "old-server-user".into(),
        password: SecureCredential::new("unsubmitted-fixture".into()),
        show_password: true,
        remember_device: false,
        error: None,
        loading: false,
    };
    let epoch = state.connection.epoch();
    drop(update(
        &mut state,
        DomainMessage::Auth(AuthMessage::ServerRecovery(Server::Open {
            epoch,
        })),
    ));
    let visit =
        ferrex_player_ui::domains::auth::server_recovery::current(&state)
            .expect("healthy desktop Login can open the existing editor")
            .visit;
    select_idle(&mut state, "http://127.0.0.1:3031", false).await;
    // The new server answers the lifecycle's probe and lists no account:
    // its login flow is the sign-in form.
    drop(ferrex_player_ui::connection::testing::answer_probe(
        &mut state,
        ferrex_player_ui::infra::api_client::SetupStatus::default(),
    ));
    drop(update(
        &mut state,
        DomainMessage::Auth(AuthMessage::UsersLoaded(Ok(Vec::new()))),
    ));
    for message in [
        AuthMessage::PreAuthUpdateUsername("stale-account".into()),
        AuthMessage::UpdateCredential("stale-password".into()),
        AuthMessage::ServerRecovery(Server::Edit {
            visit,
            value: "http://retired.invalid".into(),
        }),
    ] {
        drop(update(
            &mut state,
            DomainMessage::EndpointScoped {
                epoch,
                message: Box::new(DomainMessage::Auth(message)),
            },
        ));
    }
    assert!(
        matches!(&state.domains.auth.state.auth_flow,
        AuthenticationFlow::PreAuthLogin { username, password, show_password: false, .. }
        if username.is_empty() && password.as_str().is_empty()),
        "accepted endpoint change starts with empty hidden credentials"
    );
    assert!(
        ferrex_player_ui::domains::auth::server_recovery::current(&state)
            .is_none()
    );
    assert_eq!(state.server_url, "http://127.0.0.1:3031");
}

#[tokio::test]
#[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and fresh isolated XDG paths"]
async fn completion_composed_endpoint_idle_aba_retains_windows_and_rejects_old_callbacks_and_input_scope()
 {
    isolated_root();
    let mut state = Box::new(State::new_with_interface_mode(
        "http://127.0.0.1:3030".into(),
        InterfaceMode::TenFoot,
    ));
    ferrex_player_ui::connection::testing::signed_out(&mut state);
    let main = iced::window::Id::unique();
    state.windows.set(
        ferrex_player_ui::domains::ui::windows::WindowKind::Main,
        main,
    );
    ferrex_player_ui::common::input_focus::synchronize(&mut state);
    drop(update(
        &mut state,
        DomainMessage::WindowFocusObserved {
            window: main,
            focused: true,
        },
    ));
    let original_binding =
        ferrex_player_ui::domains::ui::shell_ui::tenfoot::controller_binding(
            &state,
        )
        .unwrap();
    let original_epoch = state.connection.epoch();
    let original_input = state.focus.input_generation();
    let original_api = state.api_service.clone();
    select_idle(&mut state, "http://127.0.0.1:3031", false).await;
    assert!(!Arc::ptr_eq(&original_api, &state.api_service));
    assert!(state.focus.input_generation() > original_input);
    assert_eq!(
        state
            .windows
            .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main),
        Some(main)
    );
    let middle_binding =
        ferrex_player_ui::domains::ui::shell_ui::tenfoot::controller_binding(
            &state,
        )
        .expect(
            "same focused native window remains a current controller recipient",
        );
    assert_eq!(middle_binding.window, main);
    assert_ne!(middle_binding.generation, original_binding.generation);
    drop(update(
        &mut state,
        DomainMessage::EndpointScoped {
            epoch: original_epoch,
            message: Box::new(DomainMessage::WindowFocusObserved {
                window: main,
                focused: false,
            }),
        },
    ));
    assert_eq!(
        ferrex_player_ui::domains::ui::shell_ui::tenfoot::controller_binding(
            &state
        ),
        Some(middle_binding)
    );
    let middle_input = state.focus.input_generation();
    select_idle(&mut state, "http://127.0.0.1:3030", true).await;
    assert!(
        ferrex_player_ui::domains::ui::shell_ui::tenfoot::controller_binding(
            &state
        )
        .is_none(),
        "focus lost during drain is never restored as focused by a factory"
    );
    drop(update(
        &mut state,
        DomainMessage::WindowFocusObserved {
            window: main,
            focused: true,
        },
    ));
    let current_binding =
        ferrex_player_ui::domains::ui::shell_ui::tenfoot::controller_binding(
            &state,
        )
        .unwrap();
    assert_ne!(current_binding.generation, middle_binding.generation);
    assert!(
        state.focus.input_generation() > middle_input,
        "A -> B -> A never reuses the original deferred widget scope"
    );
    let before = state.connection.epoch();
    drop(update(&mut state, DomainMessage::EndpointScoped {
        epoch: original_epoch,
        message: Box::new(DomainMessage::Ui(ferrex_player_ui::domains::ui::shell_ui::UiShellMessage::ToggleInterfaceMode.into())),
    }));
    assert_eq!(state.interface_mode, InterfaceMode::TenFoot);
    assert_eq!(state.connection.epoch(), before);
    drop(update(
        &mut state,
        DomainMessage::EndpointScoped {
            epoch: original_epoch,
            message: Box::new(DomainMessage::Endpoint(
                endpoint::Message::DrainProgress,
            )),
        },
    ));
    assert_eq!(state.connection.epoch(), before);
    assert_eq!(state.server_url, "http://127.0.0.1:3030");
}
