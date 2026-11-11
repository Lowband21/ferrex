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
    store.remove(vec![id], false).await.unwrap();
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
    store.remove(vec![unseen], true).await.unwrap();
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
    let clear = store.remove(vec![old], true);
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
    reopened.remove(vec![id], false).await.unwrap();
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
