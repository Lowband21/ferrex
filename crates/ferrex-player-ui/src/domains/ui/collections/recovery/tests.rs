use super::*;
use ferrex_player_api::collection_authoring::*;
use serde_json::json;
fn intent() -> StoredAuthoringWrite {
    let request = CreateBrowseCollectionRequest {
        schema_version: 1,
        operation_id: Uuid::new_v4(),
        title: "Exact query".into(),
        input: BrowseCollectionInput::Expression {
            query: CollectionBrowseQuery {
                filters: Default::default(),
                search: None,
                expression: None,
                sort: Default::default(),
            },
        },
        expected_observation: BrowseCollectionObservation {
            query_hash: "query".into(),
            authority: CollectionAuthoringAuthority {
                server_id: Uuid::from_u128(2),
                policy_revision: 3,
                corpus_revision: 4,
            },
            ordered_membership_hash: "ordered".into(),
            member_count: 2,
        },
    };
    serde_json::from_value(json!({"version":1,"origin":"http://127.0.0.1:9","server_id":Uuid::from_u128(2),"account_id":Uuid::from_u128(1),"kind":"create","operation_id":request.operation_id,"collection_id":null,"base_revision":null,"body":serde_json::to_vec(&request).unwrap()})).unwrap()
}
#[test]
fn restart_preserves_exact_unknown_operation_and_rejects_stale_tickets() {
    let dir = tempfile::tempdir().unwrap();
    let intent = intent();
    let scope = Scope::of(&intent);
    let store = Journal::at(dir.path().into(), scope.clone()).unwrap();
    let prepared = store.prepare(intent.clone()).unwrap();
    let dispatched = store.advance(&prepared, Phase::Dispatching).unwrap();
    assert!(
        store
            .advance(
                &prepared,
                Phase::Rejected {
                    reason: "late".into()
                }
            )
            .is_err()
    );
    assert!(store.prepare(intent.clone()).is_err());
    assert!(
        Journal::at(dir.path().into(), scope.clone()).is_err(),
        "single scope writer"
    );
    drop(store);
    let store = Journal::at(dir.path().into(), scope).unwrap();
    let records = store.records().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].intent, intent);
    assert!(matches!(records[0].phase, Phase::Dispatching));
    assert!(
        store
            .advance(
                &dispatched,
                Phase::Rejected {
                    reason: "old incarnation".into()
                }
            )
            .is_err()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(store.path(intent.operation_id()))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}
#[test]
fn corrupt_payload_and_wrong_owner_fail_closed_without_eviction() {
    let dir = tempfile::tempdir().unwrap();
    let intent = intent();
    let scope = Scope::of(&intent);
    let store = Journal::at(dir.path().into(), scope.clone()).unwrap();
    store.prepare(intent.clone()).unwrap();
    let mut other = scope;
    other.account = Uuid::new_v4();
    let other_store = Journal::at(dir.path().into(), other).unwrap();
    assert!(other_store.records().unwrap().is_empty());
    assert!(other_store.prepare(intent.clone()).is_err());
    let path = store.path(intent.operation_id());
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    value["integrity"] = json!("corrupt");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(store.records().is_err());
    assert!(path.exists());
}
#[test]
fn storage_failure_keeps_dispatch_unresolved_and_receipt_identity_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let intent = intent();
    let store = Journal::at(dir.path().into(), Scope::of(&intent)).unwrap();
    let first = store.prepare(intent.clone()).unwrap();
    let ticket = store.advance(&first, Phase::Dispatching).unwrap();
    let mut receipt: CollectionAuthoringReceipt = serde_json::from_value(json!({"schema_version":1,"operation_id":Uuid::new_v4(),"payload_hash":"payload","collection_id":Uuid::new_v4(),"base_revision":null,"result_revision":1,"definition_hash":"definition","membership_hash":"members","member_count":2,"outcomes":[],"available":false,"replayed":true})).unwrap();
    assert!(
        store
            .advance(
                &ticket,
                Phase::Acknowledged {
                    receipt: receipt.clone()
                }
            )
            .is_err()
    );
    receipt.operation_id = intent.operation_id();
    receipt.payload_hash = intent.expected_payload_hash().unwrap().unwrap();
    // A real filesystem obstruction before rename must not erase the old file.
    let parent = store.0.directory.clone();
    let moved = parent.with_extension("held");
    fs::rename(&parent, &moved).unwrap();
    fs::write(&parent, b"blocked").unwrap();
    assert!(
        store
            .advance(
                &ticket,
                Phase::Acknowledged {
                    receipt: receipt.clone()
                }
            )
            .is_err()
    );
    fs::remove_file(&parent).unwrap();
    fs::rename(&moved, &parent).unwrap();
    assert!(matches!(
        store.records().unwrap()[0].phase,
        Phase::Dispatching
    ));
    store
        .0
        .fail_before_publish
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(
        store
            .advance(
                &ticket,
                Phase::Acknowledged {
                    receipt: receipt.clone()
                }
            )
            .is_err()
    );
    assert!(
        matches!(store.records().unwrap()[0].phase, Phase::Dispatching),
        "acknowledgement fsync completed but failed publication must retain uncertain record"
    );
    store
        .advance(&ticket, Phase::Acknowledged { receipt })
        .unwrap();
    assert!(
        matches!(&store.records().unwrap()[0].phase,Phase::Acknowledged{receipt} if !receipt.available)
    );
    assert!(
        store.advance(&ticket, Phase::Dispatching).is_err(),
        "deleted results cannot be dispatched again"
    );
}

#[test]
fn successful_saves_continue_past_capacity_without_retiring_uncertain_work() {
    let root = tempfile::tempdir().unwrap();
    let pending = intent();
    let scope = Scope::of(&pending);
    let store = Journal::at(root.path().into(), scope.clone()).unwrap();
    let ticket = store.prepare(pending.clone()).unwrap();
    store.advance(&ticket, Phase::Dispatching).unwrap();
    let mut stale = None;
    for _ in 0..(MAX_RECORDS * 2 + 3) {
        let next = intent();
        let prepared = store.prepare(next.clone()).unwrap();
        let dispatched = store.advance(&prepared, Phase::Dispatching).unwrap();
        let receipt=serde_json::from_value(json!({"schema_version":1,"operation_id":next.operation_id(),"payload_hash":next.expected_payload_hash().unwrap().unwrap(),"collection_id":Uuid::new_v4(),"base_revision":null,"result_revision":1,"definition_hash":"definition","membership_hash":"members","member_count":2,"outcomes":[],"available":true,"replayed":false})).unwrap();
        store
            .advance(&dispatched, Phase::Acknowledged { receipt })
            .unwrap();
        stale.get_or_insert(prepared);
    }
    assert!(store.advance(&stale.unwrap(), Phase::Dispatching).is_err());
    let records = store.records().unwrap();
    assert!(records.len() <= MAX_RECORDS);
    assert!(
        records
            .iter()
            .any(|r| r.intent == pending
                && matches!(r.phase, Phase::Dispatching))
    );
    drop(store);
    let reopened = Journal::at(root.path().into(), scope).unwrap();
    assert!(
        reopened
            .records()
            .unwrap()
            .iter()
            .any(|r| r.intent == pending
                && matches!(r.phase, Phase::Dispatching))
    );
}

#[test]
fn readback_reconciles_ack_rename_then_directory_sync_failure_and_later_deletion()
 {
    let root = tempfile::tempdir().unwrap();
    let intent = intent();
    let store = Journal::at(root.path().into(), Scope::of(&intent)).unwrap();
    let prepared = store.prepare(intent.clone()).unwrap();
    let dispatched = store.advance(&prepared, Phase::Dispatching).unwrap();
    let mut receipt:CollectionAuthoringReceipt=serde_json::from_value(json!({"schema_version":1,"operation_id":intent.operation_id(),"payload_hash":intent.expected_payload_hash().unwrap().unwrap(),"collection_id":Uuid::new_v4(),"base_revision":null,"result_revision":1,"definition_hash":"definition","membership_hash":"members","member_count":2,"outcomes":[],"available":true,"replayed":false})).unwrap();
    store
        .0
        .fail_after_rename
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(
        store
            .advance(
                &dispatched,
                Phase::Acknowledged {
                    receipt: receipt.clone()
                }
            )
            .is_err()
    );
    assert!(
        matches!(
            store.records().unwrap()[0].phase,
            Phase::Acknowledged { .. }
        ),
        "renamed receipt is visible although directory durability failed"
    );
    let current = store.ticket(intent.operation_id()).unwrap();
    receipt.replayed = true;
    let reconciled = store
        .advance(
            &current,
            Phase::Acknowledged {
                receipt: receipt.clone(),
            },
        )
        .unwrap();
    receipt.available = false;
    let deleted = store
        .advance(
            &reconciled,
            Phase::Acknowledged {
                receipt: receipt.clone(),
            },
        )
        .unwrap();
    receipt.available = true;
    assert!(
        store
            .advance(&deleted, Phase::Acknowledged { receipt })
            .is_err(),
        "deleted result must never be resurrected"
    );
    assert!(store.advance(&deleted, Phase::Dispatching).is_err());
}
