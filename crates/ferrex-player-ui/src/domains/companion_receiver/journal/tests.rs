use super::*;
use chrono::Utc;
fn scope() -> Scope {
    Scope {
        origin: "http://fixture.invalid".into(),
        server_id: Uuid::from_u128(1),
        account_id: Uuid::from_u128(2),
        auth_session_id: Uuid::from_u128(3),
        device_session_id: Uuid::from_u128(4),
        incarnation: Uuid::from_u128(5),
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
                        incarnation: scope().incarnation,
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
fn companion_receiver_journal_namespace_capacity_never_evicts_another_scope() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    for auth in 1..=8 {
        let mut scope = scope();
        scope.auth_session_id = Uuid::from_u128(auth);
        drop(Store::open(&root, scope).unwrap());
    }
    let mut ninth = scope();
    ninth.auth_session_id = Uuid::from_u128(99);
    assert!(matches!(
        Store::open(&root, ninth),
        Err(JournalError::Capacity)
    ));
    let index: Vec<String> =
        serde_json::from_slice(&fs::read(root.join("index.json")).unwrap())
            .unwrap();
    assert_eq!(index.len(), 8);
}
