use super::super::tests::{Temp, admission};
use super::*;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Mutex,
    thread,
    time::Duration,
};
const ACCOUNT: Uuid = Uuid::from_u128(10);
const SERVER: Uuid = Uuid::from_u128(11);
struct Http {
    url: String,
    stop: Arc<AtomicU8>,
    join: Option<thread::JoinHandle<()>>,
    requests: Arc<Mutex<Vec<(String, Vec<u8>)>>>,
}
impl Http {
    fn new(
        handler: impl Fn(&str, &[u8]) -> (u16, Value) + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicU8::new(0));
        let flag = stop.clone();
        let requests = Arc::new(Mutex::new(vec![]));
        let saved = requests.clone();
        let join = thread::spawn(move || {
            while flag.load(Ordering::SeqCst) == 0 {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = vec![];
                let mut buf = [0; 4096];
                let (end, len) = loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(end) =
                        bytes.windows(4).position(|b| b == b"\r\n\r\n")
                    {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let len = headers
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length: ")
                                    .and_then(|v| v.parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + len {
                            break (end, len);
                        }
                    }
                };
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let target = headers.lines().next().unwrap().to_string();
                let body = &bytes[end + 4..end + 4 + len];
                saved.lock().unwrap().push((target.clone(), body.to_vec()));
                let (status, data) = if target.contains("/native-capabilities ")
                {
                    (
                        200,
                        json!({"schema_version":1,"server_id":SERVER,"history":{"version":1,"import_version":1},"home":null,"discovery_progress":null}),
                    )
                } else if target.contains("/users/me/content-access ") {
                    (
                        200,
                        json!({"account_id":ACCOUNT,"server_id":SERVER,"policy_revision":1,"corpus_revision":1,"permitted_library_ids":[],"verified_at":Utc::now(),"expires_at":Utc::now()+chrono::Duration::hours(1)}),
                    )
                } else {
                    handler(&target, body)
                };
                let reply=if status==200 {ferrex_player_api::testing::stubs::api::with_lease(json!({"status":"success","data":data}), &headers)} else {json!({"error":{"message":"history_cursor_stale","status":status}})}.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply.len(),
                    reply
                );
            }
        });
        Self {
            url,
            stop,
            join: Some(join),
            requests,
        }
    }
    async fn controller(&self, p: &Temp, legacy: bool) -> Controller {
        let client = ferrex_player_api::ApiClient::new(self.url.clone());
        client.set_token(Some(serde_json::from_value(json!({"access_token":"test","refresh_token":"private","expires_in":3600,"session_id":null,"device_session_id":null,"user_id":null})).unwrap())).await;
        let session = client.history_session(ACCOUNT, SERVER).await.unwrap();
        let (handle, c) =
            StoreHandle::open(p.0.clone(), Scope::from(session.scope()))
                .await
                .unwrap();
        Controller::bind(
            session,
            ContentAuthority {
                account_id: ACCOUNT,
                server_id: SERVER,
                policy_revision: 1,
                corpus_revision: 1,
            },
            handle,
            c,
            legacy,
        )
        .unwrap()
    }
}
impl Drop for Http {
    fn drop(&mut self) {
        self.stop.store(1, Ordering::SeqCst);
        if !thread::panicking() {
            self.join.take().unwrap().join().unwrap();
        }
    }
}
fn page(revision: i64, entries: Value, cursor: Option<String>) -> Value {
    json!({"schema_version":1,"server_id":SERVER,"epoch":1,"revision":revision,"legacy_import_allowed":true,"entries":entries,"next_cursor":cursor})
}
fn fact(discovery: bool) -> RecordedFact {
    let mut a = admission(Uuid::new_v4());
    a.provenance.observed_epoch = Some(1);
    if discovery {
        a.discovery = Some(DiscoveryReference::Awaiting {
            request_id: Uuid::from_u128(40),
        });
    }
    RecordedFact {
        identity: RecordedIdentity {
            session_id: Uuid::new_v4(),
            submission_id: Uuid::new_v4(),
            generation: 12,
        },
        admission: a,
    }
}
fn operation() -> Value {
    json!({"request_id":Uuid::from_u128(40),"authority":{"owner_id":ACCOUNT,"server_id":SERVER,"policy_revision":1,"corpus_revision":1},"record":{"proposal_id":Uuid::from_u128(41),"run_id":Uuid::from_u128(42),"status":"running","proposal":null,"error":null},"proposal_revision":null,"rule":{"version":1,"pipeline":{},"prompt":"recorded","library_ids":[],"filters":{},"reference_media_ids":[],"target_count":8,"use_watch_history":false,"language":null,"steering":[]},"refinement":null,"comparison":null})
}
fn mutation(body: &[u8]) -> Value {
    let b: Value = serde_json::from_slice(body).unwrap();
    let import = b.get("entries").is_some();
    let imports = if import {
        b["entries"].as_array().unwrap().iter().map(|e|json!({"source_entry_id":e["source_entry_id"],"outcome":if e["record"].is_null(){"local_only"}else{"imported"}})).collect::<Vec<_>>()
    } else {
        vec![]
    };
    json!({"receipt":{"schema_version":1,"mutation_id":b["mutation_id"],"epoch":1,"revision":1,"outcome":if import{"imported"}else{"saved"},"entry_id":if import{Value::Null}else{b["record"]["id"].clone()},"imports":imports},"entry":if import{Value::Null}else{let mut r=b["record"].clone();r["revision"]=json!(1);r["updated_at"]=json!(Utc::now());r}})
}
async fn drive(c: &mut Controller) -> Stop {
    for _ in 0..5000 {
        let (key, e) =
            c.next_effect().expect("pass stopped without publication");
        let status = match &e {
            Effect::Publish { status, .. } => Some(status.clone()),
            _ => None,
        };
        let result = match e.execute().await {
            Ok(r) => r,
            Err(Effect::ReadLegacySource { .. }) => {
                EffectResult::Legacy(Ok(None))
            }
            Err(e) => panic!("unexpected {e:?}"),
        };
        c.complete(key, result).unwrap();
        if let Some(s) = status {
            return s;
        }
    }
    panic!("unbounded pass")
}
#[tokio::test]
async fn b1_recorded_search_and_discovery_use_real_http_without_foreground_state()
 {
    let http = Http::new(|target, body| {
        if target.starts_with("PUT ") {
            (200, mutation(body))
        } else if target.contains("/discovery/") {
            (200, operation())
        } else {
            (200, page(1, json!([]), None))
        }
    });
    let p = Temp::new();
    let mut c = http.controller(&p, false).await;
    let search = fact(false);
    let discovery = fact(true);
    let ids = [search.admission.id, discovery.admission.id];
    c.input(Input::RecordedSearchSucceeded(search.clone()))
        .unwrap();
    c.input(Input::RecordedDiscovery(discovery.clone()))
        .unwrap();
    assert_eq!(drive(&mut c).await, Stop::Complete);
    for id in ids {
        assert!(c.snapshot().entries.contains_key(&id));
    }
    assert_eq!(c.snapshot().recorded[&ids[0]], search.identity);
    assert_eq!(c.snapshot().recorded[&ids[1]], discovery.identity);
    assert_eq!(
        c.snapshot().admissions[&ids[1]].payload_digest().unwrap(),
        discovery.admission.payload_digest().unwrap()
    );
    assert!(
        http.requests
            .lock()
            .unwrap()
            .iter()
            .all(|(t, _)| t.starts_with("GET ") || t.starts_with("PUT "))
    );
}
#[tokio::test]
async fn b1_uncertain_delivery_stops_and_explicit_refresh_replays_identical_bytes()
 {
    let writes = Arc::new(AtomicU8::new(0));
    let w = writes.clone();
    let http = Http::new(move |target, body| {
        if target.starts_with("PUT ") {
            if w.fetch_add(1, Ordering::SeqCst) == 0 {
                (500, Value::Null)
            } else {
                (200, mutation(body))
            }
        } else {
            (200, page(1, json!([]), None))
        }
    });
    let p = Temp::new();
    let mut c = http.controller(&p, false).await;
    c.input(Input::RecordedSearchSucceeded(fact(false)))
        .unwrap();
    assert!(matches!(drive(&mut c).await, Stop::Transport(_)));
    assert!(c.next_effect().is_none());
    assert_eq!(
        c.snapshot().outbox.values().next().unwrap().state,
        OutboxState::Unresolved
    );
    c.input(Input::RefreshRequested).unwrap();
    assert_eq!(drive(&mut c).await, Stop::Complete);
    let requests = http.requests.lock().unwrap();
    let bodies: Vec<_> = requests
        .iter()
        .filter(|(t, _)| t.starts_with("PUT "))
        .map(|(_, b)| b)
        .collect();
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0], bodies[1]);
}
#[tokio::test]
async fn b1_grant_drop_requires_new_begin_and_revoked_completion_is_rejected() {
    let http = Http::new(|_, _| (200, page(1, json!([]), None)));
    let p = Temp::new();
    let mut c = http.controller(&p, false).await;
    c.input(Input::RecordedSearchSucceeded(fact(false)))
        .unwrap();
    loop {
        let (key, e) = c.next_effect().unwrap();
        if matches!(e, Effect::ExecuteGranted { .. }) {
            drop(e);
            let completion = c.completion.clone();
            let id = *c.snapshot().outbox.keys().next().unwrap();
            assert!(c.handle.try_grant(&completion, id, &c.session).is_err());
            c.input(Input::AuthorityRevoked).unwrap();
            assert_eq!(
                c.complete(
                    key,
                    EffectResult::Mutation(Err(HistoryError {
                        failure: HistoryFailure::Unavailable,
                        delivery:
                            ferrex_player_api::history::Delivery::Uncertain,
                        status: None,
                        conflict: None
                    }))
                ),
                Err(StoreError::Revoked)
            );
            break;
        }
        c.complete(key, e.execute().await.unwrap()).unwrap();
    }
    assert_eq!(
        http.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, _)| t.starts_with("PUT "))
            .count(),
        0
    );
}
#[tokio::test]
async fn b1_paging_restarts_once_and_never_publishes_mixed_anchor() {
    let lists = Arc::new(AtomicU8::new(0));
    let n = lists.clone();
    let http = Http::new(move |_, _| {
        let n = n.fetch_add(1, Ordering::SeqCst);
        if n == 2 {
            (409, Value::Null)
        } else {
            (
                200,
                page(
                    if n < 3 { 1 } else { 2 },
                    json!([]),
                    if n == 1 { Some("next".into()) } else { None },
                ),
            )
        }
    });
    let p = Temp::new();
    let mut c = http.controller(&p, false).await;
    assert_eq!(drive(&mut c).await, Stop::Complete);
    let index = c.snapshot().remote_index.as_ref().unwrap();
    assert_eq!(index.anchor.revision, 2);
    assert!(index.complete);
}
#[tokio::test]
async fn b1_ten_page_prefix_is_explicitly_truncated() {
    let lists = Arc::new(AtomicU8::new(0));
    let n = lists.clone();
    let http = Http::new(move |_, _| {
        let n = n.fetch_add(1, Ordering::SeqCst);
        let offset = if n == 0 || n == 11 {
            0
        } else {
            usize::from(n - 1) * 100
        };
        let entries = (0..100).map(|i| {
            let revision = 2000 - (offset+i) as i64;
            json!({"id":Uuid::from_u128(revision as u128),"revision":revision,"kind":"search","query":"remote","recorded_at":Utc::now(),"updated_at":Utc::now()})
        }).collect::<Vec<_>>();
        (200, page(2000, json!(entries), Some(format!("cursor{n}"))))
    });
    let p = Temp::new();
    let mut c = http.controller(&p, false).await;
    assert_eq!(drive(&mut c).await, Stop::Complete);
    assert!(!c.snapshot().remote_index.as_ref().unwrap().complete);
    assert_eq!(
        c.snapshot().remote_index.as_ref().unwrap().entries.len(),
        1000
    );
    assert_eq!(lists.load(Ordering::SeqCst), 12);
}
#[tokio::test]
async fn b1_source_revocation_after_begin_prevents_import() {
    let http = Http::new(|_, _| (200, page(1, json!([]), None)));
    let p = Temp::new();
    let mut c = http.controller(&p, true).await;
    let lease = SourceLease::new();
    let source = MigrationSource {
        id: Uuid::new_v4(),
        fingerprint: "validated-source".into(),
    };
    let mut a = admission(Uuid::new_v4());
    a.provenance.source = Source::Legacy {
        source_id: source.id,
        source_entry_id: a.id,
        source_sequence: 2,
    };
    loop {
        let (key, e) = c.next_effect().unwrap();
        match e {
            Effect::ReadLegacySource { .. } => c
                .complete(
                    key,
                    EffectResult::Legacy(Ok(Some(LegacySourceSnapshot {
                        version: 1,
                        source: source.clone(),
                        generation: 2,
                        clear_cutoff: 0,
                        deleted_ids: BTreeSet::new(),
                        lease: lease.clone(),
                        admissions: vec![a.clone()],
                        next_cursor: None,
                    }))),
                )
                .unwrap(),
            Effect::Commit { ref transition, .. }
                if matches!(transition, Transition::Begin(_)) =>
            {
                let r = e.execute().await.unwrap();
                lease.revoke();
                c.complete(key, r).unwrap();
            }
            Effect::CheckLegacyFence { .. } => {
                c.complete(
                    key,
                    EffectResult::SourceFence(Err(StoreError::Revoked)),
                )
                .unwrap();
            }
            Effect::Publish { status, .. } => {
                assert_ne!(status, Stop::Complete);
                break;
            }
            other => {
                assert!(!matches!(other, Effect::ExecuteGranted { .. }));
                c.complete(key, other.execute().await.unwrap()).unwrap();
            }
        }
    }
    assert_eq!(c.snapshot().outbox.len(), 1);
    assert_eq!(c.snapshot().import_fences.len(), 1);
    assert!(
        http.requests
            .lock()
            .unwrap()
            .iter()
            .all(|(t, _)| t.starts_with("GET "))
    );
}

#[tokio::test]
async fn b1_offline_first_read_keeps_recorded_fact_on_disk() {
    let http = Http::new(|_, _| (503, Value::Null));
    let p = Temp::new();
    let mut c = http.controller(&p, false).await;
    let f = fact(false);
    c.input(Input::RecordedSearchSucceeded(f.clone())).unwrap();
    assert!(matches!(drive(&mut c).await, Stop::Transport(_)));
    assert_eq!(
        c.snapshot().admissions[&f.admission.id]
            .payload_digest()
            .unwrap(),
        f.admission.payload_digest().unwrap()
    );
    assert_eq!(c.pending_facts().count(), 0);
    let scope = c.snapshot().scope.clone();
    c.input(Input::AuthorityRevoked).unwrap();
    drop(c);
    let (_, opened) = loop {
        match StoreHandle::open(p.0.clone(), scope.clone()).await {
            Ok(v) => break v,
            Err(StoreError::Locked) => {
                tokio::time::sleep(Duration::from_millis(2)).await
            }
            Err(e) => panic!("{e}"),
        }
    };
    assert!(opened.snapshot().admissions.contains_key(&f.admission.id));
}
#[tokio::test]
async fn b1_legacy_batch_replays_after_restart_with_same_source_and_bytes() {
    let writes = Arc::new(AtomicU8::new(0));
    let w = writes.clone();
    let http = Http::new(move |target, body| {
        if target.starts_with("POST ") {
            if w.fetch_add(1, Ordering::SeqCst) == 0 {
                (500, Value::Null)
            } else {
                (200, mutation(body))
            }
        } else {
            (200, page(1, json!([]), None))
        }
    });
    let p = Temp::new();
    let mut c = http.controller(&p, true).await;
    let source = MigrationSource {
        id: Uuid::new_v4(),
        fingerprint: "legacy-batch-stable".into(),
    };
    let mut records =
        vec![admission(Uuid::new_v4()), admission(Uuid::new_v4())];
    for a in &mut records {
        a.provenance.source = Source::Legacy {
            source_id: source.id,
            source_entry_id: a.id,
            source_sequence: 4,
        };
    }
    let mut first = true;
    loop {
        let (key, e) = c.next_effect().unwrap();
        let result = match e {
            Effect::ReadLegacySource { .. } => {
                assert!(first);
                first = false;
                EffectResult::Legacy(Ok(Some(LegacySourceSnapshot {
                    version: 1,
                    source: source.clone(),
                    generation: 4,
                    clear_cutoff: 0,
                    deleted_ids: BTreeSet::new(),
                    lease: SourceLease::new(),
                    admissions: records.clone(),
                    next_cursor: Some("page2".into()),
                })))
            }
            Effect::Publish { status, .. } => {
                assert!(matches!(status, Stop::Transport(_)));
                break;
            }
            other => other.execute().await.unwrap(),
        };
        c.complete(key, result).unwrap();
    }
    assert_eq!(c.snapshot().import_fences.len(), 1);
    let id = *c.snapshot().outbox.keys().next().unwrap();
    let fence = c.snapshot().import_fences[&id].clone();
    assert_eq!(fence.entry_ids.len(), 2);
    let session = c.session.clone();
    let authority = c.authority.clone();
    let scope = c.snapshot().scope.clone();
    c.input(Input::AuthorityRevoked).unwrap();
    drop(c);
    let (handle, opened) = loop {
        match StoreHandle::open(p.0.clone(), scope.clone()).await {
            Ok(v) => break v,
            Err(StoreError::Locked) => {
                tokio::time::sleep(Duration::from_millis(2)).await
            }
            Err(e) => panic!("{e}"),
        }
    };
    let mut c =
        Controller::bind(session, authority, handle, opened, true).unwrap();
    let mut checked = false;
    loop {
        let (key, e) = c.next_effect().unwrap();
        let result = match e {
            Effect::CheckLegacyFence { fence: requested } => {
                assert_eq!(requested, fence);
                checked = true;
                EffectResult::SourceFence(Ok(CheckedSourceFence {
                    fence: requested,
                    lease: SourceLease::new(),
                }))
            }
            Effect::ReadLegacySource {
                completed_ids,
                resume,
            } => {
                assert_eq!(
                    resume[&source.id],
                    MigrationCursor {
                        generation: 4,
                        next: Some("page2".into())
                    }
                );
                assert!(records.iter().all(|a| completed_ids.contains(&a.id)));
                EffectResult::Legacy(Ok(None))
            }
            Effect::Publish { status, .. } => {
                assert_eq!(status, Stop::Complete);
                break;
            }
            other => other.execute().await.unwrap(),
        };
        c.complete(key, result).unwrap();
    }
    assert!(checked);
    assert!(c.snapshot().outbox.is_empty());
    assert_eq!(c.snapshot().receipts[&id].imports.len(), 2);
    let req = http.requests.lock().unwrap();
    let bodies: Vec<_> = req
        .iter()
        .filter(|(t, _)| t.starts_with("POST "))
        .map(|(_, b)| b)
        .collect();
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0], bodies[1]);
}
#[tokio::test]
async fn b1_import_disabled_and_changed_discovery_authority_do_not_write() {
    for discovery in [false, true] {
        let http = Http::new(move |target, _| {
            if target.contains("/discovery/") {
                let mut o = operation();
                o["authority"]["policy_revision"] = json!(2);
                (200, o)
            } else {
                let mut p = page(1, json!([]), None);
                p["legacy_import_allowed"] = json!(false);
                (200, p)
            }
        });
        let p = Temp::new();
        let mut c = http.controller(&p, true).await;
        let mut f = fact(discovery);
        f.admission.provenance.observed_epoch = None;
        c.input(if discovery {
            Input::RecordedDiscovery(f.clone())
        } else {
            Input::RecordedSearchSucceeded(f.clone())
        })
        .unwrap();
        let status = drive(&mut c).await;
        assert_eq!(
            status,
            if discovery {
                Stop::Held
            } else {
                Stop::Complete
            }
        );
        assert!(c.snapshot().admissions.contains_key(&f.admission.id));
        assert!(c.snapshot().outbox.is_empty());
        assert!(
            http.requests
                .lock()
                .unwrap()
                .iter()
                .all(|(t, _)| t.starts_with("GET "))
        );
    }
}

#[tokio::test]
async fn b1_new_content_revision_holds_old_uncertain_payload() {
    let http = Http::new(|target, _| {
        if target.starts_with("PUT ") {
            (500, Value::Null)
        } else {
            (200, page(1, json!([]), None))
        }
    });
    let p = Temp::new();
    let mut c = http.controller(&p, false).await;
    c.input(Input::RecordedSearchSucceeded(fact(false)))
        .unwrap();
    assert!(matches!(drive(&mut c).await, Stop::Transport(_)));
    let mut authority = c.authority.clone();
    authority.policy_revision = 2;
    let mut replacement = Controller::bind(
        c.session.clone(),
        authority,
        c.handle.clone(),
        c.completion.clone(),
        false,
    )
    .unwrap();
    assert_eq!(drive(&mut replacement).await, Stop::Held);
    assert_eq!(
        http.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, _)| t.starts_with("PUT "))
            .count(),
        1
    );
    assert_eq!(replacement.snapshot().outbox.len(), 1);
}

// Hold the actual TCP list response after Recover has built its work queue.
// Arrivals are injected while the request is in flight, not by a reducer model.
async fn late_page_admissions(
    discovery: bool,
    fail_page: bool,
    fail_write: bool,
) {
    let entered = Arc::new(tokio::sync::Notify::new());
    let signal = entered.clone();
    let (release, wait) = std::sync::mpsc::channel();
    let reads = Arc::new(AtomicU8::new(0));
    let count = reads.clone();
    let http = Http::new(move |target, body| {
        if target.starts_with("PUT ") {
            return if fail_write {
                (500, Value::Null)
            } else {
                (200, mutation(body))
            };
        }
        if target.contains("/discovery/") {
            return (200, operation());
        }
        if count.fetch_add(1, Ordering::SeqCst) == 1 {
            signal.notify_one();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            if fail_page {
                return (503, Value::Null);
            }
        }
        (200, page(1, json!([]), None))
    });
    let p = Temp::new();
    let mut c = http.controller(&p, false).await;
    loop {
        let (key, e) = c.next_effect().unwrap();
        if matches!(c.waiting.as_ref().unwrap().1, Waiting::Page) {
            let request = tokio::spawn(e.execute());
            tokio::time::timeout(Duration::from_secs(5), entered.notified())
                .await
                .unwrap();
            // Multiple arrivals must coalesce into one fresh pass.
            for _ in 0..2 {
                let f = fact(discovery);
                c.input(if discovery {
                    Input::RecordedDiscovery(f)
                } else {
                    Input::RecordedSearchSucceeded(f)
                })
                .unwrap();
            }
            release.send(()).unwrap();
            c.complete(key, request.await.unwrap().unwrap()).unwrap();
            if fail_page {
                // Also arrive after stop() has cleared refresh but before its
                // failure Publish. Persisting this fact must not re-arm retry.
                c.input(Input::RecordedSearchSucceeded(fact(false)))
                    .unwrap();
            }
            break;
        }
        c.complete(key, e.execute().await.unwrap()).unwrap();
    }
    let first = drive(&mut c).await;
    assert_eq!(c.snapshot().admissions.len(), if fail_page { 3 } else { 2 });
    assert_eq!(c.pending_facts().count(), 0);
    assert!(c.snapshot().entries.is_empty());
    if fail_page {
        assert!(matches!(first, Stop::Transport(_)));
        assert!(
            c.next_effect().is_none(),
            "failed pass must not retry late facts"
        );
    } else {
        assert_eq!(first, Stop::Complete);
        // No RefreshRequested or rebind: the next pass must be scheduled by
        // these already accepted, durable facts and must observe afresh.
        let second = drive(&mut c).await;
        if fail_write {
            assert!(matches!(second, Stop::Transport(_)));
            assert_eq!(c.snapshot().outbox.len(), 1);
            assert_eq!(
                c.snapshot().outbox.values().next().unwrap().state,
                OutboxState::Unresolved
            );
        } else {
            assert_eq!(second, Stop::Complete);
            assert_eq!(c.snapshot().entries.len(), 2);
            assert_eq!(reads.load(Ordering::SeqCst), 6);
        }
        assert!(
            c.next_effect().is_none(),
            "one coalesced follow-up must not turn into a polling loop"
        );
    }
    let requests = http.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .all(|(t, _)| t.starts_with("GET ") || t.starts_with("PUT ")),
        "Discovery history must never start inference"
    );
    assert_eq!(
        requests
            .iter()
            .filter(|(t, _)| t.starts_with("PUT "))
            .count(),
        if fail_page {
            0
        } else if fail_write {
            1
        } else {
            2
        }
    );
}
#[tokio::test]
async fn correction_late_search_gets_one_fresh_pass() {
    late_page_admissions(false, false, false).await;
}
#[tokio::test]
async fn correction_late_discovery_gets_one_read_only_resolution_pass() {
    late_page_admissions(true, false, false).await;
}
#[tokio::test]
async fn correction_late_admissions_do_not_retry_failed_page() {
    late_page_admissions(false, true, false).await;
}
#[tokio::test]
async fn correction_late_discovery_stops_on_uncertain_followup_write() {
    late_page_admissions(true, false, true).await;
}
