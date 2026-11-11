//! Disk evidence for the checkpoint-A writer. No manually reenacted writer.
use super::store::{StoreHandle, test_support};
use super::*;
use ferrex_player_api::history::HistoryRecord;
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
pub(super) struct Temp(pub(super) PathBuf);
impl Temp {
    pub(super) fn new() -> Self {
        let p = std::env::temp_dir()
            .join(format!("ferrex-history-test-{}", Uuid::new_v4()));
        std::fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn scope() -> Scope {
    Scope {
        origin: "http://127.0.0.1:1".into(),
        server_id: Uuid::from_u128(1),
        account_id: Uuid::from_u128(2),
    }
}
pub(super) fn admission(id: Uuid) -> Admission {
    Admission {
        id,
        recorded_at: Utc::now(),
        search: HistorySearch {
            query: "saved privately".into(),
            fields: vec![],
            filters: Default::default(),
            fuzzy: false,
            library: None,
            series: false,
        },
        discovery: None,
        provenance: Provenance {
            policy_revision: 1,
            corpus_revision: 1,
            observed_epoch: None,
            source: Source::Submitted,
        },
        qualification: Qualification::AwaitingCapability,
        local_sequence: 0,
    }
}
fn put(scope: &Scope, id: Uuid, mutation: Uuid) -> DurableHistoryCommand {
    let r = ferrex_player_api::history::HistoryPut {
        schema_version: 1,
        mutation_id: mutation,
        epoch: 1,
        expected_revision: None,
        record: HistoryRecord {
            schema_version: 1,
            id,
            recorded_at: Utc::now(),
            kind: ferrex_player_api::history::HistoryKind::Search,
            search: admission(id).search,
            discovery: None,
        },
    };
    serde_json::from_value(json!({"version":1,"origin":scope.origin,"server_id":scope.server_id,"account_id":scope.account_id,"kind":"put","entry_id":id,"body":serde_json::to_string(&r).unwrap()})).unwrap()
}
async fn apply(h: &StoreHandle, t: Transition) -> store::Completion {
    h.try_submit(t).unwrap().finish().await.unwrap()
}
async fn reopen(p: &Temp) -> (StoreHandle, store::Completion) {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match StoreHandle::open(p.0.clone(), scope()).await {
            Ok(v) => return v,
            Err(StoreError::Locked) if Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(2)).await
            }
            Err(e) => panic!("{e:?}"),
        }
    }
}
fn state_file(p: &Temp) -> PathBuf {
    use sha2::{Digest, Sha256};
    p.0.join("v1")
        .join(format!("{:x}", Sha256::digest(scope().origin.as_bytes())))
        .join(scope().server_id.to_string())
        .join(scope().account_id.to_string())
        .join("state.json")
}
#[tokio::test]
async fn held_search_discovery_and_migration_provenance_survive_restart() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    let search = admission(Uuid::new_v4());
    let mut discovery = admission(Uuid::new_v4());
    discovery.discovery = Some(DiscoveryReference::Awaiting {
        request_id: Uuid::new_v4(),
    });
    discovery.qualification = Qualification::AwaitingPortableReference;
    let source = MigrationSource {
        id: Uuid::new_v4(),
        fingerprint: "legacy-scope-stable-source".into(),
    };
    apply(&h, Transition::RegisterSource(source.clone())).await;
    discovery.provenance.source = Source::Legacy {
        source_id: source.id,
        source_entry_id: discovery.id,
        source_sequence: 12,
    };
    apply(&h, Transition::Admit(search.clone())).await;
    apply(&h, Transition::Admit(discovery.clone())).await;
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    h.revoke();
    drop(h);
    let (h, c) = reopen(&p).await;
    assert_eq!(
        c.snapshot.admissions[&search.id].qualification,
        Qualification::AwaitingCapability
    );
    assert_eq!(
        c.snapshot.admissions[&discovery.id].qualification,
        Qualification::AwaitingPortableReference
    );
    assert_eq!(
        c.snapshot.admissions[&discovery.id].provenance.source,
        discovery.provenance.source
    );
    assert_eq!(
        c.snapshot.migration_sources[&source.id].fingerprint,
        source.fingerprint
    );
    assert!(
        h.try_submit(Transition::RegisterSource(MigrationSource {
            id: Uuid::new_v4(),
            fingerprint: source.fingerprint
        }))
        .unwrap()
        .finish()
        .await
        .is_err()
    );
}
#[tokio::test]
async fn inflight_reopens_without_becoming_rejected_or_changing_bytes() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    let id = Uuid::new_v4();
    let cmd = put(&scope(), Uuid::new_v4(), id);
    let bytes = serde_json::to_vec(&cmd).unwrap();
    apply(&h, Transition::Stage(cmd)).await;
    apply(&h, Transition::Begin(id)).await;
    h.revoke();
    drop(h);
    let (_, c) = reopen(&p).await;
    assert_eq!(c.snapshot.outbox[&id].state, OutboxState::InFlight);
    assert_eq!(
        serde_json::to_vec(&c.snapshot.outbox[&id].command).unwrap(),
        bytes
    );
}
#[tokio::test]
async fn fsync_blocked_writer_does_not_block_revoke_or_publish_current_state() {
    let p = Temp::new();
    let armed = Arc::new(AtomicBool::new(false));
    let flag = armed.clone();
    let entered = Arc::new(tokio::sync::Notify::new());
    let signal = entered.clone();
    let (release, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let (h, _) = test_support::open(p.0.clone(), scope(), move |point| {
        if point == test_support::Point::BeforeRename
            && flag.load(Ordering::SeqCst)
        {
            signal.notify_one();
            wait.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        Ok(())
    })
    .await
    .unwrap();
    armed.store(true, Ordering::SeqCst);
    let id = Uuid::new_v4();
    let pending = h.try_submit(Transition::Admit(admission(id))).unwrap();
    entered.notified().await;
    // This call must return before release. It cannot acquire the writer mutex.
    h.revoke();
    assert_eq!(
        h.try_submit(Transition::Read).unwrap_err().error,
        StoreError::Revoked
    );
    release.send(()).unwrap();
    let old = pending.finish().await.unwrap();
    assert!(!old.is_current(&h));
    drop(h);
    let (new, current) = reopen(&p).await;
    assert!(current.snapshot.admissions.contains_key(&id));
    assert!(!old.is_current(&new));
}
#[tokio::test]
async fn bounded_queue_returns_original_admission_without_blocking() {
    let p = Temp::new();
    let armed = Arc::new(AtomicBool::new(false));
    let flag = armed.clone();
    let entered = Arc::new(tokio::sync::Notify::new());
    let signal = entered.clone();
    let (release, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let (h, _) = test_support::open(p.0.clone(), scope(), move |point| {
        if point == test_support::Point::BeforeRename
            && flag.swap(false, Ordering::SeqCst)
        {
            signal.notify_one();
            wait.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        Ok(())
    })
    .await
    .unwrap();
    armed.store(true, Ordering::SeqCst);
    let first = h
        .try_submit(Transition::Admit(admission(Uuid::new_v4())))
        .unwrap();
    entered.notified().await;
    let mut pending = vec![];
    for _ in 0..8 {
        pending.push(h.try_submit(Transition::Read).unwrap());
    }
    let id = Uuid::new_v4();
    let rejected = h.try_submit(Transition::Admit(admission(id))).unwrap_err();
    assert_eq!(rejected.error, StoreError::QueueFull);
    assert!(matches!(rejected.transition,Transition::Admit(a) if a.id==id));
    h.revoke();
    release.send(()).unwrap();
    first.finish().await.unwrap();
}
#[tokio::test]
async fn before_and_after_rename_failures_preserve_the_correct_disk_state() {
    for (point, committed) in [
        (test_support::Point::BeforeRename, false),
        (test_support::Point::AfterRename, true),
    ] {
        let p = Temp::new();
        let armed = Arc::new(AtomicBool::new(false));
        let flag = armed.clone();
        let (h, _) = test_support::open(p.0.clone(), scope(), move |at| {
            if at == point && flag.swap(false, Ordering::SeqCst) {
                Err(StoreError::Io)
            } else {
                Ok(())
            }
        })
        .await
        .unwrap();
        let first = Uuid::new_v4();
        apply(&h, Transition::Admit(admission(first))).await;
        armed.store(true, Ordering::SeqCst);
        let second = Uuid::new_v4();
        let e = h
            .try_submit(Transition::Admit(admission(second)))
            .unwrap()
            .finish()
            .await
            .unwrap_err();
        assert_eq!(
            e,
            if committed {
                StoreError::AmbiguousCommit
            } else {
                StoreError::Io
            }
        );
        drop(h);
        let (_, c) = reopen(&p).await;
        assert!(c.snapshot.admissions.contains_key(&first));
        assert_eq!(c.snapshot.admissions.contains_key(&second), committed);
    }
}
#[tokio::test]
async fn exclusive_lock_corruption_and_future_schema_fail_closed() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    assert!(matches!(
        StoreHandle::open(p.0.clone(), scope()).await,
        Err(StoreError::Locked)
    ));
    h.revoke();
    drop(h);
    let (h, c) = reopen(&p).await;
    drop(h);
    // Wait for the previous worker to release its lock before mutating fixture bytes.
    let (h, _) = reopen(&p).await;
    h.revoke();
    drop(h);
    let path = state_file(&p);
    let mut value = serde_json::to_value(&*c.snapshot).unwrap();
    value["version"] = json!(9);
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match StoreHandle::open(p.0.clone(), scope()).await {
            Err(StoreError::Locked) if Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(2)).await
            }
            Err(StoreError::Invalid) => break,
            other => {
                panic!("Expected preserved unsupported schema, got {other:?}")
            }
        }
    }
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(
            &std::fs::read(path).unwrap()
        )
        .unwrap()["version"],
        json!(9)
    );
}
#[tokio::test]
async fn changed_mutation_identity_and_old_epoch_cannot_replace_outbox() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    let id = Uuid::new_v4();
    let cmd = put(&scope(), Uuid::new_v4(), id);
    let original = serde_json::to_vec(&cmd).unwrap();
    apply(&h, Transition::Stage(cmd)).await;
    assert_eq!(
        h.try_submit(Transition::Stage(put(&scope(), Uuid::new_v4(), id)))
            .unwrap()
            .finish()
            .await
            .unwrap_err(),
        StoreError::Conflict
    );
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 2,
            revision: 1,
            legacy_import_allowed: false,
        }),
    )
    .await;
    assert_eq!(
        h.try_submit(Transition::Begin(id))
            .unwrap()
            .finish()
            .await
            .unwrap_err(),
        StoreError::EpochUnqualified
    );
    let c = apply(&h, Transition::Read).await;
    assert_eq!(
        serde_json::to_vec(&c.snapshot.outbox[&id].command).unwrap(),
        original
    );
}

async fn http_session(
    write: bool,
) -> (
    ferrex_player_api::history::HistorySession,
    std::thread::JoinHandle<()>,
) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(8);
        for _ in 0..(2 + usize::from(write)) {
            let mut socket = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            Instant::now() < until,
                            "missing scoped HTTP request"
                        );
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = vec![];
            let mut buf = [0; 4096];
            let end = loop {
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                if let Some(end) =
                    bytes.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&bytes[..end]);
                    let size = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|s| s.parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + size {
                        break end;
                    }
                }
            };
            let header = String::from_utf8_lossy(&bytes[..end]);
            assert!(
                header
                    .to_ascii_lowercase()
                    .contains("authorization: bearer old-scope")
            );
            let data = if header.contains("/native-capabilities ") {
                json!({"schema_version":1,"server_id":scope().server_id,"history":{"version":1,"import_version":1},"home":null,"discovery_progress":null})
            } else if header.contains("/users/me/content-access ") {
                let now = Utc::now();
                json!({"account_id":scope().account_id,"server_id":scope().server_id,"policy_revision":1,"corpus_revision":1,"permitted_library_ids":[],"verified_at":now,"expires_at":now+chrono::Duration::hours(1)})
            } else {
                assert!(write && header.starts_with("PUT "));
                let put: ferrex_player_api::history::HistoryPut =
                    serde_json::from_slice(&bytes[end + 4..]).unwrap();
                serde_json::to_value(HistoryMutationResponse {
                    receipt: HistoryReceipt {
                        schema_version: 1,
                        mutation_id: put.mutation_id,
                        epoch: 1,
                        revision: 1,
                        outcome:
                            ferrex_player_api::history::HistoryOutcome::Saved,
                        entry_id: Some(put.record.id),
                        imports: vec![],
                    },
                    entry: Some(ferrex_player_api::history::HistoryEntry {
                        revision: 1,
                        updated_at: Utc::now(),
                        record: put.record,
                    }),
                })
                .unwrap()
            };
            let body = ferrex_player_api::testing::stubs::api::with_lease(
                json!({"status":"success","data":data}),
                &header,
            )
            .to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let client = ferrex_player_api::ApiClient::new(origin);
    client.set_token(Some(serde_json::from_value(json!({"access_token":"old-scope","refresh_token":"private","expires_in":3600})).unwrap())).await;
    let session = client
        .history_session(scope().account_id, scope().server_id)
        .await
        .unwrap();
    (session, server)
}
#[tokio::test]
async fn grant_before_revoke_is_old_scope_inflight_and_revoke_before_grant_sends_nothing()
 {
    for granted_first in [false, true] {
        let (session, server) = http_session(granted_first).await;
        let p = Temp::new();
        let scoped = Scope::from(session.scope());
        let (h, _) = StoreHandle::open(p.0.clone(), scoped.clone())
            .await
            .unwrap();
        apply(
            &h,
            Transition::Observe(RemoteObservation {
                epoch: 1,
                revision: 0,
                legacy_import_allowed: true,
            }),
        )
        .await;
        let id = Uuid::new_v4();
        apply(&h, Transition::Stage(put(&scoped, Uuid::new_v4(), id))).await;
        let completion = apply(&h, Transition::Begin(id)).await;
        if granted_first {
            let grant = h.try_grant(&completion, id, &session).unwrap();
            h.revoke();
            let response = grant.execute().await.unwrap();
            assert_eq!(response.receipt.mutation_id, id);
            assert_eq!(
                h.try_submit(Transition::Acknowledge {
                    mutation_id: id,
                    response
                })
                .unwrap_err()
                .error,
                StoreError::Revoked
            );
            // Releasing the grant must not turn the revoked lease active again.
            assert!(!completion.is_current(&h));
            assert!(h.try_grant(&completion, id, &session).is_err());
        } else {
            h.revoke();
            assert!(h.try_grant(&completion, id, &session).is_err());
        }
        server.join().unwrap();
    }
}
#[tokio::test]
async fn receipt_commit_is_atomic_and_reopen_does_not_dispatch_from_cached_epoch()
 {
    let (session, server) = http_session(true).await;
    let p = Temp::new();
    let scoped = Scope::from(session.scope());
    let (h, _) = StoreHandle::open(p.0.clone(), scoped.clone())
        .await
        .unwrap();
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    let id = Uuid::new_v4();
    let entry = Uuid::new_v4();
    apply(&h, Transition::Stage(put(&scoped, entry, id))).await;
    let began = apply(&h, Transition::Begin(id)).await;
    let response = h
        .try_grant(&began, id, &session)
        .unwrap()
        .execute()
        .await
        .unwrap();
    let ack = apply(
        &h,
        Transition::Acknowledge {
            mutation_id: id,
            response,
        },
    )
    .await;
    assert!(ack.snapshot.outbox.is_empty());
    assert!(ack.snapshot.entries.contains_key(&entry));
    assert!(ack.snapshot.receipts.contains_key(&id));
    assert!(
        !serde_json::to_string(&ack.snapshot.receipts)
            .unwrap()
            .contains("saved privately")
    );
    h.revoke();
    drop(h);
    server.join().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    let (h, c) = loop {
        match StoreHandle::open(p.0.clone(), scoped.clone()).await {
            Ok(v) => break v,
            Err(StoreError::Locked) if Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(2)).await
            }
            Err(e) => panic!("{e:?}"),
        }
    };
    assert!(c.snapshot.receipts.contains_key(&id));
    // A second prepared write survives restart but cannot obtain a dispatch grant
    // from the cached observation alone. No network request is scheduled here.
    let next = Uuid::new_v4();
    apply(&h, Transition::Stage(put(&scoped, Uuid::new_v4(), next))).await;
    let c = apply(&h, Transition::Begin(next)).await;
    assert_eq!(
        h.try_grant(&c, next, &session).unwrap_err(),
        StoreError::EpochUnqualified
    );
}
#[tokio::test]
async fn outbox_bound_rejects_new_work_without_evicting_uncertain_commands() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    let first = Uuid::new_v4();
    apply(&h, Transition::Stage(put(&scope(), Uuid::new_v4(), first))).await;
    apply(&h, Transition::Begin(first)).await;
    for _ in 1..MAX_COMMANDS {
        apply(
            &h,
            Transition::Stage(put(&scope(), Uuid::new_v4(), Uuid::new_v4())),
        )
        .await;
    }
    let error = h
        .try_submit(Transition::Stage(put(
            &scope(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        )))
        .unwrap()
        .finish()
        .await
        .unwrap_err();
    assert_eq!(error, StoreError::Limit);
    let c = apply(&h, Transition::Read).await;
    assert_eq!(c.snapshot.outbox.len(), MAX_COMMANDS);
    assert_eq!(c.snapshot.outbox[&first].state, OutboxState::InFlight);
}

fn saved(
    command: &DurableHistoryCommand,
    revision: i64,
) -> HistoryMutationResponse {
    let envelope = serde_json::to_value(command).unwrap();
    let request: ferrex_player_api::history::HistoryPut =
        serde_json::from_str(envelope["body"].as_str().unwrap()).unwrap();
    HistoryMutationResponse {
        receipt: HistoryReceipt {
            schema_version: 1,
            mutation_id: request.mutation_id,
            epoch: request.epoch,
            revision,
            outcome: ferrex_player_api::history::HistoryOutcome::Saved,
            entry_id: Some(request.record.id),
            imports: vec![],
        },
        entry: Some(ferrex_player_api::history::HistoryEntry {
            revision,
            updated_at: Utc::now(),
            record: request.record,
        }),
    }
}
async fn delayed_receipt(scenario: &str) {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    let entry = Uuid::new_v4();
    let old_id = Uuid::new_v4();
    let old = put(&scope(), entry, old_id);
    apply(&h, Transition::Stage(old.clone())).await;
    apply(&h, Transition::Begin(old_id)).await;
    if scenario == "remote_clear" {
        apply(
            &h,
            Transition::Observe(RemoteObservation {
                epoch: 2,
                revision: 2,
                legacy_import_allowed: false,
            }),
        )
        .await;
    } else if scenario == "local_clear" {
        let clear_id = Uuid::new_v4();
        let clear = ferrex_player_api::history::HistoryClear {
            schema_version: 1,
            mutation_id: clear_id,
            expected_epoch: 1,
            expected_revision: 0,
            confirmed: true,
        };
        let cmd:DurableHistoryCommand=serde_json::from_value(json!({"version":1,"origin":scope().origin,"server_id":scope().server_id,"account_id":scope().account_id,"kind":"clear","entry_id":null,"body":serde_json::to_string(&clear).unwrap()})).unwrap();
        apply(&h, Transition::Stage(cmd)).await;
        apply(&h, Transition::Begin(clear_id)).await;
        apply(
            &h,
            Transition::Acknowledge {
                mutation_id: clear_id,
                response: HistoryMutationResponse {
                    receipt: HistoryReceipt {
                        schema_version: 1,
                        mutation_id: clear_id,
                        epoch: 2,
                        revision: 2,
                        outcome:
                            ferrex_player_api::history::HistoryOutcome::Cleared,
                        entry_id: None,
                        imports: vec![],
                    },
                    entry: None,
                },
            },
        )
        .await;
    } else {
        let newer_id = Uuid::new_v4();
        let newer = put(&scope(), entry, newer_id);
        apply(&h, Transition::Stage(newer.clone())).await;
        apply(&h, Transition::Begin(newer_id)).await;
        apply(
            &h,
            Transition::Acknowledge {
                mutation_id: newer_id,
                response: saved(&newer, 2),
            },
        )
        .await;
    }
    let result = apply(
        &h,
        Transition::Acknowledge {
            mutation_id: old_id,
            response: saved(&old, 1),
        },
    )
    .await;
    assert!(result.snapshot.receipts.contains_key(&old_id));
    assert!(!result.snapshot.outbox.contains_key(&old_id));
    if scenario == "newer_revision" {
        assert_eq!(result.snapshot.entries[&entry].revision, 2);
    } else {
        assert!(
            !result.snapshot.entries.contains_key(&entry),
            "{scenario} resurrected content"
        );
    }
}
#[tokio::test]
async fn correction_remote_epoch_fences_old_receipt() {
    delayed_receipt("remote_clear").await;
}
#[tokio::test]
async fn correction_local_clear_fences_outbox_only_entry() {
    delayed_receipt("local_clear").await;
}
#[tokio::test]
async fn correction_older_receipt_cannot_regress_entry() {
    delayed_receipt("newer_revision").await;
}
#[tokio::test]
async fn correction_repeated_failed_writes_do_not_accumulate_owned_temps() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    h.revoke();
    drop(h);
    for _ in 0..3 {
        let armed = Arc::new(AtomicBool::new(false));
        let flag = armed.clone();
        let until = Instant::now() + Duration::from_secs(5);
        let h = loop {
            let flag = flag.clone();
            match test_support::open(p.0.clone(), scope(), move |at| {
                if at == test_support::Point::BeforeRename
                    && flag.load(Ordering::SeqCst)
                {
                    Err(StoreError::Io)
                } else {
                    Ok(())
                }
            })
            .await
            {
                Ok((h, _)) => break h,
                Err(StoreError::Locked) if Instant::now() < until => {
                    tokio::time::sleep(Duration::from_millis(2)).await
                }
                Err(e) => panic!("{e:?}"),
            }
        };
        armed.store(true, Ordering::SeqCst);
        assert!(
            h.try_submit(Transition::Admit(admission(Uuid::new_v4())))
                .unwrap()
                .finish()
                .await
                .is_err()
        );
        let root = state_file(&p).parent().unwrap().to_path_buf();
        assert_eq!(
            std::fs::read_dir(root)
                .unwrap()
                .filter(|e| e
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp"))
                .count(),
            0
        );
        drop(h);
    }
}
#[tokio::test]
async fn correction_dispatch_witness_is_consumed_even_when_grant_is_dropped() {
    let (session, server) = http_session(false).await;
    let p = Temp::new();
    let scoped = Scope::from(session.scope());
    let (h, _) = StoreHandle::open(p.0.clone(), scoped.clone())
        .await
        .unwrap();
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    let id = Uuid::new_v4();
    apply(&h, Transition::Stage(put(&scoped, Uuid::new_v4(), id))).await;
    let began = apply(&h, Transition::Begin(id)).await;
    let copy = began.clone();
    drop(h.try_grant(&began, id, &session).unwrap());
    assert!(
        h.try_grant(&copy, id, &session).is_err(),
        "same durable witness granted twice"
    );
    let read = apply(&h, Transition::Read).await;
    assert!(h.try_grant(&read, id, &session).is_err());
    let retry = apply(&h, Transition::Begin(id)).await;
    drop(h.try_grant(&retry, id, &session).unwrap());
    server.join().unwrap();
}

#[tokio::test]
async fn correction_recovery_bounds_orphans_without_touching_committed_outbox()
{
    use std::io::Write;
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    let id = Uuid::new_v4();
    apply(&h, Transition::Stage(put(&scope(), Uuid::new_v4(), id))).await;
    apply(&h, Transition::Begin(id)).await;
    let path = state_file(&p);
    let original = std::fs::read(&path).unwrap();
    let root = path.parent().unwrap();
    std::fs::write(root.join("unrelated.tmp"), b"retain").unwrap();
    for _ in 0..65 {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(root.join(format!("state-{}.tmp", Uuid::new_v4())))
            .unwrap()
            .write_all(b"orphan partial snapshot")
            .unwrap();
    }
    h.revoke();
    drop(h);
    let until = Instant::now() + Duration::from_secs(5);
    let mut bounded = false;
    let (_, c) = loop {
        match StoreHandle::open(p.0.clone(), scope()).await {
            Err(StoreError::Locked) if Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(2)).await
            }
            Err(StoreError::Limit) if !bounded => bounded = true,
            Ok(v) => break v,
            other => panic!("unexpected recovery result: {other:?}"),
        }
    };
    assert!(bounded);
    assert_eq!(c.snapshot.outbox[&id].state, OutboxState::InFlight);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(
        std::fs::read(root.join("unrelated.tmp")).unwrap(),
        b"retain"
    );
    assert_eq!(
        std::fs::read_dir(root)
            .unwrap()
            .filter(|e| e
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("state-"))
            .count(),
        0
    );
}

#[tokio::test]
async fn b1_qualification_cas_preserves_original_and_clear_blocks_it() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    let mut a = admission(Uuid::new_v4());
    a.provenance.observed_epoch = Some(1);
    let c = apply(&h, Transition::Admit(a.clone())).await;
    let original = c.snapshot().admissions[&a.id].clone();
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    let evidence = QualificationEvidence {
        epoch: 1,
        payload_digest: original.payload_digest().unwrap(),
        discovery: None,
        import_source: None,
    };
    let transition = Transition::QualifyAdmission {
        id: a.id,
        expected_sequence: original.local_sequence,
        evidence,
    };
    let c = apply(&h, transition.clone()).await;
    assert_eq!(
        c.snapshot().admissions[&a.id].payload_digest().unwrap(),
        original.payload_digest().unwrap()
    );
    assert_eq!(
        c.snapshot().admissions[&a.id].qualification,
        Qualification::ReadyAtEpoch
    );
    assert_eq!(
        h.try_submit(transition)
            .unwrap()
            .finish()
            .await
            .unwrap_err(),
        StoreError::Conflict
    );
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 2,
            revision: 1,
            legacy_import_allowed: false,
        }),
    )
    .await;
    let c = apply(&h, Transition::Read).await;
    let t = Transition::QualifyAdmission {
        id: a.id,
        expected_sequence: c.snapshot().admissions[&a.id].local_sequence,
        evidence: QualificationEvidence {
            epoch: 2,
            payload_digest: original.payload_digest().unwrap(),
            discovery: None,
            import_source: None,
        },
    };
    assert_eq!(
        h.try_submit(t).unwrap().finish().await.unwrap_err(),
        StoreError::Conflict
    );
}
#[tokio::test]
async fn b1_unwitnessed_admission_cannot_be_restamped_as_put() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    let a = admission(Uuid::new_v4());
    let c = apply(&h, Transition::Admit(a.clone())).await;
    let seq = c.snapshot().admissions[&a.id].local_sequence;
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    let evidence = QualificationEvidence {
        epoch: 1,
        payload_digest: a.payload_digest().unwrap(),
        discovery: None,
        import_source: None,
    };
    assert_eq!(
        h.try_submit(Transition::QualifyAdmission {
            id: a.id,
            expected_sequence: seq,
            evidence
        })
        .unwrap()
        .finish()
        .await
        .unwrap_err(),
        StoreError::EpochUnqualified
    );
}
#[tokio::test]
async fn b1_v1_upgrade_keeps_inflight_bytes() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    apply(
        &h,
        Transition::Observe(RemoteObservation {
            epoch: 1,
            revision: 0,
            legacy_import_allowed: true,
        }),
    )
    .await;
    let id = Uuid::new_v4();
    let cmd = put(&scope(), Uuid::new_v4(), id);
    let bytes = serde_json::to_vec(&cmd).unwrap();
    apply(&h, Transition::Stage(cmd)).await;
    let c = apply(&h, Transition::Begin(id)).await;
    let mut value = serde_json::to_value(c.snapshot()).unwrap();
    value["version"] = json!(1);
    for key in [
        "qualified",
        "recorded",
        "import_fences",
        "remote_index",
        "migration_cursors",
    ] {
        value.as_object_mut().unwrap().remove(key);
    }
    h.revoke();
    drop(h);
    // Acquire/release successor lock before replacing committed fixture bytes.
    let (h, _) = reopen(&p).await;
    h.revoke();
    drop(h);
    std::fs::write(state_file(&p), serde_json::to_vec(&value).unwrap())
        .unwrap();
    let (_, c) = reopen(&p).await;
    assert_eq!(c.snapshot().version, 2);
    assert_eq!(
        serde_json::to_vec(&c.snapshot().outbox[&id].command).unwrap(),
        bytes
    );
    assert_eq!(c.snapshot().outbox[&id].state, OutboxState::InFlight);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(
            &std::fs::read(state_file(&p)).unwrap()
        )
        .unwrap()["version"],
        json!(2)
    );
}
#[tokio::test]
async fn b1_remote_index_cas_preserves_intervening_local_admission() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    let r = RemoteObservation {
        epoch: 1,
        revision: 0,
        legacy_import_allowed: true,
    };
    let c = apply(&h, Transition::Observe(r.clone())).await;
    let seq = c.snapshot().sequence;
    apply(&h, Transition::Admit(admission(Uuid::new_v4()))).await;
    let index = RemoteIndex {
        anchor: r,
        entries: vec![],
        complete: false,
    };
    assert_eq!(
        h.try_submit(Transition::CommitRemoteIndex {
            expected_sequence: seq,
            index: index.clone()
        })
        .unwrap()
        .finish()
        .await
        .unwrap_err(),
        StoreError::Conflict
    );
    let c = apply(&h, Transition::Read).await;
    let c = apply(
        &h,
        Transition::CommitRemoteIndex {
            expected_sequence: c.snapshot().sequence,
            index,
        },
    )
    .await;
    assert!(!c.snapshot().remote_index.as_ref().unwrap().complete);
    assert_eq!(c.snapshot().admissions.len(), 1);
}

#[tokio::test]
async fn b1_cached_summaries_cannot_resurrect_pending_delete_or_clear() {
    let p = Temp::new();
    let (h, _) = reopen(&p).await;
    let id = Uuid::new_v4();
    let anchor = RemoteObservation {
        epoch: 1,
        revision: 1,
        legacy_import_allowed: true,
    };
    let c = apply(&h, Transition::Observe(anchor.clone())).await;
    let index = RemoteIndex {
        anchor,
        complete: true,
        entries: vec![HistorySummary {
            id,
            revision: 1,
            kind: ferrex_player_api::history::HistoryKind::Search,
            query: "remote".into(),
            recorded_at: Utc::now(),
            updated_at: Utc::now(),
        }],
    };
    apply(
        &h,
        Transition::CommitRemoteIndex {
            expected_sequence: c.snapshot().sequence,
            index: index.clone(),
        },
    )
    .await;
    let mutation = Uuid::new_v4();
    let command:DurableHistoryCommand=serde_json::from_value(json!({"version":1,"origin":scope().origin,"server_id":scope().server_id,"account_id":scope().account_id,"kind":"delete","entry_id":id,"body":serde_json::to_string(&ferrex_player_api::history::HistoryDelete{schema_version:1,mutation_id:mutation,epoch:1}).unwrap()})).unwrap();
    let c = apply(&h, Transition::Stage(command)).await;
    assert!(
        c.snapshot()
            .remote_index
            .as_ref()
            .unwrap()
            .entries
            .is_empty()
    );
    let c = apply(
        &h,
        Transition::CommitRemoteIndex {
            expected_sequence: c.snapshot().sequence,
            index: index.clone(),
        },
    )
    .await;
    assert!(
        c.snapshot()
            .remote_index
            .as_ref()
            .unwrap()
            .entries
            .is_empty()
    );
    let command:DurableHistoryCommand=serde_json::from_value(json!({"version":1,"origin":scope().origin,"server_id":scope().server_id,"account_id":scope().account_id,"kind":"clear","entry_id":null,"body":serde_json::to_string(&ferrex_player_api::history::HistoryClear{schema_version:1,mutation_id:Uuid::new_v4(),expected_epoch:1,expected_revision:1,confirmed:true}).unwrap()})).unwrap();
    let c = apply(&h, Transition::Stage(command)).await;
    assert!(c.snapshot().remote_index.is_none());
    assert_eq!(
        h.try_submit(Transition::CommitRemoteIndex {
            expected_sequence: c.snapshot().sequence,
            index
        })
        .unwrap()
        .finish()
        .await
        .unwrap_err(),
        StoreError::Conflict
    );
}

#[test]
fn history_repair_chronology_uses_typed_submission_times_without_rewriting_sources()
 {
    use super::super::history;
    let session = Uuid::new_v4();
    let other = Uuid::new_v4();
    let row = |id, timestamp| {
        serde_json::from_value::<history::Summary>(json!({
            "id": id, "title": "same title", "discover": true,
            "updated_at": timestamp, "checkpoint": "unchanged", "revision": 1
        }))
        .unwrap()
    };
    let rows = vec![row(session, 900), row(other, 500)];
    let original = serde_json::to_vec(&rows).unwrap();
    let mut snapshot = Snapshot::empty(scope());
    let first = Uuid::new_v4();
    let later = Uuid::new_v4();
    for (id, timestamp) in [(first, 100), (later, 300)] {
        let mut fact = admission(id);
        fact.recorded_at =
            chrono::DateTime::from_timestamp_millis(timestamp).unwrap();
        snapshot.admissions.insert(id, fact);
        snapshot.recorded.insert(
            id,
            RecordedIdentity {
                session_id: session,
                submission_id: id,
                generation: 1,
            },
        );
    }
    let projected = history::present(rows.clone(), Some(&snapshot));
    assert_eq!(
        projected.iter().map(|row| row.id).collect::<Vec<_>>(),
        [other, session]
    );
    assert_eq!(projected[1].timestamp(), 100);
    assert_eq!(serde_json::to_vec(&rows).unwrap(), original);
    assert_eq!(history::present(rows, None)[0].timestamp(), 900);
}
