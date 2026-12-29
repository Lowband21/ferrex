use super::*;

fn stopped(
    mut operation: DiscoveryOperation,
    kind: Option<DiscoveryFailureKind>,
) -> DiscoveryOperation {
    operation.rule = DiscoveryRule::from_request(
        &operation.record.proposal.as_ref().unwrap().request,
    );
    operation.record.status = ProposalStatus::Failed;
    operation.record.proposal = None;
    operation.proposal_revision = None;
    operation.record.error = Some(
        "Invalid media file: partial or filtered model output was discarded"
            .into(),
    );
    operation.record.failure = kind.map(|kind| {
        let failure = DiscoveryFailure::new(
            kind,
            DiscoveryFailureStage::Planning,
            kind != DiscoveryFailureKind::ContentFilter,
            DiscoveryFailureDetails {
                max_output_tokens: Some(8192),
                attempts: Some(2),
                ..Default::default()
            },
        );
        if kind == DiscoveryFailureKind::ProviderOutput {
            let mut failure =
                failure.with_reason(DiscoveryFailureReason::ClauseMappings);
            failure.details.validation_repairs = Some(2);
            failure.details.model_dispatches = Some(8);
            failure.details.missing_clause_mappings = Some(1);
            failure
        } else {
            failure
        }
    });
    operation
}

pub(super) async fn failed_discover(
    state: &mut State,
    api: &TestApiService,
    kind: Option<DiscoveryFailureKind>,
) -> DiscoveryRequest {
    state.domains.search.state.query =
        "substantial dramatic acting roles".into();
    state.domains.search.state.filters.genres = vec!["Drama".into()];
    act(state, Message::RequestedCount("25".into())).await;
    let task = update_task(state, Message::Start);
    let Command::Discover(request) = state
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
    api.set_reviewed_operation(stopped(
        operation(state, request.clone(), &[]),
        kind,
    ));
    drain(state, task).await;
    assert!(state.domains.ui.state.exploration.pending().is_none());
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .failed_attempt()
            .unwrap()
            .command
            .id(),
        request.request_id
    );
    request
}

fn same_payload_except_id(
    original: &impl serde::Serialize,
    retry: &impl serde::Serialize,
) {
    let first = serde_json::to_value(original).unwrap();
    let mut next = serde_json::to_value(retry).unwrap();
    assert_ne!(next["request_id"], first["request_id"]);
    next["request_id"] = first["request_id"].clone();
    assert_eq!(next, first);
}

#[tokio::test]
async fn stopped_super_explicitly_uses_a_fresh_luna_request_without_changing_history_or_decisions()
 {
    for fresh_capability_changed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("super-to-luna.json");
        let (mut state, api) = fixture(&path).await;
        let parent = start(&mut state, &api).await;
        let journal =
            state.domains.ui.state.exploration.journal.as_mut().unwrap();
        journal.keeps = vec![ids()[0]];
        journal.excluded = vec![ids()[1]];
        journal.additions = vec![ids()[3]];
        journal.draft = Some(RefinementDraft {
            target: DiscoveryRefinementTarget::Results,
            scope: DiscoveryRefinementScope::Remaining,
            instruction: "Preserve these reviewed decisions".into(),
        });
        journal.save = Some(SaveDraft {
            title: "Reviewed collection".into(),
            reviewed: vec![ids()[0], ids()[2], ids()[3]],
            pinned: vec![ids()[0]],
            automatic: false,
            interval_minutes: 120,
        });
        journal.pipeline.classifier_enabled = false;
        journal.pipeline.max_evaluated_candidates = 73;
        let original = failed_discover(
            &mut state,
            &api,
            Some(DiscoveryFailureKind::ProviderOutput),
        )
        .await;
        assert_eq!(
            original.pipeline.selector_profile,
            DiscoveryPipelineProfile::Super
        );
        let original_operation = state
            .domains
            .ui
            .state
            .exploration
            .failed_operation
            .clone()
            .unwrap();
        model_recovery::hosted_only(&mut state, &api).await;
        let e = &state.domains.ui.state.exploration;
        assert!(
            !e.failed_retry_available(),
            "The old Super command cannot be replayed on a Luna-only server"
        );
        assert!(e.failed_primary_retry_available());
        let decisions = e.failed_binding().unwrap();
        let historical_command =
            serde_json::to_value(&e.failed_attempt().unwrap().command).unwrap();
        let disk_before = std::fs::read(&path).unwrap();
        if fresh_capability_changed {
            let mut changed = model_recovery::capabilities();
            changed.profiles = vec![DiscoveryPipelineProfile::Super];
            api.set_discovery_pipeline_capabilities(changed);
        }
        let calls_before = api.discovery_requests().len();
        act(&mut state, Message::RetryFailedWithPrimary).await;
        if fresh_capability_changed {
            assert_eq!(
                api.discovery_requests().len(),
                calls_before,
                "Fresh capabilities fence the new model before POST"
            );
            assert_eq!(std::fs::read(&path).unwrap(), disk_before);
            assert_eq!(
                serde_json::to_value(
                    &state
                        .domains
                        .ui
                        .state
                        .exploration
                        .failed_attempt()
                        .unwrap()
                        .command
                )
                .unwrap(),
                historical_command
            );
            continue;
        }
        let calls = api.discovery_requests();
        assert_eq!(calls.len(), calls_before + 1);
        let fresh = calls.last().unwrap();
        assert_ne!(fresh.request_id, original.request_id);
        assert_eq!(
            fresh.pipeline.planner_profile,
            DiscoveryPipelineProfile::Hosted
        );
        assert_eq!(
            fresh.pipeline.selector_profile,
            DiscoveryPipelineProfile::Hosted
        );
        let mut comparable = fresh.clone();
        comparable.request_id = original.request_id;
        comparable.pipeline.planner_profile = original.pipeline.planner_profile;
        comparable.pipeline.selector_profile =
            original.pipeline.selector_profile;
        assert_eq!(
            serde_json::to_value(comparable).unwrap(),
            serde_json::to_value(&original).unwrap(),
            "Only the explicit new identity and model profiles change"
        );
        let e = &state.domains.ui.state.exploration;
        assert_eq!(e.failed_binding().unwrap(), decisions);
        assert_eq!(
            serde_json::to_value(e.current.as_ref().unwrap()).unwrap(),
            serde_json::to_value(&parent).unwrap()
        );
        assert_eq!(state.domains.search.state.query, original.prompt);
        assert_eq!(
            serde_json::to_value(
                state
                    .api_service
                    .read_discovery_operation(original.request_id)
                    .await
                    .unwrap()
            )
            .unwrap(),
            serde_json::to_value(original_operation).unwrap()
        );
        let pending = e.pending().unwrap().command.clone();
        assert_eq!(pending.id(), fresh.request_id);
        let disk: Journal =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(disk.pending.unwrap().command).unwrap(),
            serde_json::to_value(pending).unwrap(),
            "The new Luna request is durable before submission"
        );
    }
}

#[tokio::test]
async fn terminal_failure_survives_restart_and_explicit_retry_uses_fresh_identity_while_ambiguous_replay_does_not()
 {
    for kind in [
        None,
        Some(DiscoveryFailureKind::OutputLimit),
        Some(DiscoveryFailureKind::ProviderOutput),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("failed.json");
        let (mut state, api) = fixture(&path).await;
        let original = failed_discover(&mut state, &api, kind).await;
        assert!(
            view::stopped(&state, &ferrex_player_kit::Kit::new(1.0)).is_some()
        );
        restart(&mut state, &path).await;
        assert_eq!(api.discovery_requests().len(), 1, "restore is GET-only");
        assert!(api.reviewed_reads().contains(&original.request_id));
        assert!(state.domains.ui.state.exploration.current.is_none());
        assert_eq!(state.domains.search.state.query, original.prompt);
        if kind == Some(DiscoveryFailureKind::ProviderOutput) {
            let failure = state
                .domains
                .ui
                .state
                .exploration
                .failed_operation
                .as_ref()
                .unwrap()
                .record
                .failure
                .as_ref()
                .unwrap();
            assert_eq!(failure.kind, DiscoveryFailureKind::ProviderOutput);
            assert_eq!(failure.stage, DiscoveryFailureStage::Planning);
            assert_eq!(
                failure.reason,
                Some(DiscoveryFailureReason::ClauseMappings)
            );
            assert!(failure.retryable);
            assert_eq!(failure.details.validation_repairs, Some(2));
            assert_eq!(failure.details.model_dispatches, Some(8));
            assert_eq!(failure.details.missing_clause_mappings, Some(1));
        }
        assert!(state.domains.ui.state.exploration.failed_retry_available());
        assert!(
            view::stopped(&state, &ferrex_player_kit::Kit::new(1.0)).is_some()
        );
        state.domains.search.state.query =
            "a different search entered later".into();
        act(&mut state, Message::RetryFailed).await;
        let calls = api.discovery_requests();
        assert_eq!(calls.len(), 2);
        same_payload_except_id(&original, &calls[1]);
        assert_eq!(
            state.domains.search.state.query, original.prompt,
            "the displayed query identifies the retried request"
        );
        let pending = serde_json::to_value(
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
        assert_eq!(api.discovery_requests().len(), 2);
        assert_eq!(
            serde_json::to_value(
                &state
                    .domains
                    .ui
                    .state
                    .exploration
                    .pending()
                    .unwrap()
                    .command
            )
            .unwrap(),
            pending
        );
        act(&mut state, Message::Retry).await;
        let calls = api.discovery_requests();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            serde_json::to_value(&calls[1]).unwrap(),
            serde_json::to_value(&calls[2]).unwrap(),
            "uncertain acknowledgment replays the exact same new request"
        );
    }
}

#[tokio::test]
async fn filtered_failure_requires_edited_prompt_and_preserves_original_settings_across_restart()
 {
    {
        let kind = DiscoveryFailureKind::ContentFilter;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("filtered.json");
        let (mut state, api) = fixture(&path).await;
        let original = failed_discover(&mut state, &api, Some(kind)).await;
        assert!(!state.domains.ui.state.exploration.failed_retry_available());
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(646., 369.),
            view::stopped(&state, &ferrex_player_kit::Kit::new(1.0)).unwrap(),
        );
        assert!(
            ui.find(iced_test::selector::id("exploration-retry-failed"))
                .is_err()
        );
        ui.click(iced_test::selector::id("exploration-edit-failed"))
            .unwrap();
        assert_eq!(
            ui.into_messages()
                .filter(|message| matches!(
                    message,
                    DomainMessage::Ui(UiMessage::Exploration(
                        Message::EditFailed
                    ))
                ))
                .count(),
            1
        );
        act(&mut state, Message::RetryFailed).await;
        assert_eq!(api.discovery_requests().len(), 1);
        act(&mut state, Message::EditFailed).await;
        act(&mut state, Message::SubmitEditedFailed).await;
        assert_eq!(
            api.discovery_requests().len(),
            1,
            "opening an editor does not bypass filtering"
        );
        act(
            &mut state,
            Message::FailedPrompt("A thoughtful character drama".into()),
        )
        .await;
        restart(&mut state, &path).await;
        assert_eq!(api.discovery_requests().len(), 1);
        let failure = state
            .domains
            .ui
            .state
            .exploration
            .failed_operation
            .as_ref()
            .unwrap()
            .record
            .failure
            .as_ref()
            .unwrap();
        assert_eq!(failure.kind, kind);
        assert_eq!(
            state
                .domains
                .ui
                .state
                .exploration
                .failed_attempt()
                .unwrap()
                .edited_prompt
                .as_deref(),
            Some("A thoughtful character drama")
        );
        act(&mut state, Message::SubmitEditedFailed).await;
        let calls = api.discovery_requests();
        assert_eq!(calls.len(), 2);
        let mut expected = original;
        expected.prompt = "A thoughtful character drama".into();
        same_payload_except_id(&expected, &calls[1]);
    }
}

#[tokio::test]
async fn failed_refinement_preserves_parent_manual_decisions_and_draft_and_rejects_changed_decisions()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("refinement.json");
    let (mut state, api) = fixture(&path).await;
    let parent = start(&mut state, &api).await;
    let page = considered_page(&parent, 0, 1, None);
    let addition = page.items[0].media_id;
    api.set_discovery_considered_page(
        parent.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        page,
    );
    act(&mut state, Message::BrowseConsidered(None)).await;
    act(&mut state, Message::AddConsidered(addition)).await;
    act(&mut state, Message::Keep(ids()[0])).await;
    act(&mut state, Message::Exclude(ids()[1])).await;
    act(&mut state, Message::Refine(None)).await;
    act(
        &mut state,
        Message::Instruction("More reflective dramatic roles".into()),
    )
    .await;
    let before = state.domains.ui.state.exploration.failed_binding().unwrap();
    let parent_bytes = serde_json::to_vec(&parent).unwrap();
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
    assert!(request.keep_media_ids.contains(&addition));
    let mut source = parent.record.proposal.as_ref().unwrap().request.clone();
    source.request_id = request.request_id;
    let mut failed = stopped(
        operation(&state, source, &[]),
        Some(DiscoveryFailureKind::OutputLimit),
    );
    failed.refinement = Some(request.clone());
    api.set_reviewed_operation(failed.clone());
    drain(&mut state, task).await;
    assert_eq!(
        state.domains.ui.state.exploration.failed_binding().unwrap(),
        before
    );
    assert_eq!(
        serde_json::to_vec(
            state.domains.ui.state.exploration.current.as_ref().unwrap()
        )
        .unwrap(),
        parent_bytes
    );
    restart(&mut state, &path).await;
    assert_eq!(api.refinement_requests().len(), 1);
    assert_eq!(
        state.domains.ui.state.exploration.failed_binding().unwrap(),
        before
    );
    assert!(state.domains.ui.state.exploration.failed_retry_available());
    assert!(state.domains.ui.state.exploration.failed_leads());
    act(&mut state, Message::Keep(ids()[2])).await;
    assert!(
        !state.domains.ui.state.exploration.failed_leads(),
        "the change that is still written has an action of its own"
    );
    act(&mut state, Message::RetryFailed).await;
    assert_eq!(
        api.refinement_requests().len(),
        1,
        "a fresh retry cannot silently omit a new Keep"
    );
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .failed_attempt()
            .is_some()
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .additions,
        vec![addition]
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
            .draft
            .as_ref()
            .unwrap()
            .instruction
            .contains("reflective")
    );
}

#[tokio::test]
async fn failed_comparison_preserves_parent_and_save_and_rejects_stale_parent_revision()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("comparison.json");
    let (mut state, api) = fixture(&path).await;
    let parent = start(&mut state, &api).await;
    api.set_discovery_profiles(vec![DiscoveryProviderProfile {
        id: "luna".into(),
        model: LUNA_COMPARISON_MODEL.into(),
        is_default: false,
    }]);
    act(&mut state, Message::RefreshModels).await;
    let task = update_task(&mut state, Message::CompareHosted);
    let Command::Compare(request) = state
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
    let mut source = parent.record.proposal.as_ref().unwrap().request.clone();
    source.request_id = request.request_id;
    let mut failed = stopped(
        operation(&state, source, &[]),
        Some(DiscoveryFailureKind::ProviderOutput),
    );
    failed.comparison = Some(DiscoveryComparisonResult {
        request: request.clone(),
        evidence_revision: "failed-comparison-packet".into(),
        requested_model: LUNA_COMPARISON_MODEL.into(),
        actual_model: None,
        elapsed_ms: None,
        accounted_tokens: 0,
        usage_known: false,
        provider_requests: 0,
    });
    api.set_reviewed_operation(failed);
    drain(&mut state, task).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .current
            .as_ref()
            .unwrap()
            .request_id,
        parent.request_id
    );
    assert!(state.domains.ui.state.exploration.failed_retry_available());
    let mut mismatched = state
        .domains
        .ui
        .state
        .exploration
        .failed_operation
        .clone()
        .unwrap();
    mismatched.comparison.as_mut().unwrap().request.profile =
        DiscoveryComparisonProfile::Local;
    api.set_reviewed_operation(mismatched);
    act(&mut state, Message::RetryFailed).await;
    assert_eq!(
        api.discovery_comparison_requests().len(),
        1,
        "the exact stored comparison context is required"
    );
    api.set_reviewed_operation(
        state
            .domains
            .ui
            .state
            .exploration
            .failed_operation
            .clone()
            .unwrap(),
    );
    act(&mut state, Message::ReviewSave).await;
    act(
        &mut state,
        Message::SaveTitle("Retained reviewed collection".into()),
    )
    .await;
    let save = serde_json::to_value(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .save
            .as_ref(),
    )
    .unwrap();
    act(&mut state, Message::RetryFailed).await;
    assert_eq!(api.discovery_comparison_requests().len(), 1);
    assert_eq!(
        serde_json::to_value(
            state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_ref()
                .unwrap()
                .save
                .as_ref()
        )
        .unwrap(),
        save
    );
    act(&mut state, Message::CloseSave).await;
    let mut changed_parent = parent;
    changed_parent.proposal_revision =
        Some("changed-current-parent-revision".into());
    api.set_reviewed_operation(changed_parent);
    act(&mut state, Message::RetryFailed).await;
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .error
            .as_ref()
            .unwrap()
            .contains("results changed")
    );
    assert_eq!(api.discovery_comparison_requests().len(), 1);
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .failed_attempt()
            .is_some()
    );
}

#[tokio::test]
async fn failed_retry_rechecks_authority_operation_identity_and_model_availability_before_dispatch()
 {
    for change in [
        "authority",
        "run_identity",
        "filter",
        "count",
        "pins",
        "capability",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fenced.json");
        let (mut state, api) = fixture(&path).await;
        let original = failed_discover(
            &mut state,
            &api,
            Some(DiscoveryFailureKind::OutputLimit),
        )
        .await;
        let disk = std::fs::read(&path).unwrap();
        match change {
            "authority" => {
                let mut changed = state.content_access.clone().unwrap();
                ferrex_player_api::testing::stubs::api::edit_receipt(
                    &mut changed,
                    |a| a.policy_revision += 1,
                );
                api.set_content_access_snapshot(Some(
                    changed.snapshot().clone(),
                ));
            }
            "run_identity" => {
                let mut changed = state
                    .domains
                    .ui
                    .state
                    .exploration
                    .failed_operation
                    .clone()
                    .unwrap();
                changed.record.run_id = Uuid::new_v4();
                api.set_reviewed_operation(changed);
            }
            "capability" => {
                let mut changed = model_recovery::capabilities();
                changed.enabled = false;
                api.set_discovery_pipeline_capabilities(changed);
            }
            "filter" | "count" => {
                let mut changed = state
                    .domains
                    .ui
                    .state
                    .exploration
                    .failed_operation
                    .clone()
                    .unwrap();
                if change == "filter" {
                    changed.rule.filters.max_year = Some(1950);
                } else {
                    changed.rule.target_count += 1;
                }
                api.set_reviewed_operation(changed);
            }
            "pins" => {
                let Command::Discover(request) = &mut state
                    .domains
                    .ui
                    .state
                    .exploration
                    .journal
                    .as_mut()
                    .unwrap()
                    .failed_attempt
                    .as_mut()
                    .unwrap()
                    .command
                else {
                    panic!()
                };
                request.pinned_media_ids.push(ids()[0]);
            }
            _ => unreachable!(),
        }
        act(&mut state, Message::RetryFailed).await;
        assert_eq!(api.discovery_requests().len(), 1, "{change}");
        assert_eq!(std::fs::read(&path).unwrap(), disk);
        assert_eq!(
            state
                .domains
                .ui
                .state
                .exploration
                .failed_attempt()
                .unwrap()
                .command
                .id(),
            original.request_id
        );
        assert!(state.domains.ui.state.exploration.error.is_some());
    }
}

#[tokio::test]
async fn terminal_failure_and_fresh_retry_never_cross_a_failed_storage_commit()
{
    for before_terminal in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("durable.json");
        let (mut state, api) = fixture(&path).await;
        let obstruction = dir.path().join("regular-file");
        std::fs::write(&obstruction, b"preserve").unwrap();
        if before_terminal {
            state.domains.search.state.query = "dramatic roles".into();
            let task = update_task(&mut state, Message::Start);
            let Command::Discover(request) = state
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
            api.set_reviewed_operation(stopped(
                operation(&state, request.clone(), &[]),
                Some(DiscoveryFailureKind::OutputLimit),
            ));
            let messages = outputs(task).await;
            let disk = std::fs::read(&path).unwrap();
            state.domains.ui.state.exploration.store =
                Some(Store::at(obstruction.join("cannot-write.json")));
            for message in messages {
                let task = crate::update::update(&mut state, message);
                drain(&mut state, task).await;
            }
            assert_eq!(
                state
                    .domains
                    .ui
                    .state
                    .exploration
                    .pending()
                    .unwrap()
                    .command
                    .id(),
                request.request_id
            );
            assert!(
                state
                    .domains
                    .ui
                    .state
                    .exploration
                    .failed_attempt()
                    .is_none()
            );
            assert_eq!(std::fs::read(&path).unwrap(), disk);
            act(&mut state, Message::RetryFailed).await;
        } else {
            failed_discover(
                &mut state,
                &api,
                Some(DiscoveryFailureKind::OutputLimit),
            )
            .await;
            let disk = std::fs::read(&path).unwrap();
            state.domains.ui.state.exploration.store =
                Some(Store::at(obstruction.join("cannot-write.json")));
            act(&mut state, Message::RetryFailed).await;
            assert!(state.domains.ui.state.exploration.pending().is_some());
            assert_eq!(std::fs::read(&path).unwrap(), disk);
        }
        assert_eq!(
            api.discovery_requests().len(),
            1,
            "storage failure never submits a new request"
        );
    }
}

#[tokio::test]
async fn input_failed_prompt_keeps_overlength_draft_and_validates_before_retry()
{
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input-failed-prompt.json");
    let (mut state, api) = fixture(&path).await;
    failed_discover(
        &mut state,
        &api,
        Some(DiscoveryFailureKind::ContentFilter),
    )
    .await;
    act(&mut state, Message::EditFailed).await;
    let prompt = "x".repeat(2049);
    act(&mut state, Message::FailedPrompt(prompt.clone())).await;
    restart(&mut state, &path).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .failed_attempt()
            .unwrap()
            .edited_prompt
            .as_ref(),
        Some(&prompt)
    );
    act(&mut state, Message::SubmitEditedFailed).await;
    assert_eq!(api.discovery_requests().len(), 1);
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .error
            .as_ref()
            .unwrap()
            .contains("2048")
    );
}
