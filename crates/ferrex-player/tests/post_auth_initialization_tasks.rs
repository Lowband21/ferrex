use ferrex_core::player_prelude::UserPermissions;
use ferrex_player_auth::types::AuthenticationFlow;
use ferrex_player_library::LibrariesLoadState;
use ferrex_player_ui::common::messages::{
    CrossDomainEvent, DomainMessage, cross_domain,
};
use ferrex_player_ui::connection::testing;
use ferrex_player_ui::domains::library::update_handlers::scan_monitor;
use ferrex_player_ui::state::State;

#[tokio::test]
async fn verified_login_starts_library_loading_and_scopes_scan_monitoring() {
    let mut state = State::default();
    testing::sign_in(&mut state);
    let AuthenticationFlow::Authenticated { user, .. } =
        state.domains.auth.state.auth_flow.clone()
    else {
        panic!("expected a signed-in session");
    };
    let permissions = UserPermissions {
        user_id: user.id,
        ..Default::default()
    };
    drop(cross_domain::handle_event(
        &mut state,
        CrossDomainEvent::UserAuthenticated(user.clone(), permissions.clone()),
    ));
    assert!(state.is_authenticated);
    assert!(state.domains.auth.state.is_authenticated);
    assert!(!scan_monitor::eligible(&state));

    drop(ferrex_player_ui::update::update(
        &mut state,
        DomainMessage::Event(CrossDomainEvent::AuthenticationComplete),
    ));
    assert!(matches!(
        state.domains.library.state.load_state,
        LibrariesLoadState::InProgress
    ));

    let mut allowed = permissions;
    allowed.permissions.insert("libraries:scan".into(), true);
    drop(cross_domain::handle_event(
        &mut state,
        CrossDomainEvent::UserAuthenticated(user, allowed),
    ));
    assert!(scan_monitor::eligible(&state));
}
