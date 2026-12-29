use super::*;
use crate::infra::services::api::ApiService;
use ferrex_player_api::testing::TestApiService;
use ferrex_player_search::update::SearchUpdateContext;
use futures::StreamExt;
use std::sync::Arc;

#[tokio::test]
async fn completion_history_closes_hidden_keyboard_and_native_back_restores_search_context()
 {
    use crate::domains::search::types::SearchPresentation;
    use crate::domains::ui::{
        messages::UiMessage, shell_ui::remote_scope, views::tenfoot,
    };
    let mut s = state().await;
    s.interface_mode = crate::state::InterfaceMode::TenFoot;
    drop(fresh(&mut s, None));
    s.domains.search.state.query = "Unsent current intention".into();
    s.domains.search.state.window_scroll_offset = 317.0;
    s.domains
        .search
        .state
        .card_scroll_offsets
        .insert("current".into(), 91.0);
    let active = s.domains.ui.state.search_sessions.active;
    let generation = s.domains.search.state.generation;
    let caller = format!("{:?}", s.domains.ui.state.view);
    assert!(s.domains.search.state.tenfoot_keyboard.is_open());
    drop(update(&mut s, Message::History));
    assert!(!s.domains.search.state.tenfoot_keyboard.is_open());
    assert!(matches!(
        s.domains.ui.state.view,
        ViewState::Search(Route::History)
    ));
    let mut ui = iced_test::Simulator::new(remote_scope::search(
        &s,
        tenfoot::search::view(&s),
    ));
    ui.tap_key(iced::keyboard::key::Named::ArrowRight);
    ui.tap_key(iced::keyboard::key::Named::ArrowLeft);
    let messages = ui.into_messages().collect::<Vec<_>>();
    assert!(
        !messages
            .iter()
            .any(|message| matches!(message, DomainMessage::Search(_))),
        "History movement must not reach an invisible query keyboard"
    );
    for message in messages {
        if let DomainMessage::Ui(message) = message {
            drop(crate::domains::ui::update::update_ui(&mut s, message));
        }
    }
    drop(update(&mut s, Message::AskClear));
    let mut ui = iced_test::Simulator::new(remote_scope::search(
        &s,
        tenfoot::search::view(&s),
    ));
    ui.tap_key(iced::keyboard::key::Named::Enter);
    for message in ui.into_messages().collect::<Vec<_>>() {
        if let DomainMessage::Ui(message) = message {
            drop(crate::domains::ui::update::update_ui(&mut s, message));
        }
    }
    assert!(!s.domains.ui.state.search_sessions.confirm_clear);
    assert!(!s.domains.search.state.tenfoot_keyboard.is_open());
    let mut ui = iced_test::Simulator::new(remote_scope::search(
        &s,
        tenfoot::search::view(&s),
    ));
    ui.tap_key(iced::keyboard::key::Named::Enter);
    let messages = ui.into_messages().collect::<Vec<_>>();
    assert!(messages.iter().any(|message| matches!(
        message,
        DomainMessage::Ui(UiMessage::SearchSession(_))
    )));
    for message in messages {
        if let DomainMessage::Ui(message) = message {
            drop(crate::domains::ui::update::update_ui(&mut s, message));
        }
    }
    assert_eq!(format!("{:?}", s.domains.ui.state.view), caller);
    assert_eq!(
        s.domains.search.state.presentation,
        SearchPresentation::Overlay
    );
    assert!(s.domains.search.state.tenfoot_keyboard.is_open());
    assert_eq!(s.domains.search.state.query, "Unsent current intention");
    assert_eq!(s.domains.search.state.generation, generation);
    assert_eq!(s.domains.ui.state.search_sessions.active, active);
    assert_eq!(s.domains.search.state.window_scroll_offset, 317.0);
    assert_eq!(s.domains.search.state.card_scroll_offsets["current"], 91.0);
}

#[tokio::test]
async fn completion_history_new_search_has_a_live_entry_and_never_reopens_hidden_keys()
 {
    let mut s = state().await;
    s.interface_mode = crate::state::InterfaceMode::TenFoot;
    drop(fresh(&mut s, None));
    let old = s.domains.ui.state.search_sessions.active;
    drop(update(&mut s, Message::History));
    drop(update(&mut s, Message::Fresh));
    let current = s.domains.ui.state.search_sessions.active;
    assert_ne!(old, current);
    assert!(
        matches!(s.domains.ui.state.view, ViewState::Search(Route::Entry(id)) if id == current)
    );
    assert!(s.domains.search.state.tenfoot_keyboard.is_open());
    drop(back(&mut s));
    assert!(matches!(
        s.domains.ui.state.view,
        ViewState::Search(Route::History)
    ));
    assert!(!s.domains.search.state.tenfoot_keyboard.is_open());
    drop(crate::domains::search::update::update(
        &mut s,
        crate::domains::search::SearchMessage::ShowTenFootKeyboard,
    ));
    assert!(!s.domains.search.state.tenfoot_keyboard.is_open());
}
fn record(id: Uuid) -> Checkpoint {
    Checkpoint {
        version: 1,
        id,
        server_url: "http://test".into(),
        authority: DiscoveryAuthority {
            owner_id: Uuid::from_u128(1),
            server_id: Uuid::from_u128(2),
            policy_revision: 1,
            corpus_revision: 1,
        },
        updated_at: 42,
        search: SearchCheckpoint::capture(&SearchState {
            query: "Quiet science fiction".into(),
            ..Default::default()
        }),
        journal: None,
        legacy: false,
    }
}
#[tokio::test]
async fn history_is_durable_ordered_and_deletion_fences_delayed_writes() {
    let root = tempfile::tempdir().unwrap();
    let store = history::Store::at(root.path().join("history")).unwrap();
    let id = Uuid::new_v4();
    let old = store.ticket();
    let new = store.ticket();
    let mut latest = record(id);
    latest.search.query = "A revised search".into();
    assert!(store.save(new, latest).await.unwrap());
    assert!(!store.save(old, record(id)).await.unwrap());
    let reopened = history::Store::at(root.path().join("history")).unwrap();
    assert_eq!(
        reopened.load(id).await.unwrap().search.query,
        "A revised search"
    );
    drop(reopened);
    let delayed = store.ticket();
    store
        .remove(vec![id], None, Default::default())
        .await
        .unwrap();
    assert!(!store.save(delayed, record(id)).await.unwrap());
    assert!(!store.save(store.ticket(), record(id)).await.unwrap());
    let reopened = history::Store::at(root.path().join("history")).unwrap();
    assert!(reopened.summaries().is_empty());
    assert!(reopened.load(id).await.is_err());
}
#[tokio::test]
async fn clear_fences_inflight_entries_but_allows_future_new_searches() {
    let root = tempfile::tempdir().unwrap();
    let store = history::Store::at(root.path().join("history")).unwrap();
    let old = Uuid::new_v4();
    let unseen = Uuid::new_v4();
    store.save(store.ticket(), record(old)).await.unwrap();
    let delayed = store.ticket();
    store
        .remove(
            vec![unseen],
            Some(crate::domains::ui::search_sessions::Workspace::Search),
            Default::default(),
        )
        .await
        .unwrap();
    assert!(!store.save(delayed, record(Uuid::new_v4())).await.unwrap());
    assert!(!store.save(store.ticket(), record(unseen)).await.unwrap());
    assert!(!store.save(store.ticket(), record(old)).await.unwrap());
    let fresh = Uuid::new_v4();
    assert!(store.save(store.ticket(), record(fresh)).await.unwrap());
    assert_eq!(store.summaries().len(), 1);
    store.invalidate();
    assert!(store.save(store.ticket(), record(fresh)).await.is_err());
}
#[tokio::test]
async fn corrupt_history_fails_closed_without_losing_other_entries() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("history");
    let store = history::Store::at(dir.clone()).unwrap();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    store.save(store.ticket(), record(a)).await.unwrap();
    store.save(store.ticket(), record(b)).await.unwrap();
    let path = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&a.to_string())
        })
        .unwrap();
    std::fs::write(path, b"{}").unwrap();
    assert!(store.load(a).await.is_err());
    assert!(store.load(b).await.is_ok());
    assert_eq!(store.summaries().len(), 2);
    std::fs::write(dir.join("index.json"), b"bad").unwrap();
    assert!(history::Store::at(dir.clone()).is_err());
    assert_eq!(std::fs::read(dir.join("index.json")).unwrap(), b"bad");
}
async fn state() -> State {
    use ferrex_player_auth::types::{AuthenticationFlow, AuthenticationMode};
    let mut s = State::new("http://127.0.0.1:9".into());
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let id = user.id;
    s.api_service = api;
    s.is_authenticated = true;
    s.domains.auth.state.is_authenticated = true;
    s.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    s.domains.auth.state.user_permissions =
        Some(ferrex_core::domain::users::rbac::UserPermissions {
            user_id: id,
            ..Default::default()
        });
    let now = chrono::Utc::now();
    s.content_access =
        Some(ferrex_player_api::testing::stubs::api::access_receipt(
            ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id: id,
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        ));
    crate::connection::testing::bind(&mut s);
    s
}
#[tokio::test]
async fn fresh_tab_navigation_and_back_keep_distinct_session_ownership() {
    let mut s = state().await;
    let _ = fresh(&mut s, None);
    let first = s.domains.ui.state.search_sessions.active;
    s.domains.search.state.query = "First search".into();
    s.domains.search.state.current_strategy =
        Some(crate::domains::search::types::SearchStrategy::Server);
    s.domains.search.state.is_searching = true;
    let old_identity = request_identity(&s);
    let _ = fresh(&mut s, None);
    let second = s.domains.ui.state.search_sessions.active;
    assert_ne!(first, second);
    assert!(s.domains.search.state.query.is_empty());
    let _ = back(&mut s);
    let _ = reconcile(&mut s);
    assert_eq!(s.domains.ui.state.search_sessions.active, first);
    assert_eq!(s.domains.search.state.query, "First search");
    s.domains.ui.state.view = ViewState::Channels;
    let _ = reconcile(&mut s);
    assert_eq!(
        s.domains.search.state.presentation,
        crate::domains::search::types::SearchPresentation::Hidden
    );
    let _ = fresh(&mut s, None);
    assert!(s.domains.search.state.query.is_empty());
    let foreground = s.domains.ui.state.search_sessions.active;
    // A result reducer routed to the old session cannot mutate the fresh editor.
    let _ = forward(
        &mut s,
        first,
        DomainMessage::Search(
            crate::domains::search::SearchMessage::ResultsReceived {
                identity: old_identity,
                results: vec![],
                total_count: 0,
                next_cursor: None,
                append: false,
                group_count: 0,
            },
        ),
    );
    assert_eq!(s.domains.ui.state.search_sessions.active, foreground);
    assert!(s.domains.search.state.query.is_empty());
    assert!(
        matches!(s.domains.ui.state.view,ViewState::Search(Route::Entry(id)) if id==foreground)
    );
    let _ = resume(&mut s, first);
    assert_eq!(s.domains.search.state.query, "First search");
    assert!(
        !s.domains.search.state.is_searching,
        "the background response must reach its owning session"
    );
    ferrex_player_api::testing::stubs::api::edit_receipt(
        s.content_access.as_mut().unwrap(),
        |a| a.policy_revision += 1,
    );
    crate::connection::testing::bind(&mut s);
    assert!(!activate_memory(&mut s, foreground));
}
#[tokio::test]
async fn clear_requires_confirmation_and_preserves_operation_recovery() {
    let root = tempfile::tempdir().unwrap();
    let mut s = state().await;
    let store = history::Store::at(root.path().join("history")).unwrap();
    let id = Uuid::new_v4();
    store.save(store.ticket(), record(id)).await.unwrap();
    s.domains.ui.state.search_sessions.store = Some(store.clone());
    let task = update(&mut s, Message::Clear).task;
    assert!(iced_runtime::task::into_stream(task).is_none());
    assert_eq!(store.summaries().len(), 1);
    let journal = root.path().join("pending-operation.json");
    std::fs::write(&journal, b"durable recovery sentinel").unwrap();
    let _ = update(&mut s, Message::AskClear);
    let task = update(&mut s, Message::Clear).task;
    if let Some(mut stream) = iced_runtime::task::into_stream(task) {
        while stream.next().await.is_some() {}
    }
    assert!(store.summaries().is_empty());
    assert_eq!(
        std::fs::read(journal).unwrap(),
        b"durable recovery sentinel"
    );
}

#[tokio::test]
async fn stale_restore_cannot_take_over_navigation_or_a_new_editor() {
    let root = tempfile::tempdir().unwrap();
    let mut s = state().await;
    let store = history::Store::at(root.path().join("history")).unwrap();
    s.domains.ui.state.search_sessions.store = Some(store);
    let _ = fresh(&mut s, None);
    let _ = update(&mut s, Message::History);
    let target = Uuid::new_v4();
    let _ = resume(&mut s, target);
    let generation = s.domains.ui.state.search_sessions.generation;
    s.domains.ui.state.view = ViewState::Channels;
    let _ = reconcile(&mut s);
    let _ = update(
        &mut s,
        Message::Restored {
            id: target,
            generation,
            result: Ok(record(target)),
        },
    );
    assert!(matches!(s.domains.ui.state.view, ViewState::Channels));
    let _ = fresh(&mut s, None);
    let _ = update(&mut s, Message::History);
    let _ = resume(&mut s, target);
    let generation = s.domains.ui.state.search_sessions.generation;
    before_query_edit(&mut s, "Changed my mind");
    let _ = update(
        &mut s,
        Message::Restored {
            id: target,
            generation,
            result: Ok(record(target)),
        },
    );
    assert_ne!(s.domains.ui.state.search_sessions.active, target);
    assert!(matches!(
        s.domains.ui.state.view,
        ViewState::Search(Route::Entry(_))
    ));
}

#[tokio::test]
async fn clear_preserves_searches_started_after_the_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let store = history::Store::at(root.path().join("history")).unwrap();
    let old = Uuid::new_v4();
    store.save(store.ticket(), record(old)).await.unwrap();
    let clear = store.remove(
        vec![old],
        Some(crate::domains::ui::search_sessions::Workspace::Search),
        Default::default(),
    );
    let fresh = Uuid::new_v4();
    store.save(store.ticket(), record(fresh)).await.unwrap();
    clear.await.unwrap();
    assert_eq!(
        store.summaries().iter().map(|s| s.id).collect::<Vec<_>>(),
        vec![fresh]
    );
}

#[tokio::test]
async fn entry_drafts_wait_for_explicit_search_without_recording_keystrokes() {
    use crate::domains::search::{SearchMessage, types::SearchRequestIdentity};
    use ferrex_player_search::update::SearchUpdateContext;
    let mut s = state().await;
    let _ = fresh(&mut s, None);
    let id = s.domains.ui.state.search_sessions.active;
    let _ = crate::domains::search::update::update(
        &mut s,
        SearchMessage::UpdateQuery("Quiet science fiction".into()),
    );
    let q = &s.domains.search.state;
    let identity = SearchRequestIdentity {
        generation: q.generation,
        scope: s.search_scope(),
        query: q.query.clone(),
        fields: q.search_fields.clone(),
        library_id: q.library_id,
        fuzzy: q.fuzzy_matching,
        filters_identity: format!("{:?}", q.filters),
    };
    let result = crate::domains::search::update::update(
        &mut s,
        SearchMessage::SearchDebounced(identity),
    );
    assert!(iced_runtime::task::into_stream(result.task).is_none());
    assert!(checkpoint(&s).is_none());
    assert!(
        matches!(s.domains.ui.state.view,ViewState::Search(Route::Entry(found)) if found==id)
    );
    let _ = crate::domains::search::update::update(
        &mut s,
        SearchMessage::ExecuteSearch,
    );
    assert!(
        matches!(s.domains.ui.state.view,ViewState::Search(Route::Results(found)) if found==id)
    );
}

fn request_identity(
    s: &State,
) -> crate::domains::search::types::SearchRequestIdentity {
    let q = &s.domains.search.state;
    crate::domains::search::types::SearchRequestIdentity {
        generation: q.generation,
        scope: s.search_scope(),
        query: q.query.clone(),
        fields: q.search_fields.clone(),
        library_id: q.library_id,
        fuzzy: q.fuzzy_matching,
        filters_identity: format!("{:?}", q.filters),
    }
}

#[tokio::test]
async fn history_repair_chronology_does_not_change_when_an_old_entry_is_saved_again()
 {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("history");
    let store = history::Store::at(dir.clone()).unwrap();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    store.save(store.ticket(), record(a)).await.unwrap();
    let mut newer = record(b);
    newer.updated_at = 100;
    store.save(store.ticket(), newer).await.unwrap();
    let mut reopened = record(a);
    reopened.updated_at = 500;
    store.save(store.ticket(), reopened).await.unwrap();
    let rows = store.summaries();
    assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), [b, a]);
    assert_eq!(rows[1].timestamp(), 42);
    assert_eq!(store.load(a).await.unwrap().updated_at, 500);
    // An older index has no first-recorded field. Preserve its last known date,
    // then keep it stable, without inventing an original creation date.
    let mut index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("index.json")).unwrap())
            .unwrap();
    for entry in index["entries"].as_object_mut().unwrap().values_mut() {
        entry.as_object_mut().unwrap().remove("recorded_at");
    }
    std::fs::write(dir.join("index.json"), serde_json::to_vec(&index).unwrap())
        .unwrap();
    let store = history::Store::at(dir).unwrap();
    let mut reopened = record(a);
    reopened.updated_at = 900;
    store.save(store.ticket(), reopened).await.unwrap();
    assert_eq!(
        store
            .summaries()
            .iter()
            .find(|row| row.id == a)
            .unwrap()
            .timestamp(),
        500
    );
}

#[tokio::test]
async fn typed_refinement_history_label_preserves_checkpoint_identity_and_payload()
 {
    use ferrex_core::api::types::semantic_discovery::{
        DiscoveryRefinementTarget, DiscoverySteering,
    };
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("history");
    let store = history::Store::at(dir.clone()).unwrap();
    let id = Uuid::new_v4();
    let mut saved = record(id);
    saved.search.query = serde_json::json!({
        "original_intent": "Eighties science fiction",
        "semantic_steering": [DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: "Prefer lighthearted adventures".into(),
        }],
    })
    .to_string();
    saved.journal =
        Some(crate::domains::ui::exploration::journal::Journal::new(
            saved.server_url.clone(),
            saved.authority.clone(),
        ));
    store.save(store.ticket(), saved.clone()).await.unwrap();
    let reopened = history::Store::at(dir).unwrap();
    assert_eq!(reopened.summaries()[0].label(), "Eighties science fiction");
    assert_eq!(reopened.summaries()[0].id, id);
    let retained = reopened.load(id).await.unwrap();
    assert_eq!(retained.id, id);
    assert_eq!(retained.search.query, saved.search.query);
    assert_eq!(retained.updated_at, saved.updated_at);
}

#[tokio::test]
async fn history_repair_readable_label_keeps_the_original_prompt_and_unknown_data()
 {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("history");
    let store = history::Store::at(dir.clone()).unwrap();
    let id = Uuid::new_v4();
    let mut saved = record(id);
    saved.search.query = r#"{"original_intent":"30 minute or less binge-able comedies","semantic_steering":["praised for ensemble chemistry"]}"#.into();
    saved.journal =
        Some(crate::domains::ui::exploration::journal::Journal::new(
            saved.server_url.clone(),
            saved.authority.clone(),
        ));
    store.save(store.ticket(), saved.clone()).await.unwrap();
    assert_eq!(
        store.summaries()[0].label(),
        "30 minute or less binge-able comedies"
    );
    assert_eq!(
        store.load(id).await.unwrap().search.query,
        saved.search.query
    );
    let mut summary = store.summaries().remove(0);
    summary.discover = false;
    assert_eq!(
        summary.label(),
        saved.search.query,
        "ordinary JSON searches remain literal"
    );
    summary.discover = true;
    summary.title =
        r#"{"original_intent":"known","semantic_steering":[],"unknown":true}"#
            .into();
    assert_eq!(
        summary.label(),
        summary.title,
        "unknown formats stay visible verbatim"
    );
    // Unsupported checkpoint versions fail before any result-state restoration.
    let path = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&id.to_string())
        })
        .unwrap();
    let original = std::fs::read(&path).unwrap();
    let mut unsupported: serde_json::Value =
        serde_json::from_slice(&original).unwrap();
    unsupported["version"] = 99.into();
    let bytes = serde_json::to_vec(&unsupported).unwrap();
    use sha2::{Digest, Sha256};
    let name = format!("{id}-{:x}.json", Sha256::digest(&bytes));
    let unsupported_path = dir.join(&name);
    std::fs::write(&unsupported_path, &bytes).unwrap();
    std::fs::set_permissions(
        &unsupported_path,
        std::fs::metadata(&path).unwrap().permissions(),
    )
    .unwrap();
    let mut index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("index.json")).unwrap())
            .unwrap();
    index["entries"][id.to_string()]["checkpoint"] = name.into();
    std::fs::write(dir.join("index.json"), serde_json::to_vec(&index).unwrap())
        .unwrap();
    let store = history::Store::at(dir).unwrap();
    assert!(store.load(id).await.unwrap_err().contains("incompatible"));
    assert_eq!(std::fs::read(unsupported_path).unwrap(), bytes);
    assert_eq!(std::fs::read(path).unwrap(), original);
    assert_eq!(store.summaries().len(), 1);
}

#[tokio::test]
async fn history_repair_partial_restore_cannot_replace_the_original_checkpoint()
{
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("history");
    let store = history::Store::at(dir.clone()).unwrap();
    let mut state = state().await;
    let id = Uuid::new_v4();
    let mut saved = record(id);
    saved.server_url = state.server_url.clone();
    saved.authority = authority(&state).unwrap().1;
    store.save(store.ticket(), saved).await.unwrap();
    let original = std::fs::read(dir.join("index.json")).unwrap();
    state.domains.ui.state.search_sessions.active = id;
    state.domains.ui.state.search_sessions.store = Some(store.clone());
    state.domains.search.state.query = "partially restored request".into();
    state.domains.search.state.current_strategy =
        Some(ferrex_player_search::types::SearchStrategy::Server);
    state.domains.ui.state.exploration.restoring_history = true;
    if let Some(mut stream) = iced_runtime::task::into_stream(persist(&state)) {
        while stream.next().await.is_some() {}
    }
    assert_eq!(std::fs::read(dir.join("index.json")).unwrap(), original);
    assert_eq!(
        store.load(id).await.unwrap().search.query,
        "Quiet science fiction"
    );
    state.domains.ui.state.exploration.restoring_history = false;
    if let Some(mut stream) = iced_runtime::task::into_stream(persist(&state)) {
        while stream.next().await.is_some() {}
    }
    assert_eq!(
        store.load(id).await.unwrap().search.query,
        "partially restored request"
    );
}

#[tokio::test]
async fn local_rename_survives_checkpoint_save_without_changing_identity_query_or_order()
 {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("history");
    let store = history::Store::at(path.clone()).unwrap();
    let id = Uuid::new_v4();
    let original = record(id);
    store.save(store.ticket(), original.clone()).await.unwrap();
    let delayed = store.ticket();
    let original_time = store.summaries()[0].timestamp();
    store.rename(id, "  Rainy evening  ".into()).await.unwrap();
    let mut checkpoint = original.clone();
    checkpoint.search.scroll_y = 412.0;
    checkpoint.updated_at += 1000;
    assert!(store.save(delayed, checkpoint).await.unwrap());
    let reopened = history::Store::at(path).unwrap();
    let row = &reopened.summaries()[0];
    assert_eq!(row.id, id);
    assert_eq!(row.label(), "Rainy evening");
    assert_eq!(row.title, original.search.query);
    assert_eq!(row.timestamp(), original_time);
    let checkpoint = reopened.load(id).await.unwrap();
    assert_eq!(checkpoint.search.query, original.search.query);
    assert_eq!(checkpoint.search.scroll_y, 412.0);
    reopened
        .remove(vec![id], None, Default::default())
        .await
        .unwrap();
    assert!(reopened.rename(id, "Delayed rename".into()).await.is_err());
    assert!(reopened.summaries().is_empty());
}

#[tokio::test]
async fn stale_rename_completion_does_not_close_a_reopened_editor() {
    let root = tempfile::tempdir().unwrap();
    let store = history::Store::at(root.path().join("history")).unwrap();
    let id = Uuid::new_v4();
    store.save(store.ticket(), record(id)).await.unwrap();
    let mut s = state().await;
    s.domains.ui.state.search_sessions.rows = store.summaries();
    s.domains.ui.state.search_sessions.store = Some(store);
    drop(update(&mut s, Message::Rename(id)));
    let old_editor = s
        .domains
        .ui
        .state
        .search_sessions
        .rename
        .as_ref()
        .unwrap()
        .editor;
    drop(update(&mut s, Message::RenameCancel));
    drop(update(&mut s, Message::Rename(id)));
    drop(update(
        &mut s,
        Message::RenameDraft("Unsent new label".into()),
    ));
    drop(update(
        &mut s,
        Message::Renamed {
            id,
            editor: old_editor,
            result: Ok(()),
        },
    ));
    let rename = s.domains.ui.state.search_sessions.rename.as_ref().unwrap();
    assert_ne!(rename.editor, old_editor);
    assert_eq!(rename.draft, "Unsent new label");
    assert_eq!(
        s.domains.ui.state.search_sessions.focused,
        Some(Focus::RenameQuery)
    );
    let editor = rename.editor;
    drop(update(
        &mut s,
        Message::Renamed {
            id,
            editor,
            result: Err("Storage unavailable".into()),
        },
    ));
    let rename = s.domains.ui.state.search_sessions.rename.as_ref().unwrap();
    assert!(!rename.saving);
    assert_eq!(rename.draft, "Unsent new label");
    assert_eq!(
        s.domains.ui.state.search_sessions.error.as_deref(),
        Some("Storage unavailable")
    );
}

#[tokio::test]
async fn collection_entry_edits_without_lookup_and_global_search_creates_a_separate_session()
 {
    use crate::domains::search::{SearchMessage, update::update as reduce};
    let mut s = state().await;
    let (_, entry) = s.domains.ui.state.search_sessions.builder_entry(&s);
    drop(update(&mut s, entry));
    let builder = s.domains.ui.state.search_sessions.active;
    assert_eq!(
        s.domains.ui.state.search_sessions.workspace,
        Workspace::Builder
    );
    let idea = "Caper movies with an unreliable narrator";
    drop(reduce(&mut s, SearchMessage::UpdateQuery(idea.into())));
    drop(reduce(
        &mut s,
        SearchMessage::SetMediaTab(
            ferrex_player_search::types::SearchMediaTab::Series,
        ),
    ));
    drop(reduce(&mut s, SearchMessage::ExecuteSearch));
    assert_eq!(s.domains.search.state.query, idea);
    assert!(!s.domains.search.state.is_searching);
    assert!(s.domains.search.state.current_strategy.is_none());
    assert!(checkpoint(&s).is_none());
    assert!(view::focus_order(&s, &[]).contains(&Focus::Discover));
    assert!(!view::focus_order(&s, &[]).contains(&Focus::Lookup));
    {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(1080., 720.),
            view::view(&s),
        );
        ui.click(iced_test::selector::id(Focus::Discover.id()))
            .unwrap();
        let actions = ui.into_messages().collect::<Vec<_>>();
        assert!(actions.iter().any(|m| matches!(
            m,
            DomainMessage::Search(SearchMessage::Discover)
        )));
        assert!(!actions.iter().any(|m| matches!(
            m,
            DomainMessage::Search(SearchMessage::ExecuteSearch)
        )));
    }
    drop(update(&mut s, Message::Fresh));
    assert_eq!(
        s.domains.ui.state.search_sessions.workspace,
        Workspace::Search
    );
    assert_ne!(s.domains.ui.state.search_sessions.active, builder);
    assert!(s.domains.search.state.query.is_empty());
    drop(reduce(&mut s, SearchMessage::UpdateQuery("a title".into())));
    drop(reduce(&mut s, SearchMessage::Discover));
    assert!(s.domains.ui.state.exploration.pending().is_none());
    assert!(view::focus_order(&s, &[]).contains(&Focus::Lookup));
    assert!(!view::focus_order(&s, &[]).contains(&Focus::Discover));
    let (_, entry) = s.domains.ui.state.search_sessions.builder_entry(&s);
    assert!(matches!(entry, Message::Resume(id) if id == builder));
    drop(update(&mut s, entry));
    assert!(
        matches!(s.domains.ui.state.view, ViewState::Search(Route::Entry(id)) if id == builder)
    );
    assert_eq!(
        s.domains.ui.state.search_sessions.workspace,
        Workspace::Builder
    );
    assert_eq!(s.domains.search.state.query, idea);
}

#[tokio::test]
async fn clearing_each_history_fences_only_its_writes_and_preserves_unconfirmed_work()
 {
    use crate::domains::ui::exploration::journal::{Command, Pending};
    use ferrex_core::api::types::semantic_discovery::DiscoveryRequest;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("history");
    let store = history::Store::at(path.clone()).unwrap();
    let query = record(Uuid::new_v4());
    let mut draft = record(Uuid::new_v4());
    draft.journal = Some(Journal::new(
        draft.server_url.clone(),
        draft.authority.clone(),
    ));
    let mut pending = draft.clone();
    pending.id = Uuid::new_v4();
    let request_id = Uuid::new_v4();
    pending.journal.as_mut().unwrap().pending = Some(Pending {
        command: Command::Discover(DiscoveryRequest {
            request_id,
            prompt: pending.search.query.clone(),
            pipeline: Default::default(),
            filters: Default::default(),
            library_ids: vec![],
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            target_count: 12,
            use_watch_history: false,
            language: None,
        }),
        cancel_requested: false,
        rejection: None,
    });
    assert!(store.save(store.ticket(), query.clone()).await.unwrap());
    assert!(store.save(store.ticket(), draft.clone()).await.unwrap());
    let delayed = store.ticket();
    store
        .remove(vec![], Some(Workspace::Search), Default::default())
        .await
        .unwrap();
    assert!(store.load(query.id).await.is_err());
    assert!(store.load(draft.id).await.is_ok());
    assert!(store.save(delayed, pending.clone()).await.unwrap());
    // Clearing while this session is starting its next build must not
    // tombstone the older, already indexed revision of the same draft.
    let mut updating = pending.clone();
    updating.id = draft.id;
    let previous = store.ticket();
    store
        .remove(vec![], Some(Workspace::Builder), [updating.id].into())
        .await
        .unwrap();
    assert!(store.save(previous, updating).await.unwrap());
    assert!(store.save(store.ticket(), draft.clone()).await.unwrap());
    drop(store);
    // A version-one index from before separate workspaces has no pending flag.
    let index_path = path.join("index.json");
    let mut index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&index_path).unwrap()).unwrap();
    for entry in index["entries"].as_object_mut().unwrap().values_mut() {
        entry.as_object_mut().unwrap().remove("pending");
    }
    std::fs::write(&index_path, serde_json::to_vec(&index).unwrap()).unwrap();
    let store = history::Store::at(path.clone()).unwrap();
    let rows = store.summaries();
    assert!(
        rows.iter()
            .any(|entry| entry.id == pending.id && entry.pending())
    );
    assert!(
        rows.iter()
            .any(|entry| entry.id == draft.id && !entry.pending())
    );
    let search = record(Uuid::new_v4());
    let late_lookup = store.ticket();
    store
        .remove(
            vec![draft.id, pending.id],
            Some(Workspace::Builder),
            Default::default(),
        )
        .await
        .unwrap();
    assert!(store.save(late_lookup, search.clone()).await.unwrap());
    drop(store);
    let store = history::Store::at(path).unwrap();
    assert!(store.load(draft.id).await.is_err());
    let mut s = state().await;
    s.domains.ui.state.search_sessions.rows = store.summaries();
    let sessions = &s.domains.ui.state.search_sessions;
    assert_eq!(sessions.row_count(), 1);
    assert_eq!(sessions.visible_rows().next().unwrap().id, search.id);
    assert!(
        matches!(sessions.builder_entry(&s).1, Message::Resume(id) if id == pending.id)
    );
    let recovered = store.load(pending.id).await.unwrap().journal.unwrap();
    assert_eq!(recovered.pending.unwrap().command.id(), request_id);
}

#[tokio::test]
async fn history_clear_keeps_an_unsubmitted_editor_usable_and_retires_deleted_draft_cards()
 {
    let root = tempfile::tempdir().unwrap();
    let mut s = state().await;
    let store = history::Store::at(root.path().join("history")).unwrap();
    s.domains.ui.state.search_sessions.store = Some(store.clone());
    for workspace in [Workspace::Builder, Workspace::Search] {
        let _ = new_editor(&mut s, Some("A new idea".into()), workspace);
        let id = s.domains.ui.state.search_sessions.active;
        let _ = update(&mut s, Message::AskClear);
        let task = update(&mut s, Message::Clear).task;
        if let Some(mut stream) = iced_runtime::task::into_stream(task) {
            while stream.next().await.is_some() {}
        }
        let mut first = record(id);
        if workspace.builder() {
            first.journal = Some(Journal::new(
                first.server_url.clone(),
                first.authority.clone(),
            ));
        }
        assert!(store.save(store.ticket(), first).await.unwrap());
        let cleared = store.remove(vec![id], None, Default::default()).await;
        let _ = update(&mut s, Message::Removed(cleared));
        assert!(matches!(
            s.domains.ui.state.search_sessions.builder_entry(&s).1,
            Message::BuildCollection
        ));
    }
}

#[tokio::test]
async fn empty_couch_lookup_offers_the_untried_media_type_and_keeps_its_query()
{
    use crate::domains::search::{
        SearchMessage, types::SearchMediaTab, update::update as reduce,
    };
    use crate::domains::ui::views::{components::search_workspace, tenfoot};
    let mut s = state().await;
    s.interface_mode = crate::state::InterfaceMode::TenFoot;
    let _ = fresh(&mut s, Some("Harbour".into()));
    let _ = reduce(&mut s, SearchMessage::ExecuteSearch);
    let identity = request_identity(&s);
    let _ = reduce(
        &mut s,
        SearchMessage::ResultsReceived {
            identity,
            results: vec![],
            total_count: 0,
            next_cursor: None,
            append: false,
            group_count: 0,
        },
    );
    let query = &s.domains.search.state;
    assert_eq!(query.tab_result_count(SearchMediaTab::Movies), Some(0));
    assert!(search_workspace::empty_results(query, true).1.is_none());
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(1920., 1080.),
        tenfoot::search::view(&s),
    );
    ui.click(iced_test::selector::id("search-empty-switch"))
        .unwrap();
    let action = ui
        .into_messages()
        .find_map(|message| match message {
            DomainMessage::Ui(UiMessage::SearchSession(
                owned @ Message::Forward { .. },
            )) => Some(owned),
            _ => None,
        })
        .unwrap();
    let _ = update(&mut s, action);
    assert_eq!(s.domains.search.state.media_tab, SearchMediaTab::Series);
    assert_eq!(s.domains.search.state.query, "Harbour");
    assert!(s.domains.ui.state.exploration.pending().is_none());
    let identity = request_identity(&s);
    let _ = reduce(
        &mut s,
        SearchMessage::ResultsReceived {
            identity,
            results: vec![],
            total_count: 0,
            next_cursor: None,
            append: false,
            group_count: 0,
        },
    );
    assert!(
        search_workspace::empty_results(&s.domains.search.state, false)
            .1
            .is_none()
    );
}

#[tokio::test]
async fn title_count_owns_its_edits_and_tab_returns_to_the_idea() {
    use iced::keyboard::key::Named;
    let mut s = state().await;
    drop(update(&mut s, Message::BuildCollection));
    let idea = "Road trips through the desert";
    s.domains.search.state.query = idea.to_owned();
    let (_, grant) = authority(&s).unwrap();
    let e = &mut s.domains.ui.state.exploration;
    e.loading = false;
    e.journal = Some(Journal::new(s.server_url.clone(), grant));
    e.build_options_open = true;
    let count = iced::widget::Id::from("discovery-requested-count");
    let dispatch = |s: &mut State, key: Option<Named>| {
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(1120., 820.),
            view::view(s),
        );
        if let Some(key) = key {
            if key == Named::Backspace {
                ui.tap_key(Named::End);
            }
            ui.tap_key(key);
        } else {
            ui.click(iced_test::selector::id(count.clone())).unwrap();
        }
        for message in ui.into_messages().collect::<Vec<_>>() {
            let _ = crate::update::update(s, message);
        }
    };
    dispatch(&mut s, None);
    assert_eq!(
        s.domains.ui.state.search_sessions.focused,
        Some(Focus::BuilderControl(count.clone()))
    );
    dispatch(&mut s, Some(Named::Backspace));
    assert_eq!(s.domains.search.state.query, idea);
    assert_eq!(
        s.domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .requested_count,
        "1"
    );
    for _ in 0..8 {
        dispatch(&mut s, Some(Named::Tab));
        if s.domains.ui.state.search_sessions.focused == Some(Focus::Query) {
            break;
        }
    }
    assert_eq!(
        s.domains.ui.state.search_sessions.focused,
        Some(Focus::Query)
    );
    assert!(s.domains.ui.state.exploration.pending().is_none());
}

#[tokio::test]
async fn delayed_builder_work_cannot_displace_a_newer_unsent_idea() {
    let mut s = state().await;
    let _ = new_editor(&mut s, Some("First idea".into()), Workspace::Builder);
    let old = s.domains.ui.state.search_sessions.active;
    let _ = new_editor(&mut s, Some("Second idea".into()), Workspace::Builder);
    let latest = s.domains.ui.state.search_sessions.active;
    let _ = fresh(&mut s, Some("A title".into()));
    let _ = update(
        &mut s,
        Message::Forward {
            id: old,
            message: Box::new(DomainMessage::Search(
                crate::domains::search::SearchMessage::ResultsScrolled(24.0),
            )),
        },
    );
    assert_eq!(s.domains.search.state.query, "A title");
    let (_, resume) = s.domains.ui.state.search_sessions.builder_entry(&s);
    assert!(matches!(resume,Message::Resume(id) if id==latest));
    let _ = update(&mut s, resume);
    assert_eq!(s.domains.search.state.query, "Second idea");
}

fn window(
    s: &State,
) -> iced::Element<'_, crate::common::messages::DomainMessage> {
    crate::domains::ui::feedback_ui::alerts::compose(
        s,
        crate::domains::ui::windows::WindowKind::Main,
        view::view(s),
    )
}

#[tokio::test]
async fn a_cold_draft_that_fails_to_open_leaves_retry_and_an_editable_idea() {
    use crate::domains::search::{SearchMessage, update::update as reduce};
    let root = tempfile::tempdir().unwrap();
    let mut s = state().await;
    let store = history::Store::at(root.path().join("history")).unwrap();
    let mut draft = record(Uuid::new_v4());
    let id = draft.id;
    draft.journal =
        Some(Journal::new(s.server_url.clone(), authority(&s).unwrap().1));
    assert!(store.save(store.ticket(), draft).await.unwrap());
    s.domains.ui.state.search_sessions.rows = store.summaries();
    s.domains.ui.state.search_sessions.store = Some(store);
    let _ = update(&mut s, Message::Resume(id));
    let opened = &s.domains.ui.state.search_sessions;
    assert!(opened.workspace.builder());
    assert!(matches!(
        s.domains.ui.state.view,
        ViewState::Search(Route::Entry(_))
    ));
    assert_eq!(opened.pending_restore, Some(id));
    let generation = opened.generation;
    let _ = update(
        &mut s,
        Message::Restored {
            id,
            generation,
            result: Err("Draft unavailable".into()),
        },
    );
    assert_eq!(
        s.domains.ui.state.search_sessions.history_problem(),
        Some("Draft unavailable")
    );
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(900., 650.),
        window(&s),
    );
    ui.click(iced_test::selector::id(Focus::Retry.id()))
        .unwrap();
    for message in ui.into_messages().collect::<Vec<_>>() {
        let _ = crate::update::update(&mut s, message);
    }
    assert_eq!(s.domains.ui.state.search_sessions.pending_restore, Some(id));
    let generation = s.domains.ui.state.search_sessions.generation;
    let _ = reduce(&mut s, SearchMessage::UpdateQuery("A new idea".into()));
    let _ = update(
        &mut s,
        Message::Restored {
            id,
            generation,
            result: Err("Late read".into()),
        },
    );
    assert_eq!(s.domains.search.state.query, "A new idea");
    assert!(
        s.domains
            .ui
            .state
            .search_sessions
            .history_problem()
            .is_none()
    );
    assert!(s.domains.ui.state.exploration.pending().is_none());
    let _ = fresh(&mut s, None);
    assert!(s.domains.search.state.query.is_empty());
    assert_eq!(
        s.domains.ui.state.search_sessions.workspace,
        Workspace::Search
    );
}

/// Two searches that were made before, and a third one being typed.
async fn remembered(root: &std::path::Path) -> State {
    let store = history::Store::at(root.join("history")).unwrap();
    for id in [1, 2] {
        let one = record(Uuid::from_u128(id));
        store.save(store.ticket(), one).await.unwrap();
    }
    let mut s = state().await;
    drop(fresh(&mut s, None));
    s.domains.ui.state.search_sessions.rows = store.summaries();
    s.domains.ui.state.search_sessions.store = Some(store);
    s.domains.search.state.query = "tide".into();
    s
}

/// The page moves the keyboard itself. What it moved to must also be the
/// control that takes the next key and shows it.
#[tokio::test]
async fn tab_shows_on_every_control_that_it_reaches() {
    use crate::testing::stage::Stage;
    use iced::keyboard::{Modifiers, key::Named};
    let root = tempfile::tempdir().unwrap();
    let mut s = remembered(root.path()).await;
    let mut stage = Stage::new(900.0, 700.0);
    for whole in [false, true] {
        if whole {
            drop(update(&mut s, Message::History));
        }
        let order = view::focus_order(&s, &[]);
        assert!(order.len() > 6, "{order:?}");
        // Once around, wherever it starts.
        for _ in 0..=order.len() {
            let page = view::view(&s);
            for one in stage.key(page, Named::Tab, Modifiers::empty()) {
                drop(crate::update::update(&mut s, one));
            }
            let sessions = &s.domains.ui.state.search_sessions;
            let focus = sessions.focused.clone().unwrap();
            assert!(order.contains(&focus), "{focus:?}");
            let id = match focus {
                Focus::Query => {
                    crate::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID
                        .into()
                }
                _ => focus.id(),
            };
            let holds = iced_test::selector::is_focused();
            let holds = stage.find(view::view(&s), holds);
            assert!(holds.is_some(), "nothing holds the keyboard: {focus:?}");
            assert_eq!(holds, stage.find(view::view(&s), id), "{focus:?}");
        }
    }
}

/// Nothing is lost by leaving a question alone. A name that was typed would
/// be.
#[tokio::test]
async fn a_press_beside_a_dialog_answers_only_the_question() {
    use crate::{domains::ui::messages::UiMessage, testing::stage::Stage};
    let root = tempfile::tempdir().unwrap();
    let mut s = remembered(root.path()).await;
    drop(update(&mut s, Message::History));
    let mut stage = Stage::new(900.0, 700.0);
    let names = Message::Rename(Uuid::from_u128(1));
    for (opens, answers) in [(Message::AskClear, 1), (names, 0)] {
        drop(update(&mut s, opens));
        stage.point(view::view(&s), 20.0, 680.0);
        let said = stage.press(view::view(&s));
        let cancels = said.iter().filter(|one| {
            matches!(
                one,
                DomainMessage::Ui(UiMessage::SearchSession(
                    Message::CancelClear | Message::RenameCancel
                ))
            )
        });
        assert_eq!(cancels.count(), answers, "{said:?}");
        stage.release(view::view(&s));
        drop(update(&mut s, Message::CancelClear));
    }
}

/// So many searches, and so many drafts that are ready.
fn many(s: &mut State, searches: u128, drafts: u128) {
    let rows = &mut s.domains.ui.state.search_sessions.rows;
    let one = rows[0].clone();
    let row = |at| {
        let mut row = one.clone();
        row.id = Uuid::from_u128(at);
        row.discover = at >= searches;
        row
    };
    *rows = (0..searches + drafts).map(row).collect();
}

/// There are fewer drafts than searches. A page that was turned to among the
/// searches must not leave the drafts empty, without a way back.
#[tokio::test]
async fn the_history_never_shows_a_page_that_it_does_not_have() {
    use crate::testing::stage::Stage;
    let root = tempfile::tempdir().unwrap();
    let mut s = remembered(root.path()).await;
    drop(update(&mut s, Message::History));
    many(&mut s, 45, 3);
    drop(update(&mut s, Message::Page(1)));
    assert_eq!(s.domains.ui.state.search_sessions.page(), 1);

    s.domains.ui.state.search_sessions.workspace = Workspace::Builder;
    let mut stage = Stage::new(900.0, 700.0);
    for draft in 45..48 {
        let id = Focus::Open(Uuid::from_u128(draft)).id();
        assert!(stage.find(view::view(&s), id).is_some(), "{draft}");
    }
    assert!(!view::focus_order(&s, &[]).contains(&Focus::Previous));

    // Whoever comes from elsewhere wants to see the newest searches.
    s.domains.ui.state.search_sessions.workspace = Workspace::Search;
    drop(update(&mut s, Message::History));
    assert_eq!(s.domains.ui.state.search_sessions.page(), 1);
    drop(update(&mut s, Message::Back));
    drop(update(&mut s, Message::History));
    many(&mut s, 45, 3);
    assert_eq!(s.domains.ui.state.search_sessions.page(), 0);
}

/// A draft that waits for the server cannot be deleted. Its date and its
/// other action still stand below those of the other drafts.
#[tokio::test]
async fn a_row_without_all_of_its_actions_lines_up_with_the_others() {
    use crate::testing::stage::Stage;
    let root = tempfile::tempdir().unwrap();
    let mut s = remembered(root.path()).await;
    drop(update(&mut s, Message::History));
    let sessions = &mut s.domains.ui.state.search_sessions;
    sessions.workspace = Workspace::Builder;
    for (row, waits) in sessions.rows.iter_mut().zip([true, false]) {
        let mut draft = serde_json::to_value(&*row).unwrap();
        draft["discover"] = true.into();
        draft["pending"] = waits.into();
        *row = serde_json::from_value(draft).unwrap();
    }
    let (waits, ready) = (sessions.rows[0].id, sessions.rows[1].id);
    let mut stage = Stage::new(900.0, 700.0);
    let mut place = |focus: Focus| stage.find(view::view(&s), focus.id());
    assert_eq!(place(Focus::Delete(waits)), None);
    let above = place(Focus::Rename(waits)).unwrap();
    assert_eq!(above.x, place(Focus::Rename(ready)).unwrap().x);
}

/// "Previous page" turns off on the first page, and the keyboard goes to the
/// top. It must not stay down there as well.
#[tokio::test]
async fn a_page_step_that_turns_off_gives_the_keyboard_away() {
    use crate::testing::stage::Stage;
    use iced::{
        Rectangle,
        advanced::widget::{Operation, operation},
        keyboard::{Modifiers, key::Named},
        widget::Id,
    };
    /// Everything that thinks it holds the keyboard.
    #[derive(Default)]
    struct Held(Vec<Id>);
    impl Operation for Held {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn focusable(
            &mut self,
            id: Option<&Id>,
            _: Rectangle,
            state: &mut dyn operation::Focusable,
        ) {
            if state.is_focused() {
                self.0.extend(id.cloned());
            }
        }
    }
    let root = tempfile::tempdir().unwrap();
    let mut s = remembered(root.path()).await;
    drop(update(&mut s, Message::History));
    many(&mut s, 40, 0);
    let mut stage = Stage::new(900.0, 700.0);
    let mut held = |s: &State, presses: Option<Named>| {
        let mut held = Held::default();
        stage.with(view::view(s), |page, renderer, _| {
            page.operate(renderer, &mut held);
        });
        let said = presses
            .map(|key| stage.key(view::view(s), key, Modifiers::empty()));
        (held.0, said.unwrap_or_default())
    };
    for (page, turns) in [(1, Focus::Previous), (0, Focus::Next)] {
        drop(update(&mut s, Message::Page(page)));
        drop(update(&mut s, Message::Focus(turns.clone())));
        let (keeps, said) = held(&s, Some(Named::Enter));
        assert_eq!(keeps, [turns.id()]);
        for one in said {
            drop(crate::update::update(&mut s, one));
        }
        assert_ne!(s.domains.ui.state.search_sessions.page(), page);
        let (keeps, _) = held(&s, None);
        assert_eq!(keeps, [Focus::Back.id()], "after {turns:?}");
    }
}

/// Left on "Cancel" must not lead around to the answer that deletes.
#[tokio::test]
async fn the_arrows_stop_at_both_ends_of_a_question() {
    use crate::testing::stage::Stage;
    use iced::keyboard::{Modifiers, key::Named};
    let root = tempfile::tempdir().unwrap();
    let mut s = remembered(root.path()).await;
    drop(update(&mut s, Message::History));
    let mut stage = Stage::new(900.0, 700.0);
    let mut leads = |s: &mut State, key: Named| {
        for one in stage.key(view::view(s), key, Modifiers::empty()) {
            drop(crate::update::update(s, one));
        }
        s.domains.ui.state.search_sessions.focused.clone().unwrap()
    };
    drop(update(&mut s, Message::AskClear));
    for (key, to) in [
        (Named::ArrowLeft, Focus::Cancel),
        (Named::ArrowUp, Focus::Cancel),
        (Named::ArrowRight, Focus::Confirm),
        (Named::ArrowRight, Focus::Confirm),
        (Named::Home, Focus::Cancel),
        (Named::End, Focus::Confirm),
        (Named::ArrowDown, Focus::Confirm),
        (Named::ArrowLeft, Focus::Cancel),
    ] {
        assert_eq!(leads(&mut s, key), to, "{key:?}");
    }
    drop(update(&mut s, Message::CancelClear));

    // Left and right move the text cursor in a name, and do not lead there.
    drop(update(&mut s, Message::Rename(Uuid::from_u128(1))));
    drop(update(&mut s, Message::Focus(Focus::RenameCancel)));
    for (key, to) in [
        (Named::ArrowLeft, Focus::RenameCancel),
        (Named::ArrowRight, Focus::RenameSave),
        (Named::ArrowRight, Focus::RenameSave),
        (Named::Home, Focus::RenameCancel),
        (Named::ArrowUp, Focus::RenameQuery),
    ] {
        assert_eq!(leads(&mut s, key), to, "{key:?}");
    }
}

#[tokio::test]
async fn a_background_history_problem_keeps_the_page_in_place_and_focus_free() {
    use crate::{domains::ui::feedback_ui::alerts, testing::stage::Stage};
    let root = tempfile::tempdir().unwrap();
    let mut s = remembered(root.path()).await;
    drop(update(&mut s, Message::History));
    let mut stage = Stage::new(900.0, 700.0);
    let before = stage.find(window(&s), Focus::New.id()).unwrap();
    let why = "Could not save history.";
    drop(update(&mut s, Message::Saved(Err(why.into()))));
    alerts::reconcile(&mut s);
    assert!(!alerts::covers_input(&s));
    assert_eq!(alerts::count(&s), 1);
    assert_eq!(stage.find(window(&s), Focus::New.id()), Some(before));

    alerts::review(&mut s);
    alerts::reconcile(&mut s);
    assert!(alerts::covers_input(&s));
    assert!(stage.find(window(&s), "Open the history again").is_some());
    drop(update(&mut s, Message::Removed(Err(why.into()))));
    alerts::reconcile(&mut s);
    assert!(
        stage
            .find(window(&s), "The history change wasn’t saved")
            .is_some()
    );
}

#[tokio::test]
async fn closing_review_with_the_remote_leaves_the_issue_button_selected() {
    use crate::domains::ui::{
        feedback_ui::{FeedbackMessage, alerts, update::update_feedback_ui},
        shell_ui::tenfoot::{self, HeaderTarget},
    };
    let root = tempfile::tempdir().unwrap();
    let mut s = remembered(root.path()).await;
    s.interface_mode = crate::state::InterfaceMode::TenFoot;
    drop(update(&mut s, Message::History));
    drop(update(
        &mut s,
        Message::Saved(Err("Could not save history.".into())),
    ));
    alerts::reconcile(&mut s);
    let target = HeaderTarget::Notifications;
    assert!(tenfoot::header_targets(&s).contains(&target));
    s.domains.ui.state.tenfoot_shell.header_focus = Some(target);
    drop(tenfoot::update(
        &mut s,
        tenfoot::Message::ActivateHeader(target),
    ));
    alerts::reconcile(&mut s);
    let key = alerts::scene(&s).expect("review dialog");
    drop(update_feedback_ui(
        &mut s,
        FeedbackMessage::DismissAlert(key),
    ));
    alerts::reconcile(&mut s);
    assert!(!alerts::covers_input(&s));
    assert_eq!(s.domains.ui.state.tenfoot_shell.header_focus, Some(target));
    drop(update(&mut s, Message::Retry));
    alerts::reconcile(&mut s);
    assert_eq!(
        s.domains.ui.state.tenfoot_shell.header_focus,
        Some(HeaderTarget::Account)
    );
    assert!(!tenfoot::header_targets(&s).contains(&target));
}

/// A deletion that failed is not repeated, so nothing may promise it.
#[tokio::test]
async fn the_way_on_from_a_problem_says_what_it_does() {
    use crate::testing::stage::Stage;
    let root = tempfile::tempdir().unwrap();
    let mut s = remembered(root.path()).await;
    let why = "Could not save history.";
    drop(update(&mut s, Message::Removed(Err(why.into()))));
    let mut stage = Stage::new(900.0, 700.0);
    s.is_authenticated = true;
    s.domains.ui.state.view =
        crate::domains::ui::types::ViewState::Search(Route::History);
    let opens = "Open the history again";
    assert!(stage.find(window(&s), opens).is_some());
    let one = Uuid::from_u128(1);
    s.domains.ui.state.search_sessions.restore_failure =
        Some((one, why.into()));
    assert!(stage.find(window(&s), opens).is_none());
    assert!(stage.find(window(&s), "Try again").is_some());
}
