use super::*;
use chrono::Utc;
fn scope() -> Scope {
    Scope {
        origin: "http://fixture.invalid".into(),
        server_id: Uuid::from_u128(1),
        account_id: Uuid::from_u128(2),
        auth_session_id: Uuid::from_u128(3),
        device_session_id: Uuid::from_u128(4),
        incarnation: Some(Uuid::from_u128(5)),
    }
}
fn page() -> CommandEventPage {
    CommandEventPage {
        next_sequence: 7,
        events: vec![CommandDelivery {
            event_sequence: 7,
            payload_digest: "server-supplied-digest".into(),
            receipt: CommandReceipt {
                version: 1,
                operation_id: Uuid::from_u128(6),
                sequence: 1,
                accepted_at: Utc::now(),
                expires_at: Utc::now() + chrono::Duration::seconds(30),
                expected: ExpectedPlayback {
                    fence: ReceiverFence {
                        incarnation: scope().incarnation.unwrap(),
                        control_epoch: 1,
                        local_generation: 1,
                    },
                    snapshot_sequence: 1,
                    context: None,
                },
                action: Action::SetMuted { muted: true },
                execution: Execution::Pending,
                execution_id: None,
                observed: None,
                reason: None,
            },
        }],
    }
}
#[tokio::test]
async fn companion_receiver_journal_lock_cancelled_wait_and_cursor_are_durable()
{
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let (journal, snapshot) =
        Journal::open(root.clone(), scope()).await.unwrap();
    assert_eq!(snapshot.cursor, 0);
    assert!(matches!(
        Journal::open(root.clone(), scope()).await,
        Err(JournalError::Locked)
    ));
    let pending = journal.submit(0, Transition::Received(page())).unwrap();
    drop(pending);
    journal.close().await.unwrap();
    let (journal, snapshot) =
        Journal::open(root.clone(), scope()).await.unwrap();
    assert_eq!(snapshot.cursor, 7);
    assert_eq!(snapshot.records.len(), 1);
    let result = journal
        .submit(
            snapshot.version,
            Transition::Dispatch {
                operation: Uuid::from_u128(6),
                execution: Uuid::new_v4(),
            },
        )
        .unwrap()
        .finish()
        .await;
    assert_eq!(result, Err(JournalError::Conflict));
    journal.revoke();
    assert!(matches!(
        journal
            .submit(snapshot.version, Transition::Unknown(Uuid::from_u128(6))),
        Err(JournalError::Revoked)
    ));
    journal.close().await.unwrap();
}
#[tokio::test]
async fn companion_receiver_journal_corruption_and_orphan_replace_are_not_empty_truth()
 {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let (journal, _) = Journal::open(root.clone(), scope()).await.unwrap();
    journal.close().await.unwrap();
    let index: Vec<String> =
        serde_json::from_slice(&fs::read(root.join("index.json")).unwrap())
            .unwrap();
    let state = root.join(&index[0]).join("state.json");
    let original = fs::read(&state).unwrap();
    fs::write(&state, b"{}").unwrap();
    assert!(matches!(
        Journal::open(root.clone(), scope()).await,
        Err(JournalError::Corrupt)
    ));
    fs::write(&state, original).unwrap();
    fs::write(
        state.parent().unwrap().join("replace-orphan.tmp"),
        b"unacknowledged",
    )
    .unwrap();
    assert!(matches!(
        Journal::open(root, scope()).await,
        Err(JournalError::Corrupt)
    ));
}
#[tokio::test]
async fn companion_receiver_journal_server_digest_and_immutable_intake_survive_reopen()
 {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let (journal, _) = Journal::open(root.clone(), scope()).await.unwrap();
    let original = page();
    let durable = journal
        .submit(0, Transition::Received(original.clone()))
        .unwrap()
        .finish()
        .await
        .unwrap();
    let mut changed = original;
    changed.next_sequence = 8;
    changed.events[0].event_sequence = 8;
    changed.events[0].payload_digest = "changed digest".into();
    assert_eq!(
        journal
            .submit(durable.version, Transition::Received(changed))
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    );
    journal.close().await.unwrap();
    let (journal, snapshot) = Journal::open(root, scope()).await.unwrap();
    assert_eq!(
        snapshot.records[&Uuid::from_u128(6)]
            .delivery
            .payload_digest,
        "server-supplied-digest"
    );
    assert!(snapshot.records[&Uuid::from_u128(6)].permit.is_none());
    journal.close().await.unwrap();
}

#[test]
fn companion_receiver_journal_uncertain_sync_boundary_is_not_a_durable_ack() {
    for stage in [1, 2] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("receiver");
        let mut store = Store::open(&root, scope()).unwrap();
        IO_FAULT.with(|fault| fault.set(stage));
        let result = store.write(0, Transition::Received(page()));
        IO_FAULT.with(|fault| fault.set(0));
        assert_eq!(result, Err(JournalError::Uncertain));
        assert_eq!(store.snapshot.version, 0);
        drop(store);
        let reopened = Store::open(&root, scope());
        if stage == 1 {
            assert!(
                matches!(reopened, Err(JournalError::Corrupt)),
                "an orphan synced temporary file cannot become executable truth"
            );
        } else {
            let store = reopened.unwrap();
            assert_eq!(store.snapshot.version, 1);
            assert_eq!(store.snapshot.cursor, 7);
            assert!(
                store
                    .snapshot
                    .records
                    .values()
                    .all(|record| record.permit.is_none())
            );
        }
    }
}
#[test]
fn companion_receiver_journal_incarnation_history_has_no_lifetime_capacity() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let mut retained = Vec::new();
    for incarnation in 100..132 {
        let mut scope = scope();
        scope.incarnation = Some(Uuid::from_u128(incarnation));
        let mut store = Store::open(&root, scope.clone()).unwrap();
        let mut delivery = page();
        delivery.events[0].receipt.expected.fence.incarnation =
            scope.incarnation.unwrap();
        store.write(0, Transition::Received(delivery)).unwrap();
        store
            .write(1, Transition::Unknown(Uuid::from_u128(6)))
            .unwrap();
        retained.push((
            scope,
            store.path.clone(),
            fs::read(&store.path).unwrap(),
        ));
    }
    // Registration binding has the same lifetime requirement as cold opening.
    let mut unbound = scope();
    unbound.incarnation = None;
    let mut store = Store::open(&root, unbound).unwrap();
    let presence =
        serde_json::from_value(super::super::enrollment::tests::presence())
            .unwrap();
    assert_eq!(store.bind_receiver(0, presence).unwrap().scope, scope());
    drop(store);
    assert_eq!(
        read_scope_index(&root.join("index.json")).unwrap().len(),
        34
    );
    for (scope, path, bytes) in retained {
        let store = Store::open(&root, scope).unwrap();
        assert!(store.snapshot.records[&Uuid::from_u128(6)].unknown);
        assert!(store.snapshot.records[&Uuid::from_u128(6)].permit.is_none());
        assert_eq!(
            fs::read(path).unwrap(),
            bytes,
            "new incarnations must not rewrite or replay uncertain history"
        );
    }
    // Validation must inspect the entire directory, including entries beyond
    // the former twelve-entry scan window.
    fs::write(root.join("unindexed-history"), b"retained").unwrap();
    assert!(matches!(
        Store::open(&root, scope()),
        Err(JournalError::Corrupt)
    ));
}

#[test]
fn companion_receiver_journal_index_streams_more_than_sixty_four_kibibytes() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("index.json");
    let keys: Vec<_> = (0..1100).map(|n| format!("{n:064x}")).collect();
    write_scope_index(&path, &keys).unwrap();
    assert!(fs::metadata(&path).unwrap().len() > 64 * 1024);
    assert_eq!(read_scope_index(&path).unwrap(), keys);
    for malformed in [
        format!("[\"{}\"]", "a".repeat(65)),
        format!("[\"{}\",\"{}\"]", keys[0], keys[0]),
        format!("[\"{}\",]", keys[0]),
        format!("[\"{}\"] trailing", keys[0]),
    ] {
        fs::write(&path, malformed).unwrap();
        assert_eq!(
            read_scope_index(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[tokio::test]
async fn executor_retirement_dispatch_barrier_survives_cancelled_wait_and_blocks_later_dispatch()
 {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let (journal, _) = Journal::open(root.clone(), scope()).await.unwrap();
    let received = journal
        .submit(0, Transition::Received(page()))
        .unwrap()
        .finish()
        .await
        .unwrap();
    let operation = page().events[0].receipt.operation_id;
    let record = ExecutorRecord {
        instance_id: Uuid::from_u128(10),
        native_owner_id: Uuid::from_u128(11),
        local_generation: 1,
        run_id: Uuid::from_u128(12),
        client_device_id: Uuid::from_u128(13),
        dispatch_sequence: 0,
        closed_at: None,
    };
    let attached = journal
        .submit(received.version, Transition::AttachExecutor(record.clone()))
        .unwrap()
        .finish()
        .await
        .unwrap();
    let wire = AuthorizeCommand {
        payload_digest: "server-supplied-digest".into(),
        snapshot: ReceiverSnapshot {
            native_observation_revision: None,
            version: 1,
            fence: page().events[0].receipt.expected.fence.clone(),
            sequence: 1,
            context: None,
            state: RuntimeState::Idle,
            position: None,
            volume: None,
            audio_tracks: vec![],
            subtitle_tracks: vec![],
            selected_audio: None,
            selected_subtitle: None,
            capabilities: ReceiverCapabilities::default(),
        },
    };
    let authorized = journal
        .submit(
            attached.version,
            Transition::Authorization {
                operation,
                request: StoredRequest {
                    bytes: serde_json::to_vec(&wire).unwrap(),
                    request: wire,
                },
            },
        )
        .unwrap()
        .finish()
        .await
        .unwrap();
    let permit = ExecutionPermit {
        operation_id: operation,
        execution_id: Uuid::from_u128(14),
        expected: page().events[0].receipt.expected.clone(),
        action: page().events[0].receipt.action.clone(),
        prepared: None,
        expires_at: Utc::now() + chrono::Duration::seconds(30),
    };
    let permitted = journal
        .submit(authorized.version, Transition::Permit(permit.clone()))
        .unwrap()
        .finish()
        .await
        .unwrap();
    drop(
        journal
            .submit(
                permitted.version,
                Transition::Dispatch {
                    operation,
                    execution: permit.execution_id,
                },
            )
            .unwrap(),
    );
    journal.close().await.unwrap();
    let (journal, snapshot) =
        Journal::open(root.clone(), scope()).await.unwrap();
    assert_eq!(snapshot.executor.as_ref().unwrap().dispatch_sequence, 1);
    assert_eq!(snapshot.records[&operation].dispatch_sequence, Some(1));
    assert_eq!(
        snapshot.executor.as_ref().unwrap().instance_id,
        record.instance_id
    );
    assert!(matches!(
        journal
            .submit(
                snapshot.version,
                Transition::CloseExecutor {
                    instance_id: record.instance_id,
                    dispatch_barrier: 0
                }
            )
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    ));
    let closed = journal
        .submit(
            snapshot.version,
            Transition::CloseExecutor {
                instance_id: record.instance_id,
                dispatch_barrier: 1,
            },
        )
        .unwrap()
        .finish()
        .await
        .unwrap();
    assert_eq!(
        closed.snapshot.executor.as_ref().unwrap().closed_at,
        Some(1)
    );
    assert!(matches!(
        journal
            .submit(
                closed.version,
                Transition::Dispatch {
                    operation,
                    execution: permit.execution_id
                }
            )
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    ));
    journal.close().await.unwrap();
    let (journal, snapshot) = Journal::open(root, scope()).await.unwrap();
    assert_eq!(snapshot.executor.as_ref().unwrap().closed_at, Some(1));
    journal.close().await.unwrap();
}
#[tokio::test]
async fn executor_retirement_legacy_checksum_is_preserved_and_prior_dispatch_is_not_backfilled()
 {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let (journal, _) = Journal::open(root.clone(), scope()).await.unwrap();
    let saved = journal
        .submit(0, Transition::Received(page()))
        .unwrap()
        .finish()
        .await
        .unwrap();
    journal.close().await.unwrap();
    let index: Vec<String> =
        serde_json::from_slice(&fs::read(root.join("index.json")).unwrap())
            .unwrap();
    let path = root.join(&index[0]).join("state.json");
    let mut legacy = saved.snapshot;
    legacy.records.values_mut().next().unwrap().dispatch_started = true;
    let value = serde_json::to_value(&legacy).unwrap();
    assert!(value.get("executor").is_none());
    assert!(value.get("enrollment").is_none());
    assert!(
        value["records"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .get("dispatch_sequence")
            .is_none()
    );
    write_snapshot(&path, &legacy).unwrap();
    let original_bytes = fs::read(&path).unwrap();
    let (journal, snapshot) = Journal::open(root, scope()).await.unwrap();
    assert_eq!(snapshot, legacy);
    assert_eq!(fs::read(path).unwrap(), original_bytes);
    assert!(matches!(
        journal
            .submit(
                snapshot.version,
                Transition::AttachExecutor(ExecutorRecord {
                    instance_id: Uuid::new_v4(),
                    native_owner_id: Uuid::new_v4(),
                    local_generation: 1,
                    run_id: Uuid::new_v4(),
                    client_device_id: Uuid::new_v4(),
                    dispatch_sequence: 0,
                    closed_at: None,
                })
            )
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    ));
    journal.close().await.unwrap();
    let mut unbound = scope();
    unbound.incarnation = None;
    let (journal, _) =
        Journal::open(temporary.path().join("receiver"), unbound)
            .await
            .unwrap();
    let wire = ferrex_core::api::types::companion::RegisterReceiver {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        expected_incarnation: None,
        platform: ferrex_core::api::types::companion::ReceiverPlatform::Iced,
        protocol_version: 1,
        supported_actions: vec![],
    };
    assert!(
        matches!(
            journal
                .submit(
                    0,
                    Transition::RegistrationPrepared {
                        request_id: wire.request_id,
                        bytes: serde_json::to_vec(&wire).unwrap()
                    }
                )
                .unwrap()
                .finish()
                .await,
            Err(JournalError::Conflict)
        ),
        "initial C1 enrollment cannot bypass an undrained legacy native dispatch"
    );
    journal.close().await.unwrap();
}
#[tokio::test]
async fn executor_retirement_factual_enrollment_zero_and_pending_epoch_reconciliation()
 {
    let temporary = tempfile::tempdir().unwrap();
    let (journal, _) =
        Journal::open(temporary.path().join("receiver"), scope())
            .await
            .unwrap();
    let seed = EnrollmentSeed {
        control_epoch: 0,
        local_sequence: 0,
        snapshot_sequence: Some(15),
    };
    let enrolled = journal
        .submit(0, Transition::Enrolled(seed.clone()))
        .unwrap()
        .finish()
        .await
        .unwrap();
    assert_eq!(enrolled.snapshot.enrollment, Some(seed));
    let wire =
        ferrex_core::api::types::companion::operations::LocalSupersession {
            expected_control_epoch: 0,
            local_sequence: 1,
        };
    let prepared = journal
        .submit(
            enrolled.version,
            Transition::EpochPrepared(EpochRequest {
                expected_control_epoch: 0,
                local_sequence: 1,
                bytes: serde_json::to_vec(&wire).unwrap(),
            }),
        )
        .unwrap()
        .finish()
        .await
        .unwrap();
    let settled = journal
        .submit(
            prepared.version,
            Transition::Enrolled(EnrollmentSeed {
                control_epoch: 1,
                local_sequence: 1,
                snapshot_sequence: Some(15),
            }),
        )
        .unwrap()
        .finish()
        .await
        .unwrap();
    assert_eq!(
        settled.snapshot.epoch.as_ref().unwrap().acknowledged,
        Some(1)
    );
    assert!(matches!(
        journal
            .submit(
                settled.version,
                Transition::Enrolled(EnrollmentSeed {
                    control_epoch: 0,
                    local_sequence: 0,
                    snapshot_sequence: Some(15)
                })
            )
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    ));
    journal.close().await.unwrap();
}

#[test]
fn c1_reenrollment_scope_requires_original_close_and_preserves_original_bytes()
{
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    for incarnation in 100..112 {
        let mut historical = scope();
        historical.incarnation = Some(Uuid::from_u128(incarnation));
        drop(Store::open(&root, historical).unwrap());
    }
    let mut store = Store::open(&root, scope()).unwrap();
    let executor = ExecutorRecord {
        instance_id: Uuid::from_u128(10),
        native_owner_id: Uuid::from_u128(11),
        local_generation: 1,
        run_id: Uuid::from_u128(12),
        client_device_id: Uuid::from_u128(13),
        dispatch_sequence: 0,
        closed_at: None,
    };
    store
        .write(0, Transition::AttachExecutor(executor.clone()))
        .unwrap();
    let origin = ReenrollmentOrigin {
        original: scope(),
        client_device_id: executor.client_device_id,
        native_owner_id: Some(executor.native_owner_id),
        local_generation: Some(executor.local_generation),
        cas: None,
    };
    let mut replacement = scope();
    replacement.auth_session_id = Uuid::from_u128(30);
    replacement.incarnation = None;
    assert!(
        matches!(
            store.reenrollment_scope(1, replacement.clone(), origin.clone()),
            Err(JournalError::Conflict)
        ),
        "an admitted scope transition cannot replace an open original executor"
    );
    store
        .write(
            1,
            Transition::CloseExecutor {
                instance_id: executor.instance_id,
                dispatch_barrier: 0,
            },
        )
        .unwrap();
    let original_path = store.path.clone();
    let original_bytes = fs::read(&original_path).unwrap();
    let next = store
        .reenrollment_scope(2, replacement.clone(), origin.clone())
        .unwrap();
    assert_eq!(next.scope, replacement);
    assert!(next.records.is_empty());
    assert!(next.executor.is_none());
    assert_eq!(next.reenrollment, Some(origin.clone()));
    assert_eq!(fs::read(original_path).unwrap(), original_bytes);
    let mut incompatible = origin;
    incompatible.native_owner_id = Some(Uuid::from_u128(99));
    assert!(matches!(
        store.reenrollment_scope(0, replacement.clone(), incompatible),
        Err(JournalError::Conflict)
    ));
    assert_eq!(
        store.snapshot.scope, replacement,
        "refusal cannot mutate the current writer scope"
    );
}

#[test]
fn selected_retirement_keeps_submitted_receipt_fence_and_actual_allocated_authority_separate()
 {
    use ferrex_core::domain::watch::OrdinaryViewingStartIntent;
    use ferrex_core::player_prelude::{MediaID, MovieID};
    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::open(temp.path(), scope()).unwrap();
    let mut delivery = page();
    delivery.events[0].receipt.action = Action::PlaySelected {
        target: StartTarget::OrdinaryMedia {
            media_id: MediaID::Movie(MovieID::new_uuid()),
            intent: OrdinaryViewingStartIntent::Resume,
        },
        placement: Placement::Now,
    };
    let submitted = delivery.events[0].receipt.clone();
    let operation = submitted.operation_id;
    store.write(0, Transition::Received(delivery)).unwrap();
    let executor = ExecutorRecord {
        instance_id: Uuid::from_u128(10),
        native_owner_id: Uuid::from_u128(11),
        local_generation: 2,
        run_id: Uuid::from_u128(12),
        client_device_id: Uuid::from_u128(13),
        dispatch_sequence: 0,
        closed_at: None,
    };
    store
        .write(1, Transition::AttachExecutor(executor.clone()))
        .unwrap();
    let mut allocated = submitted.expected.fence.clone();
    allocated.local_generation = 2;
    let request = AuthorizeCommand {
        payload_digest: "server-supplied-digest".into(),
        snapshot: ReceiverSnapshot {
            native_observation_revision: None,
            version: 1,
            fence: allocated.clone(),
            sequence: 2,
            context: None,
            state: RuntimeState::Idle,
            position: None,
            volume: None,
            audio_tracks: vec![],
            subtitle_tracks: vec![],
            selected_audio: None,
            selected_subtitle: None,
            capabilities: ReceiverCapabilities::default(),
        },
    };
    store
        .write(
            2,
            Transition::Authorization {
                operation,
                request: StoredRequest {
                    bytes: serde_json::to_vec(&request).unwrap(),
                    request,
                },
            },
        )
        .unwrap();
    // Lost authorization acknowledgement: factual GET supplies only its original
    // execution locator. No live permit or native quiescence is fabricated.
    let mut receipt = submitted.clone();
    receipt.execution = Execution::Authorized;
    receipt.execution_id = Some(Uuid::from_u128(21));
    receipt.sequence = 2;
    let recovery = RetiredCommandFacts {
        channel_start_outcome: None,
        version: 1,
        original_auth_session_id: scope().auth_session_id,
        endpoint: RecoveredEndpoint::Receiver,
        authority_retired: true,
        requires_fresh_selection: true,
        last_receipt: receipt.clone(),
        effect_unknown: true,
        target_failed_before_effect: None,
    };
    store.write(3, Transition::RetiredFacts(recovery)).unwrap();
    store
        .write(
            4,
            Transition::CloseExecutor {
                instance_id: executor.instance_id,
                dispatch_barrier: 0,
            },
        )
        .unwrap();
    let packet = RetireReceiverCommand {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        original_auth_session_id: scope().auth_session_id,
        execution_id: Uuid::from_u128(21),
        expected: allocated.clone(),
        quiescence: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: executor.instance_id,
            dispatch_barrier: 0,
            drained_through: 0,
        },
    };
    store
        .write(
            5,
            Transition::RetirementPrepared {
                operation,
                request: StoredRequest {
                    bytes: serde_json::to_vec(&packet).unwrap(),
                    request: packet.clone(),
                },
            },
        )
        .unwrap();
    store
        .write(6, Transition::RetirementDispatched(operation))
        .unwrap();
    receipt.execution = Execution::Superseded;
    receipt.sequence = 3;
    receipt.reason = Some("mutable_factual_retirement_reason".into());
    let facts = RetiredReceiverFacts {
        version: 1,
        operation_id: operation,
        request_id: packet.request_id,
        witness_id: packet.quiescence.witness_id,
        authority_retired: true,
        requires_fresh_selection: true,
        effect_unknown: true,
        receipt,
        target_failed_before_effect: None,
    };
    assert_ne!(facts.receipt.expected.fence, packet.expected);
    let mut wrong = facts.clone();
    wrong.receipt.expected.fence = allocated;
    assert!(matches!(
        store.write(7, Transition::ReceiverRetired(wrong)),
        Err(JournalError::Conflict)
    ));
    store
        .write(7, Transition::ReceiverRetired(facts.clone()))
        .unwrap();
    let record = &store.snapshot.records[&operation];
    assert_eq!(record.delivery.receipt.expected, submitted.expected);
    assert_eq!(record.retirement.as_ref().unwrap().request.request, packet);
    assert_eq!(record.retirement.as_ref().unwrap().response, Some(facts));
    assert!(record.permit.is_none());
    assert!(!record.dispatch_started);
}

#[test]
fn selected_target_no_load_fact_survives_reason_changes_and_cannot_be_downgraded()
 {
    let mut snapshot = Snapshot {
        native_stops: None,
        transfers: None,
        transfer_cursor: None,
        scope: scope(),
        version: 0,
        cursor: 0,
        records: BTreeMap::new(),
        boundaries: None,
        epoch: None,
        enrollment: None,
        executor: None,
        closed_executors: None,
        registration: None,
        closed_registrations: None,
        reenrollment: None,
    };
    apply(&mut snapshot, Transition::Received(page())).unwrap();
    let record = snapshot.records.values_mut().next().unwrap();
    let target = ReplacementTargetBeforeEffect {
        execution_id: Uuid::from_u128(21),
        expected: ReceiverFence {
            incarnation: scope().incarnation.unwrap(),
            control_epoch: 1,
            local_generation: 2,
        },
    };
    let facts = RetiredCommandFacts {
        channel_start_outcome: None,
        version: 1,
        original_auth_session_id: scope().auth_session_id,
        endpoint: RecoveredEndpoint::Receiver,
        authority_retired: true,
        requires_fresh_selection: true,
        last_receipt: record.delivery.receipt.clone(),
        effect_unknown: true,
        target_failed_before_effect: Some(target.clone()),
    };
    record.retired_facts = Some(facts);
    record.retired_facts.as_mut().unwrap().last_receipt.reason =
        Some("changed_aggregate_reason".into());
    assert!(admits_target_fact(record, Some(&target)));
    assert!(!admits_target_fact(record, None));
    let mut unrelated = target.clone();
    unrelated.execution_id = Uuid::from_u128(99);
    assert!(!admits_target_fact(record, Some(&unrelated)));
    assert!(
        record.permit.is_none(),
        "a typed target-stage fact supplies no execution authority"
    );
}

#[tokio::test]
async fn executor_rotation_requires_original_close_and_keeps_operation_barriers_after_reopen()
 {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let (journal, mut state) =
        Journal::open(root.clone(), scope()).await.unwrap();
    async fn write(
        journal: &Journal,
        state: &mut Snapshot,
        transition: Transition,
    ) {
        *state = journal
            .submit(state.version, transition)
            .unwrap()
            .finish()
            .await
            .unwrap()
            .snapshot;
    }
    let first = ExecutorRecord {
        instance_id: Uuid::from_u128(10),
        native_owner_id: Uuid::from_u128(11),
        local_generation: 1,
        run_id: Uuid::from_u128(12),
        client_device_id: Uuid::from_u128(13),
        dispatch_sequence: 0,
        closed_at: None,
    };
    let mut next = first.clone();
    next.instance_id = Uuid::from_u128(20);
    next.native_owner_id = Uuid::from_u128(21);
    next.local_generation = 2;
    write(
        &journal,
        &mut state,
        Transition::AttachExecutor(first.clone()),
    )
    .await;
    write(&journal, &mut state, Transition::Received(page())).await;
    let operation = page().events[0].receipt.operation_id;
    let snapshot = ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: page().events[0].receipt.expected.fence.clone(),
        sequence: 1,
        context: None,
        state: RuntimeState::Idle,
        position: None,
        volume: None,
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        selected_audio: None,
        selected_subtitle: None,
        capabilities: ReceiverCapabilities::default(),
    };
    let request = AuthorizeCommand {
        payload_digest: "server-supplied-digest".into(),
        snapshot,
    };
    write(
        &journal,
        &mut state,
        Transition::Authorization {
            operation,
            request: StoredRequest {
                bytes: serde_json::to_vec(&request).unwrap(),
                request,
            },
        },
    )
    .await;
    let permit = ExecutionPermit {
        execution_id: Uuid::from_u128(7),
        operation_id: operation,
        expires_at: Utc::now() + chrono::Duration::seconds(15),
        expected: page().events[0].receipt.expected.clone(),
        action: page().events[0].receipt.action.clone(),
        prepared: None,
    };
    write(&journal, &mut state, Transition::Permit(permit.clone())).await;
    write(
        &journal,
        &mut state,
        Transition::Dispatch {
            operation,
            execution: permit.execution_id,
        },
    )
    .await;
    assert!(matches!(
        journal
            .submit(
                state.version,
                Transition::RotateExecutor {
                    previous: first.instance_id,
                    next: next.clone()
                }
            )
            .unwrap()
            .finish()
            .await,
        Err(JournalError::Conflict)
    ));
    write(
        &journal,
        &mut state,
        Transition::CloseExecutor {
            instance_id: first.instance_id,
            dispatch_barrier: 1,
        },
    )
    .await;
    let original = state.records[&operation].clone();
    write(
        &journal,
        &mut state,
        Transition::RotateExecutor {
            previous: first.instance_id,
            next: next.clone(),
        },
    )
    .await;
    assert_eq!(state.records[&operation], original);
    assert_eq!(
        state.original_executor(&original).unwrap().closed_at,
        Some(1)
    );
    assert_eq!(
        state.executor.as_ref().unwrap().instance_id,
        next.instance_id
    );
    assert!(
        matches!(
            journal
                .submit(
                    state.version,
                    Transition::Dispatch {
                        operation,
                        execution: permit.execution_id
                    }
                )
                .unwrap()
                .finish()
                .await,
            Err(JournalError::Conflict)
        ),
        "old dispatch cannot adopt the newly opened native slot"
    );
    journal.close().await.unwrap();
    let (journal, reopened) = Journal::open(root, scope()).await.unwrap();
    assert_eq!(reopened, state);
    assert_eq!(
        reopened
            .original_executor(&reopened.records[&operation])
            .unwrap()
            .native_owner_id,
        first.native_owner_id
    );
    journal.close().await.unwrap();
}

#[test]
fn companion_receiver_channel_facts_never_restore_permit_or_erase_original_target_no_effect()
 {
    let temporary = tempfile::tempdir().unwrap();
    let mut store =
        Store::open(&temporary.path().join("receiver"), scope()).unwrap();
    let mut event = page();
    event.events[0].receipt.action = Action::PlaySelected {
        target: StartTarget::FiniteChannel {
            channel_id: Uuid::from_u128(19),
        },
        placement: Placement::Now,
    };
    let mut receipt = event.events[0].receipt.clone();
    let operation = receipt.operation_id;
    store.write(0, Transition::Received(event)).unwrap();
    let snapshot = ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            local_generation: 2,
            ..receipt.expected.fence.clone()
        },
        sequence: 8,
        context: None,
        state: RuntimeState::Idle,
        position: None,
        volume: None,
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        selected_audio: None,
        selected_subtitle: None,
        capabilities: ReceiverCapabilities::default(),
    };
    let request = AuthorizeCommand {
        payload_digest: "server-supplied-digest".into(),
        snapshot: snapshot.clone(),
    };
    store
        .write(
            1,
            Transition::Authorization {
                operation,
                request: StoredRequest {
                    bytes: serde_json::to_vec(&request).unwrap(),
                    request,
                },
            },
        )
        .unwrap();
    receipt.sequence = 2;
    receipt.execution = Execution::Unknown;
    receipt.execution_id = Some(Uuid::from_u128(20));
    let fact = ReplacementTargetBeforeEffect {
        execution_id: receipt.execution_id.unwrap(),
        expected: snapshot.fence.clone(),
    };
    let reply = ChannelStartReply::Facts {
        receipt: receipt.clone(),
        outcome: Some(ChannelStartOutcome::Prepared),
        target_failed_before_effect: Some(fact.clone()),
    };
    store
        .write(2, Transition::ChannelFacts(reply.clone()))
        .unwrap();
    assert!(store.snapshot.records[&operation].permit.is_none());
    let attempted = ChannelStartReply::Prepare {
        receipt: receipt.clone(),
        permit: ExecutionPermit {
            execution_id: fact.execution_id,
            operation_id: operation,
            expected: snapshot.expected(),
            action: receipt.action.clone(),
            expires_at: receipt.expires_at,
            prepared: None,
        },
    };
    assert_eq!(
        store.write(3, Transition::ChannelFacts(attempted)),
        Err(JournalError::Invalid)
    );
    let mut newer = receipt;
    newer.sequence = 3;
    newer.execution = Execution::Superseded;
    let erased = ChannelStartReply::Facts {
        receipt: newer.clone(),
        outcome: Some(ChannelStartOutcome::Prepared),
        target_failed_before_effect: None,
    };
    assert_eq!(
        store.write(3, Transition::ChannelFacts(erased)),
        Err(JournalError::Conflict)
    );
    assert_eq!(
        store.snapshot.records[&operation].channel_facts.as_ref(),
        Some(&reply)
    );
    store
        .write(
            3,
            Transition::ChannelFacts(ChannelStartReply::Facts {
                receipt: newer,
                outcome: Some(ChannelStartOutcome::Prepared),
                target_failed_before_effect: Some(fact),
            }),
        )
        .unwrap();
    drop(store);
    let reopened =
        Store::open(&temporary.path().join("receiver"), scope()).unwrap();
    assert!(matches!(
        reopened.snapshot.records[&operation].channel_facts,
        Some(ChannelStartReply::Facts {
            target_failed_before_effect: Some(_),
            ..
        })
    ));
    assert!(reopened.snapshot.records[&operation].permit.is_none());
}
