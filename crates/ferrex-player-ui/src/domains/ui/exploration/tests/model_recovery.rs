use super::*;

pub(super) fn capabilities() -> DiscoveryPipelineCapabilities {
    DiscoveryPipelineCapabilities {
        plan_edit_v1: false,
        version: 2,
        enabled: true,
        profiles: vec![
            DiscoveryPipelineProfile::Super,
            DiscoveryPipelineProfile::Hosted,
        ],
        classifier_available: true,
        max_evaluated_candidates: 100_000,
        max_requested_count: 10_000,
    }
}

pub(super) async fn hosted_only(state: &mut State, api: &TestApiService) {
    let mut caps = capabilities();
    caps.profiles = vec![DiscoveryPipelineProfile::Hosted];
    api.set_discovery_pipeline_capabilities(caps);
    api.set_discovery_profiles(vec![DiscoveryProviderProfile {
        id: "luna".into(),
        model: LUNA_COMPARISON_MODEL.into(),
        is_default: true,
    }]);
    act(state, Message::RefreshModels).await;
}

#[tokio::test]
async fn hosted_only_generation_and_continue_keep_the_supported_parent_without_same_model_comparison()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("luna-primary.json")).await;
    hosted_only(&mut state, &api).await;
    api.set_discovery_profiles(vec![DiscoveryProviderProfile {
        id: "luna".into(),
        model: "inception/mercury-3".into(),
        is_default: true,
    }]);
    act(&mut state, Message::RefreshModels).await;
    let mut parent = start(&mut state, &api).await;
    assert_eq!(api.discovery_requests().len(), 1);
    let submitted = &api.discovery_requests()[0];
    assert_eq!(
        submitted.pipeline.planner_profile,
        DiscoveryPipelineProfile::Hosted
    );
    assert_eq!(
        submitted.pipeline.selector_profile,
        DiscoveryPipelineProfile::Hosted
    );
    assert_eq!(
        parent.rule.pipeline.planner_profile,
        DiscoveryPipelineProfile::Hosted
    );
    let proposal = parent.record.proposal.as_mut().unwrap();
    proposal.model = "inception/mercury-3".into();
    proposal.evaluation = Some(DiscoveryEvaluationSnapshot {
        version: 2,
        revision: "luna-partial".into(),
        query_plan_revision:
            ferrex_core::application::lab_selection::canonical_hash(
                proposal.query_plan.as_ref().unwrap(),
            )
            .unwrap(),
        evaluated_count: 24,
        classified_count: 12,
        inspected_count: 3,
        complete: false,
        partial_reason: Some("Processing bound reached".into()),
    });
    state.domains.ui.state.exploration.current = Some(parent.clone());
    api.set_reviewed_operation(parent.clone());
    assert!(state.domains.ui.state.exploration.can_continue());
    act(&mut state, Message::CompareHosted).await;
    assert!(api.discovery_comparison_requests().is_empty());
    assert!(state.domains.ui.state.exploration.pending().is_none());
    act(&mut state, Message::Keep(ids()[0])).await;
    act(&mut state, Message::Exclude(ids()[1])).await;
    act(&mut state, Message::Continue).await;
    let calls = api.refinement_requests();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].continue_evaluation);
    assert!(calls[0].steering.instruction.is_empty());
    assert_eq!(calls[0].base_proposal_id, parent.record.proposal_id);
    assert_eq!(
        Some(&calls[0].base_revision),
        parent.proposal_revision.as_ref()
    );
    assert_eq!(calls[0].keep_media_ids, vec![ids()[0]]);
    assert_eq!(calls[0].exclude_media_ids, vec![ids()[1]]);
    assert_eq!(
        serde_json::to_value(
            state.domains.ui.state.exploration.current.as_ref().unwrap()
        )
        .unwrap(),
        serde_json::to_value(&parent).unwrap()
    );
}

pub(super) fn continue_command(parent: &DiscoveryOperation) -> Command {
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
        rejection: Some(RejectionWitness {
            status: Some(400),
            reason: "Definitive rejected submission".into(),
        }),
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
    ferrex_player_api::testing::stubs::api::edit_receipt(&mut changed, |a| {
        a.policy_revision += 1
    });
    api.set_content_access_snapshot(Some(changed.snapshot().clone()));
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
    proposal.request.pipeline = DiscoveryPipelineOptions::default();
    parent.rule.pipeline = proposal.request.pipeline.clone();
    let plan = DiscoveryQueryPlan {
        version: 4,
        logic: None,
        explicit_filters: proposal.request.filters.clone(),
        hard_filters: proposal.request.filters.clone(),
        semantic_criteria: vec![DiscoverySemanticCriterion {
            research_recipe: Some(DiscoveryResearchRecipe {
                kind: Some(DiscoveryResearchKind::Interpretive),
                version: 2,
                question: "Does exact-work evidence support the criterion?"
                    .into(),
                required_evidence: vec!["Relevant work evidence".into()],
                scope: "this exact work".into(),
                shared_targets: vec![],
                requires_external_evidence: false,
                obvious_gap_fields: vec![],
            }),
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
        version: 2,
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
async fn capability_refresh_respects_the_advertised_default_and_never_submits_while_unavailable()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("models.json")).await;
    api.set_discovery_capabilities_error(true);
    act(&mut state, Message::RefreshModels).await;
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
    assert!(api.discovery_requests().is_empty());
    api.set_discovery_capabilities_error(false);
    let mut current = capabilities();
    current.version = 3;
    api.set_discovery_pipeline_capabilities(current);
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
    act(&mut state, Message::DiscoverPrimary).await;
    act(&mut state, Message::Start).await;
    let submitted = api.discovery_requests();
    assert_eq!(submitted.len(), 1);
    assert_eq!(
        submitted[0].pipeline.planner_profile,
        DiscoveryPipelineProfile::Super
    );
    assert_eq!(
        submitted[0].pipeline.selector_profile,
        DiscoveryPipelineProfile::Super
    );
    assert!(
        submitted[0].filters.media_kinds.is_empty(),
        "actor requests remain broad"
    );
    assert!(api.discovery_comparison_requests().is_empty());
}

#[test]
fn current_and_historical_capabilities_preserve_profile_and_classifier_fences()
{
    let options = DiscoveryPipelineOptions::default();
    for version in [1, 2, 3] {
        let mut caps = capabilities();
        caps.version = version;
        assert!(
            pipeline_supported(&options, &caps),
            "supported capability version {version}"
        );
        caps.enabled = false;
        assert!(!pipeline_supported(&options, &caps));
        caps.enabled = true;
        caps.profiles.clear();
        assert!(!pipeline_supported(&options, &caps));
        caps.profiles = capabilities().profiles;
        caps.classifier_available = false;
        let mut classified = options.clone();
        classified.classifier_enabled = true;
        assert!(!pipeline_supported(&classified, &caps));
    }
    let mut future = capabilities();
    future.version = 99;
    assert!(!pipeline_supported(&options, &future));
}
