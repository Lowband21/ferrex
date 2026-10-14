//! Deliberately historical fixture permits below test recovery facts only.
//! No native binding/decoder/effect-ready permission is fabricated.
use super::*;
use ferrex_core::player_prelude::AuthToken;
use ferrex_player_api::ApiClient;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};
pub(crate) async fn receiver(url: String) -> Receiver {
    let api = ApiClient::new(url);
    api.set_token(Some(AuthToken {
        access_token: "fixture".into(),
        refresh_token: "fixture".into(),
        expires_in: 3600,
        session_id: Some(Uuid::from_u128(3)),
        device_session_id: Some(Uuid::from_u128(4)),
        user_id: Some(Uuid::from_u128(2)),
        scope: Default::default(),
    }))
    .await;
    let session = api.companion_session().await.unwrap();
    let run_id = Uuid::new_v4();
    Receiver {
        identity: ReceiverIdentity {
            credentials: session.identity().clone(),
            server_id: Uuid::from_u128(1),
            client_device_id: Uuid::from_u128(9),
            incarnation: Uuid::from_u128(5),
            run_id,
        },
        session,
        lease_deadline: Instant::now() + Duration::from_secs(30),
        revoked: false,
        effect_fence: EffectFence::new(run_id),
        clock_server: chrono::Utc::now(),
        clock_started: Instant::now(),
    }
}
fn snapshot() -> ReceiverSnapshot {
    ReceiverSnapshot {
        version: 1,
        fence: ReceiverFence {
            incarnation: Uuid::from_u128(5),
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
fn receipt() -> CommandReceipt {
    CommandReceipt {
        version: 1,
        operation_id: Uuid::from_u128(6),
        sequence: 1,
        accepted_at: chrono::Utc::now(),
        expires_at: chrono::Utc::now() + chrono::Duration::seconds(30),
        expected: snapshot().expected(),
        action: Action::SetMuted { muted: true },
        execution: Execution::Pending,
        execution_id: None,
        observed: None,
        reason: None,
    }
}
async fn historical_permit(driver: &mut Driver) -> ExecutionPermit {
    let receipt = receipt();
    let operation = receipt.operation_id;
    driver
        .receive(CommandEventPage {
            next_sequence: 1,
            events: vec![CommandDelivery {
                event_sequence: 1,
                payload_digest: "exact-server-digest".into(),
                receipt: receipt.clone(),
            }],
        })
        .await
        .unwrap();
    let request = AuthorizeCommand {
        payload_digest: "exact-server-digest".into(),
        snapshot: snapshot(),
    };
    let bytes = serde_json::to_vec(&request).unwrap();
    driver
        .write(Transition::Authorization {
            operation,
            request: StoredRequest { request, bytes },
        })
        .await
        .unwrap();
    let permit = ExecutionPermit {
        execution_id: Uuid::from_u128(7),
        operation_id: operation,
        expires_at: chrono::Utc::now() + chrono::Duration::seconds(15),
        expected: receipt.expected,
        action: receipt.action,
        prepared: None,
    };
    driver
        .write(Transition::Permit(permit.clone()))
        .await
        .unwrap();
    driver
        .write(Transition::Dispatch {
            operation,
            execution: permit.execution_id,
        })
        .await
        .unwrap();
    permit
}
#[tokio::test]
async fn companion_receiver_driver_reopen_and_authorized_get_are_facts_only() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let temporary = tempfile::tempdir().unwrap();
    let first = receiver(url.clone()).await;
    let mut driver = Driver::open(&first, temporary.path().join("receiver"))
        .await
        .unwrap();
    let permit = historical_permit(&mut driver).await;
    driver.close().await.unwrap();
    let second = receiver(url).await;
    let mut driver = Driver::open(&second, temporary.path().join("receiver"))
        .await
        .unwrap();
    assert!(driver.has_unresolved_recovery());
    assert!(driver.durable.records[&permit.operation_id].dispatch_started);
    let mut reply = receipt();
    reply.sequence = 2;
    reply.execution = Execution::Authorized;
    reply.execution_id = Some(permit.execution_id);
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = [0; 4096];
        let count = socket.read(&mut bytes).unwrap();
        let request = String::from_utf8_lossy(&bytes[..count]);
        assert!(
            request.starts_with("GET /api/v1/companion/connected/commands/")
        );
        let body =
            serde_json::json!({"status":"success","data":reply}).to_string();
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
    });
    let fact = driver.reconcile(permit.operation_id).await.unwrap();
    server.join().unwrap();
    assert_eq!(fact.execution, Execution::Authorized);
    assert!(driver.has_unresolved_recovery());
    assert!(driver.active.is_none());
    driver.close().await.unwrap();
}
#[test]
fn companion_receiver_driver_live_fence_does_not_adopt_a_new_epoch() {
    let run = Uuid::new_v4();
    let fence = EffectFence::new(run);
    let captured = fence.epoch.load(Ordering::SeqCst);
    fence.invalidate();
    assert!(fence.check(run, captured).is_err());
    assert!(fence.check(Uuid::new_v4(), captured + 1).is_err());
    fence.revoke();
    assert!(fence.check(run, captured + 1).is_err());
}

#[tokio::test]
async fn observation_handoff_report_keeps_seek_frame_through_durable_http() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let receiver = receiver(url).await;
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let mut driver = Driver::open(&receiver, root.clone()).await.unwrap();
    // Historical fixture state supplies only factual report reconciliation,
    // never a live native authorization or an executable decoder handle.
    let mut accepted = receipt();
    accepted.action = Action::Seek { position_ms: 60000 };
    let operation = accepted.operation_id;
    driver
        .receive(CommandEventPage {
            next_sequence: 1,
            events: vec![CommandDelivery {
                event_sequence: 1,
                payload_digest: "seek-server-digest".into(),
                receipt: accepted.clone(),
            }],
        })
        .await
        .unwrap();
    let request = AuthorizeCommand {
        payload_digest: "seek-server-digest".into(),
        snapshot: snapshot(),
    };
    let bytes = serde_json::to_vec(&request).unwrap();
    driver
        .write(Transition::Authorization {
            operation,
            request: StoredRequest { request, bytes },
        })
        .await
        .unwrap();
    let permit = ExecutionPermit {
        operation_id: operation,
        execution_id: Uuid::from_u128(7),
        expires_at: chrono::Utc::now() + chrono::Duration::seconds(15),
        expected: accepted.expected.clone(),
        action: accepted.action.clone(),
        prepared: None,
    };
    driver
        .write(Transition::Permit(permit.clone()))
        .await
        .unwrap();
    driver
        .write(Transition::Dispatch {
            operation,
            execution: permit.execution_id,
        })
        .await
        .unwrap();
    let actual = ConfirmedPosition {
        event_sequence: 3,
        position_ms: 59990,
        duration_ms: Some(100000),
    };
    let mut completion = snapshot();
    completion.sequence = 2;
    completion.state = RuntimeState::Playing;
    completion.position = Some(actual.clone());
    let captured = ObservedCommand {
        execution_id: permit.execution_id,
        progress: None,
        effect: ObservedEffect::Seek {
            position: actual.clone(),
        },
        snapshot: completion.clone(),
    };
    let prepared = driver
        .session
        .connected_observed(operation, &captured)
        .unwrap();
    let pending = PendingObservedReport {
        operation,
        run: driver.identity.run_id,
        epoch: driver.fence.epoch.load(Ordering::SeqCst),
        request: captured.clone(),
        prepared,
    };
    // A passive update arrives after extraction. It cannot enter the captured
    // report, which is the same opaque value Runtime hands to its async task.
    let mut later_live = completion;
    later_live.sequence = 3;
    later_live.position = Some(ConfirmedPosition {
        event_sequence: 4,
        position_ms: 60250,
        duration_ms: Some(100000),
    });
    assert_ne!(later_live.position, captured.snapshot.position);
    let expected = captured.clone();
    let execution = permit.execution_id;
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut received = Vec::new();
        let body = loop {
            let mut bytes = [0; 4096];
            let count = socket.read(&mut bytes).unwrap();
            assert!(count > 0);
            received.extend_from_slice(&bytes[..count]);
            if let Some(end) =
                received.windows(4).position(|bytes| bytes == b"\r\n\r\n")
            {
                let head = String::from_utf8_lossy(&received[..end]);
                let len: usize = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .and_then(|value| value.parse().ok())
                    })
                    .unwrap();
                if received.len() >= end + 4 + len {
                    assert!(head.starts_with(
                        "POST /api/v1/companion/connected/commands/"
                    ));
                    break received[end + 4..end + 4 + len].to_vec();
                }
            }
        };
        let request: ObservedCommand = serde_json::from_slice(&body).unwrap();
        assert_eq!(request, expected);
        assert_eq!(request.snapshot.position, Some(actual.clone()));
        assert_eq!(request.effect, ObservedEffect::Seek { position: actual });
        let index: Vec<String> = serde_json::from_slice(
            &std::fs::read(root.join("index.json")).unwrap(),
        )
        .unwrap();
        let disk: Snapshot = serde_json::from_value(
            serde_json::from_slice::<serde_json::Value>(
                &std::fs::read(root.join(&index[0]).join("state.json"))
                    .unwrap(),
            )
            .unwrap()["payload"]
                .clone(),
        )
        .unwrap();
        assert_eq!(
            disk.records[&operation]
                .observation
                .as_ref()
                .unwrap()
                .request,
            request,
            "observation must be durable before its one send"
        );
        let mut reply = accepted;
        reply.sequence = 3;
        reply.execution = Execution::Observed;
        reply.execution_id = Some(execution);
        reply.observed = Some(request.effect);
        let body =
            serde_json::json!({"status":"success","data":reply}).to_string();
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
    });
    let fact = driver.report(pending).await.unwrap();
    server.join().unwrap();
    assert_eq!(fact.execution, Execution::Observed);
    assert_eq!(
        driver.durable.records[&operation]
            .observation
            .as_ref()
            .unwrap()
            .request,
        captured
    );
    driver.close().await.unwrap();
}
