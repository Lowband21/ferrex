use super::super::enrollment::tests::{Reply, api, serve};
use super::*;
use ferrex_player_api::adapters::api_client_adapter::ApiClientAdapter;
use serde_json::json;
async fn output(task: Task<Message>) -> Message {
    use futures::StreamExt;
    let mut stream =
        iced_runtime::task::into_stream(task).expect("capability task");
    match stream.next().await.unwrap() {
        iced_runtime::Action::Output(message) => message,
        _ => panic!("capability capture cannot dispatch native effects"),
    }
}
#[tokio::test]
async fn selected_idle_capability_gate_and_revoked_return_never_allocate_or_seed_native_generation()
 {
    for revoked in [false, true] {
        let (url, server) = serve(1, move |request| {
            assert_eq!(request.method, "GET");
            assert_eq!(
                request.path,
                "/api/v1/companion/connected/capabilities"
            );
            Reply {
                status: 200,
                truncate: false,
                data: json!({"version":1,"contexts":["ordinary"],"actions":["play_selected"],"target_state":revoked,"command_lifecycle":revoked,"queue":false,"transfer":false,"max_queue_entries":16,"max_event_page":32,"command_seconds":30,"execution_seconds":15}),
            }
        });
        let receiver = super::super::driver::tests::receiver(url.clone()).await;
        let temporary = tempfile::tempdir().unwrap();
        let mut runtime =
            Runtime::open(receiver, temporary.path().join("receiver"))
                .await
                .unwrap();
        runtime.set_source_api(Arc::new(ApiClientAdapter::new(Arc::new(
            api(url).await,
        ))));
        let mut player = PlayerDomainState::default();
        let generation = player.playback_generation;
        let message = output(runtime.tick(&mut player, None, None)).await;
        assert_eq!(
            runtime.endpoint_drain_classification(),
            DrainClassification::Pending
        );
        if revoked {
            runtime.revoke(&mut player);
        }
        drop(runtime.update(message, &mut player, None));
        if !revoked {
            drop(runtime.tick(&mut player, None, None));
            assert_eq!(runtime.idle_capabilities, Some(vec![]));
        } else {
            assert_eq!(runtime.status(), RuntimeStatus::Revoked);
            assert_eq!(
                runtime.endpoint_drain_classification(),
                DrainClassification::NoExecutorJoined
            );
            assert!(runtime.idle_capabilities.is_none());
        }
        assert!(player.video_opt.is_none());
        assert_eq!(player.playback_generation, generation);
        assert!(runtime.idle_allocation.is_none());
        assert!(runtime.take_started_ordinary().is_none());
        assert!(
            runtime
                .driver
                .as_ref()
                .unwrap()
                .snapshot()
                .executor
                .is_none()
        );
        server.join().unwrap();
        runtime.driver.take().unwrap().close().await.unwrap();
    }
}

#[tokio::test]
async fn queued_eof_facts_after_full_publication_change_stay_historical_without_sdk_adoption()
 {
    use super::super::driver::tests::{
        historical_queue_boundary, receiver_from_api,
    };
    use ferrex_core::player_prelude::AuthToken;
    let packet = Arc::new(Mutex::new(None::<SubmitQueueBoundary>));
    let returned_packet = packet.clone();
    let (url, server) = serve(1, move |request| {
        assert_eq!(request.method, "GET");
        assert!(
            request
                .path
                .starts_with("/api/v1/companion/connected/queue-boundaries/")
        );
        let operation =
            Uuid::parse_str(request.path.rsplit('/').next().unwrap()).unwrap();
        let historical =
            returned_packet.lock().unwrap().as_ref().unwrap().clone();
        let mut expected = historical.expected;
        expected.fence.local_generation = 1;
        let mut context = expected.context.clone().unwrap();
        let PlaybackContext::Ordinary { binding } = &mut context else {
            unreachable!()
        };
        binding.delivery_id = Uuid::from_u128(120);
        let receipt = QueueBoundaryReceipt {
            version: 1, operation_id: operation, sequence: 2,
            accepted_at: historical.issued_at, expires_at: historical.expires_at,
            expected, queue_revision: 3,
            choice: QueueBoundaryChoice::StartEntry { entry: QueueEntry {
                entry_id: Uuid::from_u128(121), operation_id: Uuid::from_u128(122),
                target: StartTarget::OrdinaryMedia {
                    media_id: context.media_id(),
                    intent: ferrex_core::domain::watch::OrdinaryViewingStartIntent::Resume,
                },
            } },
            state: QueueBoundaryState::Started, eof_accepted: true,
            execution_id: Some(Uuid::from_u128(123)),
            observed: Some(ObservedEffect::Started { context, first_position: historical.snapshot.position }),
            reason: None, target_failed_before_effect: None,
        };
        Reply {
            status: 200,
            truncate: false,
            data: serde_json::to_value(receipt).unwrap(),
        }
    });
    let api = api(url).await;
    let receiver = receiver_from_api(&api).await;
    let temporary = tempfile::tempdir().unwrap();
    let mut runtime =
        Runtime::open(receiver, temporary.path().join("receiver"))
            .await
            .unwrap();
    let mut driver = runtime.driver.take().unwrap();
    let original = historical_queue_boundary(&mut driver).await;
    *packet.lock().unwrap() = Some(original.clone());
    let original_scope = driver.snapshot().scope.clone();
    let original_record = driver.snapshot().boundaries.as_ref().unwrap()
        [&original.operation_id]
        .clone();
    let run = runtime.identity().run_id;
    // Complete the actual factual GET and durable write, but leave its GUI
    // completion queued until after publishing a fresh Full session.
    let message = output(task(run, async move {
        let result =
            driver.reconcile_queue_boundary(original.operation_id).await;
        (
            driver,
            IoOutcome::Queue(Box::new(queue_boundary::QueueIo::Reconciled(
                result,
            ))),
        )
    }))
    .await;
    server.join().unwrap();
    assert!(runtime.receiver.check_current().is_ok());
    api.set_token(Some(AuthToken {
        access_token: "renewed".into(),
        refresh_token: "fixture".into(),
        expires_in: 3600,
        session_id: Some(Uuid::from_u128(30)),
        device_session_id: Some(Uuid::from_u128(4)),
        user_id: Some(Uuid::from_u128(2)),
        scope: Default::default(),
    }))
    .await;
    assert!(runtime.receiver.check_current().is_err());
    let mut player = PlayerDomainState::default();
    let generation = player.playback_generation;
    drop(runtime.update(message, &mut player, None));
    assert_eq!(runtime.status(), RuntimeStatus::Unavailable);
    let driver = runtime.driver.as_ref().unwrap();
    assert_eq!(driver.snapshot().scope, original_scope);
    let record = &driver.snapshot().boundaries.as_ref().unwrap()
        [&original_record.submitted.request.operation_id];
    assert_eq!(record.submitted, original_record.submitted);
    assert_eq!(
        record.normal_request_bytes,
        original_record.normal_request_bytes
    );
    assert_eq!(
        record.receipt.as_ref().unwrap().state,
        QueueBoundaryState::Started
    );
    assert!(record.permit.is_none());
    assert_eq!(
        runtime.queue_boundary_receipt().unwrap().state,
        QueueBoundaryState::Started
    );
    assert!(runtime.take_accepted_eof().is_none());
    assert!(runtime.normal_eof_continuation.is_none());
    assert!(!runtime.normal_eof_done);
    assert!(runtime.take_started_ordinary().is_none());
    assert!(runtime.take_started_channel().is_none());
    assert!(player.video_opt.is_none());
    assert_eq!(player.playback_generation, generation);
    assert!(player.ordinary_observations.is_empty());
    runtime.driver.take().unwrap().close().await.unwrap();
}

#[tokio::test]
async fn live_idle_receiver_attaches_and_loads_start_capabilities_after_many_restarts()
 {
    use super::super::enrollment::tests::read;
    use super::super::journal::{Journal, Scope};
    let (url, server) = serve(5, |request| {
        assert_eq!(request.method, "GET");
        Reply {
            status: 200,
            truncate: false,
            data: if request.path == "/api/v1/companion/connected/capabilities"
            {
                json!({"version":1,"contexts":["ordinary"],"actions":["play_selected","transfer"],"target_state":true,"command_lifecycle":true,"queue":true,"transfer":true,"max_queue_entries":16,"max_event_page":32,"command_seconds":30,"execution_seconds":15})
            } else {
                read(&request.path, true)
            },
        }
    });
    let api = Arc::new(api(url.clone()).await);
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("receiver");
    let mut retained = Vec::new();
    for incarnation in 100..132 {
        let scope = Scope {
            origin: url.clone(),
            server_id: Uuid::from_u128(1),
            account_id: Uuid::from_u128(2),
            auth_session_id: Uuid::from_u128(3),
            device_session_id: Uuid::from_u128(4),
            incarnation: Some(Uuid::from_u128(incarnation)),
        };
        let (journal, _) = Journal::open(root.clone(), scope).await.unwrap();
        journal.close().await.unwrap();
    }
    for key in super::super::journal::read_scope_index(&root.join("index.json"))
        .unwrap()
    {
        let path = root.join(key).join("state.json");
        retained.push((path.clone(), std::fs::read(path).unwrap()));
    }
    let mut runtime = Runtime::attach_live(
        api.companion_session().await.unwrap(),
        root,
        Uuid::from_u128(5),
    )
    .await
    .unwrap();
    assert_eq!(runtime.status(), RuntimeStatus::Ready);
    assert!(runtime.projector.is_some());
    assert!(!runtime.driver.as_ref().unwrap().has_unresolved_recovery());
    runtime.set_source_api(Arc::new(ApiClientAdapter::new(api)));
    let mut player = PlayerDomainState::default();
    let message = output(runtime.tick(&mut player, None, None)).await;
    drop(runtime.update(message, &mut player, None));
    assert_eq!(runtime.idle_capabilities, Some(vec![ContextKind::Ordinary]));
    assert!(
        player.video_opt.is_none(),
        "attachment cannot start playback"
    );
    for (path, bytes) in retained {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    server.join().unwrap();
    runtime.driver.take().unwrap().close().await.unwrap();
}
