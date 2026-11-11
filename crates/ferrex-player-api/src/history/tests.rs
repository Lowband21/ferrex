//! Actual TCP/HTTP through production capture, serialization and decoding.
use super::*;
use chrono::Utc;
use ferrex_core::{
    domain::content_access::ContentAccessSnapshot, player_prelude::AuthToken,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const ACCOUNT: Uuid = Uuid::from_u128(1);
const SERVER: Uuid = Uuid::from_u128(2);
const ENTRY: Uuid = Uuid::from_u128(3);
#[derive(Debug, Clone)]
struct Request {
    method: String,
    target: String,
    bearer: String,
    head: String,
    body: Vec<u8>,
}
struct Reply {
    status: u16,
    body: String,
    headers: String,
    truncate: bool,
    body_gate:
        Option<(Arc<tokio::sync::Notify>, std::sync::mpsc::Receiver<()>)>,
}
impl Reply {
    fn data(data: impl serde::Serialize) -> Self {
        Self::raw(200, json!({"status":"success", "data":data}).to_string())
    }
    fn raw(status: u16, body: String) -> Self {
        Self {
            status,
            body,
            headers: String::new(),
            truncate: false,
            body_gate: None,
        }
    }
    fn error(status: u16, message: &str) -> Self {
        Self::raw(
            status,
            json!({"error":{"message":message,"status":status}}).to_string(),
        )
    }
}
struct Http {
    url: String,
    requests: Arc<Mutex<Vec<Request>>>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}
impl Http {
    fn new(
        handler: impl Fn(&Request) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(vec![]));
        let stop = Arc::new(AtomicBool::new(false));
        let (saved, stopping) = (requests.clone(), stop.clone());
        let handler = Arc::new(handler);
        let join = thread::spawn(move || {
            let mut workers = vec![];
            let deadline = Instant::now() + Duration::from_secs(20);
            while !stopping.load(Ordering::SeqCst) {
                assert!(Instant::now() < deadline, "HTTP test did not finish");
                let (mut socket, _) = match listener.accept() {
                    Ok(s) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                let (saved, handler) = (saved.clone(), handler.clone());
                workers.push(thread::spawn(move || {
                    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut bytes = vec![];
                    let mut buf = [0; 4096];
                    let end = loop {
                        let n = socket.read(&mut buf).unwrap();
                        assert!(n > 0);
                        bytes.extend_from_slice(&buf[..n]);
                        if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                            let header = String::from_utf8_lossy(&bytes[..end]);
                            let len = header.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|v| v.parse::<usize>().ok())).unwrap_or(0);
                            if bytes.len() >= end + 4 + len { break end; }
                        }
                    };
                    let header = String::from_utf8_lossy(&bytes[..end]);
                    let mut first = header.lines().next().unwrap().split_whitespace();
                    let request = Request {
                        method: first.next().unwrap().into(), target: first.next().unwrap().into(),
                        bearer: header.lines().find_map(|l| l.split_once(':').filter(|(k,_)| k.eq_ignore_ascii_case("authorization")).map(|(_,v)| v.trim().to_owned())).unwrap_or_default(),
                        head: header.to_string(),
                        body: bytes[end+4..].to_vec(),
                    };
                    saved.lock().unwrap().push(request.clone());
                    let reply = handler(&request);
                    let extra = usize::from(reply.truncate) * 20;
                    let _ = write!(socket, "HTTP/1.1 {} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n", reply.status, reply.body.len() + extra, reply.headers);
                    if let Some((signal, wait)) = reply.body_gate {
                        socket.flush().unwrap();
                        signal.notify_one();
                        wait.recv_timeout(Duration::from_secs(5)).unwrap();
                    }
                    let _ = socket.write_all(reply.body.as_bytes());
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        Self {
            url,
            requests,
            stop,
            join: Some(join),
        }
    }
    fn history(
        handler: impl Fn(&Request) -> Reply + Send + Sync + 'static,
    ) -> Self {
        Self::new(move |r| match r.target.as_str() {
            "/api/v1/native-capabilities" => capabilities(1),
            "/api/v1/users/me/content-access" => identity(
                r,
                if r.bearer == "Bearer replacement" {
                    Uuid::from_u128(99)
                } else {
                    ACCOUNT
                },
            ),
            _ => handler(r),
        })
    }
    fn seen(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
    async fn session(&self) -> (ApiClient, HistorySession) {
        let client = ApiClient::new(self.url.clone());
        client.set_token(Some(token("initial"))).await;
        let session = client.history_session(ACCOUNT, SERVER).await.unwrap();
        (client, session)
    }
}
impl Drop for Http {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            if !thread::panicking() {
                j.join().unwrap();
            }
        }
    }
}
fn token(access: &str) -> AuthToken {
    AuthToken {
        access_token: access.into(),
        refresh_token: "private-refresh".into(),
        expires_in: 3600,
        session_id: None,
        device_session_id: None,
        user_id: None,
        scope: Default::default(),
    }
}
fn capabilities(import: u32) -> Reply {
    Reply::data(
        json!({"schema_version":1,"server_id":SERVER,"history":{"version":1,"import_version":import},"home":null,"discovery_progress":null}),
    )
}
/// The server's content-access answer, with the v2 lease it adds when asked.
fn identity(request: &Request, account: Uuid) -> Reply {
    let now = Utc::now();
    let envelope = json!({"status":"success","data":ContentAccessSnapshot {
        account_id: account,
        server_id: SERVER,
        policy_revision: 1,
        corpus_revision: 1,
        permitted_library_ids: vec![],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    }});
    let body = crate::testing::stubs::api::with_lease(envelope, &request.head);
    Reply::raw(200, body.to_string())
}
fn record() -> HistoryRecord {
    HistoryRecord {
        schema_version: 1,
        id: ENTRY,
        recorded_at: Utc::now(),
        kind: HistoryKind::Search,
        search: HistorySearch {
            query: "portable query".into(),
            fields: vec![],
            filters: Default::default(),
            fuzzy: false,
            library: None,
            series: false,
        },
        discovery: None,
    }
}
fn put() -> HistoryPut {
    HistoryPut {
        schema_version: 1,
        mutation_id: Uuid::new_v4(),
        epoch: 1,
        expected_revision: None,
        record: record(),
    }
}
fn response(request: &Request, outcome: HistoryOutcome) -> Reply {
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    let clear = request.target.ends_with(":clear");
    let import = request.target.ends_with(":import");
    let entry = (outcome == HistoryOutcome::Saved).then(|| HistoryEntry {
        revision: 1,
        updated_at: Utc::now(),
        record: serde_json::from_value(body["record"].clone()).unwrap(),
    });
    let imports = if import {
        body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| HistoryImportOutcome {
                source_entry_id: serde_json::from_value(
                    e["source_entry_id"].clone(),
                )
                .unwrap(),
                outcome: if outcome == HistoryOutcome::Superseded {
                    outcome
                } else if e["record"].is_null() {
                    HistoryOutcome::LocalOnly
                } else {
                    HistoryOutcome::Imported
                },
            })
            .collect()
    } else {
        vec![]
    };
    Reply::data(HistoryMutationResponse {
        receipt: HistoryReceipt {
            schema_version: 1,
            mutation_id: serde_json::from_value(body["mutation_id"].clone())
                .unwrap(),
            epoch: if clear { 2 } else { 1 },
            revision: 1,
            outcome,
            entry_id: if clear || import { None } else { Some(ENTRY) },
            imports,
        },
        entry,
    })
}
fn page() -> Reply {
    Reply::data(HistoryPage {
        schema_version: 1,
        server_id: SERVER,
        epoch: 1,
        revision: 0,
        legacy_import_allowed: true,
        entries: vec![],
        next_cursor: None,
    })
}

#[tokio::test]
async fn all_routes_and_json_delete_use_verified_scope() {
    let http = Http::history(|r| {
        if r.method == "GET" {
            if r.target.starts_with("/api/v1/history?") {
                return page();
            }
            return Reply::data(HistoryReopen {
                schema_version: 1,
                entry: HistoryEntry {
                    revision: 1,
                    updated_at: Utc::now(),
                    record: record(),
                },
                discovery_availability: HistoryAvailability::Ready,
            });
        }
        response(
            r,
            if r.method == "PUT" {
                HistoryOutcome::Saved
            } else if r.method == "DELETE" {
                HistoryOutcome::Deleted
            } else if r.target.ends_with(":clear") {
                HistoryOutcome::Cleared
            } else {
                HistoryOutcome::Imported
            },
        )
    });
    let (_, s) = http.session().await;
    assert_eq!(s.scope().account_id, ACCOUNT);
    s.list(Some(12), Some("opaque+/cursor=")).await.unwrap();
    s.reopen(ENTRY).await.unwrap();
    let put = s.prepare_put(put()).unwrap();
    assert!(!format!("{put:?}").contains("portable query"));
    s.execute(&put).await.unwrap();
    let delete = s
        .prepare_delete(
            ENTRY,
            HistoryDelete {
                schema_version: 1,
                mutation_id: Uuid::new_v4(),
                epoch: 1,
            },
        )
        .unwrap();
    s.execute(&delete).await.unwrap();
    let clear = s
        .prepare_clear(HistoryClear {
            schema_version: 1,
            mutation_id: Uuid::new_v4(),
            expected_epoch: 1,
            expected_revision: 0,
            confirmed: true,
        })
        .unwrap();
    s.execute(&clear).await.unwrap();
    let import = s
        .prepare_import(HistoryImport {
            schema_version: 1,
            mutation_id: Uuid::new_v4(),
            epoch: 1,
            source_id: Uuid::new_v4(),
            entries: vec![
                HistoryImportEntry {
                    source_entry_id: ENTRY,
                    record: Some(record()),
                },
                HistoryImportEntry {
                    source_entry_id: Uuid::new_v4(),
                    record: None,
                },
            ],
        })
        .unwrap();
    let imported = s.execute(&import).await.unwrap();
    assert_eq!(
        imported.receipt.imports[1].outcome,
        HistoryOutcome::LocalOnly
    );
    let seen = http.seen();
    assert_eq!(seen.len(), 8);
    assert!(seen.iter().all(|r| r.bearer == "Bearer initial"));
    assert_eq!(
        seen[2].target,
        "/api/v1/history?limit=12&cursor=opaque%2B%2Fcursor%3D"
    );
    assert_eq!(
        serde_json::from_slice::<HistoryDelete>(&seen[5].body)
            .unwrap()
            .mutation_id,
        delete.mutation_id()
    );
}

#[tokio::test]
async fn unpolled_capture_and_queued_write_never_acquire_replacement_bearer() {
    let http = Http::history(|_| panic!("stale operation reached history"));
    let client = ApiClient::new(http.url.clone());
    client.set_token(Some(token("initial"))).await;
    let capture = client.history_session(ACCOUNT, SERVER);
    client.set_token(Some(token("replacement"))).await;
    assert_eq!(capture.await.unwrap_err().delivery, Delivery::NotDispatched);
    assert!(http.seen().is_empty());
    client.set_token(Some(token("initial"))).await;
    let s = client.history_session(ACCOUNT, SERVER).await.unwrap();
    let command = s.prepare_put(put()).unwrap();
    let queued = s.execute(&command);
    client.set_token(None).await;
    client.set_token(Some(token("replacement"))).await;
    assert_eq!(
        queued.await.unwrap_err().failure,
        HistoryFailure::IdentityChanged
    );
    assert_eq!(http.seen().len(), 2);
}

#[tokio::test]
async fn expected_labels_are_verified_not_trusted_and_handles_are_instance_bound()
 {
    let http = Http::history(|_| panic!("wrong owner request"));
    let client = ApiClient::new(http.url.clone());
    client.set_token(Some(token("replacement"))).await;
    assert_eq!(
        client
            .history_session(ACCOUNT, SERVER)
            .await
            .unwrap_err()
            .failure,
        HistoryFailure::IdentityChanged
    );
    let (_, first) = http.session().await;
    let (_, second) = http.session().await;
    let command = first.prepare_put(put()).unwrap();
    assert_eq!(
        second.execute(&command).await.unwrap_err().delivery,
        Delivery::NotDispatched
    );
    assert_eq!(http.seen().len(), 6);
}

#[tokio::test]
async fn capture_suspension_does_not_relabel_new_login() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let signal = entered.clone();
    let (release, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let http = Http::new(move |_| {
        signal.notify_one();
        wait.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        capabilities(1)
    });
    let client = ApiClient::new(http.url.clone());
    client.set_token(Some(token("initial"))).await;
    let task = tokio::spawn(client.history_session(ACCOUNT, SERVER));
    entered.notified().await;
    client.set_token(Some(token("replacement"))).await;
    release.send(()).unwrap();
    assert_eq!(
        task.await.unwrap().unwrap_err().failure,
        HistoryFailure::IdentityChanged
    );
    assert_eq!(http.seen().len(), 1);
    assert_eq!(http.seen()[0].bearer, "Bearer initial");
}

#[tokio::test]
async fn lost_response_replays_exact_bytes_and_superseded_never_restores_entry()
{
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = calls.clone();
    let http = Http::history(move |r| {
        let mut reply = response(
            r,
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                HistoryOutcome::Saved
            } else {
                HistoryOutcome::Superseded
            },
        );
        if count.load(Ordering::SeqCst) == 1 {
            reply.truncate = true;
        }
        reply
    });
    let (_, s) = http.session().await;
    let command = s.prepare_put(put()).unwrap();
    assert_eq!(
        s.execute(&command).await.unwrap_err().delivery,
        Delivery::Uncertain
    );
    let replay = s.execute(&command).await.unwrap();
    assert_eq!(replay.receipt.outcome, HistoryOutcome::Superseded);
    assert!(replay.entry.is_none());
    let seen = http.seen();
    assert_eq!(seen[2].body, seen[3].body);
}

#[tokio::test]
async fn replacement_after_mutation_dispatch_is_uncertain() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let signal = entered.clone();
    let (release, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let http = Http::history(move |r| {
        signal.notify_one();
        wait.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        response(r, HistoryOutcome::Saved)
    });
    let (client, s) = http.session().await;
    let command = s.prepare_put(put()).unwrap();
    let task = tokio::spawn(async move { s.execute(&command).await });
    entered.notified().await;
    client.set_token(Some(token("replacement"))).await;
    release.send(()).unwrap();
    let error = task.await.unwrap().unwrap_err();
    assert_eq!(
        (error.failure, error.delivery),
        (HistoryFailure::IdentityChanged, Delivery::Uncertain)
    );
    assert!(http.seen().iter().all(|r| r.bearer == "Bearer initial"));
}

#[tokio::test]
async fn same_login_refresh_replays_once_but_logout_during_refresh_does_not() {
    let http = Http::history(|r| {
        if r.bearer == "Bearer initial" {
            Reply::error(401, "expired")
        } else {
            response(r, HistoryOutcome::Saved)
        }
    });
    let (client, s) = http.session().await;
    let publisher = client.clone();
    client
        .set_refresh_callback(move |expected| {
            let c = publisher.clone();
            async move {
                assert_eq!(expected, "initial");
                let t = token("rotated");
                c.set_refreshed_token(t.clone()).await;
                Ok(t)
            }
        })
        .await;
    let command = s.prepare_put(put()).unwrap();
    s.execute(&command).await.unwrap();
    let seen = http.seen();
    assert_eq!(seen.len(), 4);
    assert_eq!(seen[2].body, seen[3].body);
    assert_eq!(seen[3].bearer, "Bearer rotated");

    let http2 = Http::history(|_| Reply::error(401, "expired"));
    let (client, s) = http2.session().await;
    let publisher = client.clone();
    client
        .set_refresh_callback(move |_| {
            let c = publisher.clone();
            async move {
                c.set_token(Some(token("replacement"))).await;
                Ok(token("ignored-return"))
            }
        })
        .await;
    let command = s.prepare_put(put()).unwrap();
    let error = s.execute(&command).await.unwrap_err();
    assert_eq!(
        (error.failure, error.delivery),
        (HistoryFailure::IdentityChanged, Delivery::Rejected)
    );
    assert_eq!(http2.seen().len(), 3);
}

#[tokio::test]
async fn capability_absence_differs_from_missing_history_and_bad_protocol() {
    for status in [404, 405, 501] {
        let http = Http::new(move |_| Reply::error(status, "absent"));
        let client = ApiClient::new(http.url.clone());
        client.set_token(Some(token("initial"))).await;
        assert_eq!(
            client
                .history_session(ACCOUNT, SERVER)
                .await
                .unwrap_err()
                .failure,
            HistoryFailure::Unsupported
        );
    }
    for (reply, expected) in [
        (Reply::raw(200, "not-json".into()), HistoryFailure::Protocol),
        (Reply::error(503, "offline"), HistoryFailure::Unavailable),
        (
            Reply::data(
                json!({"schema_version":2,"server_id":SERVER,"history":null,"home":null,"discovery_progress":null}),
            ),
            HistoryFailure::Unsupported,
        ),
    ] {
        let reply = Mutex::new(Some(reply));
        let http = Http::new(move |_| reply.lock().unwrap().take().unwrap());
        let client = ApiClient::new(http.url.clone());
        client.set_token(Some(token("initial"))).await;
        assert_eq!(
            client
                .history_session(ACCOUNT, SERVER)
                .await
                .unwrap_err()
                .failure,
            expected
        );
    }
    let http = Http::history(|_| Reply::error(404, "history_not_found"));
    let (_, s) = http.session().await;
    assert_eq!(
        s.reopen(ENTRY).await.unwrap_err().failure,
        HistoryFailure::Missing
    );
}

#[tokio::test]
async fn typed_failures_and_malformed_success_preserve_write_uncertainty() {
    for (status, body, failure, delivery) in [
        (
            409,
            json!({"error":{"message":"history_epoch_conflict"}}).to_string(),
            HistoryFailure::Conflict,
            Delivery::Rejected,
        ),
        (410, "{}".into(), HistoryFailure::Gone, Delivery::Rejected),
        (
            401,
            "{}".into(),
            HistoryFailure::Reauthentication,
            Delivery::Rejected,
        ),
        (
            403,
            "{}".into(),
            HistoryFailure::AccessDenied,
            Delivery::Rejected,
        ),
        (
            422,
            "{}".into(),
            HistoryFailure::InvalidRequest,
            Delivery::Rejected,
        ),
        (
            503,
            "{}".into(),
            HistoryFailure::Unavailable,
            Delivery::Uncertain,
        ),
        (
            200,
            "{malformed".into(),
            HistoryFailure::Protocol,
            Delivery::Uncertain,
        ),
        (
            200,
            json!({"status":"success","data":null}).to_string(),
            HistoryFailure::Protocol,
            Delivery::Uncertain,
        ),
    ] {
        let http = Http::history(move |_| Reply::raw(status, body.clone()));
        let (_, s) = http.session().await;
        let command = s.prepare_put(put()).unwrap();
        let error = s.execute(&command).await.unwrap_err();
        assert_eq!((error.failure, error.delivery), (failure, delivery));
        if status == 409 {
            assert_eq!(error.conflict, Some(HistoryConflict::Epoch));
        }
    }
}

#[tokio::test]
async fn receipt_identity_and_entry_validation_reject_false_acknowledgements() {
    for defect in [
        "mutation_id",
        "entry_id",
        "epoch",
        "revision",
        "record",
        "outcome",
    ] {
        let http = Http::history(move |r| {
            let mut value: Value =
                serde_json::from_str(&response(r, HistoryOutcome::Saved).body)
                    .unwrap();
            match defect {
                "mutation_id" | "entry_id" => {
                    value["data"]["receipt"][defect] = json!(Uuid::new_v4())
                }
                "epoch" => value["data"]["receipt"]["epoch"] = json!(7),
                "revision" => value["data"]["entry"]["revision"] = json!(2),
                "record" => {
                    value["data"]["entry"]["id"] = json!(Uuid::new_v4())
                }
                _ => value["data"]["receipt"]["outcome"] = json!("cleared"),
            }
            Reply::raw(200, value.to_string())
        });
        let (_, s) = http.session().await;
        let command = s.prepare_put(put()).unwrap();
        assert_eq!(
            s.execute(&command).await.unwrap_err().delivery,
            Delivery::Uncertain,
            "{defect}"
        );
    }
}

#[tokio::test]
async fn import_negotiation_and_input_bounds_do_not_dispatch() {
    let http = Http::new(|r| {
        if r.target.ends_with("native-capabilities") {
            capabilities(2)
        } else {
            identity(r, ACCOUNT)
        }
    });
    let (_, s) = http.session().await;
    assert!(!s.import_supported());
    let import = HistoryImport {
        schema_version: 1,
        mutation_id: Uuid::new_v4(),
        epoch: 1,
        source_id: Uuid::new_v4(),
        entries: vec![HistoryImportEntry {
            source_entry_id: ENTRY,
            record: None,
        }],
    };
    assert_eq!(
        s.prepare_import(import).unwrap_err().failure,
        HistoryFailure::Unsupported
    );
    assert_eq!(
        s.list(Some(101), None).await.unwrap_err().delivery,
        Delivery::NotDispatched
    );
    let mut oversized = put();
    oversized.record.search.query = "x".repeat(4097);
    assert_eq!(
        s.prepare_put(oversized).unwrap_err().delivery,
        Delivery::NotDispatched
    );
    assert_eq!(http.seen().len(), 2);
}

#[tokio::test]
async fn redirect_is_not_followed_and_response_bytes_are_bounded() {
    let target = Http::new(|_| panic!("redirect leaked request"));
    let location = target.url.clone();
    let http = Http::history(move |_| {
        let mut reply = Reply::raw(307, String::new());
        reply.headers = format!("Location: {location}/api/v1/history\r\n");
        reply
    });
    let (_, s) = http.session().await;
    let command = s.prepare_put(put()).unwrap();
    let error = s.execute(&command).await.unwrap_err();
    assert_eq!(
        (error.failure, error.delivery),
        (HistoryFailure::Protocol, Delivery::Uncertain)
    );
    assert!(target.seen().is_empty());
    let http2 = Http::history(|_| Reply::raw(200, "x".repeat(1024 * 1024 + 1)));
    let (_, s) = http2.session().await;
    assert_eq!(
        s.list(None, None).await.unwrap_err().failure,
        HistoryFailure::Protocol
    );
}

#[tokio::test]
async fn login_change_while_response_body_is_pending_fences_decoding() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let signal = entered.clone();
    let (release, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(Some(wait));
    let http = Http::history(move |r| {
        let mut reply = response(r, HistoryOutcome::Saved);
        reply.body_gate =
            Some((signal.clone(), wait.lock().unwrap().take().unwrap()));
        reply
    });
    let (client, session) = http.session().await;
    let command = session.prepare_put(put()).unwrap();
    let task = tokio::spawn(async move { session.execute(&command).await });
    entered.notified().await;
    client.set_token(Some(token("replacement"))).await;
    release.send(()).unwrap();
    let error = task.await.unwrap().unwrap_err();
    assert_eq!(
        (error.failure, error.delivery),
        (HistoryFailure::IdentityChanged, Delivery::Uncertain)
    );
    assert_eq!(http.seen().len(), 3);
}

#[tokio::test]
async fn import_replay_outcomes_and_receipt_membership_are_checked() {
    for corrupt in [false, true] {
        let http = Http::history(move |r| {
            let mut body: Value = serde_json::from_str(
                &response(r, HistoryOutcome::Imported).body,
            )
            .unwrap();
            let outcomes = [
                "imported",
                "already_imported",
                "local_only",
                "deleted",
                "superseded",
            ];
            for (i, outcome) in outcomes.iter().enumerate() {
                body["data"]["receipt"]["imports"][i]["outcome"] =
                    json!(outcome);
            }
            if corrupt {
                body["data"]["receipt"]["imports"][4]["source_entry_id"] = body
                    ["data"]["receipt"]["imports"][0]["source_entry_id"]
                    .clone();
            }
            Reply::raw(200, body.to_string())
        });
        let (_, s) = http.session().await;
        let command = s
            .prepare_import(HistoryImport {
                schema_version: 1,
                mutation_id: Uuid::new_v4(),
                epoch: 1,
                source_id: Uuid::new_v4(),
                entries: (0..5)
                    .map(|i| {
                        let id = Uuid::new_v4();
                        let mut r = record();
                        r.id = id;
                        HistoryImportEntry {
                            source_entry_id: id,
                            record: (i != 2).then_some(r),
                        }
                    })
                    .collect(),
            })
            .unwrap();
        let result = s.execute(&command).await;
        if corrupt {
            assert_eq!(result.unwrap_err().delivery, Delivery::Uncertain);
        } else {
            assert_eq!(
                result.unwrap().receipt.imports[4].outcome,
                HistoryOutcome::Superseded
            );
        }
    }
}

#[tokio::test]
async fn stale_cursor_and_wrong_server_page_are_not_merged_into_history() {
    let http = Http::history(|r| {
        if r.target.contains("cursor=") {
            return Reply::error(409, "history_cursor_stale");
        }
        let mut body: Value = serde_json::from_str(&page().body).unwrap();
        body["data"]["server_id"] = json!(Uuid::new_v4());
        Reply::raw(200, body.to_string())
    });
    let (_, s) = http.session().await;
    let error = s.list(None, Some("old-cursor")).await.unwrap_err();
    assert_eq!(
        (error.conflict, error.delivery),
        (Some(HistoryConflict::Cursor), Delivery::ReadOnly)
    );
    assert_eq!(
        s.list(None, None).await.unwrap_err().failure,
        HistoryFailure::Protocol
    );
}

#[tokio::test]
async fn durable_commands_rebind_and_replay_exact_bytes_after_new_login() {
    let http = Http::history(|r| {
        response(
            r,
            if r.method == "DELETE" {
                HistoryOutcome::Deleted
            } else if r.target.ends_with(":clear") {
                HistoryOutcome::Cleared
            } else if r.target.ends_with(":import") {
                HistoryOutcome::Imported
            } else {
                HistoryOutcome::Saved
            },
        )
    });
    let (client, first) = http.session().await;
    let commands = vec![
        first.prepare_put(put()).unwrap(),
        first
            .prepare_delete(
                ENTRY,
                HistoryDelete {
                    schema_version: 1,
                    mutation_id: Uuid::new_v4(),
                    epoch: 1,
                },
            )
            .unwrap(),
        first
            .prepare_clear(HistoryClear {
                schema_version: 1,
                mutation_id: Uuid::new_v4(),
                expected_epoch: 1,
                expected_revision: 0,
                confirmed: true,
            })
            .unwrap(),
        first
            .prepare_import(HistoryImport {
                schema_version: 1,
                mutation_id: Uuid::new_v4(),
                epoch: 1,
                source_id: Uuid::new_v4(),
                entries: vec![HistoryImportEntry {
                    source_entry_id: ENTRY,
                    record: Some(record()),
                }],
            })
            .unwrap(),
    ];
    let durable = commands
        .iter()
        .map(|c| {
            serde_json::to_vec(&first.durable_command(c).unwrap()).unwrap()
        })
        .collect::<Vec<_>>();
    for c in &commands {
        first.execute(c).await.unwrap();
    }
    client.set_token(None).await;
    client.set_token(Some(token("initial"))).await;
    let rebound = client.history_session(ACCOUNT, SERVER).await.unwrap();
    assert!(rebound.execute(&commands[0]).await.is_err());
    for bytes in &durable {
        let d: DurableHistoryCommand = serde_json::from_slice(bytes).unwrap();
        let c = rebound.restore_command(&d).unwrap();
        let result = rebound.execute(&c).await.unwrap();
        d.validate_response(&result).unwrap();
    }
    let writes = http
        .seen()
        .into_iter()
        .filter(|r| r.method != "GET")
        .collect::<Vec<_>>();
    assert_eq!(writes.len(), 8);
    for i in 0..4 {
        assert_eq!(writes[i].body, writes[i + 4].body);
        assert_eq!(writes[i].target, writes[i + 4].target);
    }
}

#[tokio::test]
async fn durable_restore_rejects_scope_schema_and_byte_reencoding_without_http()
{
    let http = Http::history(|_| panic!("invalid durable command dispatched"));
    let (_, s) = http.session().await;
    let d = s.durable_command(&s.prepare_put(put()).unwrap()).unwrap();
    assert!(!format!("{d:?}").contains("portable query"));
    for defect in ["origin", "account_id", "server_id", "version", "body"] {
        let mut value = serde_json::to_value(&d).unwrap();
        match defect {
            "origin" => value[defect] = json!("http://another-origin"),
            "account_id" | "server_id" => value[defect] = json!(Uuid::new_v4()),
            "version" => value[defect] = json!(2),
            _ => {
                value[defect] =
                    json!(format!("{} ", value[defect].as_str().unwrap()))
            }
        }
        let changed: DurableHistoryCommand =
            serde_json::from_value(value).unwrap();
        assert!(s.restore_command(&changed).is_err(), "{defect}");
    }
    assert_eq!(http.seen().len(), 2);
}

#[tokio::test]
async fn service_adapter_captures_before_future_poll_and_default_stub_is_unsupported()
 {
    use crate::services::api::ApiService;
    let http = Http::history(|_| panic!("stale adapter request"));
    let client = Arc::new(ApiClient::new(http.url.clone()));
    client.set_token(Some(token("initial"))).await;
    let adapter = crate::ApiClientAdapter::new(client.clone());
    let queued = adapter.history_session(ACCOUNT, SERVER);
    client.set_token(Some(token("replacement"))).await;
    assert_eq!(queued.await.unwrap_err().delivery, Delivery::NotDispatched);
    assert!(http.seen().is_empty());
    let stub = crate::testing::stubs::TestApiService::default();
    assert_eq!(
        stub.history_session(ACCOUNT, SERVER)
            .await
            .unwrap_err()
            .failure,
        HistoryFailure::Unsupported
    );
}

fn discovery_operation(request_id: Uuid) -> Value {
    json!({"request_id":request_id,"authority":{"owner_id":ACCOUNT,"server_id":SERVER,"policy_revision":1,"corpus_revision":1},
        "record":{"proposal_id":Uuid::from_u128(20),"run_id":Uuid::from_u128(21),"status":"running","proposal":null,"error":null},
        "proposal_revision":null,"rule":{"version":1,"pipeline":{},"prompt":"recorded","library_ids":[],"filters":{},"reference_media_ids":[],"target_count":8,"use_watch_history":false,"language":null,"steering":[]},"refinement":null,"comparison":null})
}
#[tokio::test]
async fn b1_discovery_read_is_get_and_rejects_wrong_identity() {
    let request_id = Uuid::new_v4();
    for wrong in 0..4 {
        let http = Http::history(move |r| {
            assert_eq!(r.method, "GET");
            assert!(r.target.ends_with(&request_id.to_string()));
            let mut o = discovery_operation(request_id);
            match wrong {
                1 => o["request_id"] = json!(Uuid::new_v4()),
                2 => o["authority"]["owner_id"] = json!(Uuid::new_v4()),
                3 => o["authority"]["server_id"] = json!(Uuid::new_v4()),
                _ => {}
            }
            Reply::data(o)
        });
        let (_, s) = http.session().await;
        let result = s.read_discovery_operation(request_id).await;
        if wrong == 0 {
            assert_eq!(result.unwrap().request_id, request_id);
        } else {
            assert_eq!(result.unwrap_err().failure, HistoryFailure::Protocol);
        }
    }
}
#[tokio::test]
async fn b1_queued_discovery_read_never_acquires_replacement_login() {
    let http = Http::history(|_| {
        panic!("queued old-login lookup must not reach the server")
    });
    let (client, s) = http.session().await;
    let queued = s.read_discovery_operation(Uuid::new_v4());
    client.set_token(Some(token("replacement"))).await;
    assert_eq!(
        queued.await.unwrap_err().failure,
        HistoryFailure::IdentityChanged
    );
    assert_eq!(http.requests.lock().unwrap().len(), 2);
}

/// The lease's wiring on a real local server (D6): every verification sends
/// the v2 headers with a fresh nonce, and the receipt is judged on them.
mod content_access_lease {
    use super::*;
    use crate::content_access::LeaseError;
    use ferrex_presentation::access_lease::VerificationFailure;

    fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
        request.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
    /// A snapshot issued by a server clock `ahead` of this one.
    fn snapshot(ahead: chrono::Duration) -> Value {
        let verified = Utc::now() + ahead;
        json!({"account_id":ACCOUNT,"server_id":SERVER,"policy_revision":1,"corpus_revision":1,
            "permitted_library_ids":[],"verified_at":verified,"expires_at":verified + chrono::Duration::hours(1)})
    }
    fn answer(data: Value, lease: Option<Value>) -> Reply {
        let mut body = json!({"status":"success","data":data});
        if let Some(lease) = lease {
            body["lease"] = lease;
        }
        Reply::raw(200, body.to_string())
    }
    async fn client(http: &Http) -> ApiClient {
        let client = ApiClient::new(http.url.clone());
        let mut bearer = token("initial");
        bearer.user_id = Some(ACCOUNT);
        client.set_token(Some(bearer)).await;
        client
    }
    fn rejected(error: anyhow::Error) -> VerificationFailure {
        match error.downcast::<LeaseError>() {
            Ok(LeaseError::Rejected(reason)) => reason,
            other => panic!("not a lease rejection: {other:?}"),
        }
    }

    #[tokio::test]
    async fn every_verification_sends_a_fresh_nonce_and_refuses_another_echo() {
        let echo = Arc::new(Mutex::new(None::<String>));
        let wrong = echo.clone();
        let http = Http::new(move |r| {
            let data = snapshot(chrono::Duration::zero());
            let nonce = wrong.lock().unwrap().clone().unwrap_or_else(|| {
                header(r, "x-ferrex-verification-nonce").unwrap().to_owned()
            });
            answer(
                data.clone(),
                Some(
                    json!({"version":2,"request_nonce":nonce,"server_now":data["verified_at"]}),
                ),
            )
        });
        let client = client(&http).await;
        assert!(
            client
                .content_access_receipt()
                .await
                .unwrap()
                .grant()
                .is_lease()
        );
        assert!(client.content_access_receipt().await.is_ok());
        *echo.lock().unwrap() = Some("fedcba9876543210fedcba9876543210".into());
        let error = client.content_access_receipt().await.unwrap_err();
        assert_eq!(rejected(error), VerificationFailure::Nonce);
        let seen = http.seen();
        assert_eq!(seen.len(), 3);
        let nonces: Vec<_> = seen
            .iter()
            .map(|r| {
                assert_eq!(r.target, "/api/v1/users/me/content-access");
                assert_eq!(header(r, "x-ferrex-content-lease"), Some("2"));
                assert!(
                    header(r, "cache-control").unwrap().contains("no-store")
                );
                let nonce = header(r, "x-ferrex-verification-nonce").unwrap();
                assert!(
                    nonce.len() == 32
                        && nonce
                            .bytes()
                            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                );
                nonce
            })
            .collect();
        assert!(nonces[0] != nonces[1] && nonces[1] != nonces[2]);
    }

    #[tokio::test]
    async fn a_lease_admits_a_receipt_minutes_off_the_client_clock_and_legacy_does_not()
     {
        for minutes in [5, -5] {
            let legacy = Arc::new(AtomicBool::new(false));
            let lease_less = legacy.clone();
            let http = Http::new(move |r| {
                let data = snapshot(chrono::Duration::minutes(minutes));
                let lease = json!({"version":2,"request_nonce":header(r, "x-ferrex-verification-nonce").unwrap(),"server_now":data["verified_at"]});
                answer(
                    data,
                    (!lease_less.load(Ordering::SeqCst)).then_some(lease),
                )
            });
            let client = client(&http).await;
            let receipt = client.content_access_receipt().await.unwrap();
            assert!(
                receipt.is_current(crate::content_access::now()),
                "{minutes} min"
            );
            // The same login now holds a lease: a lease-less answer is a downgrade.
            legacy.store(true, Ordering::SeqCst);
            let error = client.content_access_receipt().await.unwrap_err();
            assert_eq!(rejected(error), VerificationFailure::MissingV2);
            // A new login starts without one; only the wall clock judges it.
            let mut bearer = token("next");
            bearer.user_id = Some(ACCOUNT);
            client.set_token(Some(bearer)).await;
            let legacy = client.content_access_receipt().await;
            if minutes > 0 {
                assert_eq!(
                    rejected(legacy.unwrap_err()),
                    VerificationFailure::LegacyClock
                );
            } else {
                assert!(!legacy.unwrap().grant().is_lease());
            }
        }
    }

    #[tokio::test]
    async fn native_sessions_verify_over_the_lease_and_refuse_a_stale_server_reading()
     {
        let stale = Arc::new(AtomicBool::new(false));
        let outside = stale.clone();
        let http = Http::new(move |r| {
            if r.target.ends_with("native-capabilities") {
                return capabilities(1);
            }
            let data = snapshot(chrono::Duration::minutes(-5));
            let server_now = if outside.load(Ordering::SeqCst) {
                data["expires_at"].clone()
            } else {
                data["verified_at"].clone()
            };
            let nonce = header(r, "x-ferrex-verification-nonce").unwrap();
            answer(
                data,
                Some(
                    json!({"version":2,"request_nonce":nonce,"server_now":server_now}),
                ),
            )
        });
        let client = client(&http).await;
        assert!(client.history_session(ACCOUNT, SERVER).await.is_ok());
        stale.store(true, Ordering::SeqCst);
        let error = client.history_session(ACCOUNT, SERVER).await.unwrap_err();
        assert_eq!(error.failure, HistoryFailure::IdentityChanged);
        assert!(
            http.seen()
                .iter()
                .filter(|r| r.target.ends_with("content-access"))
                .all(|r| header(r, "x-ferrex-content-lease") == Some("2"))
        );
    }
}
