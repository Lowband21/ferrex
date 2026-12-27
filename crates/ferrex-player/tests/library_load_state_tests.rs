//! Library load state machine tests
//!
//! These tests validate idempotent loading, auth gating, retry on failure,
//! session-scoped success handling, and proper resets on clear/logout events.

use chrono::Utc;
use ferrex_core::domain::users::user::{User, UserPreferences};
use ferrex_player_api::testing::TestApiService;
use ferrex_player_auth::types::{AuthenticationFlow, AuthenticationMode};
use ferrex_player_library::{
    LibrariesLoadState, messages::LibraryMessage,
    types::LibrariesBootstrapPayload,
};
use ferrex_player_ui::common::messages::DomainMessage;
use ferrex_player_ui::connection::testing;
use ferrex_player_ui::domains::library::startup;
use ferrex_player_ui::domains::library::update_handlers::library_loaded::handle_libraries_loaded;
use ferrex_player_ui::state::State;
use ferrex_player_ui::update::update;
use futures::StreamExt;
use std::sync::Arc;
use uuid::Uuid;

fn load(state: &mut State) -> iced::Task<DomainMessage> {
    update(state, LibraryMessage::LoadLibraries.into())
}

fn make_user(id: Uuid) -> User {
    User {
        id,
        username: format!("user-{id}"),
        display_name: "Test User".to_string(),
        avatar_url: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        last_login: Some(Utc::now()),
        is_active: true,
        email: None,
        preferences: UserPreferences::default(),
    }
}

fn bind_user(state: &mut State, user_id: Uuid) {
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user: make_user(user_id),
        mode: AuthenticationMode::Online,
    };
    testing::bind(state);
}

fn loaded_session() -> (State, Uuid) {
    let mut state = State::default();
    let user_id = Uuid::now_v7();
    bind_user(&mut state, user_id);
    state.domains.library.state.load_state = LibrariesLoadState::Succeeded {
        user_id: Some(user_id),
        server_url: state.server_url.clone(),
    };
    ferrex_player_ui::testing::preloaded_catalogue(&mut state);
    (state, user_id)
}

#[tokio::test]
async fn load_is_gated_when_not_authenticated() {
    let mut state = State::default();

    match &state.domains.library.state.load_state {
        LibrariesLoadState::NotStarted => {}
        _ => panic!("expected NotStarted"),
    }

    // Attempt to load libraries while unauthenticated
    let _ = load(&mut state);

    // State must remain NotStarted
    match &state.domains.library.state.load_state {
        LibrariesLoadState::NotStarted => {}
        other => panic!("unexpected load_state after gated load: {:?}", other),
    }
}

#[tokio::test]
async fn start_load_transitions_to_in_progress_when_authenticated() {
    let mut state = State::default();
    testing::sign_in(&mut state);

    // Trigger loading
    let _ = load(&mut state);

    match &state.domains.library.state.load_state {
        LibrariesLoadState::InProgress => {}
        other => panic!("expected InProgress, got {:?}", other),
    }
}

#[tokio::test]
async fn duplicate_load_during_in_progress_is_idempotent() {
    let mut state = State::default();
    testing::sign_in(&mut state);

    // First load → InProgress
    let _ = load(&mut state);
    // Duplicate load while in progress
    let _ = load(&mut state);

    match &state.domains.library.state.load_state {
        LibrariesLoadState::InProgress => {}
        other => panic!("duplicate should be ignored; got {:?}", other),
    }
}

#[tokio::test]
async fn failure_transitions_to_failed_and_allows_retry() {
    let mut state = State::default();
    state.api_service = Arc::new(TestApiService::default());
    testing::sign_in(&mut state);

    // Fail the actual pending request so the retry exercises the same controller.
    let mut stream = iced_runtime::task::into_stream(load(&mut state)).unwrap();
    let mut reply = loop {
        if let iced_runtime::Action::Output(DomainMessage::LibraryStartup(
            reply @ startup::Message::LibrariesLoaded { .. },
        )) = stream.next().await.expect("library request")
        {
            break reply;
        }
    };
    if let startup::Message::LibrariesLoaded { result, .. } = &mut reply {
        *result = Err("network error".into());
    }
    drop(update(&mut state, DomainMessage::LibraryStartup(reply)));

    match &state.domains.library.state.load_state {
        LibrariesLoadState::Failed { last_error } => {
            assert!(
                last_error.contains("network error"),
                "error should be captured"
            );
        }
        other => panic!("expected Failed, got {:?}", other),
    }

    // Retry after failure → should go to InProgress again
    let _ = load(&mut state);
    match &state.domains.library.state.load_state {
        LibrariesLoadState::InProgress => {}
        other => panic!("retry should set InProgress; got {:?}", other),
    }
}

#[tokio::test]
async fn successful_load_seeds_repo_with_libraries_index() {
    use ferrex_model::LibraryType;
    use ferrex_model::library::LibraryLikeMut;
    use ferrex_player_api::testing::stubs::api::access_receipt;
    use ferrex_player_repository::catalogue_load_boundary;
    use std::path::PathBuf;

    let mut state = State::default();

    let movies = ferrex_core::player_prelude::Library::new(
        "Movies".to_string(),
        LibraryType::Movies,
        vec![PathBuf::from("/tmp")],
    );

    let series = ferrex_core::player_prelude::Library::new(
        "Series".to_string(),
        LibraryType::Series,
        vec![PathBuf::from("/tmp")],
    );

    let user_id = Uuid::now_v7();
    let mut snapshot = testing::snapshot_for(user_id);
    snapshot.permitted_library_ids = vec![movies.id, series.id];
    state.content_access = Some(access_receipt(snapshot));
    bind_user(&mut state, user_id);
    let payload = LibrariesBootstrapPayload {
        catalogue_receipts: Default::default(),
        catalogue_load_boundary: Some(catalogue_load_boundary()),
        content_access: state.content_access.clone(),
        libraries: vec![movies.clone(), series.clone()],
        movie_batches: Vec::new(),
        series_bundles: Vec::new(),
    };

    let _ = handle_libraries_loaded(&mut state, Ok(payload));

    assert!(matches!(
        state.domains.library.state.load_state,
        LibrariesLoadState::Succeeded { .. }
    ));
    assert!(state.domains.ui.state.repo_accessor.is_initialized());

    let library_ids = state
        .domains
        .ui
        .state
        .repo_accessor
        .libraries_index()
        .expect("libraries_index should be readable");
    assert_eq!(library_ids.len(), 2);
    assert!(library_ids.contains(&movies.id.0));
    assert!(library_ids.contains(&series.id.0));

    let archived = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_archived_library_yoke(&movies.id.0)
        .expect("archived library lookup should succeed")
        .expect("movies library should exist in repo seed");
    assert_eq!(archived.get().name.to_string(), "Movies");
}

#[tokio::test]
async fn succeeded_same_session_ignores_duplicate_load() {
    let (mut state, user_id) = loaded_session();

    // Duplicate load should be ignored
    let _ = load(&mut state);

    match &state.domains.library.state.load_state {
        LibrariesLoadState::Succeeded {
            user_id: uid,
            server_url,
        } => {
            assert_eq!(uid, &Some(user_id));
            assert_eq!(server_url, &state.server_url);
        }
        other => panic!("state should remain Succeeded; got {:?}", other),
    }
}

#[tokio::test]
async fn succeeded_different_server_triggers_reload() {
    let (mut state, _) = loaded_session();

    // Change server URL
    state.server_url = "http://localhost:3999".to_string();
    testing::bind(&mut state);

    // Now a load should trigger reload → InProgress
    let _ = load(&mut state);

    match &state.domains.library.state.load_state {
        LibrariesLoadState::InProgress => {}
        other => panic!("server change should trigger reload; got {:?}", other),
    }
}

#[tokio::test]
async fn succeeded_different_user_triggers_reload() {
    let (mut state, _) = loaded_session();

    // Switch to a different authenticated user
    bind_user(&mut state, Uuid::now_v7());

    let _ = load(&mut state);
    match &state.domains.library.state.load_state {
        LibrariesLoadState::InProgress => {}
        other => panic!("user change should trigger reload; got {:?}", other),
    }
}

#[tokio::test]
async fn clear_events_reset_to_not_started() {
    use ferrex_player_ui::common::messages::CrossDomainEvent;

    let mut state = State::default();
    state.domains.library.state.load_state = LibrariesLoadState::Failed {
        last_error: "x".to_string(),
    };

    // ClearLibraries event
    let _ = state
        .domains
        .library
        .handle_event(&CrossDomainEvent::ClearLibraries);
    match &state.domains.library.state.load_state {
        LibrariesLoadState::NotStarted => {}
        other => panic!("ClearLibraries should reset; got {:?}", other),
    }

    // Move to Succeeded and then DatabaseCleared
    state.domains.library.state.load_state = LibrariesLoadState::Succeeded {
        user_id: None,
        server_url: state.server_url.clone(),
    };
    let _ = state
        .domains
        .library
        .handle_event(&CrossDomainEvent::DatabaseCleared);
    match &state.domains.library.state.load_state {
        LibrariesLoadState::NotStarted => {}
        other => panic!("DatabaseCleared should reset; got {:?}", other),
    }
}
