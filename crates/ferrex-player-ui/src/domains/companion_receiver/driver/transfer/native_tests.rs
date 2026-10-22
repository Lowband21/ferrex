//! Opt-in real libmpv regression; use a disposable synthetic media fixture.
use super::*;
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

#[tokio::test]
#[ignore = "requires the disposable FERREX_TRANSFER_SMOKE_MEDIA synthetic fixture and linked libmpv"]
async fn reliable_native_preflight_is_silent_and_paused_move_never_becomes_playing()
 {
    use ferrex_player_playback::companion_receiver::{
        NativeStartPreferences, prepare_silent_media_blocking,
    };
    let path = std::env::var("FERREX_TRANSFER_SMOKE_MEDIA").unwrap();
    let source = PlaybackSource::new(url::Url::from_file_path(path).unwrap());
    let preferences = NativeStartPreferences {
        paused: true,
        audio_language: Some("eng".into()),
        subtitle_language: None,
        subtitles_disabled: true,
    };
    let preflight_source = source.clone();
    let preparation_id = Uuid::now_v7();
    let preflight_preferences = preferences.clone();
    let ready = tokio::task::spawn_blocking(move || {
        prepare_silent_media_blocking(
            preflight_source,
            preparation_id,
            preflight_preferences,
            Instant::now() + Duration::from_secs(10),
        )
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(ready.preparation_id(), preparation_id);
    assert!(ready.is_current());
    let mut player = PlayerDomainState::default();
    player.backend_request =
        BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW);
    player.volume = 0.35;
    #[cfg(target_os = "linux")]
    let allocation = {
        let request = player.reserve_empty_companion_runtime().unwrap();
        let prepared = tokio::task::spawn_blocking(move || request.build())
            .await
            .unwrap()
            .unwrap();
        player.install_empty_companion_runtime(prepared).unwrap()
    };
    #[cfg(not(target_os = "linux"))]
    let allocation = player.allocate_empty_companion_runtime().unwrap();
    let generation = allocation.owner().generation();
    assert!(
        player.current_media_id.is_none(),
        "preflight cannot create a viewing or progress owner"
    );
    let empty_readback = player.read_empty_companion_runtime(&allocation);
    assert!(
        empty_readback.is_ok(),
        "allocated empty readback: {empty_readback:?}; ticket={allocation:?}; current={:?}; snapshot={:?}",
        player.capture_empty_companion_runtime(),
        player.video_opt.as_ref().map(|s| s.snapshot())
    );
    let receiver =
        super::super::tests::receiver("http://fixture.invalid".into()).await;
    let ack = AcknowledgedEpoch {
        run: receiver.identity().run_id,
        incarnation: receiver.identity().incarnation,
        epoch: 1,
        local_gate: receiver.effect_fence().local_gate(),
        snapshot_sequence: None,
    };
    let mut projector = SnapshotProjector::new(&receiver, &ack).unwrap();
    let expected = projector
        .project_empty(
            player.read_empty_companion_runtime(&allocation).unwrap(),
            &[ContextKind::Ordinary],
        )
        .unwrap()
        .snapshot()
        .expected();
    let binding = OrdinaryViewingBinding {
        version: 1,
        viewing_id: Uuid::new_v4(),
        media_id: MediaID::Movie(MovieID::new_uuid()),
        canonical_media_key: CanonicalMediaKey::Movie {
            provider: CanonicalProvider::Tmdb,
            movie_id: 550,
        },
        device_id: receiver.identity().client_device_id,
        delivery_id: Uuid::new_v4(),
        server_generation: 1,
        revision: 1,
        progress_policy: ChannelProgressPolicy::Ordinary,
    };
    let mut pending = NativeLoad::dispatch(
        &mut player,
        allocation,
        Uuid::now_v7(),
        PlaybackContext::Ordinary { binding },
        source,
        Duration::from_secs(3),
        Instant::now() + Duration::from_secs(10),
        preferences,
    )
    .unwrap();
    let witness = loop {
        match pending.observe(&mut player, &mut projector, &expected) {
            NativeLoadReadback::Pending(next) => pending = next,
            NativeLoadReadback::Started {
                witness: NativeStartedWitness::Ordinary(witness),
                ..
            } => break witness,
            NativeLoadReadback::Started { .. }
            | NativeLoadReadback::Unknown => panic!(
                "the shared load lifecycle must return actual pause and position getters for this media"
            ),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    assert_eq!(witness.snapshot().state, PlaybackState::Paused);
    assert_eq!(witness.snapshot().generation, generation);
    assert!(witness.snapshot().position >= Duration::from_secs(2));
    assert!(witness.snapshot().last_position_sequence.is_some());
    assert!(
        (witness.snapshot().volume - 0.35).abs() < 0.01,
        "the destination retains its own volume"
    );
    assert!(
        witness.snapshot().first_playing_position.is_none(),
        "paused handoff never reports a playing sample"
    );
    let context = PlaybackContext::Ordinary {
        binding: witness.binding().clone(),
    };
    assert!(player.commit_companion_started(witness, 1));
    // Return the actual paused incoming handoff immediately, with no local
    // Resume/Pause setter or playing position event to refresh its native stamp.
    let temporary = tempfile::tempdir().unwrap();
    let mut driver = Driver::open(&receiver, temporary.path().join("receiver"))
        .await
        .unwrap();
    let baseline = projector
        .project(player.companion_readback().unwrap(), context.clone())
        .unwrap();
    assert_eq!(baseline.snapshot.state, RuntimeState::Paused);
    let operation = Uuid::new_v4();
    driver.active_transfer = Some(operation);
    let authorization = TransferSourceAuthorization {
        permit: TransferQuiescePermit {
            operation_id: operation,
            execution_id: Uuid::new_v4(),
            expires_at: chrono::Utc::now() + chrono::Duration::seconds(10),
            expected: baseline.snapshot.expected(),
        },
        binding: baseline.native.binding.clone(),
        owner: player.native_owner_identity().unwrap(),
        run: receiver.identity().run_id,
        epoch: driver.fence.local_gate(),
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let mut pending = driver
        .dispatch_transfer_source(
            authorization,
            &mut player,
            &baseline,
            &mut projector,
        )
        .unwrap();
    let confirmed = loop {
        match driver.observe_transfer_source(
            pending,
            &mut player,
            &mut projector,
            context.clone(),
        ) {
            TransferSourceReadback::Pending(next) => pending = next,
            TransferSourceReadback::Paused(paused) => break paused,
            TransferSourceReadback::Unknown { .. } => panic!(
                "already-paused incoming handoff must return through correlated getters"
            ),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    assert_eq!(confirmed.snapshot().state, RuntimeState::Paused);
    assert_eq!(
        confirmed.snapshot().position.as_ref().unwrap().position_ms,
        baseline.snapshot.position.as_ref().unwrap().position_ms
    );
    driver.close().await.unwrap();
    let owner = player.native_owner_identity().unwrap();
    ferrex_player_playback::video::close_video(&mut player);
    let until = Instant::now() + Duration::from_secs(10);
    while player.take_companion_worker_join(owner).is_none() {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires linked libmpv; uses an empty disposable decoder"]
async fn obsolete_background_native_allocation_never_installs_over_newer_intent()
 {
    let mut player = PlayerDomainState::default();
    player.backend_request =
        BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW);
    let request = player.reserve_empty_companion_runtime().unwrap();
    let generation = player.playback_generation;
    let prepared = tokio::task::spawn_blocking(move || request.build())
        .await
        .unwrap()
        .unwrap();
    player.begin_playback_attempt();
    let returned = Instant::now();
    assert!(player.install_empty_companion_runtime(prepared).is_err());
    assert!(
        returned.elapsed() < Duration::from_secs(1),
        "obsolete native cleanup cannot join on Iced"
    );
    assert!(player.video_opt.is_none());
    assert!(player.current_media_id.is_none());
    assert_eq!(
        player.playback_generation, generation,
        "wire history cannot seed or roll back the native generation"
    );
}

#[tokio::test]
#[ignore = "requires FERREX_TRANSFER_SMOKE_MEDIA pointing to disposable synthetic media and real libmpv"]
async fn transfer_pause_revision_projects_correlated_native_readback_and_fences_local_control()
 {
    let path = std::env::var("FERREX_TRANSFER_SMOKE_MEDIA")
        .expect("synthetic fixture path");
    let source = PlaybackSource::new(url::Url::from_file_path(path).unwrap());
    for already_paused in [false, true] {
        let receiver =
            super::super::tests::receiver("http://fixture.invalid".into())
                .await;
        let temporary = tempfile::tempdir().unwrap();
        let mut driver =
            Driver::open(&receiver, temporary.path().join("receiver"))
                .await
                .unwrap();
        let binding = OrdinaryViewingBinding {
            version: 1,
            viewing_id: Uuid::new_v4(),
            media_id: MediaID::Movie(MovieID::new_uuid()),
            canonical_media_key: CanonicalMediaKey::Movie {
                provider: CanonicalProvider::Tmdb,
                movie_id: 550,
            },
            device_id: receiver.identity().client_device_id,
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
        player.playback_generation = SessionGeneration::INITIAL;
        player.current_media_id = Some(binding.media_id);
        player.identified_playback =
            Some(IdentifiedPlaybackBinding::Ordinary(binding));
        player.video_opt = Some(
            open_playback_session(
                &source,
                Duration::ZERO,
                SessionGeneration::INITIAL,
                BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW),
            )
            .unwrap(),
        );
        player.observe_companion_worker_join();
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if player.companion_readback().is_ok_and(|r| {
                r.snapshot.state == PlaybackState::Playing
                    && r.snapshot.last_position_sequence.is_some()
            }) {
                break;
            }
            assert!(
                Instant::now() < until,
                "synthetic media must actually play"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if already_paused {
            player.video_opt.as_mut().unwrap().set_paused(true);
            let until = Instant::now() + Duration::from_secs(5);
            while !player
                .companion_readback()
                .is_ok_and(|r| r.snapshot.state == PlaybackState::Paused)
            {
                assert!(
                    Instant::now() < until,
                    "local pause must be observed before remote admission"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        let ack = AcknowledgedEpoch {
            run: receiver.identity().run_id,
            incarnation: receiver.identity().incarnation,
            epoch: 1,
            local_gate: driver.fence.local_gate(),
            snapshot_sequence: None,
        };
        let mut projector = SnapshotProjector::new(&receiver, &ack).unwrap();
        projector.native_observation_protocol(true);
        let baseline = projector
            .project(player.companion_readback().unwrap(), context.clone())
            .unwrap();
        // Reproduce the omitted-handoff branch with the same real native baseline.
        // It must reject the new revision even when the engine itself succeeds.
        let mut without_handoff =
            SnapshotProjector::new(&receiver, &ack).unwrap();
        without_handoff
            .project(baseline.native.clone(), context.clone())
            .unwrap();
        let original_stamp = baseline.native.binding.local_control_stamp();
        let operation = Uuid::new_v4();
        driver.active_transfer = Some(operation);
        let mut expected = baseline.snapshot.expected();
        expected.snapshot_sequence += 10_000;
        let authorization = TransferSourceAuthorization {
            permit: TransferQuiescePermit {
                operation_id: operation,
                execution_id: Uuid::new_v4(),
                expires_at: chrono::Utc::now() + chrono::Duration::seconds(10),
                expected,
            },
            binding: baseline.native.binding.clone(),
            owner: player.native_owner_identity().unwrap(),
            run: receiver.identity().run_id,
            epoch: driver.fence.local_gate(),
            deadline: Instant::now() + Duration::from_secs(10),
        };
        // This is the same consuming production dispatch called by SourceAuthorized.
        let mut pending = driver
            .dispatch_transfer_source(
                authorization,
                &mut player,
                &baseline,
                &mut projector,
            )
            .unwrap();
        assert_ne!(
            original_stamp,
            pending.native_binding().local_control_stamp(),
            "successful native submission changes the session revision"
        );
        assert!(
            matches!(
                without_handoff.project(
                    player.companion_readback().unwrap(),
                    context.clone()
                ),
                Err(DriverError::EpochSynchronizationRequired)
            ),
            "the original omitted expectation reproduces the source-pause projection failure"
        );
        let paused = loop {
            match driver.observe_transfer_source(
                pending,
                &mut player,
                &mut projector,
                context.clone(),
            ) {
                TransferSourceReadback::Pending(next) => pending = next,
                TransferSourceReadback::Paused(paused) => break paused,
                TransferSourceReadback::Unknown { .. } => panic!(
                    "the dispatched pause must remain projectable at its new revision"
                ),
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(paused.snapshot().state, RuntimeState::Paused);
        assert!(paused.snapshot().sequence > baseline.snapshot.sequence);
        let observed = paused.snapshot().position.as_ref().unwrap();
        let previous_position_sequence =
            baseline.snapshot.position.as_ref().unwrap().event_sequence;
        if already_paused {
            assert!(
                observed.event_sequence >= previous_position_sequence,
                "a correlated already-paused drain need not invent a new native position event"
            );
        } else {
            assert!(observed.event_sequence > previous_position_sequence);
        }
        let passive = projector
            .project(player.companion_readback().unwrap(), context.clone())
            .unwrap();
        assert_eq!(
            passive.snapshot.position.as_ref().unwrap().event_sequence,
            observed.event_sequence,
            "passive readback cannot replace the original correlated pause sample"
        );
        player.video_opt.as_mut().unwrap().set_volume(0.4);
        assert!(
            matches!(
                projector
                    .project(player.companion_readback().unwrap(), context),
                Err(DriverError::EpochSynchronizationRequired)
            ),
            "an unrelated local control must still require a new control epoch"
        );
        let owner = player.native_owner_identity().unwrap();
        let stopping = Instant::now();
        ferrex_player_playback::video::close_video(&mut player);
        assert!(
            stopping.elapsed() < Duration::from_secs(1),
            "receiver Stop must return without waiting for a worker join on Iced"
        );
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(joined) = player.take_companion_worker_join(owner) {
                assert!(joined.worker_joined());
                break;
            }
            assert!(
                Instant::now() < until,
                "only actual native shutdown/join can prove source closure"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        driver.close().await.unwrap();
    }
}
