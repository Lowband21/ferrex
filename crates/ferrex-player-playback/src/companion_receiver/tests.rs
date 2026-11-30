//! Admission/authority fixtures; no decoder or physical observation is claimed.
use super::*;
use crate::contract::{
    PlaybackCapabilities, PlaybackEvent, PlaybackEventEnvelope, reduce_event,
};
use ferrex_core::{
    api::types::channels::{
        CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
        ChannelViewingBinding,
    },
    player_prelude::{MediaID, MovieID},
};

fn fixture() -> (PlayerDomainState, PlaybackSnapshot) {
    let binding = OrdinaryViewingBinding {
        version: 1,
        viewing_id: Uuid::new_v4(),
        media_id: MediaID::Movie(MovieID::new_uuid()),
        canonical_media_key: CanonicalMediaKey::Movie {
            provider: CanonicalProvider::Tmdb,
            movie_id: 550,
        },
        device_id: Uuid::new_v4(),
        delivery_id: Uuid::new_v4(),
        server_generation: 3,
        revision: 4,
        progress_policy: ChannelProgressPolicy::Ordinary,
    };
    let state = PlayerDomainState {
        playback_attempt: 1,
        playback_generation: SessionGeneration::INITIAL,
        current_media_id: Some(binding.media_id),
        identified_playback: Some(IdentifiedPlaybackBinding::Ordinary(binding)),
        ..Default::default()
    };
    let mut snapshot = PlaybackSnapshot::new(
        SessionGeneration::INITIAL,
        PlaybackTarget::MPV_NATIVE_WINDOW,
        PlaybackCapabilities::default(),
    );
    for (sequence, event) in [
        (1, PlaybackEvent::StateChanged(PlaybackState::Playing)),
        (2, PlaybackEvent::PositionChanged(Duration::from_secs(10))),
    ] {
        let generation = snapshot.generation;
        reduce_event(
            &mut snapshot,
            PlaybackEventEnvelope {
                generation,
                sequence: EventSequence::new(sequence),
                event,
            },
        );
    }
    (state, snapshot)
}

#[test]
fn idle_reenrollment_boundary_is_consumed_and_local_birth_cannot_reopen_it() {
    let mut state = PlayerDomainState::default();
    let generation = state.playback_generation;
    let witness = state.quiesce_idle_companion_admission().unwrap();
    assert!(state.admits_idle_reenrollment(&witness));
    assert!(state.quiesce_idle_companion_admission().is_err());
    assert!(state.reopen_idle_companion_admission(witness));
    assert_eq!(state.playback_generation, generation);
    assert!(state.video_opt.is_none());
    let witness = state.quiesce_idle_companion_admission().unwrap();
    state.begin_playback_attempt();
    assert!(!state.admits_idle_reenrollment(&witness));
    assert!(!state.reopen_idle_companion_admission(witness));
    state.reset();
    assert!(
        state.quiesce_idle_companion_admission().is_err(),
        "reset cannot clear a closed admission gate"
    );
    let (mut active, _) = fixture();
    assert!(
        active.quiesce_idle_companion_admission().is_err(),
        "identified source intent is not an empty native boundary"
    );
}

#[test]
fn passive_positions_and_checkpoint_revisions_do_not_supersede_but_control_does()
 {
    let (mut state, mut snapshot) = fixture();
    let Some(IdentifiedPlaybackBinding::Ordinary(binding)) =
        state.identified_playback.as_ref()
    else {
        unreachable!()
    };
    let binding = binding.clone();
    state.ordinary_observations.insert(
        binding.delivery_id,
        crate::channel_mode::OrdinaryObservationQueue::with_viewing_revision(
            binding.clone(),
            binding.revision,
        )
        .unwrap(),
    );
    let captured = state.capture_companion_binding(&snapshot, Some(1)).unwrap();
    snapshot.position = Duration::from_secs(11);
    snapshot.last_sequence = Some(EventSequence::new(3));
    // Passive SDK acknowledgement advances its row CAS, never the immutable
    // delivery binding. Exercise the same queue revision producer used natively.
    state.ordinary_observations.insert(
        binding.delivery_id,
        crate::channel_mode::OrdinaryObservationQueue::with_viewing_revision(
            binding.clone(),
            binding.revision + 1,
        )
        .unwrap(),
    );
    let current = state.capture_companion_binding(&snapshot, Some(1)).unwrap();
    assert!(captured.admits(&current));
    assert!(
        !current.admits(&captured),
        "revision rollback cannot rearm a permit"
    );
    state.invalidate_companion_execution();
    assert!(
        !captured.admits(
            &state.capture_companion_binding(&snapshot, Some(1)).unwrap()
        )
    );
}

#[test]
fn delivery_policy_generation_and_backend_mutation_fence_old_execution() {
    let (state, snapshot) = fixture();
    let captured = state.capture_companion_binding(&snapshot, Some(1)).unwrap();
    let mut newer = captured.clone();
    if let ReceiverPlaybackContext::Ordinary(binding) = &mut newer.context {
        binding.delivery_id = Uuid::new_v4();
    }
    assert!(!captured.admits(&newer));
    let mut newer = captured.clone();
    newer.generation = SessionGeneration::new(2);
    assert!(!captured.admits(&newer));
    let mut newer = captured.clone();
    newer.session_revision += 1;
    assert!(!captured.admits(&newer));
    let mut newer = captured.clone();
    if let ReceiverPlaybackContext::Ordinary(binding) = &mut newer.context {
        binding.progress_policy = ChannelProgressPolicy::Independent;
    }
    assert!(!captured.admits(&newer));
}

#[test]
fn passive_track_metadata_and_order_remain_compatible_but_selection_resets_fence()
 {
    use crate::contract::{AudioTrack, TrackId};
    let (state, mut snapshot) = fixture();
    snapshot.tracks.audio = ["first", "second"]
        .map(|id| AudioTrack {
            role: Default::default(),
            playable: true,
            id: TrackId::new(id),
            title: Some(id.into()),
            language: None,
            codec: None,
            channels: None,
            sample_rate: None,
            is_default: false,
            is_forced: false,
        })
        .to_vec();
    let captured = state.capture_companion_binding(&snapshot, Some(1)).unwrap();
    snapshot.tracks.audio[0].title = Some("loaded metadata".into());
    snapshot.tracks.audio.reverse();
    assert!(
        captured.admits(
            &state.capture_companion_binding(&snapshot, Some(1)).unwrap()
        )
    );
    snapshot.tracks.selected_audio = Some(TrackId::new("second"));
    assert!(
        !captured.admits(
            &state.capture_companion_binding(&snapshot, Some(1)).unwrap()
        )
    );
}

#[test]
fn personal_authority_is_preserved_and_inconsistent_ticket_never_downgrades() {
    let (mut state, snapshot) = fixture();
    let media_id = state.current_media_id.unwrap();
    let ticket = ChannelPlaybackTicket {
        directive_id: Uuid::new_v4(),
        channel_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        occurrence_id: Uuid::new_v4(),
        server_generation: 1,
        lease_epoch: Some(1),
        media_id,
        resume_position_ms: 0,
    };
    state.playback_context = PlaybackContext::Channel(ticket.clone());
    state.identified_playback = None;
    assert!(matches!(
        state
            .capture_companion_binding(&snapshot, Some(1))
            .unwrap()
            .context,
        ReceiverPlaybackContext::FiniteChannel(_)
    ));
    let personal = PersonalChannelPlaybackTicket {
        ticket: ferrex_core::api::types::channels::ChannelPlaybackTicket {
            directive_id: ticket.directive_id,
            channel_id: ticket.channel_id,
            session_id: ticket.session_id,
            occurrence_id: ticket.occurrence_id,
            server_generation: ticket.server_generation,
            lease_epoch: ticket.lease_epoch,
            media_id,
            resume_position_ms: 0,
        },
        viewing_binding: ChannelViewingBinding {
            version: 1,
            turn_id: Uuid::new_v4(),
            source_id: Uuid::new_v4(),
            viewing_id: Uuid::new_v4(),
            canonical_media_key: CanonicalMediaKey::Movie {
                provider: CanonicalProvider::Tmdb,
                movie_id: 550,
            },
            progress_policy: ChannelProgressPolicy::Independent,
            cursor_id: Some(Uuid::new_v4()),
            cursor_cycle: Some(2),
        },
    };
    state.identified_playback =
        Some(IdentifiedPlaybackBinding::PersonalChannel(personal.clone()));
    assert_eq!(
        state
            .capture_companion_binding(&snapshot, Some(1))
            .unwrap()
            .context,
        ReceiverPlaybackContext::PersonalChannel(personal)
    );
    if let PlaybackContext::Channel(ticket) = &mut state.playback_context {
        ticket.occurrence_id = Uuid::new_v4();
    }
    assert_eq!(
        state.capture_companion_binding(&snapshot, Some(1)),
        Err(ReceiverRejection::Unidentified)
    );
}

#[test]
fn missing_identity_drag_terminal_and_exhausted_fences_refuse_admission() {
    let (mut state, mut snapshot) = fixture();
    state.identified_playback = None;
    assert_eq!(
        state.capture_companion_binding(&snapshot, Some(1)),
        Err(ReceiverRejection::Unidentified)
    );
    let (mut state, _) = fixture();
    state.dragging = true;
    assert_eq!(
        state.capture_companion_binding(&snapshot, Some(1)),
        Err(ReceiverRejection::Unavailable)
    );
    state.dragging = false;
    snapshot.state = PlaybackState::Ended;
    assert_eq!(
        state.capture_companion_binding(&snapshot, Some(1)),
        Err(ReceiverRejection::Unavailable)
    );
    snapshot.state = PlaybackState::Playing;
    assert_eq!(
        state.capture_companion_binding(&snapshot, None),
        Err(ReceiverRejection::Unavailable)
    );
    state.companion_epoch = u64::MAX;
    state.invalidate_companion_execution();
    state.invalidate_companion_execution();
    assert_eq!(
        state.capture_companion_binding(&snapshot, Some(1)),
        Err(ReceiverRejection::Unavailable)
    );
}

#[test]
fn local_intent_fences_before_async_work_while_passive_ticks_do_not() {
    use crate::{messages::PlayerMessage, update::*};
    use ferrex_core::player_prelude::EpisodeID;
    use ferrex_player_api::testing::TestApiService;
    struct Shell;
    impl PlaybackUiShell for Shell {
        fn is_player_view(&self) -> bool {
            true
        }
        fn set_player_view(&mut self) {}
        fn set_loading_video_view(&mut self, _: String) {}
        fn set_video_error(&mut self, _: String) {}
        fn clear_error(&mut self) {}
    }
    impl PlaybackWatchProgressPort for Shell {
        fn take_pending_resume_position(&mut self) -> Option<f32> {
            None
        }
    }
    impl PlaybackEpisodeNavigator for Shell {
        fn next_episode(&self, _: EpisodeID) -> Option<EpisodeID> {
            None
        }
        fn previous_episode(&self, _: EpisodeID) -> Option<EpisodeID> {
            None
        }
    }
    struct Port;
    impl PlaybackUpdatePort for Port {
        type AppMessage = ();
        fn playback_message(_: PlayerMessage) {}
        fn send_progress_update(_: MediaID, _: f64, _: f64) {}
        fn navigate_back() {}
        fn navigate_home() {}
        fn play_media_with_id(_: MediaID, _: PlaybackStartMode) {}
    }
    let (mut state, snapshot) = fixture();
    let captured = state.capture_companion_binding(&snapshot, Some(1)).unwrap();
    let api =
        std::sync::Arc::new(TestApiService::new("http://fixture.invalid"));
    let mut context = PlaybackUpdateContext {
        playback: &mut state,
        watch_progress: &mut Shell,
        ui: &mut Shell,
        episodes: &Shell,
        api_service: api,
        server_url: "http://fixture.invalid",
        window_size: iced::Size::new(800.0, 600.0),
        window_position: None,
    };
    let result = update_player::<Port>(
        &mut context,
        PlayerMessage::PlaybackSnapshotTick,
    );
    drop(result);
    assert!(
        captured.admits(
            &context
                .playback
                .capture_companion_binding(&snapshot, Some(1))
                .unwrap()
        )
    );
    // The absence of a decoder means no actual pause can occur. Intent must
    // nevertheless revoke the queued remote effect before an async handoff.
    let result = update_player::<Port>(&mut context, PlayerMessage::Pause);
    drop(result);
    assert!(
        !captured.admits(
            &context
                .playback
                .capture_companion_binding(&snapshot, Some(1))
                .unwrap()
        )
    );
}

#[test]
fn ordinary_issuance_and_row_baselines_remain_independent_across_native_admission()
 {
    use crate::channel_mode::{
        OrdinaryEngineObservation, OrdinaryObservationQueue,
    };
    use ferrex_core::domain::watch::{
        OrdinaryViewingReceipt, OrdinaryViewingTerminal,
    };
    let (mut state, snapshot) = fixture();
    let Some(IdentifiedPlaybackBinding::Ordinary(issued)) =
        state.identified_playback.as_mut()
    else {
        unreachable!()
    };
    issued.revision = 9;
    let issued = issued.clone();
    state.ordinary_observations.insert(
        issued.delivery_id,
        OrdinaryObservationQueue::with_viewing_revision(issued.clone(), 9)
            .unwrap(),
    );
    assert!(
        OrdinaryObservationQueue::with_viewing_revision(issued.clone(), 0)
            .is_none()
    );
    let captured = state.capture_companion_binding(&snapshot, Some(1)).unwrap();
    assert!(
        matches!(&captured.context,ReceiverPlaybackContext::Ordinary(binding) if binding.revision==9)
    );
    assert_eq!(captured.ordinary_viewing_revision(), Some(9));
    let queue = state
        .ordinary_observations
        .get_mut(&issued.delivery_id)
        .unwrap();
    assert!(queue.capture(OrdinaryEngineObservation {
        local_engine_generation: 1,
        event_sequence: 2,
        position_ms: 10_000,
        duration_ms: None,
        terminal: OrdinaryViewingTerminal::Heartbeat
    }));
    let request = queue.dispatch().unwrap();
    assert!(queue.acknowledge(
        &request,
        &OrdinaryViewingReceipt {
            command_id: request.command_id,
            viewing_id: issued.viewing_id,
            accepted_event_sequence: 2,
            viewing_revision: 10,
            ordinary_watch_revision: 17,
            global_watch_revision: 28,
            completion_applied: false,
            playback_closed: false
        }
    ));
    state.identified_playback =
        Some(IdentifiedPlaybackBinding::Ordinary(queue.binding().clone()));
    let current = state.capture_companion_binding(&snapshot, Some(1)).unwrap();
    assert_eq!(current.ordinary_viewing_revision(), Some(10));
    assert!(
        matches!(&current.context,ReceiverPlaybackContext::Ordinary(binding) if *binding==issued)
    );
    assert!(
        captured.admits_current(&current),
        "a real row9 to row10 acknowledgement does not supersede native admission at issuance9"
    );
    assert!(
        !current.admits_current(&captured),
        "the independent row baseline still cannot regress"
    );
    assert_eq!(request.binding.revision, 9);
    assert_eq!(issued.revision, 9);
    state.invalidate_companion_execution();
    assert!(!captured.admits_current(
        &state.capture_companion_binding(&snapshot, Some(1)).unwrap()
    ));
}

#[test]
fn ordinary_malformed_signed_binding_is_non_panicking_and_never_emits_or_admits_native_report()
 {
    let (state, snapshot) = fixture();
    let Some(IdentifiedPlaybackBinding::Ordinary(original)) =
        &state.identified_playback
    else {
        panic!()
    };
    for revision in [0, i64::MAX as u64 + 1] {
        let mut invalid = original.clone();
        invalid.revision = revision;
        let mut queue =
            crate::channel_mode::OrdinaryObservationQueue::new(invalid.clone());
        assert!(crate::channel_mode::OrdinaryObservationQueue::with_viewing_revision(invalid.clone(),revision).is_none());
        assert!(!queue.capture(crate::channel_mode::OrdinaryEngineObservation {local_engine_generation:1,event_sequence:1,position_ms:0,duration_ms:None,terminal:ferrex_core::domain::watch::OrdinaryViewingTerminal::Heartbeat}));
        assert!(queue.dispatch().is_none());
        let (mut player, snapshot) = fixture();
        player.current_media_id = Some(invalid.media_id);
        player.identified_playback =
            Some(IdentifiedPlaybackBinding::Ordinary(invalid));
        assert_eq!(
            player.capture_companion_binding(&snapshot, Some(1)),
            Err(ReceiverRejection::Unidentified)
        );
    }
    let mut invalid = original.clone();
    invalid.server_generation = i64::MAX as u64 + 1;
    let mut player = state;
    player.identified_playback =
        Some(IdentifiedPlaybackBinding::Ordinary(invalid));
    assert_eq!(
        player.capture_companion_binding(&snapshot, Some(1)),
        Err(ReceiverRejection::Unidentified)
    );
}
