use super::*;

fn evaluated(operation: &mut DiscoveryOperation) {
    operation.record.proposal.as_mut().unwrap().evaluation =
        Some(DiscoveryEvaluationSnapshot {
            version: 1,
            revision: "evaluation-fixture-v1".into(),
            query_plan_revision: "plan-fixture-v1".into(),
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
    let mut op = operation(&state, request, &ids()[..3]);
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
    assert_eq!(current_ids(e), ids()[..3]);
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
        ids()[..3]
    );
    act(&mut state, Message::AddConsideredPage).await;
    let expected: Vec<_> = ids()[..3].iter().copied().chain([added]).collect();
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
async fn preview_hides_parent_alternatives_and_apply_loads_only_its_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("preview.json")).await;
    let mut parent = start(&mut state, &api).await;
    evaluated(&mut parent);
    state.domains.ui.state.exploration.current = Some(parent.clone());
    api.set_discovery_considered_page(
        parent.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        considered_page(&parent, 0, 2, None),
    );
    act(&mut state, Message::Resume).await;
    assert!(view::considered(&state, 1.0).is_some());
    let mut child = parent.clone();
    child.request_id = Uuid::new_v4();
    child.record.proposal_id = Uuid::new_v4();
    child.record.proposal.as_mut().unwrap().id = child.record.proposal_id;
    child.proposal_revision = Some("accepted-child".into());
    state.domains.ui.state.exploration.preview = Some(child.clone());
    act(&mut state, Message::Resume).await;
    assert!(view::considered(&state, 1.0).is_none());
    assert_eq!(api.discovery_considered_requests().len(), 1);
    let page = considered_page(&child, 20, 2, None);
    let new_ids: Vec<_> = page.items.iter().map(|item| item.media_id).collect();
    api.set_discovery_considered_page(
        child.record.proposal_id,
        None,
        DiscoveryConsideredSort::Relevance,
        page,
    );
    act(&mut state, Message::Apply).await;
    assert_eq!(api.discovery_considered_requests().len(), 2);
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
    assert!(api.refinement_requests().is_empty());
}

#[tokio::test]
async fn automatic_empty_page_scan_stops_repeating_cursors_without_losing_picks()
 {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("loop.json")).await;
    let mut op = start(&mut state, &api).await;
    evaluated(&mut op);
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
    act(&mut state, Message::Resume).await;
    assert_eq!(api.discovery_considered_requests().len(), 2);
    let e = &state.domains.ui.state.exploration;
    assert!(e.error.is_some());
    assert!(e.considered_results.is_empty());
    assert_eq!(current_ids(e), ids()[..3]);
    assert!(e.journal.as_ref().unwrap().additions.is_empty());
    assert_eq!(api.discovery_requests().len(), 1);
}
