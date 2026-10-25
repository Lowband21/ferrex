use super::*;

fn luna_profile() -> DiscoveryProviderProfile {
    DiscoveryProviderProfile {
        id: "luna".into(),
        model: LUNA_COMPARISON_MODEL.into(),
        is_default: false,
    }
}
fn evaluated(operation: &mut DiscoveryOperation, revision: &str) {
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
            version: 1,
            revision: revision.into(),
            query_plan_revision: plan_revision,
            evaluated_count: 45,
            classified_count: 44,
            inspected_count: 3,
            complete: true,
            partial_reason: None,
        });
}

#[tokio::test]
async fn luna_action_binds_profile_parent_revision_and_survives_preview_restore()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("luna.json");
    let (mut state, api) = fixture(&path).await;
    api.set_discovery_profiles(vec![luna_profile()]);
    state.domains.ui.state.exploration.pipeline_capabilities =
        Some(DiscoveryPipelineCapabilities {
            plan_edit_v1: false,
            version: 1,
            enabled: true,
            profiles: vec![DiscoveryPipelineProfile::Super],
            classifier_available: true,
            max_evaluated_candidates: 100_000,
            max_requested_count: 10_000,
        });
    act(&mut state, Message::DiscoverPrimary).await;
    let mut first = start(&mut state, &api).await;
    evaluated(&mut first, "parent-evaluation");
    state.domains.ui.state.exploration.current = Some(first.clone());
    api.set_reviewed_operation(first.clone());
    let mut parent_page = considered_page(&first, 40, 2, None);
    let shared_id = parent_page.items[0].media_id;
    parent_page.items[0].estimated_match_probability = Some(0.81);
    api.set_discovery_considered_page(
        first.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        parent_page,
    );
    // Reload the parent after start() autoloaded its empty baseline page.
    act(
        &mut state,
        Message::ConsideredSort(DiscoveryConsideredSort::Relevance),
    )
    .await;
    state.domains.ui.state.exploration.profiles = vec![luna_profile()];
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
    assert_eq!(request.profile, DiscoveryComparisonProfile::Hosted);
    assert_eq!(request.base_proposal_id, first.record.proposal_id);
    assert_eq!(
        Some(&request.base_revision),
        first.proposal_revision.as_ref()
    );
    let mut source = first.record.proposal.as_ref().unwrap().request.clone();
    source.request_id = request.request_id;
    let mut compared = operation(&state, source, &ids()[1..3]);
    evaluated(&mut compared, "child-evaluation");
    compared.record.proposal.as_mut().unwrap().model =
        LUNA_COMPARISON_MODEL.into();
    compared.comparison = Some(DiscoveryComparisonResult {
        request: request.clone(),
        evidence_revision: "frozen-packet-revision".into(),
        requested_model: LUNA_COMPARISON_MODEL.into(),
        actual_model: Some(LUNA_COMPARISON_MODEL.into()),
        elapsed_ms: Some(10),
        accounted_tokens: 10,
        usage_known: true,
        provider_requests: 1,
    });
    let mut child_page = considered_page(&compared, 40, 4, None);
    child_page.items[0].estimated_match_probability = Some(0.23);
    child_page.items[1].media_id = ids()[0]; // A former parent primary is now a child alternative.
    child_page.items[2].classified = false;
    child_page.items[3].selected = true;
    for sort in [
        DiscoveryConsideredSort::Relevance,
        DiscoveryConsideredSort::Title,
    ] {
        api.set_discovery_considered_page(
            compared.record.proposal_id,
            None,
            sort,
            child_page.clone(),
        );
    }
    api.set_reviewed_operation(compared.clone());
    drain(&mut state, task).await;
    let e = &state.domains.ui.state.exploration;
    assert_eq!(
        e.displayed_considered_page().unwrap().proposal_id,
        compared.record.proposal_id
    );
    assert_eq!(
        e.displayed_considered_results()
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        [shared_id, ids()[0]]
    );
    assert_eq!(
        e.displayed_considered_card(shared_id)
            .unwrap()
            .estimated_match_probability,
        Some(0.23)
    );
    assert_eq!(
        e.considered_cards
            .get(&shared_id)
            .unwrap()
            .estimated_match_probability,
        Some(0.81)
    );
    assert!(view::considered(&state, 1.0).is_some());
    assert_eq!(current_ids(e), ids()[..3]);
    act(&mut state, Message::AddConsidered(shared_id)).await;
    act(&mut state, Message::AddConsideredPage).await;
    act(
        &mut state,
        Message::ConsideredSort(DiscoveryConsideredSort::Title),
    )
    .await;
    let journal = state.domains.ui.state.exploration.journal.as_ref().unwrap();
    assert!(journal.additions.is_empty());
    assert_eq!(journal.considered_sort, DiscoveryConsideredSort::Relevance);
    assert!(journal.considered_cursor.is_none());
    assert_eq!(api.discovery_comparison_requests().len(), 1);
    assert_eq!(
        serde_json::to_value(&api.discovery_comparison_requests()[0]).unwrap(),
        serde_json::to_value(&request).unwrap()
    );
    assert_eq!(
        api.discovery_requests().len(),
        1,
        "comparison must not regenerate Super"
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
        first.request_id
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
        request.request_id
    );
    let options = &state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_ref()
        .unwrap()
        .pipeline;
    assert_eq!(options.planner_profile, DiscoveryPipelineProfile::Super);
    assert_eq!(options.selector_profile, DiscoveryPipelineProfile::Super);
    restart(&mut state, &path).await;
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .displayed_considered_card(shared_id)
            .unwrap()
            .estimated_match_probability,
        Some(0.23)
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .displayed_considered_sort(),
        DiscoveryConsideredSort::Relevance
    );
    assert_eq!(
        api.discovery_considered_requests()
            .iter()
            .map(|(proposal, _, _, _)| *proposal)
            .collect::<Vec<_>>(),
        [
            first.record.proposal_id,
            first.record.proposal_id,
            compared.record.proposal_id,
            compared.record.proposal_id,
            compared.record.proposal_id
        ]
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
        request.request_id
    );
    assert_eq!(
        api.discovery_comparison_requests().len(),
        1,
        "restore only reads the original comparison"
    );
}

#[tokio::test]
async fn new_native_generation_uses_super_and_luna_requires_exact_capability_and_membership()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("historical-astra.json");
    let (mut state, api) = fixture(&path).await;
    state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_mut()
        .unwrap()
        .pipeline = DiscoveryPipelineOptions {
        planner_profile: DiscoveryPipelineProfile::Astra,
        selector_profile: DiscoveryPipelineProfile::Astra,
        classifier_enabled: false,
        max_evaluated_candidates: 73,
    };
    start(&mut state, &api).await;
    let requests = api.discovery_requests();
    let options = &requests[0].pipeline;
    assert_eq!(options.planner_profile, DiscoveryPipelineProfile::Super);
    assert_eq!(options.selector_profile, DiscoveryPipelineProfile::Super);
    assert!(!options.classifier_enabled);
    assert_eq!(options.max_evaluated_candidates, 73);
    let mut wrong = luna_profile();
    wrong.model = "openai/gpt-6-astra".into();
    state.domains.ui.state.exploration.profiles = vec![wrong];
    act(&mut state, Message::CompareHosted).await;
    assert!(state.domains.ui.state.exploration.pending().is_none());
    state.domains.ui.state.exploration.profiles = vec![luna_profile()];
    state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_mut()
        .unwrap()
        .additions
        .push(ids()[3]);
    act(&mut state, Message::CompareHosted).await;
    assert!(state.domains.ui.state.exploration.pending().is_none());
    assert!(api.discovery_comparison_requests().is_empty());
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
        [ids()[3]]
    );
    state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_mut()
        .unwrap()
        .additions
        .clear();
    act(&mut state, Message::Keep(ids()[0])).await;
    act(&mut state, Message::CompareHosted).await;
    assert!(
        state.domains.ui.state.exploration.pending().is_none(),
        "unapplied Keep must enter the frozen proposal through Refine first"
    );
    act(&mut state, Message::Keep(ids()[0])).await;
    act(&mut state, Message::Exclude(ids()[1])).await;
    act(&mut state, Message::CompareHosted).await;
    assert!(
        state.domains.ui.state.exploration.pending().is_none(),
        "unapplied Exclude must enter the frozen proposal through Refine first"
    );
    assert!(api.discovery_comparison_requests().is_empty());
}

#[tokio::test]
async fn pending_refine_and_save_drafts_block_comparison_without_losing_decisions()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) =
        fixture(&dir.path().join("pending-drafts.json")).await;
    start(&mut state, &api).await;
    state.domains.ui.state.exploration.profiles = vec![luna_profile()];
    act(&mut state, Message::Refine(None)).await;
    act(
        &mut state,
        Message::Instruction("Preserve the adventurous mood".into()),
    )
    .await;
    let draft = serde_json::to_value(
        &state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .draft,
    )
    .unwrap();
    assert!(
        !state
            .domains
            .ui
            .state
            .exploration
            .comparison_ready(DiscoveryComparisonProfile::Hosted)
    );
    act(&mut state, Message::CompareHosted).await;
    assert!(state.domains.ui.state.exploration.pending().is_none());
    assert_eq!(
        serde_json::to_value(
            &state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_ref()
                .unwrap()
                .draft
        )
        .unwrap(),
        draft
    );
    act(&mut state, Message::CloseRefine).await;
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .comparison_ready(DiscoveryComparisonProfile::Hosted)
    );
    act(&mut state, Message::ReviewSave).await;
    act(
        &mut state,
        Message::SaveTitle("My reviewed collection".into()),
    )
    .await;
    act(&mut state, Message::SavePin(ids()[0])).await;
    act(&mut state, Message::SaveMember(ids()[1])).await;
    let save = serde_json::to_value(
        &state
            .domains
            .ui
            .state
            .exploration
            .journal
            .as_ref()
            .unwrap()
            .save,
    )
    .unwrap();
    assert!(
        !state
            .domains
            .ui
            .state
            .exploration
            .comparison_ready(DiscoveryComparisonProfile::Hosted)
    );
    act(&mut state, Message::CompareHosted).await;
    assert!(state.domains.ui.state.exploration.pending().is_none());
    assert_eq!(
        serde_json::to_value(
            &state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_ref()
                .unwrap()
                .save
        )
        .unwrap(),
        save
    );
    assert!(api.discovery_comparison_requests().is_empty());
    act(&mut state, Message::CloseSave).await;
    assert!(
        state
            .domains
            .ui
            .state
            .exploration
            .comparison_ready(DiscoveryComparisonProfile::Hosted)
    );
}
