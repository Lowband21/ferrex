use super::*;

fn snapshot() -> DiscoveryRuntimeProgress {
    serde_json::from_value(serde_json::json!({
        "schema_version":1,"request_id":Uuid::new_v4(),"run_id":Uuid::new_v4(),
        "execution":"planned","state":"running","queued_at_epoch_ms":1000,
        "started_at_epoch_ms":1100,"observed_at_epoch_ms":1250,"elapsed_ms":250,"timing_complete":true,
        "stages":[{"stage":"interpretation","started_at_epoch_ms":1100,"elapsed_ms":150,"timing_complete":true,
            "visits":1,"reported_retries":0,"finished_activities":0,"failed_activities":0,"cancelled_activities":0,"interrupted_activities":0,
            "active":[{"activity_id":Uuid::new_v4(),"activity":"planning","started_at_epoch_ms":1100}]}]
    })).unwrap()
}

#[test]
fn restart_keeps_last_observed_stage_time_and_never_invents_completion() {
    let mut snapshot = snapshot();
    reconcile_terminal(&mut snapshot, "failed", Some(10_000), Some(10_000));
    assert_eq!(snapshot.state, DiscoveryProgressState::Interrupted);
    assert_eq!(
        snapshot.elapsed_ms, 9_000,
        "wall elapsed includes time until interruption was observed"
    );
    assert!(!snapshot.timing_complete);
    assert_eq!(
        snapshot.stages[0].elapsed_ms, 150,
        "unknown downtime is not stage runtime"
    );
    assert!(!snapshot.stages[0].timing_complete);
    assert_eq!(snapshot.stages[0].ended_at_epoch_ms, None);
    assert_eq!(
        snapshot.stages[0].last_outcome,
        Some(DiscoveryProgressOutcome::Interrupted)
    );
    assert_eq!(snapshot.stages[0].finished_activities, 0);
    assert!(snapshot.stages[0].active.is_empty());
}

#[test]
fn missing_terminal_event_recovers_run_truth_without_completing_unobserved_stage()
 {
    let mut snapshot = snapshot();
    reconcile_terminal(&mut snapshot, "succeeded", Some(1500), None);
    assert_eq!(snapshot.state, DiscoveryProgressState::Finished);
    assert_eq!(
        snapshot.stages[0].last_outcome,
        Some(DiscoveryProgressOutcome::Interrupted)
    );
    assert!(!snapshot.timing_complete);
    let exact_terminal = snapshot.clone();
    reconcile_terminal(&mut snapshot, "failed", Some(9999), Some(9999));
    assert_eq!(
        snapshot, exact_terminal,
        "terminal snapshots remain immutable"
    );
}

#[test]
fn version_and_run_request_binding_fail_closed() {
    let mut snapshot = snapshot();
    assert!(valid_binding(
        &snapshot,
        snapshot.request_id,
        snapshot.run_id
    ));
    assert!(!valid_binding(&snapshot, Uuid::new_v4(), snapshot.run_id));
    assert!(!valid_binding(
        &snapshot,
        snapshot.request_id,
        Uuid::new_v4()
    ));
    snapshot.schema_version = 2;
    assert!(!valid_binding(
        &snapshot,
        snapshot.request_id,
        snapshot.run_id
    ));
    snapshot.schema_version = 1;
    snapshot.stages.push(snapshot.stages[0].clone());
    assert!(!valid_binding(
        &snapshot,
        snapshot.request_id,
        snapshot.run_id
    ));
}
