//! Persistent role/stage facts; executor rows are data, never native proofs.
use super::*;
#[tokio::test]
async fn transfer_lost_prepare_cannot_use_original_empty_executor_or_erase_target_closure()
 {
    let source = super::super::queue_boundary::tests::source();
    let incarnation = Uuid::from_u128(15);
    let mut idle = source.snapshot.clone();
    idle.fence.incarnation = incarnation;
    idle.fence.local_generation = 8;
    idle.sequence = 3;
    idle.state = RuntimeState::Idle;
    idle.context = None;
    idle.position = None;
    let operation = Uuid::from_u128(6);
    let destination_operation_id = Uuid::from_u128(7);
    let endpoint = |grant, expected, queue| TransferEndpoint {
        grant_id: Uuid::from_u128(grant),
        grant_revision: 1,
        expected,
        expected_queue_revision: queue,
    };
    let request = SubmitTransfer {
        version: 1,
        operation_id: operation,
        issued_at: source.issued_at,
        expires_at: source.expires_at,
        source: endpoint(16, source.snapshot.expected(), 2),
        destination: endpoint(17, idle.expected(), 0),
        destination_placement: Placement::Now,
    };
    let mut receipt = TransferReceipt {
        reliable: None,
        version: 1,
        operation_id: operation,
        destination_operation_id,
        sequence: 1,
        accepted_at: source.issued_at,
        expires_at: source.expires_at,
        source_incarnation: source.expected.fence.incarnation,
        destination_incarnation: incarnation,
        source_queue_revision: 2,
        destination_queue_revision: 0,
        state: TransferState::Accepted,
        ownership_committed: false,
        source_ownership_verified_at_close: false,
        source_execution_id: None,
        source_failed_before_effect: None,
        destination_execution_id: None,
        observed: None,
        target_failed_before_effect: None,
        reason: None,
    };
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("receiver");
    let (journal, mut snapshot) = Journal::open(
        path.clone(),
        Scope {
            origin: "http://fixture.invalid".into(),
            server_id: Uuid::from_u128(1),
            account_id: Uuid::from_u128(2),
            auth_session_id: Uuid::from_u128(3),
            device_session_id: Uuid::from_u128(4),
            incarnation: Some(incarnation),
        },
    )
    .await
    .unwrap();
    async fn write(j: &Journal, s: &mut Snapshot, t: Transition) {
        *s = j
            .submit(s.version, t)
            .unwrap()
            .finish()
            .await
            .unwrap()
            .snapshot;
    }
    write(
        &journal,
        &mut snapshot,
        Transition::Transfer(TransferTransition::Received(TransferEventPage {
            events: vec![TransferEvent {
                sequence: 1,
                delivery: TransferDelivery {
                    endpoint_operation_id: destination_operation_id,
                    payload_digest: "original-pair-digest".into(),
                    request,
                    receipt: receipt.clone(),
                },
            }],
            next_sequence: 1,
            more: false,
        })),
    )
    .await;
    write(
        &journal,
        &mut snapshot,
        Transition::Transfer(TransferTransition::Delivered(operation)),
    )
    .await;
    let empty = ExecutorRecord {
        instance_id: Uuid::from_u128(40),
        native_owner_id: Uuid::from_u128(41),
        local_generation: 8,
        run_id: Uuid::from_u128(42),
        client_device_id: Uuid::from_u128(10),
        dispatch_sequence: 0,
        closed_at: None,
    };
    write(
        &journal,
        &mut snapshot,
        Transition::AttachExecutor(empty.clone()),
    )
    .await;
    write(
        &journal,
        &mut snapshot,
        Transition::Transfer(TransferTransition::Bound {
            operation,
            executor: empty.instance_id,
        }),
    )
    .await;
    write(
        &journal,
        &mut snapshot,
        Transition::CloseExecutor {
            instance_id: empty.instance_id,
            dispatch_barrier: 0,
        },
    )
    .await;
    let target = ExecutorRecord {
        instance_id: Uuid::from_u128(50),
        native_owner_id: Uuid::from_u128(51),
        local_generation: 9,
        ..empty.clone()
    };
    write(
        &journal,
        &mut snapshot,
        Transition::RotateExecutor {
            previous: empty.instance_id,
            next: target.clone(),
        },
    )
    .await;
    idle.fence.local_generation = 9;
    idle.sequence = 4;
    let prepare = PrepareTransferDestination {
        request_id: Uuid::now_v7(),
        issued_at: chrono::Utc::now(),
        runtime: idle.clone(),
    };
    let preparation = TransferTransition::DestinationPreparation {
        operation,
        request: StoredRequest {
            bytes: serde_json::to_vec(&prepare).unwrap(),
            request: prepare,
        },
    };
    assert_eq!(
        journal
            .submit(snapshot.version, Transition::Transfer(preparation.clone()))
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    );
    receipt.sequence = 3;
    receipt.state = TransferState::SourcePausedObserved;
    receipt.source_execution_id = Some(Uuid::from_u128(60));
    write(
        &journal,
        &mut snapshot,
        Transition::Transfer(TransferTransition::Receipt(receipt.clone())),
    )
    .await;
    write(&journal, &mut snapshot, Transition::Transfer(preparation)).await;
    receipt.sequence = 4;
    receipt.state = TransferState::DestinationStartAuthorized;
    receipt.ownership_committed = true;
    receipt.destination_execution_id = Some(Uuid::from_u128(61));
    write(
        &journal,
        &mut snapshot,
        Transition::Transfer(TransferTransition::Receipt(receipt.clone())),
    )
    .await;
    let record = &snapshot.transfers.as_ref().unwrap()[&operation];
    assert!(record.destination_permit.is_none());
    assert_eq!(
        snapshot.transfer_executor(record).unwrap().instance_id,
        target.instance_id
    );
    write(
        &journal,
        &mut snapshot,
        Transition::CloseExecutor {
            instance_id: target.instance_id,
            dispatch_barrier: 0,
        },
    )
    .await;
    let mut retire = RetireTransferEndpoint {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: chrono::Utc::now(),
        original_auth_session_id: snapshot.scope.auth_session_id,
        execution_id: receipt.destination_execution_id,
        expected: idle.fence.clone(),
        quiescence: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: empty.instance_id,
            dispatch_barrier: 0,
            drained_through: 0,
        },
    };
    assert_eq!(
        journal
            .submit(
                snapshot.version,
                Transition::Transfer(TransferTransition::RetirementPrepared {
                    operation,
                    request: StoredRequest {
                        bytes: serde_json::to_vec(&retire).unwrap(),
                        request: retire.clone()
                    }
                })
            )
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    );
    retire.quiescence.executor_instance_id = target.instance_id;
    write(
        &journal,
        &mut snapshot,
        Transition::Transfer(TransferTransition::RetirementPrepared {
            operation,
            request: StoredRequest {
                bytes: serde_json::to_vec(&retire).unwrap(),
                request: retire.clone(),
            },
        }),
    )
    .await;
    write(
        &journal,
        &mut snapshot,
        Transition::Transfer(TransferTransition::RetirementDispatched(
            operation,
        )),
    )
    .await;
    let queue = QueueSnapshot {
        version: 1,
        revision: 0,
        entries: vec![],
        unavailable_entry_ids: vec![],
        continuation: None,
        boundary_pending: false,
    };
    let mut facts = RetiredTransferFacts {
        version: 1,
        original_auth_session_id: snapshot.scope.auth_session_id,
        endpoint: TransferEndpointRole::Destination,
        authority_retired: true,
        requires_fresh_selection: true,
        receipt,
        source_queue: queue.clone(),
        destination_queue: queue,
        source_pause_effect_unknown: false,
        destination_load_effect_unknown: true,
        source_retirement_witness_id: None,
        destination_retirement_witness_id: None,
    };
    write(
        &journal,
        &mut snapshot,
        Transition::Transfer(TransferTransition::Retired(facts.clone())),
    )
    .await;
    assert!(
        !snapshot.transfers.as_ref().unwrap()[&operation].retirement_complete()
    );
    facts.destination_retirement_witness_id =
        Some(retire.quiescence.witness_id);
    write(
        &journal,
        &mut snapshot,
        Transition::Transfer(TransferTransition::Retired(facts.clone())),
    )
    .await;
    assert!(
        snapshot.transfers.as_ref().unwrap()[&operation].retirement_complete()
    );
    facts.destination_retirement_witness_id = None;
    assert_eq!(
        journal
            .submit(
                snapshot.version,
                Transition::Transfer(TransferTransition::Retired(facts))
            )
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    );
    journal.close().await.unwrap();
    let (journal, reopened) =
        Journal::open(path, snapshot.scope.clone()).await.unwrap();
    assert_eq!(reopened, snapshot);
    assert!(
        reopened.transfers.as_ref().unwrap()[&operation]
            .destination_permit
            .is_none()
    );
    journal.close().await.unwrap();
}
