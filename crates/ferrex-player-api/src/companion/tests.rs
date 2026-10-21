//! Real loopback HTTP; no service/database or playback executor.
use super::*;
use crate::ApiClient;
use chrono::Utc;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize},
    },
    thread,
    time::Instant,
};
#[derive(Debug, Clone)]
struct Request {
    method: String,
    target: String,
    bearer: String,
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
    fn seen(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
    async fn session(&self) -> (ApiClient, CompanionSession) {
        let client = ApiClient::new(self.url.clone());
        client.set_token(Some(token("initial"))).await;
        let s = client.companion_session().await.unwrap();
        (client, s)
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
        refresh_token: "fixture-private-refresh".into(),
        expires_in: 3600,
        session_id: Some(Uuid::from_u128(1)),
        device_session_id: Some(Uuid::from_u128(2)),
        user_id: Some(Uuid::from_u128(3)),
        scope: Default::default(),
    }
}
fn registration() -> RegisterReceiver {
    RegisterReceiver {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        expected_incarnation: None,
        platform: ReceiverPlatform::Iced,
        protocol_version: 1,
        supported_actions: vec![],
    }
}
fn presence() -> ReceiverPresence {
    ReceiverPresence {
        incarnation: Uuid::from_u128(4),
        device_session_id: Uuid::from_u128(2),
        client_device_id: Uuid::from_u128(5),
        device_name: "Fixture".into(),
        platform: ReceiverPlatform::Iced,
        sequence: 0,
        expires_at: Utc::now() + chrono::Duration::seconds(30),
        state: PresenceState::Fresh,
    }
}
#[tokio::test]
async fn queued_capture_cannot_adopt_rotation_or_replacement() {
    let http = Http::new(|_| panic!("stale capture dispatched"));
    let (client, _) = http.session().await;
    for refresh in [true, false] {
        let future = client.companion_session();
        let mut next = token("replacement");
        next.session_id = Some(Uuid::now_v7());
        if refresh {
            client.set_refreshed_token(next).await
        } else {
            client.set_token(Some(next)).await
        };
        let e = future.await.unwrap_err();
        assert_eq!(
            (e.failure, e.delivery),
            (Failure::BindingChanged, Delivery::NotDispatched)
        );
    }
    assert!(http.seen().is_empty());
}
#[tokio::test]
async fn queued_send_is_fenced_by_refresh_logout_and_server_switch() {
    let first = Http::new(|_| panic!("old queued request dispatched"));
    let second = Http::new(|_| Reply::data(None::<ReceiverPresence>));
    for kind in 0..3 {
        let (client, s) = first.session().await;
        let queued = s.register(&registration()).unwrap().send();
        match kind {
            0 => client.set_refreshed_token(token("rotated")).await,
            1 => client.set_token(None).await,
            _ => client.invalidate_companion_sessions(),
        };
        assert_eq!(queued.await.unwrap_err().delivery, Delivery::NotDispatched);
    }
    let (_, new) = second.session().await;
    assert!(
        new.current_receiver()
            .unwrap()
            .send()
            .await
            .unwrap()
            .is_none()
    );
    assert!(first.seen().is_empty());
    assert_eq!(second.seen().len(), 1);
}
#[tokio::test]
async fn actual_publication_identity_and_original_bytes_are_captured() {
    let http = Http::new(|_| Reply::data(presence()));
    let (client, s) = http.session().await;
    assert_eq!(s.identity().auth_session_id, Uuid::from_u128(1));
    assert_eq!(s.identity().device_session_id, Uuid::from_u128(2));
    assert_eq!(s.identity().account_id, Uuid::from_u128(3));
    assert_eq!(s.identity().origin, http.url);
    let mut r = registration();
    let original = r.request_id;
    let prepared = s.register(&r).unwrap();
    let bytes = prepared.body().unwrap().to_vec();
    r.request_id = Uuid::now_v7();
    r.protocol_version = 999;
    let p = prepared.send().await.unwrap();
    assert_eq!(p.device_session_id, s.identity().device_session_id);
    let seen = http.seen();
    assert_eq!(seen[0].body, bytes);
    assert_eq!(seen[0].bearer, "Bearer initial");
    assert_eq!(seen[0].method, "POST");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&seen[0].body).unwrap()["request_id"],
        original.to_string()
    );
    client.set_refreshed_token(token("rotated")).await;
    assert_eq!(
        s.check_current().unwrap_err().failure,
        Failure::BindingChanged
    );
}
#[tokio::test]
async fn absent_actual_identity_and_playback_scope_are_unavailable() {
    let http = Http::new(|_| panic!("missing identity dispatched"));
    let c = ApiClient::new(http.url.clone());
    for field in 0..5 {
        let mut t = token("initial");
        match field{0=>t.user_id=None,1=>t.session_id=None,2=>t.device_session_id=None,3=>t.scope=ferrex_core::domain::users::auth::domain::value_objects::SessionScope::Playback,_=>t.access_token.clear()};
        c.set_token(Some(t)).await;
        assert_eq!(
            c.companion_session().await.unwrap_err().failure,
            Failure::MissingIdentity
        );
    }
    assert!(http.seen().is_empty());
}
#[tokio::test]
async fn unauthorized_is_one_request_without_refresh_or_resend() {
    let http = Http::new(|_| Reply::error(401, "private server echo"));
    let (client, s) = http.session().await;
    let count = Arc::new(AtomicUsize::new(0));
    let hits = count.clone();
    client
        .set_refresh_callback(move |_| {
            hits.fetch_add(1, Ordering::SeqCst);
            async { Ok(token("must-not-publish")) }
        })
        .await;
    let e = s
        .register(&registration())
        .unwrap()
        .send()
        .await
        .unwrap_err();
    assert_eq!((e.status, e.delivery), (Some(401), Delivery::Rejected));
    assert_eq!(count.load(Ordering::SeqCst), 0);
    assert_eq!(http.seen().len(), 1);
    assert_eq!(client.get_token().await.unwrap().access_token, "initial");
    assert!(!format!("{e:?} {e}").contains("private server echo"));
}

#[tokio::test]
async fn typed_move_blocker_preserves_unknown_delivery_without_retaining_private_body()
 {
    let operation = Uuid::new_v4();
    let http = Http::new(move |_| {
        Reply::raw(409, json!({"error": {
        "code": "destination_closure_required", "delivery": "uncertain", "message": "private fixture echo",
        "blocker": {"operation_id": operation, "client_device_id": null, "incarnation": null,
            "recovery_actions": ["wait_for_destination_closure"]}
    }}).to_string())
    });
    let (_, session) = http.session().await;
    let error = session
        .register(&registration())
        .unwrap()
        .send()
        .await
        .unwrap_err();
    assert_eq!(error.code.as_deref(), Some("destination_closure_required"));
    assert_eq!(
        error.delivery,
        Delivery::Uncertain,
        "a 409 cannot downgrade a server-declared unknown effect"
    );
    assert_eq!(error.remote_delivery, Some(Delivery::Uncertain));
    assert_eq!(
        error.blocker.as_ref().unwrap().operation_id,
        Some(operation)
    );
    assert_eq!(
        http.seen().len(),
        1,
        "typed recovery never retries a rejected/unknown mutation"
    );
    assert!(!format!("{error:?}").contains("private fixture echo"));
}
#[tokio::test]
async fn dropped_ack_is_uncertain_and_never_automatically_replayed() {
    let http = Http::new(|_| {
        let mut r = Reply::data(presence());
        r.truncate = true;
        r
    });
    let (_, s) = http.session().await;
    let e = s
        .register(&registration())
        .unwrap()
        .send()
        .await
        .unwrap_err();
    assert_eq!(
        (e.failure, e.delivery),
        (Failure::Transport, Delivery::Uncertain)
    );
    assert_eq!(http.seen().len(), 1);
}
#[tokio::test]
async fn late_mutation_ack_after_rotation_is_uncertain_and_uses_old_bearer() {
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
        Reply::data(presence())
    });
    let (client, s) = http.session().await;
    let request = s.register(&registration()).unwrap();
    let task = tokio::spawn(request.send());
    entered.notified().await;
    client.set_refreshed_token(token("new-bearer")).await;
    release.send(()).unwrap();
    let e = task.await.unwrap().unwrap_err();
    assert_eq!(
        (e.failure, e.delivery),
        (Failure::BindingChanged, Delivery::Uncertain)
    );
    assert_eq!(http.seen().len(), 1);
    assert_eq!(http.seen()[0].bearer, "Bearer initial");
}
#[tokio::test]
async fn rotation_during_body_does_not_deliver_stale_read() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let signal = entered.clone();
    let (release, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(Some(wait));
    let http = Http::new(move |_| {
        let mut r = Reply::data(vec![presence()]);
        r.body_gate =
            Some((signal.clone(), wait.lock().unwrap().take().unwrap()));
        r
    });
    let (client, s) = http.session().await;
    let task = tokio::spawn(s.targets().unwrap().send());
    entered.notified().await;
    client.set_token(None).await;
    release.send(()).unwrap();
    let e = task.await.unwrap().unwrap_err();
    assert_eq!(
        (e.failure, e.delivery),
        (Failure::BindingChanged, Delivery::ReadOnly)
    );
}
#[tokio::test]
async fn redirect_never_forwards_credentials_or_request_body() {
    let target = Http::new(|_| panic!("redirect followed"));
    let location = target.url.clone();
    let http = Http::new(move |_| {
        let mut r = Reply::raw(307, String::new());
        r.headers = format!("Location: {location}/stolen\r\n");
        r
    });
    let (_, s) = http.session().await;
    let e = s
        .register(&registration())
        .unwrap()
        .send()
        .await
        .unwrap_err();
    assert_eq!(
        (e.failure, e.delivery),
        (Failure::RedirectRefused, Delivery::Uncertain)
    );
    assert_eq!(http.seen().len(), 1);
    assert!(target.seen().is_empty());
}
#[tokio::test]
async fn error_bodies_are_redacted_and_success_bodies_bounded() {
    let http = Http::new(|_| {
        Reply::error(500, "initial fixture-private-refresh secret-body")
    });
    let (_, s) = http.session().await;
    let e = s
        .register(&registration())
        .unwrap()
        .send()
        .await
        .unwrap_err();
    assert_eq!(e.delivery, Delivery::Uncertain);
    let debug =
        format!("{e:?} {e} {s:?} {:?}", s.register(&registration()).unwrap());
    for secret in ["initial", "fixture-private-refresh", "secret-body"] {
        assert!(!debug.contains(secret));
    }
    let huge = Http::new(|_| Reply::raw(200, "x".repeat(RESPONSE_LIMIT + 1)));
    let (_, s) = huge.session().await;
    assert_eq!(
        s.targets().unwrap().send().await.unwrap_err().failure,
        Failure::ResponseTooLarge
    );
    let mut r = registration();
    r.supported_actions = vec!["x".repeat(REQUEST_LIMIT)];
    assert_eq!(
        s.register(&r).unwrap_err().delivery,
        Delivery::NotDispatched
    );
}
#[tokio::test]
async fn null_success_and_exact_receipt_read_routes_are_supported() {
    let http = Http::new(|r| {
        if r.method == "GET" {
            Reply::data(None::<ReceiverPresence>)
        } else {
            Reply::data(())
        }
    });
    let (_, s) = http.session().await;
    assert!(
        s.current_receiver()
            .unwrap()
            .send()
            .await
            .unwrap()
            .is_none()
    );
    let id = Uuid::now_v7();
    s.withdraw(id).unwrap().send().await.unwrap();
    let seen = http.seen();
    assert_eq!(seen[1].method, "DELETE");
    assert_eq!(seen[1].target, format!("/api/v1/companion/receivers/{id}"));
}
fn pause_context() -> PauseContext {
    use ferrex_core::api::types::channels::ChannelPlaybackTicket;
    PauseContext {
        control_epoch: 1,
        mode_revision: 2,
        session_revision: 3,
        ticket: ChannelPlaybackTicket {
            directive_id: Uuid::from_u128(10),
            channel_id: Uuid::from_u128(11),
            session_id: Uuid::from_u128(12),
            occurrence_id: Uuid::from_u128(13),
            server_generation: 1,
            lease_epoch: None,
            media_id: ferrex_model::MediaID::Movie(ferrex_model::MovieID(
                Uuid::from_u128(14),
            )),
            resume_position_ms: 0,
        },
    }
}
fn receipt(id: Uuid) -> PauseReceipt {
    PauseReceipt {
        operation_id: id,
        sequence: 2,
        accepted_at: Utc::now(),
        authorized_at: Some(Utc::now()),
        observed_at: None,
        acceptance: Acceptance::Accepted,
        delivery:
            ferrex_core::api::types::companion::operations::Delivery::Received,
        execution: Execution::Authorized,
        execution_id: Some(Uuid::from_u128(15)),
        expires_at: Utc::now() + chrono::Duration::seconds(15),
        context: pause_context(),
        context_current: true,
        reason: None,
        observation: None,
    }
}
#[tokio::test]
async fn lost_pause_authorization_is_not_reissued_and_get_is_only_receipt() {
    let id = Uuid::now_v7();
    let http = Http::new(move |r| {
        if r.target.ends_with("/authorize") {
            let mut reply = Reply::data(PauseAuthorization {
                execution_id: Uuid::from_u128(15),
                operation_id: id,
                incarnation: Uuid::from_u128(4),
                expires_at: Utc::now() + chrono::Duration::seconds(15),
                context: pause_context(),
            });
            reply.truncate = true;
            reply
        } else {
            assert_eq!(r.method, "GET");
            Reply::data(receipt(id))
        }
    });
    let (_, s) = http.session().await;
    let request = AuthorizePause {
        observation:
            ferrex_core::api::types::channels::ChannelPlaybackObservation {
                ticket: pause_context().ticket,
                local_engine_generation: 1,
                event_sequence: 5,
                position_ms: 1000,
                duration_ms: Some(100000),
            },
    };
    let prepared = s.authorize_pause(id, &request).unwrap();
    let expected = prepared.body().unwrap().to_vec();
    let error = prepared.send().await.unwrap_err();
    assert_eq!(error.delivery, Delivery::Uncertain);
    let facts = s.receipt(id).unwrap().send().await.unwrap();
    assert_eq!(facts.execution, Execution::Authorized);
    assert_eq!(facts.operation_id, id);
    let seen = http.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0].target,
        format!("/api/v1/companion/operations/{id}/authorize")
    );
    assert_eq!(seen[0].body, expected);
    assert!(seen[1].body.is_empty());
}
#[tokio::test]
async fn foreign_operation_and_receiver_acknowledgements_are_rejected() {
    let http = Http::new(|r| {
        if r.target.ends_with("/delivered") {
            Reply::data(receipt(Uuid::new_v4()))
        } else {
            let mut p = presence();
            p.device_session_id = Uuid::new_v4();
            Reply::data(p)
        }
    });
    let (_, s) = http.session().await;
    let error = s
        .delivered(
            Uuid::now_v7(),
            &DeliveryAck {
                payload_digest: "digest".into(),
            },
        )
        .unwrap()
        .send()
        .await
        .unwrap_err();
    assert_eq!(
        (error.failure, error.delivery),
        (Failure::InvalidResponse, Delivery::Uncertain)
    );
    let error = s
        .register(&registration())
        .unwrap()
        .send()
        .await
        .unwrap_err();
    assert_eq!(error.failure, Failure::InvalidResponse);
}

fn connected_snapshot()
-> ferrex_core::api::types::companion::connected::ReceiverSnapshot {
    use ferrex_core::api::types::companion::connected::*;
    ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            incarnation: Uuid::from_u128(4),
            control_epoch: 1,
            local_generation: 1,
        },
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
    }
}
#[tokio::test]
async fn connected_body_limit_is_additive_and_preserves_exact_server_digest() {
    use ferrex_core::api::types::companion::connected::*;
    let operation = Uuid::from_u128(90);
    let http = Http::new(move |request| {
        assert_eq!(
            request.target,
            format!(
                "/api/v1/companion/connected/commands/{operation}/authorize"
            )
        );
        let body: AuthorizeCommand =
            serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body.payload_digest, "server-verbatim-digest");
        Reply::data(ExecutionPermit {
            operation_id: operation,
            execution_id: Uuid::from_u128(91),
            expires_at: Utc::now() + chrono::Duration::seconds(15),
            expected: body.snapshot.expected(),
            action: Action::SetMuted { muted: true },
            prepared: None,
        })
    });
    let (_, session) = http.session().await;
    let mut snapshot = connected_snapshot();
    snapshot.audio_tracks = (0..64)
        .map(|id| Track {
            id: format!("opaque-{id}"),
            label: "x".repeat(256),
            language: None,
        })
        .collect();
    let request = AuthorizeCommand {
        payload_digest: "server-verbatim-digest".into(),
        snapshot,
    };
    let prepared = session.connected_authorize(operation, &request).unwrap();
    assert!(prepared.body().unwrap().len() > REQUEST_LIMIT);
    let bytes = prepared.body().unwrap().to_vec();
    let result = prepared.send().await.unwrap();
    assert_eq!(result.operation_id, operation);
    assert_eq!(http.seen()[0].body, bytes);
    let mut oversized = request;
    oversized.snapshot.audio_tracks[0].label = "x".repeat(64 * 1024);
    assert_eq!(
        session
            .connected_authorize(operation, &oversized)
            .unwrap_err()
            .delivery,
        Delivery::NotDispatched
    );
    assert_eq!(http.seen().len(), 1);
}
#[tokio::test]
async fn connected_lost_authorize_ack_reads_facts_without_another_post() {
    use ferrex_core::api::types::companion::connected::*;
    let operation = Uuid::from_u128(92);
    let execution = Uuid::from_u128(93);
    let http = Http::new(move |request| {
        if request.target.ends_with("/authorize") {
            let mut reply = Reply::data(ExecutionPermit {
                operation_id: operation,
                execution_id: execution,
                expires_at: Utc::now() + chrono::Duration::seconds(15),
                expected: connected_snapshot().expected(),
                action: Action::Pause,
                prepared: None,
            });
            reply.truncate = true;
            reply
        } else {
            assert_eq!(request.method, "GET");
            Reply::data(CommandReceipt {
                version: 1,
                operation_id: operation,
                sequence: 2,
                accepted_at: Utc::now(),
                expires_at: Utc::now() + chrono::Duration::seconds(30),
                expected: connected_snapshot().expected(),
                action: Action::Pause,
                execution: Execution::Authorized,
                execution_id: Some(execution),
                observed: None,
                reason: None,
            })
        }
    });
    let (_, session) = http.session().await;
    let error = session
        .connected_authorize(
            operation,
            &AuthorizeCommand {
                payload_digest: "exact digest".into(),
                snapshot: connected_snapshot(),
            },
        )
        .unwrap()
        .send()
        .await
        .unwrap_err();
    assert_eq!(error.delivery, Delivery::Uncertain);
    let fact = session
        .connected_receipt(operation)
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(fact.execution, Execution::Authorized);
    let requests = http.seen();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        1
    );
}

#[tokio::test]
async fn executor_retirement_enrollment_reads_real_zero_epoch_and_sequence() {
    use ferrex_core::api::types::companion::connected::ReceiverEnrollment;
    let http = Http::new(|request| {
        assert_eq!(request.method, "GET");
        assert_eq!(
            request.target,
            format!(
                "/api/v1/companion/connected/receivers/{}/enrollment",
                presence().incarnation
            )
        );
        Reply::data(ReceiverEnrollment {
            version: 1,
            receiver: presence(),
            control_epoch: 0,
            local_sequence: 0,
            snapshot_sequence: Some(15),
            server_time: Utc::now(),
        })
    });
    let (_, session) = http.session().await;
    let facts = session
        .connected_enrollment(presence().incarnation)
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(facts.control_epoch, 0);
    assert_eq!(facts.local_sequence, 0);
    assert_eq!(facts.snapshot_sequence, Some(15));
    assert!(http.seen()[0].body.is_empty());
}
#[tokio::test]
async fn executor_retirement_full_recovery_uses_current_publication_and_retains_authorized_facts()
 {
    use ferrex_core::api::types::companion::connected::*;
    let operation = Uuid::from_u128(20);
    let original = Uuid::from_u128(1);
    let http = Http::new(move |request| {
        assert_eq!(request.method, "GET");
        assert_eq!(request.bearer, "Bearer current");
        assert_eq!(
            request.target,
            format!(
                "/api/v1/companion/connected/commands/{operation}/recovery?original_auth_session_id={original}"
            )
        );
        Reply::data(RetiredCommandFacts {
            version: 1,
            original_auth_session_id: original,
            endpoint: RecoveredEndpoint::Receiver,
            authority_retired: true,
            requires_fresh_selection: true,
            effect_unknown: true,
            target_failed_before_effect: None,
            channel_start_outcome: None,
            last_receipt: CommandReceipt {
                version: 1,
                operation_id: operation,
                sequence: 2,
                accepted_at: Utc::now(),
                expires_at: Utc::now() + chrono::Duration::seconds(30),
                expected: connected_snapshot().expected(),
                action: Action::Pause,
                execution: Execution::Authorized,
                execution_id: Some(Uuid::from_u128(21)),
                observed: None,
                reason: None,
            },
        })
    });
    let (client, old) = http.session().await;
    let old_read = old.connected_receipt(operation).unwrap();
    let mut renewed = token("current");
    renewed.session_id = Some(Uuid::from_u128(22));
    client.set_refreshed_token(renewed).await;
    assert_eq!(
        old_read.send().await.unwrap_err().delivery,
        Delivery::NotDispatched
    );
    let current = client.companion_session().await.unwrap();
    assert!(
        current
            .connected_recovery(operation, current.identity().auth_session_id)
            .is_err()
    );
    let facts = current
        .connected_recovery(operation, original)
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(facts.last_receipt.execution, Execution::Authorized);
    assert!(
        facts.effect_unknown
            && facts.authority_retired
            && facts.requires_fresh_selection
    );
    assert_eq!(http.seen().len(), 1);
}

#[tokio::test]
async fn selected_failure_and_owned_queue_transport_keep_captured_session_and_exact_packet()
 {
    use ferrex_core::api::types::companion::connected::*;
    let operation = Uuid::from_u128(20);
    let execution = Uuid::from_u128(21);
    let original_snapshot = connected_snapshot();
    let expected = original_snapshot.expected();
    let http = Http::new(move |request| {
        assert_eq!(request.bearer, "Bearer initial");
        if request.target.ends_with("/queue") {
            assert_eq!(
                request.target,
                format!(
                    "/api/v1/companion/connected/receivers/{}/queue",
                    Uuid::from_u128(4)
                )
            );
            assert_eq!(request.method, "GET");
            assert!(request.body.is_empty());
            return Reply::data(QueueSnapshot {
                version: 1,
                revision: 7,
                entries: vec![],
                unavailable_entry_ids: vec![],
                continuation: None,
                boundary_pending: true,
            });
        }
        assert_eq!(
            request.target,
            format!("/api/v1/companion/connected/commands/{operation}/failure")
        );
        assert_eq!(request.method, "POST");
        let wire: ReportFailure =
            serde_json::from_slice(&request.body).unwrap();
        assert_eq!(wire.execution_id, execution);
        assert_eq!(wire.kind, FailureKind::BeforeEffect);
        Reply::data(CommandReceipt {
            version: 1,
            operation_id: operation,
            sequence: 3,
            accepted_at: Utc::now(),
            expires_at: Utc::now() + chrono::Duration::seconds(30),
            expected: expected.clone(),
            action: Action::Pause,
            execution: Execution::FailedBeforeEffect,
            execution_id: Some(execution),
            observed: None,
            reason: Some("positive_no_dispatch".into()),
        })
    });
    let (api, session) = http.session().await;
    let request = ReportFailure {
        execution_id: execution,
        kind: FailureKind::BeforeEffect,
    };
    let packet = session.connected_failure(operation, &request).unwrap();
    let bytes = packet.body().unwrap().to_vec();
    assert_eq!(bytes, serde_json::to_vec(&request).unwrap());
    assert_eq!(
        packet.send().await.unwrap().execution,
        Execution::FailedBeforeEffect
    );
    assert_eq!(
        session
            .connected_receiver_queue(Uuid::from_u128(4))
            .unwrap()
            .send()
            .await
            .unwrap()
            .revision,
        7
    );
    let old = session
        .connected_receiver_queue(Uuid::from_u128(4))
        .unwrap();
    api.set_refreshed_token(token("rotated")).await;
    assert_eq!(
        old.send().await.unwrap_err().delivery,
        Delivery::NotDispatched
    );
    assert_eq!(
        http.seen().len(),
        2,
        "a latest account/selection cannot retarget captured receiver queue IO"
    );
}

#[tokio::test]
async fn playback_projection_negotiates_http_and_checks_original_output_identity()
 {
    let incarnation = Uuid::from_u128(4);
    let projection = json!({
        "version": 1, "session": null,
        "output": {"client_device_id":Uuid::from_u128(5), "incarnation":incarnation,
            "executor_instance_id":null, "fence":{"incarnation":incarnation,"control_epoch":1,"local_generation":2}, "ownership_revision":null},
        "observation": {"version":1,"fence":{"incarnation":incarnation,"control_epoch":1,"local_generation":2},
            "sequence":3,"context":null,"state":"idle","position":null,"volume":null,
            "audio_tracks":[],"subtitle_tracks":[],"selected_audio":null,"selected_subtitle":null,"capabilities":{"contexts":[],"actions":[]}},
        "timeline":null,"blocker":null,"server_clock":{"clock_id":Uuid::from_u128(6),"received_at_us":10,"sent_at_us":12}
    });
    let reply = projection.clone();
    let http = Http::new(move |request| {
        if request.target.contains("/capabilities?") {
            assert!(request.target.contains("playback_session_version=1"));
            assert!(request.target.contains("native_observation_version=1"));
            return Reply::data(
                json!({"version":1,"contexts":[],"actions":[],"target_state":true,
                "command_lifecycle":true,"queue":true,"transfer":true,"reliable_transfer_version":2,
                "playback_session_version":1,"max_queue_entries":32,"max_event_page":32,
                "command_seconds":30,"execution_seconds":15}),
            );
        }
        assert!(
            request
                .target
                .ends_with("/playback?playback_session_version=1")
        );
        Reply::data(reply.clone())
    });
    let (_, session) = http.session().await;
    let capabilities = session
        .connected_playback_capabilities()
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(capabilities.playback_session_version, Some(1));
    let actual = session
        .connected_own_playback(incarnation)
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(actual).unwrap(), projection);
    let error = session
        .connected_own_playback(Uuid::from_u128(99))
        .unwrap()
        .send()
        .await
        .unwrap_err();
    assert_eq!(
        error.failure,
        Failure::InvalidResponse,
        "an old or different output cannot be adopted"
    );
    assert!(http.seen().iter().all(|request| request.method == "GET"));
}

#[tokio::test]
async fn live_transport_distinguishes_normal_close_from_broken_connection() {
    use super::live::{ReceiverEvent, connect};
    use futures_util::SinkExt;
    for normal in [true, false] {
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let peer = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket =
                tokio_tungstenite::accept_async(socket).await.unwrap();
            if normal {
                socket.close(None).await.unwrap();
            }
        });
        let client = ApiClient::new(url);
        client.set_token(Some(token("synthetic-ws"))).await;
        let (_, mut receiver) =
            connect(client.companion_session().await.unwrap())
                .await
                .unwrap();
        let event = receiver.next_event().await;
        if normal {
            assert!(matches!(event, Ok(ReceiverEvent::Closed)));
        } else {
            assert!(
                event.is_err(),
                "failed IO is not evidence of unsupported v2"
            );
        }
        peer.await.unwrap();
    }
}

#[tokio::test]
async fn native_observation_publication_preserves_captured_revision_and_negotiates_response()
 {
    let http = Http::new(|request| {
        let body: serde_json::Value =
            serde_json::from_slice(&request.body).unwrap();
        let stamped = body.get("native_observation_revision").is_some();
        assert_eq!(
            request.target.contains("native_observation_version=1"),
            stamped
        );
        Reply::data(body)
    });
    let (_, session) = http.session().await;
    let incarnation = Uuid::from_u128(4);
    let mut captured = connected_snapshot();
    captured.native_observation_revision = Some(12);
    let request = session.connected_publish(incarnation, &captured).unwrap();
    captured.native_observation_revision = Some(13);
    let sent = request.send().await.unwrap();
    assert_eq!(
        sent.native_observation_revision,
        Some(12),
        "queued IO cannot retag an older native frame"
    );
    captured.native_observation_revision = None;
    let legacy = session
        .connected_publish(incarnation, &captured)
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(legacy.native_observation_revision, None);
}
