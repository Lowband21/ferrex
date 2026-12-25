//! Thin Discovery history projection. Original tasks/journal own all commands.
use super::*;
use crate::domains::ui::search_sessions::history_sync::controller::RecordedFact;
use crate::domains::ui::search_sessions::sync_binding::{self, admissions};

pub(crate) fn sources(state: &State) -> Vec<Store> {
    state
        .domains
        .ui
        .state
        .exploration
        .store
        .iter()
        .cloned()
        .collect()
}
pub(super) fn capture(state: &mut State) {
    let Some(command) = state
        .domains
        .ui
        .state
        .exploration
        .pending()
        .map(|p| &p.command)
    else {
        return;
    };
    if !matches!(command, Command::Discover(_) | Command::Refine(_)) {
        return;
    }
    let id = command.id();
    if state.domains.ui.state.search_sessions.active.is_nil() {
        state.domains.ui.state.search_sessions.active = Uuid::new_v4();
    }
    if let Some(record) = admissions::discovery(state, id) {
        state
            .domains
            .ui
            .state
            .search_sessions
            .sync
            .submissions
            .discovery
            .entry(id)
            .or_insert(record);
    }
}
pub(super) fn recorded(
    state: &State,
    id: Uuid,
) -> Option<(ContentTaskAuthority, RecordedFact)> {
    state
        .domains
        .ui
        .state
        .search_sessions
        .sync
        .submissions
        .discovery
        .get(&id)
        .cloned()
}
pub(super) fn admit(
    state: &mut State,
    authority: ContentTaskAuthority,
    fact: RecordedFact,
) -> Task<DomainMessage> {
    sync_binding::update(
        state,
        sync_binding::Message::Recorded { authority, fact },
    )
}
/// Portable readback validates its exact selection and never constructs a pending
/// command. Recovery already resident in this session takes precedence.
pub(crate) fn apply_readback(
    state: &mut State,
    reference: &ferrex_player_api::history::HistoryDiscovery,
    op: DiscoveryOperation,
) -> Result<(), String> {
    let (_, grant) =
        authority(state).ok_or("Collection builder access unavailable.")?;
    network::validate_operation(&op, &grant)?;
    if op.request_id != reference.request_id
        || op.record.proposal_id != reference.proposal_id
        || op.record.run_id != reference.run_id
        || reference
            .proposal_revision
            .as_ref()
            .is_some_and(|r| op.proposal_revision.as_ref() != Some(r))
    {
        return Err("The draft selection changed.".into());
    }
    if state.domains.ui.state.exploration.pending().is_some() {
        return Err("Recover the pending operation first.".into());
    }
    if op.record.proposal.is_none() || !reviewable_operation(&op) {
        return Err("The draft has no picks to review yet.".into());
    }
    state.domains.ui.state.exploration.current = Some(op);
    show_results(state, true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::search_sessions::sync_binding::tests as fixture;
    use crate::domains::ui::search_sessions::{Checkpoint, SearchCheckpoint};
    use futures::StreamExt;
    fn command(refine: bool, id: Uuid) -> Command {
        if refine {
            Command::Refine(DiscoveryRefinementRequest {
                request_id: id,
                base_proposal_id: Uuid::from_u128(41),
                base_revision: "r1".into(),
                reviewed_media_ids: None,
                continue_evaluation: false,
                scope: DiscoveryRefinementScope::Remaining,
                steering: DiscoverySteering {
                    target: DiscoveryRefinementTarget::Results,
                    instruction: "slower".into(),
                },
                keep_media_ids: vec![],
                exclude_media_ids: vec![],
            })
        } else {
            Command::Discover(serde_json::from_value(serde_json::json!({"request_id":id,"prompt":"recorded","library_ids":[],"filters":{},"reference_media_ids":[],"pinned_media_ids":[],"target_count":8,"pipeline":{}})).unwrap())
        }
    }
    #[tokio::test]
    async fn history_b2_discover_refine_commit_and_dispatch_while_list_or_receipt_is_blocked()
     {
        for receipt in [false, true] {
            for refine in [false, true] {
                let block = if receipt {
                    "POST /api/v1/history:import"
                } else {
                    "GET /api/v1/history"
                };
                let mut http = fixture::Http::new(block).await;
                let (mut state, client) = fixture::fixture(&http).await;
                let temp = tempfile::tempdir().unwrap();
                fixture::bind_fixture(&mut state, &client, temp.path().into())
                    .await;
                let (_, grant) = authority(&state).unwrap();
                let history = state
                    .domains
                    .ui
                    .state
                    .search_sessions
                    .store
                    .clone()
                    .unwrap();
                let legacy = Uuid::new_v4();
                history
                    .save(
                        history.ticket(),
                        Checkpoint {
                            version: 1,
                            id: legacy,
                            server_url: http.url.clone(),
                            authority: grant.clone(),
                            updated_at: 42,
                            search: SearchCheckpoint {
                                query: "legacy".into(),
                                fields: vec![],
                                filters: Default::default(),
                                fuzzy: false,
                                library: None,
                                series: false,
                                scroll_y: 0.,
                                card_offsets: Default::default(),
                                tab_offsets: [0.; 2],
                                selected_group: None,
                            },
                            journal: None,
                            legacy: false,
                        },
                    )
                    .await
                    .unwrap();
                let old = history.source_page(None).await.unwrap();
                state.domains.ui.state.search_sessions.store =
                    Some(history.clone());
                let store = Store::at(temp.path().join("operation.json"));
                let e = &mut state.domains.ui.state.exploration;
                e.store = Some(store.clone());
                e.journal = Some(Journal::new(http.url.clone(), grant));
                e.loading = false;
                state.domains.search.state.query = "recorded".into();
                let history_work =
                    fixture::blocked(&mut state, &mut http, block).await;
                assert_eq!(http.gate.available_permits(), 0);
                let id = Uuid::new_v4();
                let task = begin(&mut state, command(refine, id));
                let mut stream = iced_runtime::task::into_stream(task).unwrap();
                let mut notified = false;
                tokio::time::timeout(Duration::from_secs(10), async {
                    while let Some(action) = stream.next().await {
                        if let iced_runtime::Action::Output(message) = action {
                            let mut m = message;
                            while let DomainMessage::ContentScoped {
                                message,
                                ..
                            } = m
                            {
                                m = *message;
                            }
                            if let DomainMessage::Ui(UiMessage::Exploration(
                                Message::HistoryRecorded { authority, fact },
                            )) = m
                            {
                                assert_eq!(fact.identity.submission_id, id);
                                let _queued =
                                    admit(&mut state, authority, fact);
                                notified = true;
                            }
                        }
                    }
                })
                .await
                .unwrap();
                assert!(
                    notified,
                    "durable notification comes from production run_pending"
                );
                let journal = store.load().await.unwrap().unwrap();
                match journal {
                    StoredJournal::Typed { journal, .. } => {
                        assert_eq!(journal.pending.unwrap().command.id(), id)
                    }
                    _ => panic!("typed recovery required"),
                }
                let requests = http.requests.lock().unwrap();
                assert_eq!(
                    requests
                        .iter()
                        .filter(|(p, b)| p.starts_with("POST ")
                            && p.contains("/discovery/")
                            && b["request_id"] == serde_json::json!(id))
                        .count(),
                    1
                );
                drop(requests);
                assert!(
                    !history_work.is_finished(),
                    "History is still blocked after original dispatch"
                );
                let removal =
                    history.remove(vec![legacy], None, Default::default());
                assert!(!old.lease.is_current());
                removal.await.unwrap();
                assert!(history.load(legacy).await.is_err());
                assert!(
                    store.load().await.unwrap().is_some(),
                    "History delete preserves operation recovery"
                );
                let uncertain = receipt
                    .then(|| fixture::uncertain_disk(&state, temp.path()));
                // Revocation cannot undo a delivery already granted. Leave durable
                // uncertainty, then release transport and refuse its stale completion.
                state.domains.ui.state.search_sessions.sync.revoke();
                http.gate.add_permits(100);
                let late = history_work.await.unwrap();
                for m in late {
                    let _ = crate::update::update(&mut state, m);
                }
                assert!(store.load().await.unwrap().is_some());
                if let Some((path, bytes)) = uncertain {
                    assert_eq!(
                        std::fs::read(path).unwrap(),
                        bytes,
                        "revocation/late HTTP cannot rewrite immutable uncertain command"
                    );
                }
                eprintln!(
                    "blocked History {}: {} durable journal and one original dispatch passed",
                    if receipt { "receipt" } else { "list" },
                    if refine { "Refine" } else { "Discover" }
                );
            }
        }
    }
}

#[cfg(test)]
mod recorded_tests {
    use super::*;
    use crate::domains::ui::search_sessions::sync_binding::tests as fixture;
    #[tokio::test]
    async fn history_b2_recorded_discovery_resolves_exact_run_through_registered_effects()
     {
        let http = fixture::Http::new("").await;
        let (mut state, client) = fixture::fixture(&http).await;
        let temp = tempfile::tempdir().unwrap();
        fixture::bind_fixture(&mut state, &client, temp.path().into()).await;
        let (_, grant) = authority(&state).unwrap();
        let store = Store::at(temp.path().join("operation.json"));
        state.domains.ui.state.exploration.store = Some(store.clone());
        state.domains.ui.state.exploration.journal =
            Some(Journal::new(http.url.clone(), grant));
        state.domains.ui.state.exploration.loading = false;
        state.domains.search.state.query = "recorded".into();
        let id = Uuid::new_v4();
        let command=Command::Discover(serde_json::from_value(serde_json::json!({"request_id":id,"prompt":"recorded","library_ids":[],"filters":{},"reference_media_ids":[],"pinned_media_ids":[],"target_count":8,"pipeline":{}})).unwrap());
        let task = begin(&mut state, command);
        let messages = fixture::outputs(task).await;
        let mut tasks = vec![];
        for message in messages {
            let mut m = message;
            while let DomainMessage::ContentScoped { message, .. } = m {
                m = *message;
            }
            if let DomainMessage::Ui(UiMessage::Exploration(
                Message::HistoryRecorded { authority, fact },
            )) = m
            {
                tasks.push(admit(&mut state, authority, fact));
            }
        }
        let mut count = 0;
        while let Some(task) = tasks.pop() {
            for m in fixture::outputs(task).await {
                tasks.push(crate::update::update(&mut state, m));
            }
            count += 1;
            assert!(count < 150);
        }
        let snapshot = state
            .domains
            .ui
            .state
            .search_sessions
            .sync
            .snapshot
            .as_ref()
            .unwrap();
        assert_eq!(snapshot.recorded.len(), 1);
        assert!(snapshot.qualified.contains_key(&id));
        let reference = snapshot.qualified[&id].discovery.as_ref().unwrap();
        assert_eq!(reference.request_id, id);
        assert_eq!(reference.run_id, Uuid::from_u128(42));
        assert_eq!(
            http.requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p.starts_with("POST ")
                    && p.contains("/discovery/"))
                .count(),
            1
        );
        assert!(store.load().await.unwrap().is_some());
    }
}
