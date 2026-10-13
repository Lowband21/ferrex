use super::*;

fn clock() -> (ProgressClock, Instant) {
    let now = Instant::now();
    (
        ProgressClock::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            DiscoveryProgressExecution::Planned,
            now,
            1_000,
        ),
        now,
    )
}

#[test]
fn concurrent_intervals_revisits_and_retries_preserve_wall_duration() {
    let (mut clock, origin) = clock();
    clock.snapshot.state = DiscoveryProgressState::Running;
    let first = clock
        .begin(
            DiscoveryProgressStage::Evidence,
            DiscoveryProgressActivity::RetrievingAndEvaluating,
            None,
            false,
        )
        .unwrap();
    clock.observe(origin + Duration::from_millis(10), 1_010);
    let second = clock
        .begin(
            DiscoveryProgressStage::Evidence,
            DiscoveryProgressActivity::ProviderRequest,
            None,
            true,
        )
        .unwrap();
    let picks = clock
        .begin(
            DiscoveryProgressStage::Picks,
            DiscoveryProgressActivity::Selecting,
            None,
            false,
        )
        .unwrap();
    clock.observe(origin + Duration::from_millis(20), 1_020);
    clock
        .end(first, DiscoveryProgressOutcome::Finished)
        .unwrap();
    assert_eq!(clock.snapshot.stages[0].active.len(), 1);
    assert!(clock.snapshot.stages[0].ended_at_epoch_ms.is_none());
    clock.observe(origin + Duration::from_millis(30), 1_030);
    clock.end(second, DiscoveryProgressOutcome::Failed).unwrap();
    clock
        .end(picks, DiscoveryProgressOutcome::Finished)
        .unwrap();
    clock.observe(origin + Duration::from_millis(50), 1_050);
    let retry = clock
        .begin(
            DiscoveryProgressStage::Evidence,
            DiscoveryProgressActivity::ProviderRequest,
            Some(DiscoveryProgressRetry::OutputRecovery),
            true,
        )
        .unwrap();
    clock.observe(origin + Duration::from_millis(60), 1_060);
    clock
        .end(retry, DiscoveryProgressOutcome::Finished)
        .unwrap();
    clock.finish(DiscoveryProgressState::Finished).unwrap();
    let evidence = &clock.snapshot.stages[0];
    assert_eq!(
        evidence.elapsed_ms, 40,
        "overlap counts once and the idle gap is excluded"
    );
    assert_eq!(clock.snapshot.stages[1].elapsed_ms, 20);
    assert_eq!(
        clock.snapshot.elapsed_ms, 60,
        "total is not the sum of stage work"
    );
    assert_eq!(evidence.reported_retries, 1);
    assert_eq!(evidence.failed_activities, 1);
    assert_eq!(
        evidence.last_outcome,
        Some(DiscoveryProgressOutcome::Finished)
    );
    assert_eq!(
        clock.snapshot.stages.len(),
        2,
        "unentered interpretation remains absent"
    );
}

#[test]
fn monotonic_runtime_survives_clock_adjustment_and_terminal_freezes() {
    for state in [
        DiscoveryProgressState::Failed,
        DiscoveryProgressState::Cancelled,
    ] {
        let (mut clock, origin) = clock();
        clock.snapshot.state = DiscoveryProgressState::Running;
        clock
            .begin(
                DiscoveryProgressStage::Interpretation,
                DiscoveryProgressActivity::Planning,
                None,
                false,
            )
            .unwrap();
        clock.observe(origin + Duration::from_millis(50), 900);
        clock.finish(state).unwrap();
        let terminal = clock.snapshot.clone();
        clock.observe(origin + Duration::from_secs(100), 100_000);
        assert_eq!(clock.snapshot, terminal);
        assert_eq!(terminal.elapsed_ms, 50);
        assert_eq!(terminal.stages[0].elapsed_ms, 50);
        assert!(terminal.stages[0].active.is_empty());
        assert!(terminal.timing_complete);
        assert!(
            clock
                .begin(
                    DiscoveryProgressStage::Picks,
                    DiscoveryProgressActivity::Selecting,
                    None,
                    false
                )
                .is_err()
        );
    }
    let (mut clock, origin) = clock();
    clock.observe(origin + Duration::from_millis(5), 1_005);
    clock.finish(DiscoveryProgressState::Cancelled).unwrap();
    assert!(clock.snapshot.started_at_epoch_ms.is_none());
    assert!(clock.snapshot.stages.is_empty());
    assert_eq!(clock.snapshot.elapsed_ms, 5);
}

#[test]
fn snapshot_is_bounded_below_existing_event_payload_limit() {
    let (mut clock, origin) = clock();
    clock.snapshot.state = DiscoveryProgressState::Running;
    // Completed activity history is summarized, never retained in a snapshot.
    for _ in 0..1_000 {
        let id = clock
            .begin(
                DiscoveryProgressStage::Evidence,
                DiscoveryProgressActivity::ProviderRequest,
                None,
                true,
            )
            .unwrap();
        clock.end(id, DiscoveryProgressOutcome::Finished).unwrap();
    }
    for stage in [
        DiscoveryProgressStage::Interpretation,
        DiscoveryProgressStage::Evidence,
        DiscoveryProgressStage::Picks,
    ] {
        for _ in 0..10 {
            clock
                .begin(
                    stage,
                    DiscoveryProgressActivity::ProviderRequest,
                    Some(DiscoveryProgressRetry::SelectionCorrection),
                    true,
                )
                .unwrap();
        }
    }
    clock
        .begin(
            DiscoveryProgressStage::Evidence,
            DiscoveryProgressActivity::ProviderRequest,
            None,
            true,
        )
        .unwrap();
    clock
        .begin(
            DiscoveryProgressStage::Evidence,
            DiscoveryProgressActivity::ProviderRequest,
            None,
            true,
        )
        .unwrap();
    assert!(
        clock
            .begin(
                DiscoveryProgressStage::Evidence,
                DiscoveryProgressActivity::ProviderRequest,
                None,
                true
            )
            .is_err()
    );
    clock.observe(origin + Duration::from_secs(1), 2_000);
    let payload = json!({"discovery_progress_v1":clock.snapshot});
    assert!(
        serde_json::to_vec(&payload).unwrap().len() < MAX_EVENT_PAYLOAD_BYTES
    );
    assert_eq!(bounded_event_payload(payload.clone()), payload);
}
