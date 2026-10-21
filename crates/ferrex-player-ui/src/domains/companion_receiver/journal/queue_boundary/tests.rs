//! Ledger-only evidence; executor rows below are historical data, never seals.
use super::*;
use ferrex_core::{
    api::types::channels::{
        CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
    },
    domain::watch::*,
    player_prelude::{MediaID, MovieID},
};
pub(crate) fn source() -> SubmitQueueBoundary {
    let now = chrono::Utc::now();
    let binding = OrdinaryViewingBinding {
        version: 1,
        viewing_id: Uuid::from_u128(30),
        delivery_id: Uuid::from_u128(31),
        media_id: MediaID::Movie(MovieID::new_uuid()),
        canonical_media_key: CanonicalMediaKey::Movie {
            provider: CanonicalProvider::Tmdb,
            movie_id: 550,
        },
        device_id: Uuid::from_u128(9),
        server_generation: 3,
        revision: 9,
        progress_policy: ChannelProgressPolicy::Ordinary,
    };
    let snapshot = ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            incarnation: Uuid::from_u128(5),
            control_epoch: 1,
            local_generation: 29,
        },
        sequence: 8,
        context: Some(PlaybackContext::Ordinary {
            binding: binding.clone(),
        }),
        state: RuntimeState::Ended,
        position: Some(ConfirmedPosition {
            event_sequence: 19,
            position_ms: 1000,
            duration_ms: None,
        }),
        volume: None,
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        selected_audio: None,
        selected_subtitle: None,
        capabilities: ReceiverCapabilities {
            contexts: vec![ContextKind::Ordinary],
            actions: vec![ActionKind::QueueMove, ActionKind::QueueRemove],
        },
    };
    SubmitQueueBoundary {
        version: 1,
        operation_id: Uuid::now_v7(),
        issued_at: now,
        expires_at: now + chrono::Duration::seconds(30),
        expected_queue_revision: 2,
        expected: snapshot.expected(),
        snapshot,
        eof: IdentifiedObservation::Ordinary {
            request: OrdinaryViewingObservationRequest {
                command_id: Uuid::from_u128(32),
                binding,
                expected_viewing_revision: 10,
                local_engine_generation: 71,
                event_sequence: 91,
                position_ms: 1000,
                duration_ms: None,
                terminal: OrdinaryViewingTerminal::Eof,
            },
        },
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::from_u128(40),
            dispatch_barrier: 4,
            drained_through: 4,
        },
    }
}
fn setup() -> (Snapshot, SubmitQueueBoundary, Vec<u8>) {
    let r = source();
    let eof_bytes = match &r.eof {
        IdentifiedObservation::Ordinary { request } => {
            serde_json::to_vec(request).unwrap()
        }
        _ => unreachable!(),
    };
    let snapshot = Snapshot {
        native_stops: None,
        epoch: None,
        scope: Scope {
            origin: "http://fixture.invalid".into(),
            server_id: Uuid::from_u128(1),
            account_id: Uuid::from_u128(2),
            auth_session_id: Uuid::from_u128(3),
            device_session_id: Uuid::from_u128(4),
            incarnation: Some(Uuid::from_u128(5)),
        },
        version: 0,
        cursor: 0,
        records: BTreeMap::new(),
        boundaries: None,
        transfers: None,
        transfer_cursor: None,
        enrollment: None,
        executor: Some(ExecutorRecord {
            instance_id: r.closed_executor.executor_instance_id,
            native_owner_id: Uuid::from_u128(41),
            local_generation: 29,
            run_id: Uuid::from_u128(42),
            client_device_id: Uuid::from_u128(9),
            dispatch_sequence: 4,
            closed_at: Some(4),
        }),
        closed_executors: None,
        registration: None,
        closed_registrations: None,
        reenrollment: None,
    };
    (snapshot, r, eof_bytes)
}
fn submitted(
    snapshot: &mut Snapshot,
    r: &SubmitQueueBoundary,
    normal: Vec<u8>,
) {
    apply_boundary(
        snapshot,
        BoundaryTransition::Submitted {
            request: StoredRequest {
                request: r.clone(),
                bytes: serde_json::to_vec(r).unwrap(),
            },
            normal_request_bytes: normal,
        },
    )
    .unwrap();
    apply_boundary(
        snapshot,
        BoundaryTransition::SubmitDispatched(r.operation_id),
    )
    .unwrap();
}
fn receipt(
    r: &SubmitQueueBoundary,
    choice: QueueBoundaryChoice,
) -> QueueBoundaryReceipt {
    QueueBoundaryReceipt {
        version: 1,
        operation_id: r.operation_id,
        sequence: 1,
        accepted_at: r.issued_at,
        expires_at: r.expires_at,
        expected: r.expected.clone(),
        queue_revision: 2,
        choice,
        state: QueueBoundaryState::NormalAdvanceSelected,
        eof_accepted: false,
        execution_id: None,
        observed: None,
        reason: None,
        target_failed_before_effect: None,
    }
}
#[test]
fn eof_ledger_keeps_original_normal_bytes_and_requires_one_actual_sdk_receipt()
{
    let (mut snapshot, r, bytes) = setup();
    submitted(&mut snapshot, &r, bytes.clone());
    apply_boundary(
        &mut snapshot,
        BoundaryTransition::Receipt(receipt(
            &r,
            QueueBoundaryChoice::AdvanceNormally,
        )),
    )
    .unwrap();
    let original = match &r.eof {
        IdentifiedObservation::Ordinary { request } => request,
        _ => unreachable!(),
    };
    let ack = NormalEofReceipt::Ordinary {
        receipt: OrdinaryViewingReceipt {
            command_id: original.command_id,
            viewing_id: original.binding.viewing_id,
            accepted_event_sequence: 91,
            viewing_revision: 11,
            ordinary_watch_revision: 17,
            global_watch_revision: 28,
            completion_applied: false,
            playback_closed: true,
        },
    };
    assert_eq!(
        apply_boundary(
            &mut snapshot,
            BoundaryTransition::NormalAcknowledged {
                operation: r.operation_id,
                receipt: ack.clone()
            }
        ),
        Err(JournalError::Conflict)
    );
    apply_boundary(
        &mut snapshot,
        BoundaryTransition::NormalDelegated(r.operation_id),
    )
    .unwrap();
    assert_eq!(
        apply_boundary(
            &mut snapshot,
            BoundaryTransition::NormalDelegated(r.operation_id)
        ),
        Err(JournalError::Conflict)
    );
    apply_boundary(
        &mut snapshot,
        BoundaryTransition::NormalAcknowledged {
            operation: r.operation_id,
            receipt: ack,
        },
    )
    .unwrap();
    let record = &snapshot.boundaries.as_ref().unwrap()[&r.operation_id];
    assert_eq!(record.normal_request_bytes, bytes);
    assert!(record.permit.is_none());
    assert_eq!(record.submitted.request.snapshot.fence.local_generation, 29);
    let IdentifiedObservation::Ordinary { request } =
        &record.submitted.request.eof
    else {
        panic!()
    };
    assert_eq!(
        (request.binding.revision, request.expected_viewing_revision),
        (9, 10)
    );
    assert_eq!(
        (request.local_engine_generation, request.event_sequence),
        (71, 91)
    );
}
#[test]
fn eof_ledger_lost_prepare_uses_target_executor_without_reconstructing_a_permit()
 {
    let (mut snapshot, r, bytes) = setup();
    submitted(&mut snapshot, &r, bytes);
    let mut fact = receipt(
        &r,
        QueueBoundaryChoice::ResumeContinuation {
            context: ContextKind::Ordinary,
        },
    );
    fact.state = QueueBoundaryState::Selected;
    fact.eof_accepted = true;
    apply_boundary(&mut snapshot, BoundaryTransition::Receipt(fact.clone()))
        .unwrap();
    let source = snapshot.executor.take().unwrap();
    snapshot.closed_executors =
        Some(BTreeMap::from([(source.instance_id, source)]));
    snapshot.executor = Some(ExecutorRecord {
        instance_id: Uuid::from_u128(50),
        native_owner_id: Uuid::from_u128(51),
        local_generation: 30,
        run_id: Uuid::from_u128(42),
        client_device_id: Uuid::from_u128(9),
        dispatch_sequence: 0,
        closed_at: None,
    });
    let mut runtime = r.snapshot.clone();
    runtime.fence.local_generation = 30;
    runtime.sequence = 9;
    runtime.context = None;
    runtime.state = RuntimeState::Idle;
    runtime.position = None;
    let prepare = PrepareQueueBoundary {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: chrono::Utc::now(),
        runtime: runtime.clone(),
    };
    let prepared_transition = BoundaryTransition::Prepare {
        operation: r.operation_id,
        request: StoredRequest {
            bytes: serde_json::to_vec(&prepare).unwrap(),
            request: prepare,
        },
    };
    assert_eq!(
        apply_boundary(&mut snapshot, prepared_transition.clone()),
        Err(JournalError::Conflict)
    );
    let IdentifiedObservation::Ordinary { request: original } = &r.eof else {
        unreachable!()
    };
    apply_boundary(
        &mut snapshot,
        BoundaryTransition::AcceptedAcknowledged {
            operation: r.operation_id,
            receipt: NormalObservationReceipt::Ordinary {
                receipt: OrdinaryViewingReceipt {
                    command_id: original.command_id,
                    viewing_id: original.binding.viewing_id,
                    accepted_event_sequence: original.event_sequence,
                    viewing_revision: 11,
                    ordinary_watch_revision: 17,
                    global_watch_revision: 28,
                    completion_applied: false,
                    playback_closed: true,
                },
            },
        },
    )
    .unwrap();
    apply_boundary(&mut snapshot, prepared_transition).unwrap();
    fact.sequence = 2;
    fact.state = QueueBoundaryState::LoadAuthorized;
    fact.execution_id = Some(Uuid::from_u128(60));
    apply_boundary(&mut snapshot, BoundaryTransition::Receipt(fact.clone()))
        .unwrap();
    let record = &snapshot.boundaries.as_ref().unwrap()[&r.operation_id];
    assert!(record.permit.is_none());
    assert_eq!(
        snapshot.boundary_executor(record).unwrap().instance_id,
        Uuid::from_u128(50)
    );
    snapshot.executor.as_mut().unwrap().closed_at = Some(0);
    let wrong = RetireQueueBoundary {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: chrono::Utc::now(),
        original_auth_session_id: snapshot.scope.auth_session_id,
        execution_id: fact.execution_id,
        expected: runtime.fence.clone(),
        quiescence: r.closed_executor.clone(),
    };
    assert_eq!(
        apply_boundary(
            &mut snapshot,
            BoundaryTransition::RetirementPrepared {
                operation: r.operation_id,
                request: StoredRequest {
                    bytes: serde_json::to_vec(&wrong).unwrap(),
                    request: wrong
                }
            }
        ),
        Err(JournalError::Conflict)
    );
    let correct = RetireQueueBoundary {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: chrono::Utc::now(),
        original_auth_session_id: snapshot.scope.auth_session_id,
        execution_id: fact.execution_id,
        expected: runtime.fence,
        quiescence: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::from_u128(50),
            dispatch_barrier: 0,
            drained_through: 0,
        },
    };
    apply_boundary(
        &mut snapshot,
        BoundaryTransition::RetirementPrepared {
            operation: r.operation_id,
            request: StoredRequest {
                bytes: serde_json::to_vec(&correct).unwrap(),
                request: correct,
            },
        },
    )
    .unwrap();
}
