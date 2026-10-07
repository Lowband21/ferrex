use super::*;

fn capabilities() -> DiscoveryPipelineCapabilities {
    DiscoveryPipelineCapabilities {
        version: 1,
        enabled: true,
        profiles: vec![
            DiscoveryPipelineProfile::Super,
            DiscoveryPipelineProfile::Luna,
        ],
        classifier_available: true,
        max_evaluated_candidates: 100_000,
        max_requested_count: 10_000,
    }
}

fn continue_command(parent: &DiscoveryOperation) -> Command {
    Command::Refine(DiscoveryRefinementRequest {
        request_id: Uuid::new_v4(),
        base_proposal_id: parent.record.proposal_id,
        base_revision: parent.proposal_revision.clone().unwrap(),
        continue_evaluation: true,
        scope: DiscoveryRefinementScope::Remaining,
        steering: DiscoverySteering {
            target: DiscoveryRefinementTarget::Results,
            instruction: String::new(),
        },
        keep_media_ids: vec![],
        exclude_media_ids: vec![],
        reviewed_media_ids: None,
    })
}

#[tokio::test]
async fn fresh_restore_defaults_to_advertised_super_and_old_null_preference_stays_legacy()
 {
    let dir = tempfile::tempdir().unwrap();
    let old_path = dir.path().join("old.json");
    let (mut state, api) = fixture(&old_path).await;
    let mut old = serde_json::to_value(
        state.domains.ui.state.exploration.journal.as_ref().unwrap(),
    )
    .unwrap();
    old.as_object_mut().unwrap().remove("pipeline_selected");
    let old: Journal = serde_json::from_value(old).unwrap();
    assert!(
        old.pipeline_selected,
        "historical journals are not converted to a new default"
    );
    let store = state.domains.ui.state.exploration.store.as_ref().unwrap();
    store.write(store.ticket(), old).await.unwrap();
    for enabled in [false, true] {
        let mut caps = capabilities();
        caps.enabled = enabled;
        api.set_discovery_pipeline_capabilities(caps);
        clear(&mut state);
        let (scope, grant) = authority(&state).unwrap();
        let task = restore_from_store(
            &mut state,
            scope,
            grant,
            Store::at(dir.path().join(format!("fresh-{enabled}.json"))),
        );
        drain(&mut state, task).await;
        let journal =
            state.domains.ui.state.exploration.journal.as_ref().unwrap();
        assert_eq!(journal.pipeline.is_some(), enabled);
        assert_eq!(journal.pipeline_selected, enabled);
    }
    restart(&mut state, &old_path).await;
    let journal = state.domains.ui.state.exploration.journal.as_ref().unwrap();
    assert!(journal.pipeline.is_none());
    assert!(journal.pipeline_selected);
    assert!(api.discovery_requests().is_empty());
}

#[tokio::test]
async fn rejected_legacy_continue_restores_checks_and_cancels_without_inference()
 {
    for recovery in [None, Some(Message::CheckStatus), Some(Message::Cancel)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy-continue.json");
        let (mut state, api) = fixture(&path).await;
        let parent = start(&mut state, &api).await;
        act(&mut state, Message::Keep(ids()[0])).await;
        act(&mut state, Message::Exclude(ids()[1])).await;
        let original_parent = serde_json::to_value(&parent).unwrap();
        let command = continue_command(&parent);
        let original_command = serde_json::to_value(&command).unwrap();
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_mut()
            .unwrap()
            .pending = Some(Pending {
            command,
            cancel_requested: false,
            rejection: None,
        });
        let task = persist(&state);
        drain(&mut state, task).await;
        let saved_before =
            serde_json::from_slice::<Journal>(&std::fs::read(&path).unwrap())
                .unwrap();
        assert!(!state.domains.ui.state.exploration.can_edit());
        if let Some(message) = recovery {
            act(&mut state, message).await
        } else {
            restart(&mut state, &path).await
        }
        let e = &state.domains.ui.state.exploration;
        assert!(e.pending().is_none());
        assert!(e.can_edit());
        assert_eq!(
            serde_json::to_value(e.current.as_ref().unwrap()).unwrap(),
            original_parent
        );
        let restored =
            serde_json::from_slice::<Journal>(&std::fs::read(&path).unwrap())
                .unwrap();
        assert_eq!(restored.current_request, saved_before.current_request);
        assert_eq!(restored.keeps, saved_before.keeps);
        assert_eq!(restored.excluded, saved_before.excluded);
        assert_eq!(restored.rejected_commands.len(), 1);
        assert_eq!(
            serde_json::to_value(
                &restored.rejected_commands[0].pending.command
            )
            .unwrap(),
            original_command
        );
        assert!(api.refinement_requests().is_empty());
        assert!(api.discovery_comparison_requests().is_empty());
        assert_eq!(api.discovery_requests().len(), 1);
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("\"choices\"")
        );
        act(&mut state, Message::Continue).await;
        assert!(state.domains.ui.state.exploration.pending().is_none());
        assert!(
            api.refinement_requests().is_empty(),
            "Legacy Continue is explained before dispatch"
        );
    }
}

#[tokio::test]
async fn historical_nonblank_legacy_continue_stays_ambiguous_on_missing_readback()
 {
    for recovery in [None, Some(Message::CheckStatus), Some(Message::Cancel)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nonblank-legacy.json");
        let (mut state, api) = fixture(&path).await;
        let parent = start(&mut state, &api).await;
        let mut command = continue_command(&parent);
        let Command::Refine(request) = &mut command else {
            panic!()
        };
        request.steering.instruction = "Continue the evaluation".into();
        let original = serde_json::to_value(&command).unwrap();
        assert!(invalid_continuation(Some(&parent), &command).is_none());
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_mut()
            .unwrap()
            .pending = Some(Pending {
            command,
            cancel_requested: false,
            rejection: None,
        });
        let task = persist(&state);
        drain(&mut state, task).await;
        if let Some(message) = recovery {
            act(&mut state, message).await
        } else {
            restart(&mut state, &path).await
        }
        let e = &state.domains.ui.state.exploration;
        assert_eq!(
            serde_json::to_value(&e.pending().unwrap().command).unwrap(),
            original
        );
        assert!(e.pending().unwrap().rejection.is_none());
        assert!(e.journal.as_ref().unwrap().rejected_commands.is_empty());
        assert!(!e.can_edit());
        assert!(api.refinement_requests().is_empty());
        assert_eq!(api.discovery_requests().len(), 1);
    }
}

#[tokio::test]
async fn definitive_submission_rejection_requires_absence_and_preserves_accepted_operation()
 {
    for status in [400, 422] {
        for accepted in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (mut state, api) =
                fixture(&dir.path().join("rejected.json")).await;
            let parent = start(&mut state, &api).await;
            act(&mut state, Message::Refine(None)).await;
            act(
                &mut state,
                Message::Instruction("A more substantial dramatic role".into()),
            )
            .await;
            api.set_discovery_submission_error(Some(status));
            let task = update_task(&mut state, Message::SubmitRefinement);
            let Command::Refine(request) = state
                .domains
                .ui
                .state
                .exploration
                .pending()
                .unwrap()
                .command
                .clone()
            else {
                panic!()
            };
            if accepted {
                let mut child_request =
                    parent.record.proposal.as_ref().unwrap().request.clone();
                child_request.request_id = request.request_id;
                let mut child = operation(&state, child_request, &ids()[..3]);
                child.refinement = Some(request.clone());
                api.set_reviewed_operation(child);
            }
            drain(&mut state, task).await;
            let e = &state.domains.ui.state.exploration;
            assert!(e.pending().is_none());
            assert_eq!(
                e.journal.as_ref().unwrap().rejected_commands.len(),
                usize::from(!accepted)
            );
            assert_eq!(e.preview.is_some(), accepted);
            assert_eq!(
                e.current.as_ref().unwrap().request_id,
                parent.request_id
            );
            assert_eq!(api.refinement_requests().len(), 1);
            assert!(api.reviewed_reads().contains(&request.request_id));
        }
    }
}

#[tokio::test]
async fn unknown_submission_and_plain_read_404_remain_pending_without_replay() {
    for status in [None, Some(500), Some(503)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ambiguous.json");
        let (mut state, api) = fixture(&path).await;
        state.domains.search.state.query =
            "roles with dramatic substance".into();
        api.set_discovery_submission_error(status);
        act(&mut state, Message::Start).await;
        let command = serde_json::to_value(
            &state
                .domains
                .ui
                .state
                .exploration
                .pending()
                .unwrap()
                .command,
        )
        .unwrap();
        restart(&mut state, &path).await;
        act(&mut state, Message::CheckStatus).await;
        let e = &state.domains.ui.state.exploration;
        assert_eq!(
            serde_json::to_value(&e.pending().unwrap().command).unwrap(),
            command
        );
        assert!(e.pending().unwrap().rejection.is_none());
        assert!(e.journal.as_ref().unwrap().rejected_commands.is_empty());
        assert_eq!(
            api.discovery_requests().len(),
            1,
            "readback never retries inference"
        );
    }
}

#[tokio::test]
async fn rejection_witness_survives_unavailable_readback_then_recovers_without_post()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("witness.json");
    let (mut state, api) = fixture(&path).await;
    state.domains.search.state.query = "dramatic roles".into();
    api.set_discovery_submission_error(Some(400));
    api.set_discovery_read_error(Some(503));
    act(&mut state, Message::Start).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .pending()
            .unwrap()
            .rejection
            .as_ref()
            .unwrap()
            .status,
        Some(400)
    );
    restart(&mut state, &path).await;
    assert!(state.domains.ui.state.exploration.pending().is_some());
    api.set_discovery_read_error(None);
    act(&mut state, Message::CheckStatus).await;
    assert!(state.domains.ui.state.exploration.pending().is_none());
    assert_eq!(api.discovery_requests().len(), 1);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .rejected_commands
            .len(),
        1
    );
}

#[tokio::test]
async fn archive_failure_and_authority_change_never_unlock_rejected_pending() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.json");
    let (mut state, api) = fixture(&path).await;
    let parent = start(&mut state, &api).await;
    let pending = Pending {
        command: continue_command(&parent),
        cancel_requested: false,
        rejection: None,
    };
    state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_mut()
        .unwrap()
        .pending = Some(pending.clone());
    let task = persist(&state);
    drain(&mut state, task).await;
    let original_disk = std::fs::read(&path).unwrap();
    let obstruction = dir.path().join("regular-file");
    std::fs::write(&obstruction, b"preserve").unwrap();
    state.domains.ui.state.exploration.store =
        Some(Store::at(obstruction.join("cannot-write.json")));
    act(&mut state, Message::CheckStatus).await;
    assert!(state.domains.ui.state.exploration.pending().is_some());
    assert!(!state.domains.ui.state.exploration.can_edit());
    assert_eq!(std::fs::read(&path).unwrap(), original_disk);
    let (_, grant) = authority(&state).unwrap();
    let mut changed = state.content_access.clone().unwrap();
    changed.policy_revision += 1;
    api.set_content_access_snapshot(Some(changed));
    let local = invalid_continuation(Some(&parent), &pending.command);
    assert!(
        network::read_pending(&state.api_service, &pending, &grant, local)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), original_disk);
    assert!(api.refinement_requests().is_empty());
}

#[tokio::test]
async fn eligible_partial_continue_keeps_empty_instruction_and_exact_parent_binding()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("partial.json")).await;
    let mut parent = start(&mut state, &api).await;
    let proposal = parent.record.proposal.as_mut().unwrap();
    proposal.request.pipeline = Some(DiscoveryPipelineOptions::default());
    parent.rule.pipeline = proposal.request.pipeline.clone();
    let plan = DiscoveryQueryPlan {
        version: 1,
        logic: None,
        explicit_filters: proposal.request.filters.clone(),
        hard_filters: proposal.request.filters.clone(),
        semantic_criteria: vec![DiscoverySemanticCriterion {
            id: "substance".into(),
            question: "Is the acting substantially dramatic?".into(),
            scope: "Requested actor's role".into(),
            positive_criteria: vec!["Substantial dramatic role".into()],
            ..Default::default()
        }],
        assumptions: vec![],
        recognized_clauses: vec![],
        conflicts: vec![],
    };
    proposal.evaluation = Some(DiscoveryEvaluationSnapshot {
        version: 1,
        revision: "current-partial".into(),
        query_plan_revision:
            ferrex_core::application::lab_selection::canonical_hash(&plan)
                .unwrap(),
        evaluated_count: 24,
        classified_count: 12,
        inspected_count: 3,
        complete: false,
        partial_reason: Some("Processing bound reached".into()),
    });
    proposal.query_plan = Some(plan);
    state.domains.ui.state.exploration.current = Some(parent.clone());
    assert!(state.domains.ui.state.exploration.can_continue());
    let task = update_task(&mut state, Message::Continue);
    let Command::Refine(request) = state
        .domains
        .ui
        .state
        .exploration
        .pending()
        .unwrap()
        .command
        .clone()
    else {
        panic!()
    };
    assert!(request.continue_evaluation);
    assert!(request.steering.instruction.is_empty());
    assert_eq!(request.base_proposal_id, parent.record.proposal_id);
    assert_eq!(
        request.base_revision,
        parent.proposal_revision.clone().unwrap()
    );
    assert!(request.reviewed_media_ids.is_none());
    drain(&mut state, task).await;
    assert_eq!(
        api.refinement_requests().len(),
        1,
        "valid Continue reaches the API"
    );
    assert!(
        state.domains.ui.state.exploration.pending().is_some(),
        "unknown acknowledgement remains pending"
    );
}

#[tokio::test]
async fn capability_refresh_selects_new_super_default_preserves_legacy_and_never_falls_back()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("old-models.json")).await;
    let path = dir.path().join("fresh-models.json");
    api.set_discovery_capabilities_error(true);
    clear(&mut state);
    let (scope, grant) = authority(&state).unwrap();
    let task =
        restore_from_store(&mut state, scope, grant, Store::at(path.clone()));
    drain(&mut state, task).await;
    assert!(
        !state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .pipeline_selected
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .capabilities_error
            .is_some()
    );
    state.domains.search.state.query = "requested acting roles".into();
    act(&mut state, Message::Start).await;
    assert!(
        api.discovery_requests().is_empty(),
        "unavailable defaults never become legacy implicitly"
    );
    api.set_discovery_capabilities_error(false);
    api.set_discovery_pipeline_capabilities(capabilities());
    act(&mut state, Message::RefreshModels).await;
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .capabilities_error
            .is_none()
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .pipeline
            .is_some()
    );
    act(&mut state, Message::Pipeline(0)).await;
    restart(&mut state, &path).await;
    act(&mut state, Message::RefreshModels).await;
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .pipeline
            .is_none(),
        "saved explicit Legacy remains unchanged"
    );
    act(&mut state, Message::Pipeline(1)).await;
    act(&mut state, Message::Start).await;
    let submitted = api.discovery_requests();
    assert_eq!(submitted.len(), 1);
    let options = submitted[0].pipeline.as_ref().unwrap();
    assert_eq!(options.planner_profile, DiscoveryPipelineProfile::Super);
    assert_eq!(options.selector_profile, DiscoveryPipelineProfile::Super);
    assert!(
        submitted[0].filters.media_kinds.is_empty(),
        "actor requests remain broad"
    );
    assert!(
        api.discovery_comparison_requests().is_empty(),
        "choosing Super never invokes Luna comparison"
    );
}
