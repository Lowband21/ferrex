use super::*;
#[tokio::test]
async fn stop_joins_borrowed_transfer_driver_without_clearing_historical_effect()
 {
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let temporary = tempfile::tempdir().unwrap();
    let mut runtime =
        Runtime::open(receiver, temporary.path().join("receiver"))
            .await
            .unwrap();
    let permit = super::super::driver::tests::historical_permit(
        runtime.driver.as_mut().unwrap(),
    )
    .await;
    runtime
        .driver
        .as_mut()
        .unwrap()
        .mark_unknown(permit.operation_id)
        .await
        .unwrap();
    let before = runtime.driver.as_ref().unwrap().snapshot().records
        [&permit.operation_id]
        .clone();
    runtime.transfer_admission = true;
    let driver = runtime.driver.take().unwrap();
    let old_gate = runtime.receiver.effect_fence().local_gate();
    let mut player = PlayerDomainState::default();
    runtime.request_transfer_stop(&mut player);
    assert!(
        runtime
            .receiver
            .effect_fence()
            .check(runtime.identity().run_id, old_gate)
            .is_err(),
        "Stop fences authorizations even while an HTTP task owns the only driver"
    );
    assert!(
        runtime.driver.is_none(),
        "Stop must not manufacture a second executor"
    );
    let completed = Message::Completed(Completion {
        run: runtime.identity().run_id,
        value: Arc::new(Mutex::new(Some((
            driver,
            IoOutcome::Transfer(Box::new(
                transfer::TransferIo::SourceAuthorized(Err(
                    DriverError::Unknown,
                )),
            )),
        )))),
    });
    drop(runtime.update(completed, &mut player, None));
    let driver = runtime.driver.take().unwrap();
    assert_eq!(
        driver.snapshot().records[&permit.operation_id],
        before,
        "cancelled input does not erase an already-dispatched unknown effect"
    );
    assert!(driver.snapshot().records[&permit.operation_id].unknown);
    assert!(
        player.video_opt.is_none(),
        "late transfer completion cannot allocate or load"
    );
    assert!(
        !runtime.input_requires_transfer_resolution(),
        "navigation no longer queues behind stopped work"
    );
    driver.close().await.unwrap();
}
#[tokio::test]
async fn companion_receiver_runtime_duplicate_root_completion_is_consumed_once()
{
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let temporary = tempfile::tempdir().unwrap();
    let mut runtime =
        Runtime::open(receiver, temporary.path().join("receiver"))
            .await
            .unwrap();
    let driver = runtime.driver.take().unwrap();
    let completion = Completion {
        run: runtime.identity().run_id,
        value: Arc::new(Mutex::new(Some((
            driver,
            IoOutcome::Poll(Ok(vec![])),
        )))),
    };
    let mut player = PlayerDomainState::default();
    drop(runtime.update(
        Message::Completed(completion.clone()),
        &mut player,
        None,
    ));
    let held = runtime.driver.take().unwrap();
    drop(runtime.update(Message::Completed(completion), &mut player, None));
    assert!(
        runtime.driver.is_none(),
        "a duplicate message cannot restore a second driver or execute another permit"
    );
    held.close().await.unwrap();
}

#[tokio::test]
async fn companion_receiver_runtime_epoch_http_follows_durable_bytes_and_late_revocation_fences_completion()
 {
    use futures::StreamExt;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    for revoke in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let receiver = super::super::driver::tests::receiver(url).await;
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("receiver");
        let mut runtime = Runtime::open(receiver, root.clone()).await.unwrap();
        let original = runtime.identity().clone();
        let (reached, ready) = tokio::sync::oneshot::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let body = loop {
                let mut bytes = [0; 4096];
                let count = socket.read(&mut bytes).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&bytes[..count]);
                if let Some(end) =
                    request.windows(4).position(|bytes| bytes == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&request[..end]);
                    let len: usize = head
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|value| value.parse().ok())
                        })
                        .unwrap();
                    if request.len() >= end + 4 + len {
                        assert!(head.starts_with(
                            "POST /api/v1/companion/connected/receivers/"
                        ));
                        break request[end + 4..end + 4 + len].to_vec();
                    }
                }
            };
            let index: Vec<String> = serde_json::from_slice(
                &std::fs::read(root.join("index.json")).unwrap(),
            )
            .unwrap();
            let stored: serde_json::Value = serde_json::from_slice(
                &std::fs::read(root.join(&index[0]).join("state.json"))
                    .unwrap(),
            )
            .unwrap();
            let durable_bytes: Vec<u8> = serde_json::from_value(
                stored["payload"]["epoch"]["request"]["bytes"].clone(),
            )
            .unwrap();
            assert_eq!(durable_bytes, body);
            assert!(stored["payload"]["epoch"]["acknowledged"].is_null());
            let _ = reached.send(());
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            let body =
                serde_json::json!({"status":"success","data":1}).to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        });
        let task = runtime.bootstrap(LocalSupersession {
            expected_control_epoch: 0,
            local_sequence: 1,
        });
        let mut player = PlayerDomainState::default();
        let outputs = async move {
            let mut stream = iced_runtime::task::into_stream(task).unwrap();
            match stream.next().await.unwrap() {
                iced_runtime::Action::Output(message) => message,
                _ => panic!("feature task requested a native runtime action"),
            }
        };
        let control = async {
            ready.await.unwrap();
            if revoke {
                runtime.revoke(&mut player);
            }
            resume.send(()).unwrap();
        };
        let (message, ()) = tokio::join!(outputs, control);
        server.join().unwrap();
        drop(runtime.update(message, &mut player, None));
        assert_eq!(
            runtime.identity(),
            &original,
            "no mode/recovery completion creates a new receiver"
        );
        assert_eq!(runtime.projector.is_some(), !revoke);
        if revoke {
            assert_eq!(runtime.status(), RuntimeStatus::Revoked);
            assert!(runtime.retirement_refused());
            assert!(
                runtime.take_retired_executor().is_none(),
                "an absent native owner cannot prove a drain"
            );
        }
        runtime.driver.take().unwrap().close().await.unwrap();
    }
}

#[tokio::test]
async fn restart_bootstrap_completion_cannot_cross_local_intent_or_revocation()
{
    for revoked in [false, true] {
        let receiver = super::super::driver::tests::receiver(
            "http://fixture.invalid".into(),
        )
        .await;
        let temporary = tempfile::tempdir().unwrap();
        let mut runtime =
            Runtime::open(receiver, temporary.path().join("receiver"))
                .await
                .unwrap();
        let gate = runtime.receiver.effect_fence().local_gate();
        let driver = runtime.driver.take().unwrap();
        let mut player = PlayerDomainState::default();
        if revoked {
            runtime.revoke(&mut player);
        } else {
            runtime.local_intent(&mut player);
        }
        let completed = Message::Completed(Completion {
            run: runtime.identity().run_id,
            value: Arc::new(Mutex::new(Some((
                driver,
                IoOutcome::BootstrapPublished {
                    gate,
                    idle: true,
                    result: Ok(()),
                },
            )))),
        });
        drop(runtime.update(completed, &mut player, None));
        assert!(!runtime.bootstrap_published);
        assert!(runtime.bootstrap_idle_gate.is_none());
        assert!(runtime.take_process_recovery_notice().is_none());
        if revoked {
            let driver = runtime.driver.take().unwrap();
            let completed = Message::Completed(Completion {
                run: runtime.identity().run_id,
                value: Arc::new(Mutex::new(Some((
                    driver,
                    IoOutcome::ProcessReady(Ok(())),
                )))),
            });
            drop(runtime.update(completed, &mut player, None));
            assert!(!runtime.process_ready);
            assert!(runtime.take_process_recovery_notice().is_none());
        }
        assert!(player.native_owner_identity().is_none());
        runtime.driver.take().unwrap().close().await.unwrap();
    }
}

#[test]
fn restart_recovery_acknowledgement_clears_only_its_own_warning() {
    let mut displayed = None;
    let mut error = None;
    ProcessRecoveryNotice::WaitingForState.apply(&mut displayed, &mut error);
    assert!(
        error
            .as_deref()
            .unwrap()
            .contains("publish its playback status")
    );
    ProcessRecoveryNotice::ClosureBlocked.apply(&mut displayed, &mut error);
    assert!(
        error
            .as_deref()
            .unwrap()
            .contains("not been confirmed closed")
    );
    error = Some("A different operation has an unknown outcome".into());
    ProcessRecoveryNotice::Recovered.apply(&mut displayed, &mut error);
    assert_eq!(
        error.as_deref(),
        Some("A different operation has an unknown outcome")
    );
    assert!(displayed.is_none());
    error = None;
    ProcessRecoveryNotice::ConnectionUnavailable
        .apply(&mut displayed, &mut error);
    ProcessRecoveryNotice::Recovered.apply(&mut displayed, &mut error);
    assert!(error.is_none());
}

#[tokio::test]
#[ignore = "requires disposable FERREX_TRANSFER_SMOKE_MEDIA and linked libmpv"]
async fn confirmed_stop_new_start_live_pause_resume_and_stale_input_remain_scoped()
 {
    use ferrex_core::{
        api::types::channels::{
            CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
        },
        player_prelude::{MediaID, MovieID},
    };
    use ferrex_player_playback::{
        channel_mode::{IdentifiedPlaybackBinding, OrdinaryViewingBinding},
        contract::{
            BackendRequest, PlaybackSource, PlaybackState, PlaybackTarget,
            SessionGeneration,
        },
        video::open_playback_session,
    };
    let source = PlaybackSource::new(
        url::Url::from_file_path(
            std::env::var("FERREX_TRANSFER_SMOKE_MEDIA").unwrap(),
        )
        .unwrap(),
    );
    for lost_epoch_ack in [false, true] {
        let receiver = super::super::driver::tests::receiver(
            "http://fixture.invalid".into(),
        )
        .await;
        let temporary = tempfile::tempdir().unwrap();
        let mut driver =
            Driver::open(&receiver, temporary.path().join("receiver"))
                .await
                .unwrap();
        let retained = super::super::driver::tests::historical_confirmed_stop(
            &mut driver,
            lost_epoch_ack,
        )
        .await;
        let ack = AcknowledgedEpoch {
            run: receiver.identity().run_id,
            incarnation: receiver.identity().incarnation,
            epoch: 7,
            local_gate: receiver.effect_fence().local_gate(),
            snapshot_sequence: Some(60),
        };
        let mut projector = SnapshotProjector::new(&receiver, &ack).unwrap();
        projector.native_observation_protocol(true);
        let mut runtime = Runtime::with_driver(receiver, driver);
        runtime.projector = Some(projector);
        runtime.reliable_connection = true;
        runtime.process_ready = true;
        let binding = OrdinaryViewingBinding {
            version: 1,
            viewing_id: Uuid::new_v4(),
            media_id: MediaID::Movie(MovieID::new_uuid()),
            canonical_media_key: CanonicalMediaKey::Movie {
                provider: CanonicalProvider::Tmdb,
                movie_id: 550,
            },
            device_id: runtime.identity().client_device_id,
            delivery_id: Uuid::new_v4(),
            server_generation: 1,
            revision: 1,
            progress_policy: ChannelProgressPolicy::Ordinary,
        };
        let context = PlaybackContext::Ordinary {
            binding: binding.clone(),
        };
        let mut player = PlayerDomainState::default();
        player.playback_attempt = 1;
        player.playback_generation = SessionGeneration::new(3);
        player.current_media_id = Some(binding.media_id);
        player.identified_playback =
            Some(IdentifiedPlaybackBinding::Ordinary(binding));
        player.video_opt = Some(
            open_playback_session(
                &source,
                Duration::ZERO,
                player.playback_generation,
                BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW),
            )
            .unwrap(),
        );
        player.observe_companion_worker_join();
        let until = Instant::now() + Duration::from_secs(10);
        while !player.companion_readback().is_ok_and(|read| {
            read.snapshot.state == PlaybackState::Playing
                && read.snapshot.last_position_sequence.is_some()
        }) {
            assert!(
                Instant::now() < until,
                "actual synthetic playback must start: readback={:?} snapshot={:?}",
                player.companion_readback(),
                player.video_opt.as_ref().map(|s| s.snapshot())
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            runtime
                .project_live_snapshot(&mut player, Some(context.clone()))
                .is_some()
        );
        for paused in [true, false, true] {
            let operation = Uuid::new_v4();
            runtime.dispatch_live_control(&mut player,operation,ferrex_player_playback::companion_receiver::NativeAction::Paused(paused),Instant::now()+Duration::from_secs(5)).unwrap();
            assert!(runtime.dispatch_live_control(&mut player,Uuid::new_v4(),ferrex_player_playback::companion_receiver::NativeAction::Paused(!paused),Instant::now()+Duration::from_secs(5)).is_err(),"overlap is rejected before dispatch");
            assert_eq!(
                runtime.live_pending.as_ref().map(|(id, _)| *id),
                Some(operation),
                "the original witness retains its result identity"
            );
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                let snapshot = runtime
                    .project_live_snapshot(&mut player, Some(context.clone()));
                assert!(
                    !runtime.local_intent_pending,
                    "accepted WS control is not an unrelated local epoch mutation"
                );
                if snapshot.is_some_and(|s| {
                    s.state
                        == if paused {
                            RuntimeState::Paused
                        } else {
                            RuntimeState::Playing
                        }
                }) {
                    break;
                }
                assert!(
                    Instant::now() < until,
                    "actual native state must project"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(
                runtime.take_live_control_results(),
                vec![(operation, true)],
                "completion must come from the correlated native getter"
            );
            assert!(
                runtime.live_control_epoch_current(7),
                "next remote control remains admissible without another epoch"
            );
        }
        assert_eq!(
            runtime
                .driver
                .as_ref()
                .unwrap()
                .snapshot()
                .epoch
                .as_ref()
                .filter(|e| e.acknowledged.is_none()),
            retained.as_ref()
        );
        // Unrelated later input still invalidates the accepted remote stamp.
        player.video_opt.as_mut().unwrap().set_volume(0.4);
        assert!(runtime.dispatch_live_control(&mut player,Uuid::new_v4(),ferrex_player_playback::companion_receiver::NativeAction::Paused(false),Instant::now()+Duration::from_secs(5)).is_err(),"remote admission cannot adopt an unregistered local revision");
        assert!(
            runtime
                .project_live_snapshot(&mut player, Some(context.clone()))
                .is_none()
        );
        assert!(runtime.local_intent_pending);
        // A factual Stop fences immediately and has one authority mutation path.
        runtime.local_intent_pending = false;
        runtime.request_transfer_stop(&mut player);
        assert!(runtime.stop_expected.is_some());
        assert!(
            !runtime.local_intent_pending,
            "factual Stop cannot queue another local-event CAS"
        );
        let stop_gate = runtime.receiver.effect_fence().local_gate();
        runtime.local_intent(&mut player);
        runtime.adopt_stop_authority(
            ReceiverPlaybackAuthority {
                incarnation: runtime.identity().incarnation,
                control_epoch: 8,
                session: None,
                context: None,
            },
            AcknowledgedEpoch {
                run: runtime.identity().run_id,
                incarnation: runtime.identity().incarnation,
                epoch: 8,
                local_gate: stop_gate,
                snapshot_sequence: None,
            },
        );
        assert!(
            runtime.local_intent_pending,
            "late Stop acknowledgement cannot clear a newer input"
        );
        assert!(runtime.stop_expected.is_none());
        assert_eq!(runtime.projector.as_ref().unwrap().control_epoch(), 7);
        let owner = player.native_owner_identity().unwrap();
        ferrex_player_playback::video::close_video(&mut player);
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(join) = player.take_companion_worker_join(owner) {
                assert!(join.worker_joined());
                break;
            }
            assert!(
                Instant::now() < until,
                "actual decoder must positively join"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        runtime.driver.take().unwrap().close().await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires linked libmpv; uses only disposable empty decoders"]
async fn transfer_destination_private_generation_survives_unknown_prepare_and_exact_reconciliation()
 {
    use ferrex_player_playback::contract::{BackendRequest, PlaybackTarget};
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let ack = AcknowledgedEpoch {
        run: receiver.identity().run_id,
        incarnation: receiver.identity().incarnation,
        epoch: 3,
        local_gate: receiver.effect_fence().local_gate(),
        snapshot_sequence: Some(848),
    };
    let temporary = tempfile::tempdir().unwrap();
    let mut runtime =
        Runtime::open(receiver, temporary.path().join("receiver"))
            .await
            .unwrap();
    runtime.projector =
        Some(SnapshotProjector::new(&runtime.receiver, &ack).unwrap());
    runtime.native_observation_protocol(true);
    let mut player = PlayerDomainState::default();
    player.backend_request =
        BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW);
    async fn allocate(
        player: &mut PlayerDomainState,
    ) -> AllocatedNativeRuntime {
        let request = player.reserve_empty_companion_runtime().unwrap();
        let prepared = tokio::task::spawn_blocking(move || request.build())
            .await
            .unwrap()
            .unwrap();
        player.install_empty_companion_runtime(prepared).unwrap()
    }
    let original = allocate(&mut player).await;
    let original_owner = original.owner();
    player.observe_companion_worker_join();
    runtime.idle_capabilities = Some(vec![ContextKind::Ordinary]);
    runtime.idle_allocation = Some(original);
    let original = runtime.project_live_snapshot(&mut player, None).unwrap();
    let operation = Uuid::new_v4();
    assert!(runtime.hold_destination_publication(operation));
    assert!(
        runtime.native_publication_deferred(),
        "hold begins before replacing the readiness owner"
    );
    ferrex_player_playback::video::close_video(&mut player);
    let until = Instant::now() + Duration::from_secs(5);
    while player.take_companion_worker_join(original_owner).is_none() {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let candidate = allocate(&mut player).await;
    player.observe_companion_worker_join();
    let next_owner = candidate.owner();
    assert!(next_owner.generation() > original_owner.generation());
    runtime.idle_allocation = None;
    let prepared = runtime
        .project_destination_candidate(
            operation,
            player.read_empty_companion_runtime(&candidate).unwrap(),
            ContextKind::Ordinary,
        )
        .unwrap();
    assert_eq!(
        prepared.snapshot().fence.local_generation,
        next_owner.generation().get()
    );
    assert_ne!(
        prepared.snapshot().sequence,
        848,
        "local projection count is not the service cursor"
    );
    for _ in 0..3 {
        assert!(
            runtime.project_live_snapshot(&mut player, None).is_none(),
            "WS may not publish the private preparation owner"
        );
        assert_eq!(
            runtime.projector.as_ref().unwrap().latest(),
            Some(&original),
            "candidate must not mutate the HTTP/public projector"
        );
    }
    let mut receipt = TransferReceipt {
        version: 1,
        operation_id: operation,
        destination_operation_id: Uuid::new_v4(),
        sequence: 4,
        accepted_at: chrono::Utc::now(),
        expires_at: chrono::Utc::now() + chrono::Duration::seconds(30),
        source_incarnation: Uuid::new_v4(),
        destination_incarnation: runtime.identity().incarnation,
        source_queue_revision: 1,
        destination_queue_revision: 0,
        state: TransferState::SourcePausedObserved,
        ownership_committed: false,
        source_ownership_verified_at_close: true,
        source_execution_id: Some(Uuid::new_v4()),
        source_failed_before_effect: None,
        destination_execution_id: None,
        observed: None,
        target_failed_before_effect: None,
        reason: None,
        reliable: None,
    };
    runtime.reconcile_destination_publication(&receipt, &player);
    assert!(
        runtime.native_publication_deferred(),
        "source pause/unknown preparation does not acknowledge destination admission"
    );
    receipt.state = TransferState::DestinationStartAuthorized;
    receipt.ownership_committed = true;
    receipt.destination_execution_id = Some(Uuid::new_v4());
    receipt.operation_id = Uuid::new_v4();
    runtime.reconcile_destination_publication(&receipt, &player);
    assert!(
        runtime.native_publication_deferred(),
        "another operation cannot unhide this candidate"
    );
    receipt.operation_id = operation;
    runtime.reconcile_destination_publication(&receipt, &player);
    assert!(!runtime.native_publication_deferred());
    assert_eq!(
        runtime
            .projector
            .as_ref()
            .unwrap()
            .latest()
            .unwrap()
            .fence
            .local_generation,
        next_owner.generation().get()
    );
    runtime.idle_allocation = Some(candidate);
    assert!(
        runtime.project_live_snapshot(&mut player, None).is_some(),
        "committed original admission releases its factual candidate"
    );
    // A later native owner at the same service epoch wins over this operation's
    // historical candidate, even when its terminal receipt arrives last.
    let historical = Uuid::new_v4();
    runtime
        .project_destination_candidate(
            historical,
            player
                .read_empty_companion_runtime(
                    runtime.idle_allocation.as_ref().unwrap(),
                )
                .unwrap(),
            ContextKind::Ordinary,
        )
        .unwrap();
    ferrex_player_playback::video::close_video(&mut player);
    let until = Instant::now() + Duration::from_secs(5);
    while player.take_companion_worker_join(next_owner).is_none() {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let newer = allocate(&mut player).await;
    let next_owner = newer.owner();
    player.observe_companion_worker_join();
    let newest = runtime
        .projector
        .as_mut()
        .unwrap()
        .project_empty(
            player.read_empty_companion_runtime(&newer).unwrap(),
            &[ContextKind::Ordinary],
        )
        .unwrap()
        .snapshot()
        .clone();
    assert_eq!(runtime.projector.as_ref().unwrap().control_epoch(), 3);
    runtime.idle_allocation = Some(newer);
    receipt.operation_id = historical;
    receipt.state = TransferState::Superseded;
    // An issued, uncertain destination is not retired by a label/deadline.
    runtime.reconcile_destination_publication(&receipt, &player);
    assert!(runtime.native_publication_deferred());
    receipt.destination_execution_id = None;
    receipt.ownership_committed = false;
    runtime.reconcile_destination_publication(&receipt, &player);
    assert_eq!(runtime.projector.as_ref().unwrap().latest(), Some(&newest));
    assert!(!runtime.native_publication_deferred());
    // Terminal reconciliation may retire uncertainty but cannot rewind authority
    // that a newer local input already advanced.
    let next = Uuid::new_v4();
    runtime
        .project_destination_candidate(
            next,
            player
                .read_empty_companion_runtime(
                    runtime.idle_allocation.as_ref().unwrap(),
                )
                .unwrap(),
            ContextKind::Ordinary,
        )
        .unwrap();
    runtime
        .projector
        .as_mut()
        .unwrap()
        .acknowledge_epoch(AcknowledgedEpoch { epoch: 4, ..ack })
        .unwrap();
    receipt.operation_id = next;
    receipt.state = TransferState::Cancelled;
    receipt.destination_execution_id = None;
    receipt.ownership_committed = false;
    runtime.reconcile_destination_publication(&receipt, &player);
    assert!(!runtime.native_publication_deferred());
    assert_eq!(runtime.projector.as_ref().unwrap().control_epoch(), 4);
    ferrex_player_playback::video::close_video(&mut player);
    let until = Instant::now() + Duration::from_secs(5);
    while player.take_companion_worker_join(next_owner).is_none() {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    runtime.driver.take().unwrap().close().await.unwrap();
}
