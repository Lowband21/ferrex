//! UI flow tests for the first-run transition from the lifecycle's probe

use ferrex_player_app::app::bootstrap::{AppConfig, base_state};
use ferrex_player_app::domains::auth::messages as auth_msgs;
use ferrex_player_app::domains::auth::types::AuthenticationFlow;

#[tokio::test]
async fn empty_users_on_a_server_needing_setup_transitions_to_first_run() {
    // Build a minimal state; we won't execute network tasks in this test.
    let config = AppConfig::new("http://localhost:3000");
    let mut state = base_state(&config);

    // The lifecycle's probe reads a server that needs setup (D6); signed
    // out, its login flow loads the accounts.
    ferrex_player_app::connection::testing::signed_out_with(
        &mut state,
        ferrex_player_app::infra::api_client::SetupStatus {
            needs_setup: true,
            has_admin: false,
            requires_setup_token: false,
            user_count: 0,
            library_count: 0,
            ..Default::default()
        },
    );
    assert!(matches!(
        state.domains.auth.state.auth_flow,
        AuthenticationFlow::LoadingUsers
    ));

    // No account is listed: the probe's status shows the setup wizard,
    // without reading the status again.
    let _ = ferrex_player_app::domains::auth::update::update_auth(
        &mut state,
        auth_msgs::AuthMessage::UsersLoaded(Ok(Vec::new())),
    );

    // Expect to transition to FirstRunSetup UI
    assert!(matches!(
        state.domains.auth.state.auth_flow,
        AuthenticationFlow::FirstRunSetup { .. }
    ));
}
