//! Tests for centralized auth completion signaling

use chrono::Utc;
use ferrex_core::player_prelude::{User, UserPermissions};
use ferrex_player_auth::messages as auth_msgs;
use ferrex_player_ui::common::messages::DomainUpdateResult;
use ferrex_player_ui::connection::{
    presentation::AccountKey, server_key, testing,
};
use ferrex_player_ui::state::State;
use uuid::Uuid;

fn make_user() -> User {
    User {
        id: Uuid::now_v7(),
        username: "testuser".to_string(),
        display_name: "Test User".to_string(),
        avatar_url: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        last_login: Some(Utc::now()),
        is_active: true,
        email: None,
        preferences: Default::default(),
    }
}

fn make_permissions(user_id: Uuid) -> UserPermissions {
    UserPermissions {
        user_id,
        roles: vec![],
        permissions: std::collections::HashMap::new(),
        permission_details: None,
    }
}

#[tokio::test]
async fn login_completes_only_after_verification() {
    let mut state = State::default();
    testing::signed_out(&mut state);
    let user = make_user();
    let perms = make_permissions(user.id);

    let result: DomainUpdateResult =
        ferrex_player_ui::domains::auth::update::update_auth(
            &mut state,
            auth_msgs::AuthMessage::LoginSuccess(user.clone(), perms.clone()),
        );

    assert!(result.events.is_empty());
    assert!(!state.is_authenticated);
    assert_eq!(testing::requested(&state), Some("verify"));
    let server = server_key(&state.server_url).unwrap();
    drop(testing::answer_pending(
        &mut state,
        &server,
        &AccountKey(user.id.to_string()),
        Ok(testing::snapshot_for(user.id)),
    ));
    assert!(state.is_authenticated);
    assert_eq!(
        state
            .domains
            .auth
            .state
            .user_permissions
            .as_ref()
            .unwrap()
            .user_id,
        user.id
    );
    // The fixture settles verification. The next UI update reconciles startup.
    drop(ferrex_player_ui::update::update(
        &mut state,
        ferrex_player_ui::common::messages::DomainMessage::Tick,
    ));
    assert!(matches!(
        state.domains.library.state.load_state,
        ferrex_player_library::LibrariesLoadState::InProgress
    ));
}

#[tokio::test]
async fn watch_state_loaded_does_not_emit_authentication_complete() {
    let mut state = State::default();
    testing::sign_in(&mut state);

    let result_ok: DomainUpdateResult =
        ferrex_player_ui::domains::auth::update::update_auth(
            &mut state,
            auth_msgs::AuthMessage::WatchStatusLoaded(Ok(
                ferrex_core::player_prelude::UserWatchState::default(),
            )),
        );
    assert!(
        result_ok.events.is_empty(),
        "WatchStatusLoaded(Ok) should not emit events"
    );

    let result_err: DomainUpdateResult =
        ferrex_player_ui::domains::auth::update::update_auth(
            &mut state,
            auth_msgs::AuthMessage::WatchStatusLoaded(
                Err("neterr".to_string()),
            ),
        );
    assert!(
        result_err.events.is_empty(),
        "WatchStatusLoaded(Err) should not emit events"
    );
}

#[tokio::test]
async fn unconfirmed_logout_and_local_reset_invalidate_playback_and_auth_ui() {
    use ferrex_player_auth::types::AuthenticationFlow;
    use ferrex_player_ui::common::messages::CrossDomainEvent;
    for message in [
        auth_msgs::AuthMessage::LogoutFailed(
            "Server sign-out unavailable".into(),
        ),
        auth_msgs::AuthMessage::ResetLocalAuthState,
    ] {
        let mut state = State::default();
        testing::sign_in(&mut state);
        let result = ferrex_player_ui::domains::auth::update::update_auth(
            &mut state, message,
        );
        assert!(!state.is_authenticated);
        assert!(!state.domains.auth.state.is_authenticated);
        assert!(
            result
                .events
                .iter()
                .any(|event| matches!(event, CrossDomainEvent::UserLoggedOut))
        );
        if let AuthenticationFlow::PreAuthLogin { error, .. } =
            &state.domains.auth.state.auth_flow
        {
            assert!(
                error
                    .as_ref()
                    .unwrap()
                    .contains("Server sign-out unavailable")
            );
        }
    }
}
