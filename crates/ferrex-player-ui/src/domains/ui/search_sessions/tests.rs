use super::*;
use crate::infra::services::api::ApiService;
use ferrex_player_api::testing::TestApiService;
use ferrex_player_search::update::SearchUpdateContext;
use futures::StreamExt;
use std::sync::Arc;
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
        Some(ferrex_core::domain::content_access::ContentAccessSnapshot {
            account_id: id,
            server_id: Uuid::new_v4(),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        });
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
    s.content_access.as_mut().unwrap().policy_revision += 1;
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
