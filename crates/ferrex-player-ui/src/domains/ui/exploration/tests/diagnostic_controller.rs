use super::*;
use crate::domains::ui::exploration::diagnostics::{self, Action};
use serde_json::{Value, json};

async fn prepare(state: &mut State, action: Action) -> Value {
    state.domains.ui.state.exploration.diagnostics.enabled = true;
    let (_, grant) = authority(state).unwrap();
    let (task, result) = diagnostics::execute(state, action, &grant);
    let result = result.unwrap();
    drain(state, task).await;
    assert!(
        state.domains.ui.state.exploration.pending().is_none(),
        "prepare must not create a submitted-operation journal"
    );
    result["prepared"].clone()
}
fn dispatch(
    state: &mut State,
    p: &Value,
) -> (Task<DomainMessage>, Result<Value, String>) {
    let (_, grant) = authority(state).unwrap();
    diagnostics::execute(
        state,
        Action::Dispatch {
            request_id: serde_json::from_value(p["request_id"].clone())
                .unwrap(),
            effective_request_sha256: p["effective_request_sha256"]
                .as_str()
                .unwrap()
                .into(),
            capabilities_sha256: p["capabilities_sha256"]
                .as_str()
                .unwrap()
                .into(),
            expires_at: chrono::Utc::now() + chrono::Duration::minutes(1),
        },
        &grant,
    )
}
#[tokio::test]
async fn native_prepare_dispatch_uses_exact_controller_request_and_restart_only_reads()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.json");
    let (mut state, api) = fixture(&path).await;
    model_recovery::hosted_only(&mut state, &api).await;
    let p = prepare(
        &mut state,
        Action::PrepareDiscover {
            prompt: "  Serious acting in comedies  ".into(),
            target_count: 3,
        },
    )
    .await;
    assert!(api.discovery_requests().is_empty());
    let request: DiscoveryRequest =
        serde_json::from_value(p["effective_request"].clone()).unwrap();
    assert_eq!(request.prompt, "Serious acting in comedies");
    assert_eq!(
        request.pipeline.planner_profile,
        DiscoveryPipelineProfile::Hosted
    );
    assert_eq!(
        request.pipeline.selector_profile,
        DiscoveryPipelineProfile::Hosted
    );
    let result = operation(&state, request.clone(), &ids()[..3]);
    api.set_reviewed_operation(result);
    let (task, result) = dispatch(&mut state, &p);
    assert!(result.is_ok());
    assert_eq!(
        serde_json::to_value(
            state
                .domains
                .ui
                .state
                .exploration
                .pending()
                .unwrap()
                .command
                .clone()
        )
        .unwrap()["request"],
        p["effective_request"]
    );
    assert!(
        api.discovery_requests().is_empty(),
        "normal async journal gate still precedes HTTP"
    );
    drain(&mut state, task).await;
    assert_eq!(json!(api.discovery_requests()), json!([request]));
    assert!(dispatch(&mut state, &p).1.is_err());
    restart(&mut state, &path).await;
    assert_eq!(api.discovery_requests().len(), 1);
}
#[tokio::test]
async fn stale_native_decisions_and_authority_cannot_use_prepared_admission() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, api) = fixture(&dir.path().join("journal.json")).await;
    model_recovery::hosted_only(&mut state, &api).await;
    let p = prepare(
        &mut state,
        Action::PrepareDiscover {
            prompt: "A comic drama".into(),
            target_count: 3,
        },
    )
    .await;
    state.domains.search.state.query = "Changed intent".into();
    assert!(dispatch(&mut state, &p).1.is_err());
    let p = prepare(
        &mut state,
        Action::PrepareDiscover {
            prompt: "A comic drama".into(),
            target_count: 3,
        },
    )
    .await;
    let mut changed = state.content_access.as_deref().cloned().unwrap();
    changed.corpus_revision += 1;
    drop(crate::connection::testing::reverify(
        &mut state,
        Ok(changed),
    ));
    assert!(dispatch(&mut state, &p).1.is_err());
    assert!(api.discovery_requests().is_empty());
    assert!(state.domains.ui.state.exploration.pending().is_none());
}
#[tokio::test]
async fn capability_drift_after_admission_blocks_network_and_restart_does_not_replay()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.json");
    let (mut state, api) = fixture(&path).await;
    model_recovery::hosted_only(&mut state, &api).await;
    let p = prepare(
        &mut state,
        Action::PrepareDiscover {
            prompt: "A comic drama".into(),
            target_count: 3,
        },
    )
    .await;
    let (task, result) = dispatch(&mut state, &p);
    assert!(result.is_ok());
    // Change server capabilities only after native admission, before polling the
    // normal asynchronous journal/network task. Cached UI capabilities still match.
    let mut caps = model_recovery::capabilities();
    caps.enabled = false;
    api.set_discovery_pipeline_capabilities(caps);
    drain(&mut state, task).await;
    assert!(api.discovery_requests().is_empty());
    restart(&mut state, &path).await;
    assert!(api.discovery_requests().is_empty());
}
#[tokio::test]
async fn native_continue_and_refine_preserve_reviewed_identity_and_decisions() {
    for continuing in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (mut state, api) = fixture(&dir.path().join("journal.json")).await;
        model_recovery::hosted_only(&mut state, &api).await;
        let mut parent = start(&mut state, &api).await;
        let proposal = parent.record.proposal.as_mut().unwrap();
        proposal.evaluation = Some(DiscoveryEvaluationSnapshot {
            version: 2,
            revision: "pending".into(),
            query_plan_revision:
                ferrex_core::application::lab_selection::canonical_hash(
                    proposal.query_plan.as_ref().unwrap(),
                )
                .unwrap(),
            evaluated_count: 24,
            classified_count: 12,
            inspected_count: 3,
            complete: false,
            partial_reason: Some("Pending".into()),
        });
        state.domains.ui.state.exploration.current = Some(parent.clone());
        api.set_reviewed_operation(parent.clone());
        act(&mut state, Message::Keep(ids()[0])).await;
        act(&mut state, Message::Exclude(ids()[1])).await;
        let p = prepare(
            &mut state,
            if continuing {
                Action::PrepareContinue
            } else {
                Action::PrepareRefine {
                    instruction: "More substantial performances".into(),
                }
            },
        )
        .await;
        assert!(api.refinement_requests().is_empty());
        let request: DiscoveryRefinementRequest =
            serde_json::from_value(p["effective_request"].clone()).unwrap();
        assert_eq!(request.continue_evaluation, continuing);
        assert_eq!(request.base_proposal_id, parent.record.proposal_id);
        assert_eq!(
            Some(&request.base_revision),
            parent.proposal_revision.as_ref()
        );
        assert_eq!(request.keep_media_ids, vec![ids()[0]]);
        assert_eq!(request.exclude_media_ids, vec![ids()[1]]);
        let (task, result) = dispatch(&mut state, &p);
        assert!(result.is_ok());
        drain(&mut state, task).await;
        assert_eq!(json!(api.refinement_requests()), json!([request]));
        // Manual inference routes, including Continue, cannot start another call.
        act(&mut state, Message::Continue).await;
        act(&mut state, Message::Retry).await;
        assert_eq!(api.refinement_requests().len(), 1);
    }
}
