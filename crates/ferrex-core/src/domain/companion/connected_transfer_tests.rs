use super::*;
use crate::domain::companion::connected::transfer::TransferOperation;

#[test]
fn automatic_source_return_cannot_outlive_original_foreground_move() {
    let mut source = snapshot();
    source.state = RuntimeState::Playing;
    source.capabilities.actions.push(ActionKind::Transfer);
    let mut destination = source.clone();
    destination.fence.incarnation = Uuid::now_v7();
    destination.context = None;
    destination.position = None;
    destination.state = RuntimeState::Idle;
    let now = Utc::now();
    let request = SubmitTransfer {
        version: 2,
        operation_id: Uuid::now_v7(),
        issued_at: now,
        expires_at: now + Duration::seconds(30),
        source: TransferEndpoint {
            grant_id: Uuid::now_v7(),
            grant_revision: 1,
            expected: source.expected(),
            expected_queue_revision: 1,
        },
        destination: TransferEndpoint {
            grant_id: Uuid::now_v7(),
            grant_revision: 1,
            expected: destination.expected(),
            expected_queue_revision: 1,
        },
        destination_placement: Placement::Now,
    };
    let PlaybackContext::Ordinary { binding } = source.context.clone().unwrap()
    else {
        unreachable!()
    };
    let session = PlaybackSession {
        id: Uuid::now_v7(),
        ownership_revision: 1,
        owner_client_device_id: binding.device_id,
        owner_incarnation: source.fence.incarnation,
        context: source.context.clone().unwrap(),
        queue_revision: 1,
    };
    let intent = SubmitReliableTransfer {
        transfer: request.clone(),
        source_session: PlaybackSessionFence {
            id: session.id,
            ownership_revision: 1,
        },
        desired_state: RuntimeState::Playing,
        track_preferences: SemanticTrackPreferences::from_snapshot(&source),
        automatic_source_resume: true,
        replacement: None,
    };
    let mut operation = TransferOperation::accept(
        request.clone(),
        Uuid::now_v7(),
        &source,
        &destination,
        now,
    )
    .unwrap();
    operation
        .capture_reliable_intent(intent, session.clone(), &source)
        .unwrap();
    // A real paused/drained source is prerequisite; the native reporter's
    // historical heartbeat remains independent of the compensation permit.
    let mut paused = source.clone();
    paused.sequence += 1;
    paused.state = RuntimeState::Paused;
    let sample = paused.position.clone().unwrap();
    operation.source_quiescence = Some(QuiescedTransferSource {
        request_id: Uuid::now_v7(),
        issued_at: now,
        execution_id: Uuid::now_v7(),
        source_queue_revision: 1,
        snapshot: paused.clone(),
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 0,
            drained_through: 0,
        },
        heartbeat: IdentifiedObservation::Ordinary {
            request: crate::domain::watch::OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding: binding.clone(),
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: sample.position_ms,
                duration_ms: sample.duration_ms,
                terminal:
                    crate::domain::watch::OrdinaryViewingTerminal::Heartbeat,
                expected_viewing_revision: 1,
            },
        },
    });
    let mut empty = paused;
    empty.sequence += 1;
    empty.fence.local_generation += 1;
    empty.state = RuntimeState::Idle;
    empty.context = None;
    empty.position = None;
    let compensation = RestoreTransferSource {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        expected_sequence: operation.receipt.sequence,
        runtime: empty,
    };
    let prepared = PreparedPlayback::Ordinary {
        binding,
        initial_viewing_revision: 1,
        resume_position_ms: sample.position_ms,
    };
    assert_eq!(
        operation.authorize_source_return(
            compensation,
            prepared,
            session,
            Uuid::now_v7(),
            Uuid::now_v7(),
            request.expires_at,
            now + Duration::minutes(5)
        ),
        Err(ConnectedError::Expired)
    );
    assert!(operation.compensation_permit.is_none());
}
