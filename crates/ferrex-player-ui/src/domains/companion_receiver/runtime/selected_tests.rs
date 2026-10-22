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

#[cfg(all(feature = "mpv", target_os = "linux"))]
#[tokio::test]
#[ignore = "requires linked libmpv; isolated HTTP and empty native decoders only"]
async fn selected_start_releases_original_once_and_authorizes_after_async_allocation()
 {
    use super::selected_start::SelectedAdmission;
    use ferrex_core::{
        api::types::channels::{
            CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
        },
        domain::watch::{OrdinaryViewingBinding, OrdinaryViewingStartIntent},
        player_prelude::{MediaID, MovieID},
    };
    use ferrex_player_playback::contract::{BackendRequest, PlaybackTarget};

    for unrelated_local_input in [false, true] {
        let operation = Uuid::now_v7();
        let execution = Uuid::now_v7();
        let (release, wait) = std::sync::mpsc::channel();
        let mut reads = 0;
        let captured = Arc::new(Mutex::new(None::<AuthorizeCommand>));
        let capture = captured.clone();
        let returned_receipt = Arc::new(Mutex::new(None::<CommandReceipt>));
        let receipt_reply = returned_receipt.clone();
        let (url, server) = serve(
            if unrelated_local_input { 5 } else { 6 },
            move |request| {
                let data = if request.path.ends_with("/enrollment") {
                    super::super::enrollment::tests::read(&request.path, true)
                } else if request.path.ends_with("/delivered") {
                    assert_eq!(
                        request.path,
                        format!(
                            "/api/v1/companion/connected/commands/{operation}/delivered"
                        )
                    );
                    serde_json::to_value(
                        receipt_reply.lock().unwrap().as_ref().unwrap(),
                    )
                    .unwrap()
                } else if request.path.ends_with("/capabilities") {
                    json!({"version":1,"contexts":["ordinary"],"actions":["play_selected"],"target_state":true,
                "command_lifecycle":true,"queue":false,"transfer":false,"max_queue_entries":16,"max_event_page":32,"command_seconds":30,"execution_seconds":15})
                } else if request.method == "GET" {
                    assert_eq!(
                        request.path,
                        format!(
                            "/api/v1/companion/connected/commands/{operation}"
                        )
                    );
                    reads += 1;
                    let mut receipt =
                        receipt_reply.lock().unwrap().as_ref().unwrap().clone();
                    if unrelated_local_input {
                        receipt.sequence = 2;
                        receipt.execution = Execution::Authorized;
                        receipt.execution_id = Some(execution);
                    } else if reads > 1 {
                        receipt.sequence = 2;
                        receipt.execution = Execution::Superseded;
                        receipt.reason = Some("original_retired".into());
                    }
                    serde_json::to_value(receipt).unwrap()
                } else {
                    assert_eq!(request.method, "POST");
                    assert_eq!(
                        request.path,
                        format!(
                            "/api/v1/companion/connected/commands/{operation}/authorize"
                        )
                    );
                    let value = serde_json::from_slice::<AuthorizeCommand>(
                        &request.body,
                    )
                    .unwrap();
                    assert!(
                        capture
                            .lock()
                            .unwrap()
                            .replace(value.clone())
                            .is_none(),
                        "the original operation authorizes once"
                    );
                    wait.recv_timeout(Duration::from_secs(5))
                        .expect("bounded authorization release");
                    if unrelated_local_input {
                        let receipt = receipt_reply
                            .lock()
                            .unwrap()
                            .as_ref()
                            .unwrap()
                            .clone();
                        let Action::PlaySelected {
                            target: StartTarget::OrdinaryMedia { media_id, .. },
                            ..
                        } = receipt.action.clone()
                        else {
                            unreachable!()
                        };
                        return Reply {
                            status: 200,
                            truncate: false,
                            data: serde_json::to_value(ExecutionPermit {
                                execution_id: execution,
                                operation_id: operation,
                                expires_at: receipt.expires_at,
                                expected: value.snapshot.expected(),
                                action: receipt.action,
                                prepared: Some(PreparedPlayback::Ordinary {
                                    binding: OrdinaryViewingBinding {
                                        version: 1,
                                        viewing_id: Uuid::from_u128(30),
                                        media_id,
                                        canonical_media_key:
                                            CanonicalMediaKey::Movie {
                                                provider:
                                                    CanonicalProvider::Tmdb,
                                                movie_id: 550,
                                            },
                                        device_id: Uuid::from_u128(9),
                                        delivery_id: Uuid::from_u128(31),
                                        server_generation: 1,
                                        revision: 1,
                                        progress_policy:
                                            ChannelProgressPolicy::Ordinary,
                                    },
                                    initial_viewing_revision: 1,
                                    resume_position_ms: 0,
                                }),
                            })
                            .unwrap(),
                        };
                    }
                    // An uncertain/rejected response never permits native playback.
                    return Reply {
                        status: 409,
                        truncate: false,
                        data: json!(null),
                    };
                };
                Reply {
                    status: 200,
                    truncate: false,
                    data,
                }
            },
        );
        let receiver = super::super::driver::tests::receiver(url.clone()).await;
        let temporary = tempfile::tempdir().unwrap();
        let mut driver =
            Driver::open(&receiver, temporary.path().join("receiver"))
                .await
                .unwrap();
        let ack = driver.bootstrap_enrollment().await.unwrap();
        let mut projector = SnapshotProjector::new(&receiver, &ack).unwrap();
        projector.native_observation_protocol(true);
        let mut player = PlayerDomainState::default();
        player.backend_request =
            BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW);
        let initial = player.reserve_empty_companion_runtime().unwrap();
        let initial = tokio::task::spawn_blocking(move || initial.build())
            .await
            .unwrap()
            .unwrap();
        let allocation =
            player.install_empty_companion_runtime(initial).unwrap();
        let original_owner = allocation.owner();
        let original = projector
            .project_empty(
                player.read_empty_companion_runtime(&allocation).unwrap(),
                &[ContextKind::Ordinary],
            )
            .unwrap()
            .snapshot()
            .clone();
        let mut expected = original.expected();
        expected.snapshot_sequence = original.sequence + 10_000;
        let receipt = CommandReceipt {
            version: 1,
            operation_id: operation,
            sequence: 1,
            accepted_at: chrono::Utc::now(),
            expires_at: chrono::Utc::now() + chrono::Duration::seconds(30),
            expected,
            action: Action::PlaySelected {
                target: StartTarget::OrdinaryMedia {
                    media_id: MediaID::Movie(MovieID::new_uuid()),
                    intent: OrdinaryViewingStartIntent::ReplayFromBeginning,
                },
                placement: Placement::Now,
            },
            execution: Execution::Pending,
            execution_id: None,
            observed: None,
            reason: None,
        };
        // A factual channel reply with no permit must not unhide the candidate
        // merely because HTTP returned success. The same rule governs readback.
        let mut facts = receipt.clone();
        for execution in [
            Execution::Pending,
            Execution::Unknown,
            Execution::Authorized,
        ] {
            facts.execution = execution;
            assert!(!selected_start::authorization_committed_or_retired(
                &facts
            ));
        }
        facts.execution_id = Some(execution);
        assert!(selected_start::authorization_committed_or_retired(&facts));
        facts.execution_id = None;
        facts.execution = Execution::Observed;
        assert!(
            selected_start::authorization_committed_or_retired(&facts),
            "a channel waiting/no-load outcome is terminal"
        );
        *returned_receipt.lock().unwrap() = Some(receipt.clone());
        let received = driver
            .receive(CommandEventPage {
                next_sequence: 1,
                events: vec![CommandDelivery {
                    event_sequence: 1,
                    payload_digest: "one-original-start".into(),
                    receipt,
                }],
            })
            .await
            .unwrap()
            .pop()
            .unwrap();
        let received = driver.acknowledge_selection(received).await.unwrap();
        let mut runtime = Runtime::with_driver(receiver, driver);
        runtime.projector = Some(projector);
        runtime.native_observation_protocol(true);
        runtime.idle_capabilities = Some(vec![ContextKind::Ordinary]);
        runtime.next_idle_capabilities =
            Instant::now() + Duration::from_secs(60);
        runtime.idle_allocation = Some(allocation);
        runtime.selected_admission =
            Some(SelectedAdmission::Acknowledged(received));
        runtime.set_source_api(Arc::new(ApiClientAdapter::new(Arc::new(
            api(url).await,
        ))));

        let driver = runtime.driver.take().unwrap();
        let driver = match runtime.tick_selected(driver, &mut player) {
            Err(driver) => driver,
            Ok(_) => {
                panic!(
                    "replacement native construction must finish asynchronously"
                )
            }
        };
        assert!(
            player.video_opt.is_none(),
            "only the original idle owner was released"
        );
        assert!(runtime.native_allocation_requested);
        assert!(matches!(
            runtime.selected_admission,
            Some(SelectedAdmission::Allocating { .. })
        ));
        runtime.driver = Some(driver);
        let ready = output(runtime.tick(&mut player, None, None)).await;
        drop(runtime.update(ready, &mut player, None));
        let replacement = player
            .native_owner_identity()
            .expect("actual background decoder installed");
        assert_eq!(
            replacement.generation().get(),
            original_owner.generation().get() + 1
        );
        assert!(runtime.native_publication_deferred());
        assert!(
            runtime.project_live_snapshot(&mut player, None).is_none(),
            "allocation-in-progress cannot become a public generation"
        );
        let driver = runtime.driver.take().unwrap();
        let task = match runtime.tick_selected(driver, &mut player) {
            Ok(task) => task,
            Err(_) => panic!(
                "a ready replacement must authorize instead of releasing itself again"
            ),
        };
        assert_eq!(player.native_owner_identity(), Some(replacement));
        assert!(!runtime.native_allocation_requested);
        let authorization = tokio::spawn(output(task));
        let until = Instant::now() + Duration::from_secs(5);
        while captured.lock().unwrap().is_none() {
            assert!(Instant::now() < until);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            matches!(runtime.selected_admission, Some(SelectedAdmission::Authorizing { operation: original, .. }) if original == operation)
        );
        assert_eq!(
            runtime.projector.as_ref().unwrap().latest(),
            Some(&original),
            "authorization candidate cannot mutate the public projector"
        );
        for _ in 0..3 {
            assert!(
                runtime.project_live_snapshot(&mut player, None).is_none(),
                "intervening live publications cannot supersede their own start"
            );
            assert!(
                iced_runtime::task::into_stream(runtime.tick(
                    &mut player,
                    None,
                    None
                ))
                .is_none(),
                "the sole HTTP publisher cannot run beside authorization"
            );
        }
        if unrelated_local_input {
            // Model the same generation reservation and local-intent fence used by
            // ordinary playback before its replacement worker has finished building.
            player.playback_generation =
                player.playback_generation.next().unwrap();
            runtime.local_intent(&mut player);
        }
        release.send(()).unwrap();
        let returned = authorization.await.unwrap();
        if unrelated_local_input {
            let Message::Completed(completion) = &returned else {
                panic!("original completion")
            };
            let value = completion.value.lock().unwrap();
            assert!(
                matches!(
                    value.as_ref(),
                    Some((
                        _,
                        IoOutcome::SelectedAuthorized {
                            result: Err(DriverError::Fenced),
                            ..
                        }
                    ))
                ),
                "a valid late permit is rejected by the original local-intent fence"
            );
        }
        drop(runtime.update(returned, &mut player, None));
        assert!(
            runtime.native_publication_deferred(),
            "uncertain authorization must reconcile before publication"
        );
        assert!(
            matches!(runtime.selected_admission, Some(SelectedAdmission::Reconciling { operation: original, .. }) if original == operation)
        );
        assert!(
            runtime.pending_selected.is_none(),
            "a late response cannot execute against unrelated local input"
        );
        assert!(
            player.current_media_id.is_none(),
            "the rejection cannot create playback or progress"
        );
        let captured = captured
            .lock()
            .unwrap()
            .clone()
            .expect("original operation reached authorization");
        assert_eq!(captured.payload_digest, "one-original-start");
        assert_eq!(
            captured.snapshot.fence.local_generation,
            replacement.generation().get()
        );
        assert!(captured.snapshot.sequence > original.sequence);
        for pending_read in 0..if unrelated_local_input { 1 } else { 2 } {
            runtime.next_recovery_read = Instant::now();
            let driver = runtime.driver.take().unwrap();
            let task = match runtime.tick_selected(driver, &mut player) {
                Ok(task) => task,
                Err(_) => panic!("original operation must reconcile"),
            };
            let result = output(task).await;
            drop(runtime.update(result, &mut player, None));
            if !unrelated_local_input && pending_read == 0 {
                assert!(
                    runtime.native_publication_deferred(),
                    "a Pending read does not withdraw a possibly in-flight request"
                );
                assert!(
                    runtime.project_live_snapshot(&mut player, None).is_none()
                );
            }
        }
        assert!(!runtime.native_publication_deferred());
        assert_eq!(
            runtime.projector.as_ref().unwrap().latest(),
            Some(&captured.snapshot),
            "confirmed allocation keeps exactly the original stamp/frame"
        );
        let record =
            &runtime.driver.as_ref().unwrap().snapshot().records[&operation];
        assert!(
            !record.dispatch_started,
            "late authorization cannot begin native effects"
        );
        assert_eq!(record.permit.is_some(), unrelated_local_input);
        if unrelated_local_input {
            assert!(
                runtime.project_live_snapshot(&mut player, None).is_none(),
                "publication cannot disguise a newer local generation as the admitted allocation"
            );
        } else {
            let frame =
                runtime.project_live_snapshot(&mut player, None).unwrap();
            assert_eq!(
                frame.fence.local_generation,
                replacement.generation().get()
            );
            assert_eq!(
                frame.native_observation_revision,
                captured.snapshot.native_observation_revision
            );
        }
        server.join().unwrap();
        runtime.driver.take().unwrap().close().await.unwrap();
        ferrex_player_playback::video::close_video(&mut player);
        let until = Instant::now() + Duration::from_secs(5);
        while player.take_companion_worker_join(replacement).is_none() {
            assert!(Instant::now() < until);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}
