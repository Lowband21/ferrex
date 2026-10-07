use super::*;

fn request() -> DiscoveryRequest {
    DiscoveryRequest {
        pipeline: Default::default(),
        request_id: Uuid::new_v4(),
        prompt: "Requested acting roles".into(),
        library_ids: vec![],
        filters: Default::default(),
        reference_media_ids: vec![],
        pinned_media_ids: vec![],
        target_count: 12,
        use_watch_history: false,
        language: None,
    }
}

fn archived_bytes(path: &Path) -> Vec<Vec<u8>> {
    let prefix =
        format!("{}.archive-", path.file_name().unwrap().to_str().unwrap());
    std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix))
        })
        .map(|entry| std::fs::read(entry.path()).unwrap())
        .collect()
}

fn write_old(
    state: &State,
    path: &Path,
    pending: Option<Command>,
    concrete: bool,
) -> Vec<u8> {
    let mut value = serde_json::to_value(
        state.domains.ui.state.exploration.journal.as_ref().unwrap(),
    )
    .unwrap();
    value["version"] = 1.into();
    if !concrete {
        value["pipeline"] = serde_json::Value::Null;
    }
    value["pending"] = pending
        .map(|command| {
            serde_json::to_value(Pending {
                command,
                cancel_requested: false,
                rejection: None,
            })
            .unwrap()
        })
        .unwrap_or(serde_json::Value::Null);
    let bytes = serde_json::to_vec_pretty(&value).unwrap();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

#[test]
fn required_pipeline_cannot_decode_missing_or_null_in_an_executable_journal() {
    let journal = Journal::new(
        "http://localhost:3000".into(),
        DiscoveryAuthority {
            owner_id: Uuid::new_v4(),
            server_id: Uuid::new_v4(),
            policy_revision: 1,
            corpus_revision: 1,
        },
    );
    let original = serde_json::to_value(journal).unwrap();
    assert!(original["pipeline"].is_object());
    for missing in [false, true] {
        let mut value = original.clone();
        if missing {
            value.as_object_mut().unwrap().remove("pipeline");
        } else {
            value["pipeline"] = serde_json::Value::Null;
        }
        assert!(serde_json::from_value::<Journal>(value).is_err());
    }
}

#[tokio::test]
async fn typed_v1_migration_archives_exact_bytes_and_preserves_unknown_original_command()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("typed-v1.json");
    let (mut state, api) = fixture(&path).await;
    let command = Command::Discover(request());
    let exact = serde_json::to_value(&command).unwrap();
    let original = write_old(&state, &path, Some(command), true);
    restart(&mut state, &path).await;
    let e = &state.domains.ui.state.exploration;
    assert!(!e.blocked);
    assert!(e.quarantined.is_none());
    assert_eq!(
        serde_json::to_value(&e.pending().unwrap().command).unwrap(),
        exact
    );
    assert_eq!(e.journal.as_ref().unwrap().version, 2);
    assert_eq!(archived_bytes(&path), vec![original]);
    assert!(api.discovery_requests().is_empty());
    assert!(api.refinement_requests().is_empty());
}

#[tokio::test]
async fn unsupported_completed_history_is_archived_before_fresh_session_without_auto_query()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("completed-v1.json");
    let (mut state, api) = fixture(&path).await;
    let journal = state.domains.ui.state.exploration.journal.as_mut().unwrap();
    journal.current_request = Some(Uuid::new_v4());
    journal.keeps = vec![ids()[0]];
    journal.excluded = vec![ids()[1]];
    let original = write_old(&state, &path, None, false);
    state.domains.search.state.query = "preserve draft without dispatch".into();
    restart(&mut state, &path).await;
    let e = &state.domains.ui.state.exploration;
    assert!(!e.blocked);
    assert!(e.current.is_none());
    assert!(e.pending().is_none());
    assert!(e.journal.as_ref().unwrap().current_request.is_none());
    assert_eq!(
        e.journal.as_ref().unwrap().pipeline.selector_profile,
        DiscoveryPipelineProfile::Super
    );
    assert_eq!(archived_bytes(&path), vec![original]);
    assert!(api.discovery_requests().is_empty());
    assert!(api.refinement_requests().is_empty());
}

#[tokio::test]
async fn unsupported_pending_stays_raw_quarantined_on_404_or_unavailable_readback()
 {
    for status in [None, Some(503)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unknown-v1.json");
        let (mut state, api) = fixture(&path).await;
        let original =
            write_old(&state, &path, Some(Command::Discover(request())), false);
        api.set_discovery_read_error(status);
        restart(&mut state, &path).await;
        for action in [
            Message::CheckStatus,
            Message::Retry,
            Message::Cancel,
            Message::Start,
        ] {
            act(&mut state, action).await;
            assert!(state.domains.ui.state.exploration.blocked);
            assert!(state.domains.ui.state.exploration.quarantined.is_some());
            assert!(
                state.domains.ui.state.exploration.pending().is_none(),
                "raw history is never an executable pending command"
            );
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
        assert!(archived_bytes(&path).is_empty());
        assert!(api.discovery_requests().is_empty());
        assert!(api.refinement_requests().is_empty());
        assert!(api.discovery_cancellations().is_empty());
    }
}

#[tokio::test]
async fn authorized_410_recovers_pending_history_and_accepted_readback_wins_without_post()
 {
    for retired in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resolved-v1.json");
        let (mut state, api) = fixture(&path).await;
        let request = request();
        let operation = operation(&state, request.clone(), &ids()[..3]);
        let exact = serde_json::to_value(&operation).unwrap();
        let original = write_old(
            &state,
            &path,
            Some(Command::Discover(request.clone())),
            false,
        );
        if retired {
            api.set_discovery_request_read_error(request.request_id, 410);
        } else {
            api.set_reviewed_operation(operation);
        }
        restart(&mut state, &path).await;
        let e = &state.domains.ui.state.exploration;
        assert!(!e.blocked);
        assert!(e.quarantined.is_none());
        assert!(e.pending().is_none());
        if retired {
            assert!(e.current.is_none());
        } else {
            assert_eq!(
                serde_json::to_value(e.current.as_ref().unwrap()).unwrap(),
                exact
            );
        }
        assert_eq!(archived_bytes(&path), vec![original]);
        assert!(api.discovery_requests().is_empty());
    }
}

#[tokio::test]
async fn retired_parent_does_not_discard_an_unconfirmed_pending_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("retired-parent.json");
    let (mut state, api) = fixture(&path).await;
    let parent = start(&mut state, &api).await;
    state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_mut()
        .unwrap()
        .pending = Some(Pending {
        command: model_recovery::continue_command(&parent),
        cancel_requested: false,
        rejection: None,
    });
    let task = persist(&state);
    drain(&mut state, task).await;
    let original = std::fs::read(&path).unwrap();
    api.set_discovery_request_read_error(parent.request_id, 410);
    restart(&mut state, &path).await;
    let e = &state.domains.ui.state.exploration;
    assert!(e.blocked);
    assert!(e.quarantined.is_some());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(archived_bytes(&path).is_empty());
    assert!(api.refinement_requests().is_empty());
    assert_eq!(api.discovery_requests().len(), 1);
}

#[tokio::test]
async fn changed_authority_preserves_raw_history_without_archiving_or_dispatch()
{
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("authority-v1.json");
    let (mut state, api) = fixture(&path).await;
    let original = write_old(&state, &path, None, false);
    let mut snapshot = state.content_access.clone().unwrap();
    snapshot.policy_revision += 1;
    api.set_content_access_snapshot(Some(snapshot));
    restart(&mut state, &path).await;
    assert!(state.domains.ui.state.exploration.blocked);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(archived_bytes(&path).is_empty());
    assert!(api.discovery_requests().is_empty());
}
