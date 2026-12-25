use super::*;

fn evaluated(operation: &mut DiscoveryOperation) {
    let plan_revision =
        ferrex_core::application::lab_selection::canonical_hash(
            operation
                .record
                .proposal
                .as_ref()
                .unwrap()
                .query_plan
                .as_ref()
                .unwrap(),
        )
        .unwrap();
    operation.record.proposal.as_mut().unwrap().evaluation =
        Some(DiscoveryEvaluationSnapshot {
            version: 2,
            revision: "evaluation-fixture-v1".into(),
            query_plan_revision: plan_revision,
            evaluated_count: 45,
            classified_count: 44,
            inspected_count: 3,
            complete: true,
            partial_reason: None,
        });
}

#[tokio::test]
async fn completed_results_autoload_alternatives_without_changing_reviewed_membership()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inline.json");
    let (mut state, api) = fixture(&path).await;
    state.domains.search.state.query = "An evening of mysteries".into();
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
    let mut picks = ids();
    picks[1] = MediaID::Series(ferrex_model::SeriesID(Uuid::new_v4()));
    let mut op = operation(&state, request, &picks[..3]);
    evaluated(&mut op);
    let mut first = considered_page(&op, 0, 40, Some("next".into()));
    for item in &mut first.items {
        item.selected = true;
    }
    let mut second = considered_page(&op, 40, 5, None);
    // All five rows arrive from the frozen page. Only the final movie is an
    // addable alternative in the active movie tab.
    second.items[0].media_id = ids()[0];
    second.items[1].classified = false;
    second.items[2].selected = true;
    second.items[3].media_id =
        MediaID::Series(ferrex_model::SeriesID(Uuid::new_v4()));
    let added = second.items[4].media_id;
    for (cursor, page) in [(None, first), (Some("next".into()), second)] {
        api.set_discovery_considered_page(
            op.record.proposal_id,
            cursor,
            DiscoveryConsideredSort::Relevance,
            page,
        );
    }
    api.set_reviewed_operation(op.clone());
    drain(&mut state, task).await;
    let e = &state.domains.ui.state.exploration;
    assert_eq!(e.considered_results.len(), 2);
    assert!(
        e.considered_history.is_empty(),
        "an automatically skipped page is not a visible Previous destination"
    );
    assert!(e.journal.as_ref().unwrap().additions.is_empty());
    assert_eq!(current_ids(e), picks[..3]);
    use ferrex_player_search::types::SearchMediaTab;
    assert_eq!(e.alternative_count(SearchMediaTab::Movies), 1);
    assert_eq!(e.alternative_count(SearchMediaTab::Series), 1);
    let search = &mut state.domains.search.state;
    assert_eq!(search.visible_result_indices(), [0, 1, 2]);
    search.window_scroll_offset = 174.0;
    search.selected_index = Some(0);
    search.select_in_media_tab(false);
    assert_eq!(search.selected_index, Some(1));
    search.set_media_tab(SearchMediaTab::Series);
    assert_eq!(search.visible_result_indices(), [0, 1, 2]);
    assert_eq!(search.selected_index, Some(1));
    assert_eq!(search.window_scroll_offset, 174.0);
    search.set_media_tab(SearchMediaTab::Movies);
    assert_eq!(api.discovery_considered_requests().len(), 2);
    act(&mut state, Message::Resume).await;
    assert_eq!(
        api.discovery_considered_requests().len(),
        2,
        "Resume reuses the verified loaded page"
    );
    act(&mut state, Message::ReviewSave).await;
    assert_eq!(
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
            .unwrap()
            .reviewed,
        picks[..3]
    );
    act(&mut state, Message::AddConsideredPage).await;
    let expected: Vec<_> = picks[..3].iter().copied().chain([added]).collect();
    let journal = state.domains.ui.state.exploration.journal.as_mut().unwrap();
    assert_eq!(journal.additions, [added]);
    assert_eq!(journal.save.as_ref().unwrap().reviewed, expected);
    journal.considered_open = false; // Historical closed-drawer preference is no longer a visibility gate.
    let task = persist(&mut state);
    drain(&mut state, task).await;
    restart(&mut state, &path).await;
    assert_eq!(api.discovery_considered_requests().len(), 3);
    assert_eq!(
        state.domains.ui.state.exploration.considered_results.len(),
        2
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
            .save
            .as_ref()
            .unwrap()
            .reviewed,
        expected
    );
    assert_eq!(api.discovery_requests().len(), 1);
    assert!(api.refinement_requests().is_empty());
    assert!(api.live_create_requests().is_empty());
}

#[tokio::test]
async fn completed_refine_preview_loads_its_own_alternatives_before_apply() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("preview.json")).await;
    let mut parent = start(&mut state, &api).await;
    evaluated(&mut parent);
    api.set_reviewed_operation(parent.clone());
    state.domains.ui.state.exploration.current = Some(parent.clone());
    api.set_discovery_considered_page(
        parent.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        considered_page(&parent, 0, 2, None),
    );
    // start() already loaded its empty baseline page. Reload through the real
    // sort action after installing this fixture's evaluated alternatives.
    act(
        &mut state,
        Message::ConsideredSort(DiscoveryConsideredSort::Relevance),
    )
    .await;
    assert!(view::considered(&state, 1.0).is_some());
    let parent_group = state
        .domains
        .ui
        .state
        .exploration
        .displayed_considered_results()[0]
        .1
        .group_id
        .clone();
    let journal_before = serde_json::to_vec(
        state.domains.ui.state.exploration.journal.as_ref().unwrap(),
    )
    .unwrap();
    let _ = crate::domains::search::update::update(
        &mut state,
        crate::domains::search::SearchMessage::ToggleExplanation(
            parent_group.clone(),
        ),
    );
    assert_eq!(
        state.domains.search.state.explanation_id.as_ref(),
        Some(&parent_group)
    );
    assert_eq!(
        serde_json::to_vec(
            state.domains.ui.state.exploration.journal.as_ref().unwrap()
        )
        .unwrap(),
        journal_before,
        "Why must not add a viewed alternative or alter reviewed decisions"
    );
    let mut child = parent.clone();
    // A delayed edit from another result must not create a draft here.
    act(
        &mut state,
        Message::FollowUp {
            request_id: Uuid::new_v4(),
            instruction: "Discard this edit".into(),
        },
    )
    .await;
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
            .is_none()
    );
    act(
        &mut state,
        Message::FollowUp {
            request_id: parent.request_id,
            instruction: "More mysterious".into(),
        },
    )
    .await;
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
    assert_eq!(request.base_proposal_id, parent.record.proposal_id);
    assert_eq!(request.steering.instruction, "More mysterious");
    assert!(!request.continue_evaluation);
    child.request_id = request.request_id;
    child.record.proposal.as_mut().unwrap().request.request_id =
        request.request_id;
    child.record.proposal_id = Uuid::new_v4();
    child.record.proposal.as_mut().unwrap().id = child.record.proposal_id;
    child.proposal_revision = Some("accepted-child".into());
    let page = considered_page(&child, 20, 2, None);
    let new_ids: Vec<_> = page.items.iter().map(|item| item.media_id).collect();
    api.set_discovery_considered_page(
        child.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        page,
    );
    api.set_reviewed_operation(child.clone());
    drain(&mut state, task).await;
    assert!(view::considered(&state, 1.0).is_some());
    assert!(
        state.domains.search.state.explanation_id.is_none(),
        "a child does not inherit an open parent explanation"
    );
    let _ = crate::domains::search::update::update(
        &mut state,
        crate::domains::search::SearchMessage::ToggleExplanation(parent_group),
    );
    assert!(
        state.domains.search.state.explanation_id.is_none(),
        "an undisplayed parent card is not an explanation target"
    );
    let child_group = state
        .domains
        .ui
        .state
        .exploration
        .displayed_considered_results()[0]
        .1
        .group_id
        .clone();
    let _ = crate::domains::search::update::update(
        &mut state,
        crate::domains::search::SearchMessage::ToggleExplanation(
            child_group.clone(),
        ),
    );
    assert_eq!(
        state.domains.search.state.explanation_id.as_ref(),
        Some(&child_group)
    );
    assert_eq!(
        serde_json::to_vec(
            state.domains.ui.state.exploration.preview.as_ref().unwrap()
        )
        .unwrap(),
        serde_json::to_vec(&child).unwrap()
    );
    assert_eq!(api.discovery_considered_requests().len(), 3);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .displayed_considered_results()
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        new_ids
    );
    assert_eq!(current_ids(&state.domains.ui.state.exploration), ids()[..3]);
    act(&mut state, Message::AddConsideredPage).await;
    act(&mut state, Message::AddConsidered(new_ids[0])).await;
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .additions
            .is_empty()
    );
    act(&mut state, Message::Apply).await;
    assert_eq!(api.discovery_considered_requests().len(), 4);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .considered_results
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        new_ids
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
            .additions
            .is_empty()
    );
    assert_eq!(api.discovery_requests().len(), 1);
    assert_eq!(api.refinement_requests().len(), 1);
}

#[tokio::test]
async fn automatic_empty_page_scan_stops_repeating_cursors_without_losing_picks()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("loop.json")).await;
    let mut op = start(&mut state, &api).await;
    evaluated(&mut op);
    api.set_reviewed_operation(op.clone());
    state.domains.ui.state.exploration.current = Some(op.clone());
    let mut page = considered_page(&op, 0, 2, Some("repeat".into()));
    page.items.iter_mut().for_each(|item| item.selected = true);
    api.set_discovery_considered_page(
        op.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        page.clone(),
    );
    api.set_discovery_considered_page(
        op.record.proposal_id,
        Some("repeat".into()),
        DiscoveryConsideredSort::Relevance,
        page,
    );
    act(
        &mut state,
        Message::ConsideredSort(DiscoveryConsideredSort::Relevance),
    )
    .await;
    assert_eq!(api.discovery_considered_requests().len(), 3);
    let e = &state.domains.ui.state.exploration;
    assert!(e.error.is_some());
    assert!(e.considered_results.is_empty());
    assert_eq!(current_ids(e), ids()[..3]);
    assert!(e.journal.as_ref().unwrap().additions.is_empty());
    assert_eq!(api.discovery_requests().len(), 1);
}

#[tokio::test]
async fn preview_cancel_and_apply_fence_late_reads_and_restore_parent_scan() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) =
        fixture(&dir.path().join("preview-races.json")).await;
    let mut parent = start(&mut state, &api).await;
    evaluated(&mut parent);
    api.set_reviewed_operation(parent.clone());
    state.domains.ui.state.exploration.current = Some(parent.clone());
    let mut first = considered_page(&parent, 0, 2, Some("parent-next".into()));
    first.items.iter_mut().for_each(|row| row.selected = true);
    let parent_page = considered_page(&parent, 10, 2, None);
    api.set_discovery_considered_page(
        parent.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        first.clone(),
    );
    api.set_discovery_considered_page(
        parent.record.proposal_id,
        Some("parent-next".into()),
        DiscoveryConsideredSort::Relevance,
        parent_page.clone(),
    );
    let delayed_parent = update_task(
        &mut state,
        Message::ConsideredSort(DiscoveryConsideredSort::Relevance),
    );
    let parent_token = state
        .domains
        .ui
        .state
        .exploration
        .considered_request
        .unwrap();
    let epoch = state.domains.ui.state.exploration.epoch;
    let mut child = parent.clone();
    child.request_id = Uuid::new_v4();
    child.record.proposal_id = Uuid::new_v4();
    child.record.proposal.as_mut().unwrap().id = child.record.proposal_id;
    child.proposal_revision = Some("child-race-revision".into());
    child
        .record
        .proposal
        .as_mut()
        .unwrap()
        .evaluation
        .as_mut()
        .unwrap()
        .revision = "child-race-evidence".into();
    let child_page = considered_page(&child, 20, 2, None);
    api.set_discovery_considered_page(
        child.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        child_page.clone(),
    );
    state.domains.ui.state.exploration.preview = Some(child.clone());
    act(&mut state, Message::Resume).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .displayed_considered_page()
            .unwrap()
            .proposal_id,
        child.record.proposal_id
    );
    // This parent reply completes only after the child is ready. It must neither
    // advance with the parent cursor nor replace child cards/confidence/errors.
    drain(&mut state, delayed_parent).await;
    act(
        &mut state,
        Message::ConsideredLoaded {
            epoch,
            request_id: parent_token,
            result: Err("late parent read".into()),
        },
    )
    .await;
    assert!(state.domains.ui.state.exploration.error.is_none());
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .displayed_considered_cursor(),
        None
    );
    assert_eq!(
        api.discovery_considered_requests()
            .iter()
            .filter(|(proposal, _, cursor, _)| *proposal
                == child.record.proposal_id
                && cursor.is_some())
            .count(),
        0
    );
    let delayed_child =
        update_task(&mut state, Message::BrowseConsidered(None));
    act(&mut state, Message::Cancel).await;
    assert!(state.domains.ui.state.exploration.preview.is_none());
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .considered
            .as_ref()
            .unwrap()
            .proposal_id,
        parent.record.proposal_id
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
            .considered_cursor
            .as_deref(),
        Some("parent-next")
    );
    drain(&mut state, delayed_child).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .considered
            .as_ref()
            .unwrap()
            .proposal_id,
        parent.record.proposal_id
    );
    state.domains.ui.state.exploration.preview = Some(child.clone());
    act(&mut state, Message::Resume).await;
    let delayed_child =
        update_task(&mut state, Message::BrowseConsidered(None));
    act(&mut state, Message::Apply).await;
    drain(&mut state, delayed_child).await;
    act(
        &mut state,
        Message::ConsideredLoaded {
            epoch,
            request_id: parent_token,
            result: Ok(first),
        },
    )
    .await;
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .preview_considered
            .is_none()
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .considered
            .as_ref()
            .unwrap()
            .proposal_id,
        child.record.proposal_id
    );
    assert!(state.domains.ui.state.exploration.error.is_none());
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .additions
            .is_empty()
    );
    assert_eq!(api.discovery_requests().len(), 1);
    assert!(api.refinement_requests().is_empty());
    assert!(api.discovery_comparison_requests().is_empty());
}

#[tokio::test]
async fn continue_retains_keeps_manual_additions_and_exclusions_in_a_durable_preview()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("continue.json");
    let (mut state, api) = fixture(&path).await;
    let mut parent = start(&mut state, &api).await;
    evaluated(&mut parent);
    parent
        .record
        .proposal
        .as_mut()
        .unwrap()
        .evaluation
        .as_mut()
        .unwrap()
        .classified_count = 0;
    api.set_reviewed_operation(parent.clone());
    state.domains.ui.state.exploration.current = Some(parent.clone());
    let mut page = considered_page(&parent, 0, 2, None);
    let added = page.items[0].media_id;
    for item in &mut page.items {
        item.classified = false;
        item.deterministic_match = true;
        item.matched_filter_facts = vec!["Release year 1984".into()];
    }
    api.set_discovery_considered_page(
        parent.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        page,
    );
    act(
        &mut state,
        Message::ConsideredSort(DiscoveryConsideredSort::Relevance),
    )
    .await;
    assert!(
        view::considered(&state, 1.0).is_some(),
        "deterministic candidates do not require classification"
    );
    act(&mut state, Message::AddConsideredPage).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .additions
            .len(),
        2
    );
    let unkept_added = state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_ref()
        .unwrap()
        .additions[1];
    act(&mut state, Message::Exclude(unkept_added)).await;
    act(&mut state, Message::Keep(ids()[0])).await;
    act(&mut state, Message::Exclude(ids()[1])).await;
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
    assert_eq!(request.base_proposal_id, parent.record.proposal_id);
    assert_eq!(request.keep_media_ids, vec![ids()[0], added]);
    assert!(request.exclude_media_ids.contains(&ids()[1]));
    assert!(request.exclude_media_ids.contains(&unkept_added));
    assert!(
        request.steering.instruction.is_empty(),
        "Continue adds no new preference"
    );
    assert!(matches!(request.scope, DiscoveryRefinementScope::Remaining));
    let mut child_request =
        parent.record.proposal.as_ref().unwrap().request.clone();
    child_request.request_id = request.request_id;
    let mut child =
        operation(&state, child_request, &[ids()[0], ids()[2], added]);
    child.refinement = Some(request.clone());
    api.set_reviewed_operation(child.clone());
    drain(&mut state, task).await;
    assert_eq!(
        api.refinement_requests().last().unwrap().request_id,
        request.request_id
    );
    assert!(
        api.refinement_requests()
            .last()
            .unwrap()
            .continue_evaluation
    );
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
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .preview
            .as_ref()
            .unwrap()
            .request_id,
        child.request_id
    );
    restart(&mut state, &path).await;
    let journal = state.domains.ui.state.exploration.journal.as_ref().unwrap();
    assert!(journal.keeps.contains(&ids()[0]));
    assert!(journal.additions.contains(&added));
    assert!(journal.excluded.contains(&ids()[1]));
    assert!(journal.excluded.contains(&unkept_added));
    assert_eq!(
        api.refinement_requests().len(),
        1,
        "restoration reads the exact completed request"
    );
    act(&mut state, Message::Apply).await;
    assert!(current_ids(&state.domains.ui.state.exploration).contains(&added));
    assert!(
        !state
            .domains
            .search
            .state
            .results
            .iter()
            .any(|row| row.group_id == ids()[1].as_uuid().to_string())
    );
}

#[tokio::test]
async fn interrupted_authorized_partial_proposals_remain_reviewable_after_restart()
 {
    for status in [ProposalStatus::Failed, ProposalStatus::Cancelled] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interrupted.json");
        let (mut state, api) = fixture(&path).await;
        state.domains.search.state.query = "An evening of mysteries".into();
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
        let mut partial = operation(&state, request, &ids()[..2]);
        let proposal = partial.record.proposal.as_mut().unwrap();
        let plan = proposal.query_plan.as_mut().unwrap();
        // Continue requires the current persisted plan contract.
        plan.version = 4;
        plan.logic = Some(ferrex_core::query::discovery_logic::DiscoveryPlanLogic {
            result_limit: None,
            deterministic_filters: vec![],
            expression: ferrex_core::query::discovery_logic::DiscoveryPlanExpression::Criterion {
                id: plan.semantic_criteria[0].id.clone(),
            },
            clause_mappings: vec![ferrex_core::query::discovery_logic::DiscoveryClauseMapping {
                clause: proposal.request.prompt.clone(),
                filter_ids: vec![],
                criterion_ids: vec![plan.semantic_criteria[0].id.clone()],
            }],
            classification_disposition: ferrex_core::query::discovery_logic::DiscoveryClassificationDisposition::Semantic,
        });
        plan.recognized_clauses = vec!["mysteries".into()];
        // Bind the snapshot only after the complete versioned plan is final.
        evaluated(&mut partial);
        let proposal = partial.record.proposal.as_mut().unwrap();
        let snapshot = proposal.evaluation.as_mut().unwrap();
        snapshot.complete = false;
        snapshot.partial_reason = Some("Evaluation was interrupted; Continue to evaluate remaining evidence.".into());
        partial.record.status = status;
        partial.record.failure = Some(DiscoveryFailure::new(
            DiscoveryFailureKind::OutputLimit,
            DiscoveryFailureStage::Selection,
            true,
            DiscoveryFailureDetails::default(),
        ));
        if status == ProposalStatus::Cancelled {
            state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_mut()
                .unwrap()
                .pending
                .as_mut()
                .unwrap()
                .cancel_requested = true;
        }
        api.set_discovery_considered_page(
            partial.record.proposal_id,
            None,
            DiscoveryConsideredSort::Relevance,
            considered_page(&partial, 0, 2, None),
        );
        api.set_reviewed_operation(partial.clone());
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
                .record
                .status,
            status
        );
        assert!(view::interpretation(&state, 1.0).is_some());
        assert!(view::considered(&state, 1.0).is_some());
        assert!(
            state
                .domains
                .ui
                .state
                .exploration
                .failed_attempt()
                .is_none(),
            "an authorized partial proposal stays on the Continue path"
        );
        act(&mut state, Message::Keep(ids()[0])).await;
        restart(&mut state, &path).await;
        assert!(state.domains.ui.state.exploration.can_edit());
        assert_eq!(
            state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_ref()
                .unwrap()
                .keeps,
            vec![ids()[0]]
        );
        let _ = update_task(&mut state, Message::Continue);
        let Command::Refine(request) = &state
            .domains
            .ui
            .state
            .exploration
            .pending()
            .unwrap()
            .command
        else {
            panic!()
        };
        assert!(request.continue_evaluation);
        assert_eq!(request.base_proposal_id, partial.record.proposal_id);
        assert_eq!(request.keep_media_ids, vec![ids()[0]]);
        assert!(
            api.refinement_requests().is_empty(),
            "durability still precedes submission"
        );
    }
}
