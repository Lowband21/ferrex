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
    receiver_from_api(&api).await
}
pub(crate) async fn receiver_from_api(api: &ApiClient) -> Receiver {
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
/// Historical EOF ledger data for factual callback checks, never a native seal.
pub(crate) async fn historical_queue_boundary(
    driver: &mut Driver,
) -> SubmitQueueBoundary {
    let mut request = journal::historical_boundary_source();
    request.snapshot.fence.local_generation = 1;
    request.expected = request.snapshot.expected();
    attach_historical_executor(driver).await;
    let executor = driver.snapshot().executor.as_ref().unwrap().instance_id;
    driver
        .write(Transition::CloseExecutor {
            instance_id: executor,
            dispatch_barrier: 0,
        })
        .await
        .unwrap();
    request.closed_executor.executor_instance_id = executor;
    request.closed_executor.dispatch_barrier = 0;
    request.closed_executor.drained_through = 0;
    let IdentifiedObservation::Ordinary { request: eof } = &request.eof else {
        unreachable!()
    };
    driver
        .write(Transition::Boundary(
            journal::BoundaryTransition::Submitted {
                request: StoredRequest {
                    bytes: serde_json::to_vec(&request).unwrap(),
                    request: request.clone(),
                },
                normal_request_bytes: serde_json::to_vec(eof).unwrap(),
            },
        ))
        .await
        .unwrap();
    driver
        .write(Transition::Boundary(
            journal::BoundaryTransition::SubmitDispatched(request.operation_id),
        ))
        .await
        .unwrap();
    request
}
fn snapshot() -> ReceiverSnapshot {
    ReceiverSnapshot {
        native_observation_revision: None,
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
    historical_permit_for(driver, receipt(), snapshot()).await
}
async fn historical_permit_for(
    driver: &mut Driver,
    receipt: CommandReceipt,
    source: ReceiverSnapshot,
) -> ExecutionPermit {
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
        snapshot: source,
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
async fn selected_source_resolves_logical_title_before_requesting_file_ticket()
{
    use ferrex_core::{
        api::types::media_references::ResolveMediaReferencesRequest,
        domain::content_access::ContentAccessSnapshot,
        player_prelude::{LibraryId, Media, MediaID, MovieBatchId},
    };
    use ferrex_player_api::{
        adapters::api_client_adapter::ApiClientAdapter,
        services::api::ApiService, testing::media_fixtures::movie_reference,
    };
    let library = LibraryId::new();
    let mut movie = movie_reference(library, MovieBatchId::new(1).unwrap(), 1);
    movie.file.id = Uuid::from_u128(99);
    let logical = MediaID::Movie(movie.id);
    let file = movie.file.id;
    assert_ne!(logical.as_uuid(), &file);
    let now = chrono::Utc::now();
    let authority = ContentAccessSnapshot {
        account_id: Uuid::from_u128(2),
        server_id: Uuid::from_u128(1),
        policy_revision: 1,
        corpus_revision: 1,
        permitted_library_ids: vec![library],
        verified_at: now,
        expires_at: now + chrono::Duration::minutes(5),
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for step in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut bytes = Vec::new();
            let split = loop {
                let mut buffer = [0; 4096];
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&buffer[..count]);
                if let Some(index) =
                    bytes.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    break index + 4;
                }
            };
            let headers = String::from_utf8(bytes[..split].to_vec()).unwrap();
            assert!(
                headers
                    .to_lowercase()
                    .contains("authorization: bearer fixture")
            );
            let size = headers
                .lines()
                .find_map(|line| {
                    line.to_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while bytes.len() < split + size {
                let mut buffer = [0; 4096];
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&buffer[..count]);
            }
            let mut status = "200 OK";
            let playback = format!("POST /api/v1/stream/{file}/playback ");
            let data = match step {
                0 => {
                    assert!(
                        headers.starts_with(
                            "POST /api/v1/media/references:resolve "
                        )
                    );
                    let request: ResolveMediaReferencesRequest =
                        serde_json::from_slice(&bytes[split..split + size])
                            .unwrap();
                    assert_eq!(request.media_ids, vec![logical]);
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"authority":request.expected.unwrap(),
                        "items":[{"media_id":logical,"library_id":library,"reference":Media::Movie(Box::new(movie.clone()))}]})
                }
                // This server knows of no other way than the original.
                _ if headers.starts_with(&playback) => {
                    status = "404 Not Found";
                    serde_json::Value::Null
                }
                _ => {
                    assert!(headers.starts_with(&format!(
                        "GET /api/v1/stream/{file}/ticket "
                    )));
                    serde_json::json!({"access_token":"playback-fixture","expires_in":60})
                }
            };
            let body = serde_json::to_vec(
                &serde_json::json!({"status":"success","data":data}),
            )
            .unwrap();
            write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    let api = Arc::new(ApiClient::new(origin));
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
    let receiver = receiver_from_api(&api).await;
    let directory = tempfile::tempdir().unwrap();
    let driver = Driver::open(&receiver, directory.path().join("receiver"))
        .await
        .unwrap();
    let api: Arc<dyn ApiService> = Arc::new(ApiClientAdapter::new(api));
    let resolve = || {
        driver.resolve_prepared_source(
            logical,
            Duration::ZERO,
            false,
            driver.identity.run_id,
            driver.fence.epoch.load(Ordering::SeqCst),
            Instant::now() + Duration::from_secs(30),
            api.clone(),
        )
    };
    // Only the connection lifecycle verifies access (D6): until it publishes
    // a receipt, nothing is requested for the title.
    assert!(matches!(resolve().await, Err(DriverError::Unavailable)));
    // The host publishes the lifecycle's receipt through the API service.
    api.publish_content_access(Some(
        ferrex_player_api::testing::stubs::api::access_receipt(authority),
    ));
    let source = resolve().await.unwrap();
    assert_eq!(source.uri().path(), format!("/api/v1/stream/{file}"));
    assert_eq!(
        source.headers()[0].value.expose_secret(),
        "Bearer playback-fixture"
    );
    server.join().unwrap();
    driver.close().await.unwrap();
}

#[tokio::test]
async fn observation_handoff_report_keeps_seek_frame_through_durable_http() {
    observed_report_case(false).await;
}
#[tokio::test]
async fn observation_handoff_lost_ack_explicit_retry_keeps_bytes_and_cold_reopen_cannot_retry()
 {
    observed_report_case(true).await;
}
async fn observed_report_case(lose_ack: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let receiver = receiver(url.clone()).await;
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
    let durable_root = root.clone();
    let server = thread::spawn(move || {
        let mut original_body = None;
        for attempt in 0..if lose_ack { 2 } else { 1 } {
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
            if let Some(original) = &original_body {
                assert_eq!(
                    &body, original,
                    "explicit retry must keep exact bytes"
                );
            }
            original_body = Some(body.clone());
            let request: ObservedCommand =
                serde_json::from_slice(&body).unwrap();
            assert_eq!(request, expected);
            assert_eq!(request.snapshot.position, Some(actual.clone()));
            assert_eq!(
                request.effect,
                ObservedEffect::Seek {
                    position: actual.clone()
                }
            );
            let index: Vec<String> = serde_json::from_slice(
                &std::fs::read(durable_root.join("index.json")).unwrap(),
            )
            .unwrap();
            let disk: Snapshot = serde_json::from_value(
                serde_json::from_slice::<serde_json::Value>(
                    &std::fs::read(
                        durable_root.join(&index[0]).join("state.json"),
                    )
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
            if lose_ack && attempt == 0 {
                continue;
            }
            let mut reply = accepted.clone();
            reply.sequence = 3;
            reply.execution = Execution::Observed;
            reply.execution_id = Some(execution);
            reply.observed = Some(request.effect);
            let body = serde_json::json!({"status":"success","data":reply})
                .to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }
    });
    let result = driver.report(pending).await;
    let fact = if lose_ack {
        assert!(result.is_err());
        assert!(driver.durable.records[&operation].unknown);
        driver.reconcile_report(operation).await.unwrap()
    } else {
        result.unwrap()
    };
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
    if lose_ack {
        let fresh = self::receiver(url).await;
        let mut reopened = Driver::open(&fresh, root).await.unwrap();
        assert!(matches!(
            reopened.reconcile_report(operation).await,
            Err(DriverError::RecoveryRequired)
        ));
        reopened.close().await.unwrap();
    }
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
    full_recovery_facts_case(false, false).await;
}
#[tokio::test]
async fn executor_retirement_driver_full_recovery_retains_typed_channel_no_load_without_authority()
 {
    full_recovery_facts_case(true, false).await;
    full_recovery_facts_case(true, true).await;
}
async fn full_recovery_facts_case(no_load: bool, busy: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let receiver = receiver(url.clone()).await;
    let temporary = tempfile::tempdir().unwrap();
    let mut driver = Driver::open(&receiver, temporary.path().join("receiver"))
        .await
        .unwrap();
    let operation = receipt().operation_id;
    let permit = if no_load {
        let mut delivery = receipt();
        delivery.action = Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: Uuid::from_u128(80),
            },
            placement: Placement::Now,
        };
        if busy {
            let mut original = journal::historical_boundary_source();
            original.snapshot.fence.local_generation = 1;
            original.snapshot.state = RuntimeState::Playing;
            delivery.expected = original.snapshot.expected();
            let permit = historical_permit_for(
                &mut driver,
                delivery,
                original.snapshot.clone(),
            )
            .await;
            let source_executor =
                driver.snapshot().executor.as_ref().unwrap().clone();
            driver
                .write(Transition::CloseExecutor {
                    instance_id: source_executor.instance_id,
                    dispatch_barrier: 1,
                })
                .await
                .unwrap();
            driver
                .write(Transition::RotateExecutor {
                    previous: source_executor.instance_id,
                    next: journal::ExecutorRecord {
                        instance_id: Uuid::from_u128(92),
                        native_owner_id: Uuid::from_u128(93),
                        local_generation: 2,
                        dispatch_sequence: 0,
                        closed_at: None,
                        ..source_executor.clone()
                    },
                })
                .await
                .unwrap();
            let mut paused = original.snapshot;
            paused.sequence += 1;
            paused.state = RuntimeState::Paused;
            let mut runtime = snapshot();
            runtime.sequence = paused.sequence + 1;
            runtime.fence.local_generation = 2;
            let IdentifiedObservation::Ordinary { request: stop } =
                &mut original.eof
            else {
                unreachable!()
            };
            stop.terminal =
                ferrex_core::domain::watch::OrdinaryViewingTerminal::Stop;
            let bytes = serde_json::to_vec(stop).unwrap();
            let request = AuthorizeOrdinaryReplacement {
                version: 1,
                request_id: Uuid::now_v7(),
                issued_at: chrono::Utc::now(),
                source_execution_id: permit.execution_id,
                source_snapshot: paused,
                closed_executor: RetiredExecutorQuiescence {
                    witness_id: Uuid::now_v7(),
                    executor_instance_id: source_executor.instance_id,
                    dispatch_barrier: 1,
                    drained_through: 1,
                },
                stopped: original.eof,
                runtime,
            };
            driver
                .write(Transition::Replacement(
                    journal::ReplacementTransition::Prepared {
                        operation,
                        request: journal::ReplacementRequest::Ordinary(
                            StoredRequest {
                                bytes: serde_json::to_vec(&request).unwrap(),
                                request,
                            },
                        ),
                        normal_request_bytes: bytes,
                    },
                ))
                .await
                .unwrap();
            Some(permit)
        } else {
            driver
                .receive(CommandEventPage {
                    next_sequence: 1,
                    events: vec![CommandDelivery {
                        event_sequence: 1,
                        payload_digest: "exact-channel-request".into(),
                        receipt: delivery,
                    }],
                })
                .await
                .unwrap();
            None
        }
    } else {
        Some(historical_permit(&mut driver).await)
    };
    let before = driver.durable.records[&operation].clone();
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
    let mut old_receipt = before.delivery.receipt.clone();
    old_receipt.execution = if no_load {
        Execution::Observed
    } else {
        Execution::Authorized
    };
    old_receipt.sequence = 2;
    old_receipt.execution_id =
        permit.as_ref().map(|permit| permit.execution_id);
    let facts = RetiredCommandFacts {
        channel_start_outcome: no_load.then_some(if busy {
            ChannelStartOutcome::NeedsAttention
        } else {
            ChannelStartOutcome::Waiting
        }),
        version: 1,
        original_auth_session_id: Uuid::from_u128(3),
        endpoint: RecoveredEndpoint::Receiver,
        authority_retired: true,
        requires_fresh_selection: true,
        last_receipt: old_receipt,
        effect_unknown: !no_load,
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
                        "/api/v1/companion/connected/commands/{operation}/recovery?original_auth_session_id={}&channel_start_outcome_version=1",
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
    assert_eq!(record.retired_facts, Some(facts.clone()));
    assert_eq!(record.permit, before.permit);
    assert_eq!(record.receipt, before.receipt);
    assert_eq!(
        record.dispatch_sequence,
        if no_load && !busy { None } else { Some(1) }
    );
    assert_eq!(record.authorization, before.authorization);
    if no_load {
        assert_eq!(record.permit.is_some(), busy);
        assert_eq!(record.dispatch_started, busy);
        assert!(record.channel_no_load_known());
        assert!(record.retirement_execution().is_none());
        assert!(driver.snapshot().original_executor(record).is_none());
        assert!(record.retirement.is_none());
        if busy {
            let replacement = record.replacement.as_ref().unwrap();
            assert!(replacement.permit.is_none());
            assert!(replacement.dispatch_sequence.is_none());
            assert_eq!(Some(replacement), before.replacement.as_ref());
            assert_eq!(
                record
                    .retired_facts
                    .as_ref()
                    .unwrap()
                    .last_receipt
                    .execution_id,
                Some(permit.as_ref().unwrap().execution_id)
            );
        }
        for execution_id in if busy {
            vec![None, Some(Uuid::from_u128(8))]
        } else {
            vec![Some(Uuid::from_u128(7))]
        } {
            let mut wrong_stage = facts.clone();
            wrong_stage.last_receipt.execution_id = execution_id;
            assert!(
                driver
                    .write(Transition::RetiredFacts(wrong_stage.clone()))
                    .await
                    .is_err()
            );
            let wrong = ChannelStartReply::Facts {
                receipt: wrong_stage.last_receipt,
                outcome: wrong_stage.channel_start_outcome,
                target_failed_before_effect: None,
            };
            assert!(
                driver.write(Transition::ChannelFacts(wrong)).await.is_err()
            );
        }
        driver
            .write(Transition::ChannelFacts(ChannelStartReply::Facts {
                receipt: facts.last_receipt.clone(),
                outcome: facts.channel_start_outcome,
                target_failed_before_effect: None,
            }))
            .await
            .unwrap();
        assert_eq!(
            driver.snapshot().records[&operation].receipt.as_ref(),
            Some(&facts.last_receipt)
        );
        assert_eq!(
            driver.snapshot().records[&operation].replacement,
            before.replacement
        );
        let mut malformed = facts.clone();
        malformed.channel_start_outcome = Some(ChannelStartOutcome::Prepared);
        assert!(
            driver
                .write(Transition::RetiredFacts(malformed))
                .await
                .is_err()
        );
        let mut erased = facts;
        erased.channel_start_outcome = None;
        assert!(
            driver
                .write(Transition::RetiredFacts(erased))
                .await
                .is_err()
        );
    }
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

#[tokio::test]
async fn executor_rotation_pending_selection_needs_original_unspent_current_delivery()
 {
    use ferrex_core::{
        domain::watch::OrdinaryViewingStartIntent,
        player_prelude::{MediaID, MovieID},
    };
    let receiver = receiver("http://fixture.invalid".into()).await;
    let temporary = tempfile::tempdir().unwrap();
    let mut driver = Driver::open(&receiver, temporary.path().join("receiver"))
        .await
        .unwrap();
    let mut delivery = receipt();
    delivery.action = Action::PlaySelected {
        target: StartTarget::OrdinaryMedia {
            media_id: MediaID::Movie(MovieID::new_uuid()),
            intent: OrdinaryViewingStartIntent::Resume,
        },
        placement: Placement::Now,
    };
    let operation = delivery.operation_id;
    driver
        .receive(CommandEventPage {
            next_sequence: 1,
            events: vec![CommandDelivery {
                event_sequence: 1,
                receipt: delivery.clone(),
                payload_digest: "exact-server-digest".into(),
            }],
        })
        .await
        .unwrap();
    let received = ReceivedOperation {
        operation,
        run: driver.identity.run_id,
    };
    assert!(driver.admits_pending_selection(&received));
    assert!(!driver.admits_pending_selection(&ReceivedOperation {
        operation,
        run: Uuid::new_v4()
    }));
    driver.clock_started = Instant::now() - Duration::from_secs(60);
    assert!(
        !driver.admits_pending_selection(&received),
        "an expired original selection never allocates another runtime"
    );
    driver.clock_started = Instant::now();
    driver.fence.revoke();
    assert!(
        !driver.admits_pending_selection(&received),
        "an explicit retry cannot rearm retired Full authority"
    );
    driver.close().await.unwrap();
}

#[test]
fn stamped_compatibility_preserves_exact_fence_and_context_with_divergent_cursors()
 {
    let mut current = snapshot();
    current.native_observation_revision = Some(1);
    let mut expected = current.expected();
    expected.snapshot_sequence = current.sequence + 10_000;
    assert!(compatible(&expected, &current));
    let mut unrelated = current.clone();
    unrelated.fence.control_epoch += 1;
    assert!(!compatible(&expected, &unrelated));
    unrelated = current.clone();
    unrelated.fence.local_generation += 1;
    assert!(!compatible(&expected, &unrelated));
    unrelated = current.clone();
    unrelated.fence.incarnation = Uuid::new_v4();
    assert!(!compatible(&expected, &unrelated));
    unrelated = current.clone();
    unrelated.context = journal::historical_boundary_source().snapshot.context;
    assert!(!compatible(&expected, &unrelated));
    current.native_observation_revision = None;
    assert!(
        !compatible(&expected, &current),
        "legacy frames still require their publication cursor"
    );
}

/// Historical closed-executor facts only: no effect-ready native permission.
pub(crate) async fn historical_confirmed_stop(
    driver: &mut Driver,
    lost_epoch_ack: bool,
) -> Option<journal::EpochRecord> {
    historical_confirmed_stop_with_epoch(driver, lost_epoch_ack, true).await
}
async fn historical_confirmed_stop_with_epoch(
    driver: &mut Driver,
    lost_epoch_ack: bool,
    has_epoch: bool,
) -> Option<journal::EpochRecord> {
    use ferrex_core::api::types::companion::operations::LocalSupersession;
    driver
        .write(Transition::Enrolled(journal::EnrollmentSeed {
            control_epoch: if has_epoch { 5 } else { 6 },
            local_sequence: if has_epoch { 5 } else { 6 },
            snapshot_sequence: Some(59),
        }))
        .await
        .unwrap();
    if has_epoch {
        let wire = LocalSupersession {
            expected_control_epoch: 5,
            local_sequence: 6,
        };
        driver
            .write(Transition::EpochPrepared(journal::EpochRequest {
                expected_control_epoch: 5,
                local_sequence: 6,
                bytes: serde_json::to_vec(&wire).unwrap(),
            }))
            .await
            .unwrap();
        driver
            .write(Transition::EpochAcknowledged(6))
            .await
            .unwrap();
    }
    attach_historical_executor(driver).await;
    driver
        .write(Transition::CloseExecutor {
            instance_id: Uuid::from_u128(90),
            dispatch_barrier: 0,
        })
        .await
        .unwrap();
    let old = if lost_epoch_ack {
        let wire = LocalSupersession {
            expected_control_epoch: 6,
            local_sequence: 7,
        };
        driver
            .write(Transition::EpochPrepared(journal::EpochRequest {
                expected_control_epoch: 6,
                local_sequence: 7,
                bytes: serde_json::to_vec(&wire).unwrap(),
            }))
            .await
            .unwrap();
        driver.snapshot().epoch.clone()
    } else {
        None
    };
    let mut idle = snapshot();
    idle.fence.control_epoch = 7;
    idle.fence.local_generation = 2;
    let request = StoppedReceiverPlayback {
        version: 1,
        request_id: Uuid::from_u128(92),
        issued_at: chrono::Utc::now(),
        expected: ReceiverFence {
            incarnation: Uuid::from_u128(5),
            control_epoch: 6,
            local_generation: 1,
        },
        snapshot: idle,
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::from_u128(93),
            executor_instance_id: Uuid::from_u128(90),
            dispatch_barrier: 0,
            drained_through: 0,
        },
    };
    driver
        .write(Transition::NativeStopPrepared(StoredRequest {
            bytes: serde_json::to_vec(&request).unwrap(),
            request,
        }))
        .await
        .unwrap();
    driver
        .write(Transition::NativeStopped {
            executor: Uuid::from_u128(90),
            authority: ReceiverPlaybackAuthority {
                incarnation: Uuid::from_u128(5),
                control_epoch: 7,
                session: None,
                context: None,
            },
        })
        .await
        .unwrap();
    old
}

#[tokio::test]
async fn confirmed_stop_anchors_next_local_control_and_preserves_unacknowledged_history()
 {
    use super::super::enrollment::tests::{Reply, serve};
    for (lost_epoch_ack, has_epoch) in
        [(false, true), (true, true), (false, false)]
    {
        let (url, server) = serve(1, move |request| {
            assert_eq!(request.method, "POST");
            assert!(request.path.ends_with("/local-events"));
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&request.body)
                    .unwrap(),
                serde_json::json!({"expected_control_epoch":7,"local_sequence": if lost_epoch_ack {8} else {7}})
            );
            Reply {
                data: serde_json::json!(8),
                truncate: false,
                status: 200,
            }
        });
        let receiver = receiver(url.clone()).await;
        let temporary = tempfile::tempdir().unwrap();
        let mut driver =
            Driver::open(&receiver, temporary.path().join("receiver"))
                .await
                .unwrap();
        let old = historical_confirmed_stop_with_epoch(
            &mut driver,
            lost_epoch_ack,
            has_epoch,
        )
        .await;
        assert_eq!(driver.snapshot().resolved_control_epoch(), Some(7));
        assert!(!driver.has_unresolved_recovery());
        if let Some(old) = &old {
            assert_eq!(driver.snapshot().epoch.as_ref(), Some(old));
            assert_eq!(
                old.acknowledged, None,
                "Stop is not a fabricated local-event acknowledgement"
            );
        }
        driver.close().await.unwrap();
        if lost_epoch_ack {
            // Reopen the actual legacy schema shape: the new optional history
            // field is absent. Only this disposable fixture is rewritten.
            use sha2::{Digest, Sha256};
            let root = temporary.path().join("receiver");
            let path = std::fs::read_dir(&root)
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.path().join("state.json"))
                .find(|p| p.is_file())
                .unwrap();
            let mut envelope: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            for stop in envelope["payload"]["native_stops"]
                .as_object_mut()
                .unwrap()
                .values_mut()
            {
                stop.as_object_mut().unwrap().remove("retired_epoch");
            }
            let legacy: journal::Snapshot =
                serde_json::from_value(envelope["payload"].clone()).unwrap();
            let digest = Sha256::digest(serde_json::to_vec(&legacy).unwrap());
            envelope["checksum"] = digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                .into();
            std::fs::write(path, serde_json::to_vec(&envelope).unwrap())
                .unwrap();
        }
        let reopened = super::tests::receiver(url).await;
        let mut driver =
            Driver::open(&reopened, temporary.path().join("receiver"))
                .await
                .unwrap();
        let ack = driver.rotate_local_control().await.unwrap();
        assert_eq!(ack.epoch, 8);
        let stop = &driver.snapshot().native_stops.as_ref().unwrap()
            [&Uuid::from_u128(90)];
        assert_eq!(stop.retired_epoch, old);
        // An older Stop cannot erase a distinct newer uncertain local input.
        let wire =
            ferrex_core::api::types::companion::operations::LocalSupersession {
                expected_control_epoch: 8,
                local_sequence: 10,
            };
        driver
            .write(Transition::EpochPrepared(journal::EpochRequest {
                expected_control_epoch: 8,
                local_sequence: 10,
                bytes: serde_json::to_vec(&wire).unwrap(),
            }))
            .await
            .unwrap();
        assert!(driver.has_unresolved_recovery());
        assert!(matches!(
            driver.rotate_local_control().await,
            Err(DriverError::RecoveryRequired)
        ));
        driver.close().await.unwrap();
        server.join().unwrap();
    }
}
