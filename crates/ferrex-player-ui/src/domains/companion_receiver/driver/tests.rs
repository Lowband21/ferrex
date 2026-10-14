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
pub(crate) async fn historical_permit(driver: &mut Driver) -> ExecutionPermit {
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
    attach_historical_executor(driver).await;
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
    attach_historical_executor(&mut driver).await;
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

async fn attach_historical_executor(driver: &mut Driver) {
    driver
        .write(Transition::AttachExecutor(journal::ExecutorRecord {
            instance_id: Uuid::from_u128(90),
            native_owner_id: Uuid::from_u128(91),
            local_generation: 1,
            run_id: driver.identity.run_id,
            client_device_id: driver.identity.client_device_id,
            dispatch_sequence: 0,
            closed_at: None,
        }))
        .await
        .unwrap();
}

#[tokio::test]
async fn executor_retirement_driver_enrollment_uses_factual_zero_without_a_local_event()
 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let receiver =
        receiver(format!("http://{}", listener.local_addr().unwrap())).await;
    let temporary = tempfile::tempdir().unwrap();
    let mut driver = Driver::open(&receiver, temporary.path().join("receiver"))
        .await
        .unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = [0; 4096];
        let n = socket.read(&mut request).unwrap();
        assert!(String::from_utf8_lossy(&request[..n]).starts_with("GET /api/v1/companion/connected/receivers/00000000-0000-0000-0000-000000000005/enrollment "));
        let now = chrono::Utc::now();
        let data = ReceiverEnrollment {
            version: 1,
            receiver: ferrex_core::api::types::companion::ReceiverPresence {
                incarnation: Uuid::from_u128(5),
                device_session_id: Uuid::from_u128(4),
                client_device_id: Uuid::from_u128(9),
                device_name: "Fixture".into(),
                platform:
                    ferrex_core::api::types::companion::ReceiverPlatform::Iced,
                sequence: 0,
                expires_at: now + chrono::Duration::seconds(30),
                state: ferrex_core::api::types::companion::PresenceState::Fresh,
            },
            control_epoch: 0,
            local_sequence: 0,
            snapshot_sequence: Some(15),
            server_time: now,
        };
        let body =
            serde_json::json!({"status":"success","data":data}).to_string();
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
    });
    let ack = driver.bootstrap_enrollment().await.unwrap();
    server.join().unwrap();
    assert_eq!(ack.epoch, 0);
    assert_eq!(ack.snapshot_sequence, Some(15));
    assert!(
        driver.durable.epoch.is_none(),
        "factual startup cannot invent a local-event POST"
    );
    assert_eq!(driver.durable.enrollment.as_ref().unwrap().control_epoch, 0);
    super::super::projection::SnapshotProjector::new(&receiver, &ack).unwrap();
    driver.close().await.unwrap();
}
#[tokio::test]
async fn executor_retirement_driver_full_recovery_retains_original_authorized_facts_without_replay()
 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let receiver = receiver(url.clone()).await;
    let temporary = tempfile::tempdir().unwrap();
    let mut driver = Driver::open(&receiver, temporary.path().join("receiver"))
        .await
        .unwrap();
    let permit = historical_permit(&mut driver).await;
    let before = driver.durable.records[&permit.operation_id].clone();
    driver.fence.revoke();
    let current_api = ApiClient::new(url);
    current_api
        .set_token(Some(AuthToken {
            access_token: "renewed".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: Some(Uuid::from_u128(30)),
            device_session_id: Some(Uuid::from_u128(4)),
            user_id: Some(Uuid::from_u128(2)),
            scope: Default::default(),
        }))
        .await;
    let current = current_api.companion_session().await.unwrap();
    let operation = permit.operation_id;
    let mut old_receipt = receipt();
    old_receipt.execution = Execution::Authorized;
    old_receipt.sequence = 2;
    old_receipt.execution_id = Some(permit.execution_id);
    let facts = RetiredCommandFacts {
        version: 1,
        original_auth_session_id: Uuid::from_u128(3),
        endpoint: RecoveredEndpoint::Receiver,
        authority_retired: true,
        requires_fresh_selection: true,
        last_receipt: old_receipt,
        effect_unknown: true,
        target_failed_before_effect: None,
    };
    let returned = facts.clone();
    let server = thread::spawn(move || {
        for index in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|b| b == b"\r\n\r\n") {
                let mut buffer = [0; 4096];
                let n = socket.read(&mut buffer).unwrap();
                assert!(n > 0);
                request.extend_from_slice(&buffer[..n]);
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with("GET "));
            let path = request.split_whitespace().nth(1).unwrap();
            let data = if index == 0 {
                assert_eq!(
                    path,
                    ferrex_core::api::routes::v1::native::CAPABILITIES
                );
                serde_json::json!({"schema_version":1,"server_id":Uuid::from_u128(1),"home":null,"history":null,"discovery_progress":null})
            } else {
                assert_eq!(
                    path,
                    format!(
                        "/api/v1/companion/connected/commands/{operation}/recovery?original_auth_session_id={}",
                        Uuid::from_u128(3)
                    )
                );
                serde_json::to_value(&returned).unwrap()
            };
            let body =
                serde_json::json!({"status":"success","data":data}).to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }
    });
    let recovered = driver.reconcile_retired(current, operation).await.unwrap();
    server.join().unwrap();
    assert_eq!(recovered, facts);
    let record = &driver.durable.records[&operation];
    assert_eq!(record.retired_facts, Some(facts));
    assert_eq!(record.permit, before.permit);
    assert_eq!(record.receipt, before.receipt);
    assert_eq!(record.dispatch_sequence, Some(1));
    assert!(
        driver.live_owner.is_none(),
        "historical fixture metadata cannot acquire native executor ownership"
    );
    assert!(driver.current().is_err());
    driver.close().await.unwrap();
}

#[test]
fn selected_linked_heartbeat_preserves_reporter_request_and_omits_stale_native_sample()
 {
    use ferrex_core::{
        api::types::channels::{
            CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
        },
        domain::watch::*,
        player_prelude::{MediaID, MovieID},
    };
    let issued = OrdinaryViewingBinding {
        version: 1,
        viewing_id: Uuid::from_u128(30),
        media_id: MediaID::Movie(MovieID::new_uuid()),
        canonical_media_key: CanonicalMediaKey::Movie {
            provider: CanonicalProvider::Tmdb,
            movie_id: 550,
        },
        device_id: Uuid::from_u128(9),
        delivery_id: Uuid::from_u128(31),
        server_generation: 3,
        revision: 9,
        progress_policy: ChannelProgressPolicy::Ordinary,
    };
    let mut snapshot = snapshot();
    snapshot.context = Some(PlaybackContext::Ordinary {
        binding: issued.clone(),
    });
    snapshot.position = Some(ConfirmedPosition {
        event_sequence: 10,
        position_ms: 2_000,
        duration_ms: Some(60_000),
    });
    let malformed = OrdinaryViewingObservationRequest {
        command_id: Uuid::from_u128(32),
        binding: issued.clone(),
        local_engine_generation: 1,
        event_sequence: 10,
        position_ms: 2_000,
        duration_ms: Some(60_000),
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: 0,
    };
    assert!(!linked_progress_matches_snapshot(
        &IdentifiedObservation::Ordinary { request: malformed },
        &snapshot,
        Some(9)
    ));
    for row in [9, 10, 19] {
        let request = OrdinaryViewingObservationRequest {
            command_id: Uuid::from_u128(32),
            binding: issued.clone(),
            local_engine_generation: 1,
            event_sequence: 10,
            position_ms: 2_000,
            duration_ms: Some(60_000),
            terminal: OrdinaryViewingTerminal::Heartbeat,
            expected_viewing_revision: row,
        };
        let original_bytes = serde_json::to_vec(&request).unwrap();
        let progress = IdentifiedObservation::Ordinary {
            request: request.clone(),
        };
        assert!(linked_progress_matches_snapshot(
            &progress,
            &snapshot,
            Some(row)
        ));
        assert!(
            !linked_progress_matches_snapshot(
                &progress,
                &snapshot,
                Some(row + 1)
            ),
            "a stale reporter row cannot be promoted from issuance or native counters"
        );
        let mut stale = snapshot.clone();
        stale.position.as_mut().unwrap().event_sequence = 11;
        assert!(!linked_progress_matches_snapshot(
            &progress,
            &stale,
            Some(row)
        ));
        let mut wrong = request.clone();
        wrong.binding.delivery_id = Uuid::from_u128(99);
        assert!(!linked_progress_matches_snapshot(
            &IdentifiedObservation::Ordinary { request: wrong },
            &snapshot,
            Some(row)
        ));
        let mut wrong = request.clone();
        wrong.local_engine_generation = 2;
        assert!(!linked_progress_matches_snapshot(
            &IdentifiedObservation::Ordinary { request: wrong },
            &snapshot,
            Some(row)
        ));
        let mut wrong = request.clone();
        wrong.binding.revision = row + 1;
        assert!(!linked_progress_matches_snapshot(
            &IdentifiedObservation::Ordinary { request: wrong },
            &snapshot,
            Some(row)
        ));
        assert!(ordinary_issuance_matches_row(&issued, &request.binding));
        let IdentifiedObservation::Ordinary { request: retained } = &progress
        else {
            unreachable!()
        };
        assert_eq!(serde_json::to_vec(retained).unwrap(), original_bytes);
        assert_eq!(retained.expected_viewing_revision, row);
        assert_eq!(
            snapshot.context,
            Some(PlaybackContext::Ordinary {
                binding: issued.clone()
            })
        );
    }
}
