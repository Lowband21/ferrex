//! Historical executor rows exercise persistence, never native closure seals.
use super::*;

#[tokio::test]
async fn replacement_lost_prepare_preserves_source_bytes_and_requires_target_retirement()
 {
    let mut boundary = super::super::queue_boundary::tests::source();
    boundary.snapshot.state = RuntimeState::Paused;
    let IdentifiedObservation::Ordinary { request: stop } = &mut boundary.eof
    else {
        unreachable!()
    };
    stop.terminal = ferrex_core::domain::watch::OrdinaryViewingTerminal::Stop;
    let stop = stop.clone();
    let normal_bytes = serde_json::to_vec(&stop).unwrap();
    let temporary = tempfile::tempdir().unwrap();
    let (journal, mut snapshot) = Journal::open(
        temporary.path().join("receiver"),
        Scope {
            origin: "http://fixture.invalid".into(),
            server_id: Uuid::from_u128(1),
            account_id: Uuid::from_u128(2),
            auth_session_id: Uuid::from_u128(3),
            device_session_id: Uuid::from_u128(4),
            incarnation: Some(boundary.snapshot.fence.incarnation),
        },
    )
    .await
    .unwrap();
    async fn write(journal: &Journal, snapshot: &mut Snapshot, t: Transition) {
        *snapshot = journal
            .submit(snapshot.version, t)
            .unwrap()
            .finish()
            .await
            .unwrap()
            .snapshot;
    }
    let source = ExecutorRecord {
        instance_id: Uuid::from_u128(40),
        native_owner_id: Uuid::from_u128(41),
        local_generation: 29,
        run_id: Uuid::from_u128(42),
        client_device_id: Uuid::from_u128(9),
        dispatch_sequence: 0,
        closed_at: None,
    };
    write(
        &journal,
        &mut snapshot,
        Transition::AttachExecutor(source.clone()),
    )
    .await;
    let operation = Uuid::from_u128(6);
    let mut original = boundary.snapshot.clone();
    original.sequence = 7;
    original.state = RuntimeState::Playing;
    let action = Action::PlaySelected {
        target: StartTarget::OrdinaryMedia {
            media_id: stop.binding.media_id,
            intent:
                ferrex_core::domain::watch::OrdinaryViewingStartIntent::Resume,
        },
        placement: Placement::Now,
    };
    let mut receipt = CommandReceipt {
        version: 1,
        operation_id: operation,
        sequence: 1,
        accepted_at: boundary.issued_at,
        expires_at: boundary.expires_at,
        expected: original.expected(),
        action: action.clone(),
        execution: Execution::Pending,
        execution_id: None,
        observed: None,
        reason: None,
    };
    write(
        &journal,
        &mut snapshot,
        Transition::Received(CommandEventPage {
            next_sequence: 1,
            events: vec![CommandDelivery {
                event_sequence: 1,
                payload_digest: "original-digest".into(),
                receipt: receipt.clone(),
            }],
        }),
    )
    .await;
    let request = AuthorizeCommand {
        payload_digest: "original-digest".into(),
        snapshot: original.clone(),
    };
    write(
        &journal,
        &mut snapshot,
        Transition::Authorization {
            operation,
            request: StoredRequest {
                bytes: serde_json::to_vec(&request).unwrap(),
                request,
            },
        },
    )
    .await;
    write(
        &journal,
        &mut snapshot,
        Transition::Permit(ExecutionPermit {
            execution_id: Uuid::from_u128(60),
            operation_id: operation,
            expires_at: boundary.expires_at,
            expected: original.expected(),
            action,
            prepared: None,
        }),
    )
    .await;
    write(
        &journal,
        &mut snapshot,
        Transition::Dispatch {
            operation,
            execution: Uuid::from_u128(60),
        },
    )
    .await;
    write(
        &journal,
        &mut snapshot,
        Transition::CloseExecutor {
            instance_id: source.instance_id,
            dispatch_barrier: 1,
        },
    )
    .await;
    let target = ExecutorRecord {
        instance_id: Uuid::from_u128(50),
        native_owner_id: Uuid::from_u128(51),
        local_generation: 30,
        dispatch_sequence: 0,
        closed_at: None,
        ..source.clone()
    };
    write(
        &journal,
        &mut snapshot,
        Transition::RotateExecutor {
            previous: source.instance_id,
            next: target.clone(),
        },
    )
    .await;
    let mut runtime = boundary.snapshot.clone();
    runtime.sequence = 9;
    runtime.fence.local_generation = 30;
    runtime.context = None;
    runtime.position = None;
    runtime.state = RuntimeState::Idle;
    let request = AuthorizeOrdinaryReplacement {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: chrono::Utc::now(),
        source_execution_id: Uuid::from_u128(60),
        source_snapshot: boundary.snapshot.clone(),
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: source.instance_id,
            dispatch_barrier: 1,
            drained_through: 1,
        },
        stopped: boundary.eof.clone(),
        runtime: runtime.clone(),
    };
    write(
        &journal,
        &mut snapshot,
        Transition::Replacement(ReplacementTransition::Prepared {
            operation,
            request: ReplacementRequest::Ordinary(StoredRequest {
                bytes: serde_json::to_vec(&request).unwrap(),
                request: request.clone(),
            }),
            normal_request_bytes: normal_bytes.clone(),
        }),
    )
    .await;
    assert_eq!(
        snapshot
            .original_executor(&snapshot.records[&operation])
            .unwrap()
            .instance_id,
        source.instance_id
    );
    // A lost first response is later factual execution evidence, never a permit.
    receipt.sequence = 2;
    receipt.execution = Execution::Authorized;
    receipt.execution_id = Some(Uuid::from_u128(61));
    write(
        &journal,
        &mut snapshot,
        Transition::Receipt(receipt.clone()),
    )
    .await;
    let record = &snapshot.records[&operation];
    assert!(record.replacement.as_ref().unwrap().permit.is_none());
    assert_eq!(
        record.permit.as_ref().unwrap().execution_id,
        Uuid::from_u128(60)
    );
    assert_eq!(
        snapshot.original_executor(record).unwrap().instance_id,
        target.instance_id
    );
    assert_eq!(
        record.replacement.as_ref().unwrap().normal_request_bytes,
        normal_bytes
    );
    assert_eq!(
        record.replacement.as_ref().unwrap().request.observation(),
        &boundary.eof
    );
    let mut ack = ferrex_core::domain::watch::OrdinaryViewingReceipt {
        command_id: stop.command_id,
        viewing_id: stop.binding.viewing_id,
        accepted_event_sequence: 91,
        viewing_revision: 11,
        ordinary_watch_revision: 1,
        global_watch_revision: 1,
        completion_applied: false,
        playback_closed: true,
    };
    ack.viewing_id = Uuid::new_v4();
    assert_eq!(
        journal
            .submit(
                snapshot.version,
                Transition::Replacement(
                    ReplacementTransition::NormalAcknowledged {
                        operation,
                        receipt: NormalEofReceipt::Ordinary {
                            receipt: ack.clone()
                        }
                    }
                )
            )
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    );
    ack.viewing_id = stop.binding.viewing_id;
    write(
        &journal,
        &mut snapshot,
        Transition::Replacement(ReplacementTransition::NormalAcknowledged {
            operation,
            receipt: NormalEofReceipt::Ordinary { receipt: ack },
        }),
    )
    .await;
    write(
        &journal,
        &mut snapshot,
        Transition::CloseExecutor {
            instance_id: target.instance_id,
            dispatch_barrier: 0,
        },
    )
    .await;
    let mut retirement = RetireReceiverCommand {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: chrono::Utc::now(),
        original_auth_session_id: snapshot.scope.auth_session_id,
        execution_id: Uuid::from_u128(61),
        expected: runtime.fence.clone(),
        quiescence: request.closed_executor,
    };
    assert_eq!(
        journal
            .submit(
                snapshot.version,
                Transition::RetirementPrepared {
                    operation,
                    request: StoredRequest {
                        bytes: serde_json::to_vec(&retirement).unwrap(),
                        request: retirement.clone()
                    }
                }
            )
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    );
    retirement.quiescence = RetiredExecutorQuiescence {
        witness_id: Uuid::now_v7(),
        executor_instance_id: target.instance_id,
        dispatch_barrier: 0,
        drained_through: 0,
    };
    write(
        &journal,
        &mut snapshot,
        Transition::RetirementPrepared {
            operation,
            request: StoredRequest {
                bytes: serde_json::to_vec(&retirement).unwrap(),
                request: retirement,
            },
        },
    )
    .await;
    let path = temporary.path().join("receiver");
    journal.close().await.unwrap();
    let (journal, reopened) =
        Journal::open(path, snapshot.scope.clone()).await.unwrap();
    assert_eq!(reopened, snapshot);
    assert_eq!(
        reopened.records[&operation]
            .replacement
            .as_ref()
            .unwrap()
            .normal_request_bytes,
        normal_bytes
    );
    journal.close().await.unwrap();
}
