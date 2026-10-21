use super::*;
use ferrex_player_playback::contract::{
    EventSequence, PlaybackCapabilities, PlaybackTarget, SessionGeneration,
};
#[test]
fn companion_receiver_projection_retains_actual_watermark_through_gaps_and_epoch_changes()
 {
    let mut raw = PlaybackSnapshot::new(
        SessionGeneration::INITIAL,
        PlaybackTarget::MPV_NATIVE_WINDOW,
        PlaybackCapabilities::default(),
    );
    let previous = ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            incarnation: uuid::Uuid::new_v4(),
            control_epoch: 2,
            local_generation: 1,
        },
        sequence: 4,
        context: None,
        state: RuntimeState::Seeking,
        position: Some(ConfirmedPosition {
            event_sequence: 7,
            position_ms: 1200,
            duration_ms: None,
        }),
        volume: None,
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        selected_audio: None,
        selected_subtitle: None,
        capabilities: ReceiverCapabilities::default(),
    };
    assert_eq!(
        retain_position(&raw, Some(&previous)).unwrap(),
        previous.position
    );
    raw.last_position_sequence = Some(EventSequence::new(6));
    assert!(retain_position(&raw, Some(&previous)).is_err());
    raw.last_position_sequence = Some(EventSequence::new(7));
    raw.duration = Some(std::time::Duration::from_secs(100));
    assert_eq!(
        retain_position(&raw, Some(&previous)).unwrap(),
        previous.position,
        "a duration update cannot rewrite an old actual sample"
    );
    raw.generation = SessionGeneration::new(2);
    raw.last_position_sequence = None;
    assert_eq!(
        retain_position(&raw, Some(&previous)).unwrap(),
        None,
        "only an actual new engine generation resets the watermark"
    );
}

#[tokio::test]
async fn observation_handoff_equal_values_need_correlated_freshness() {
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let ack = super::super::driver::AcknowledgedEpoch {
        run: receiver.identity().run_id,
        incarnation: receiver.identity().incarnation,
        epoch: 1,
        local_gate: 1,
        snapshot_sequence: None,
    };
    let mut projector = SnapshotProjector::new(&receiver, &ack).unwrap();
    let mut baseline = ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            incarnation: receiver.identity().incarnation,
            control_epoch: 1,
            local_generation: 1,
        },
        sequence: 20,
        context: None,
        state: RuntimeState::Paused,
        position: Some(ConfirmedPosition {
            event_sequence: 2,
            position_ms: 1000,
            duration_ms: None,
        }),
        volume: Some(PlayerVolume {
            level: 500,
            muted: true,
        }),
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        selected_audio: Some("same-audio".into()),
        selected_subtitle: Some("same-subtitle".into()),
        capabilities: ReceiverCapabilities::default(),
    };
    projector.advance_freshness(&mut baseline, None).unwrap();
    let mut passive = baseline.clone();
    projector.advance_freshness(&mut passive, None).unwrap();
    assert_eq!(
        passive.sequence, 20,
        "an unchanged passive frame cannot claim command observation"
    );
    // The private watermark stands for the genuine getter evidence exercised
    // through the adapter in the paired lower regression; no witness is forged.
    let mut observed = baseline.clone();
    projector
        .advance_freshness(
            &mut observed,
            Some((SessionGeneration::INITIAL, EventSequence::new(4))),
        )
        .unwrap();
    assert_eq!(
        observed.sequence, 21,
        "a successful no-op getter must be newer than authorization"
    );
    let mut expected = baseline;
    expected.sequence = 21;
    assert_eq!(
        observed, expected,
        "freshness must not fabricate changed values"
    );
    let mut repeated = observed.clone();
    assert!(
        projector
            .advance_freshness(
                &mut repeated,
                Some((SessionGeneration::INITIAL, EventSequence::new(4)))
            )
            .is_err()
    );
    assert_eq!(repeated.sequence, 21);
    let mut passive_again = observed;
    projector
        .advance_freshness(&mut passive_again, None)
        .unwrap();
    assert_eq!(passive_again.sequence, 21);
}

#[tokio::test]
async fn executor_retirement_enrollment_epoch_zero_seeds_actual_snapshot_sequence()
 {
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let ack = super::super::driver::AcknowledgedEpoch {
        run: receiver.identity().run_id,
        incarnation: receiver.identity().incarnation,
        epoch: 0,
        local_gate: 1,
        snapshot_sequence: Some(15),
    };
    let projector = SnapshotProjector::new(&receiver, &ack).unwrap();
    assert_eq!(projector.epoch, 0);
    assert_eq!(projector.first_sequence, 16);
}

#[tokio::test]
async fn fresh_next_target_capability_requires_bound_reporters_and_exact_target_kind()
 {
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let ack = super::super::driver::AcknowledgedEpoch {
        run: receiver.identity().run_id,
        incarnation: receiver.identity().incarnation,
        epoch: 1,
        local_gate: 1,
        snapshot_sequence: None,
    };
    let mut projector = SnapshotProjector::new(&receiver, &ack).unwrap();
    let kinds = [
        ContextKind::Ordinary,
        ContextKind::FiniteChannel,
        ContextKind::PersonalChannel,
    ];
    let requests = [Action::NextEpisode, Action::NextItem, Action::NextTurn];
    let next = [
        ActionKind::NextEpisode,
        ActionKind::NextItem,
        ActionKind::NextTurn,
    ];
    // Exercise the capability producer actually used by the real empty-target
    // projection; no worker, empty readback or native witness is constructed.
    for (action, kind) in requests.iter().zip(kinds) {
        assert!(matches!(
            projector.source_target_capabilities(action, kind),
            Err(DriverError::Unavailable)
        ));
    }
    assert!(
        !projector
            .empty_capabilities(&kinds)
            .actions
            .iter()
            .any(|a| next.contains(a))
    );
    projector.bind_boundary_reporters();
    assert!(
        !projector
            .empty_capabilities(&kinds)
            .actions
            .iter()
            .any(|a| next.contains(a)),
        "generic idle is not a Next preparation"
    );
    for ((action, kind), expected) in requests.iter().zip(kinds).zip(next) {
        let caps = projector.source_target_capabilities(action, kind).unwrap();
        assert_eq!(caps.contexts, vec![kind]);
        assert!(caps.actions.contains(&ActionKind::PlaySelected));
        assert!(caps.actions.contains(&ActionKind::Transfer));
        assert_eq!(
            caps.actions
                .iter()
                .filter(|a| next.contains(a))
                .copied()
                .collect::<Vec<_>>(),
            vec![expected]
        );
    }
    assert!(matches!(
        projector.source_target_capabilities(
            &Action::NextItem,
            ContextKind::Ordinary
        ),
        Err(DriverError::Invalid)
    ));
    assert!(matches!(
        projector.source_target_capabilities(
            &Action::NextTurn,
            ContextKind::FiniteChannel
        ),
        Err(DriverError::Invalid)
    ));
    let selected = Action::PlaySelected {
        target: StartTarget::FiniteChannel {
            channel_id: uuid::Uuid::from_u128(100),
        },
        placement: Placement::Now,
    };
    assert!(
        !projector
            .source_target_capabilities(&selected, ContextKind::FiniteChannel)
            .unwrap()
            .actions
            .iter()
            .any(|a| next.contains(a))
    );
    assert!(projector.last.is_none());
}

#[tokio::test]
async fn native_observation_orders_state_tracks_and_context_independently_of_transport()
 {
    let receiver =
        super::super::driver::tests::receiver("http://fixture.invalid".into())
            .await;
    let ack = super::super::driver::AcknowledgedEpoch {
        run: receiver.identity().run_id,
        incarnation: receiver.identity().incarnation,
        epoch: 1,
        local_gate: 1,
        snapshot_sequence: None,
    };
    let mut projector = SnapshotProjector::new(&receiver, &ack).unwrap();
    projector.native_observation_protocol(true);
    let mut frame = ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            incarnation: receiver.identity().incarnation,
            control_epoch: 1,
            local_generation: 1,
        },
        sequence: 100,
        context: None,
        state: RuntimeState::Playing,
        position: Some(ConfirmedPosition {
            event_sequence: 7,
            position_ms: 1234,
            duration_ms: None,
        }),
        volume: None,
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        selected_audio: None,
        selected_subtitle: None,
        capabilities: ReceiverCapabilities::default(),
    };
    projector.advance_freshness(&mut frame, None).unwrap();
    let playing = frame.clone(); // An HTTP task may retain this while WS advances.
    assert_eq!(frame.native_observation_revision, Some(1));
    frame.state = RuntimeState::Paused;
    projector.advance_freshness(&mut frame, None).unwrap();
    assert_eq!(frame.native_observation_revision, Some(2));
    assert_eq!(
        frame.position, playing.position,
        "state-only changes have no new position event"
    );
    assert_eq!(
        playing.native_observation_revision,
        Some(1),
        "a delayed HTTP capture remains older"
    );
    frame.audio_tracks.push(Track {
        id: "audio".into(),
        label: "Audio".into(),
        language: None,
    });
    frame.selected_audio = Some("audio".into());
    projector.advance_freshness(&mut frame, None).unwrap();
    assert_eq!(frame.native_observation_revision, Some(3));
    use ferrex_core::{
        api::types::channels::{
            CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
        },
        domain::watch::OrdinaryViewingBinding,
        player_prelude::{MediaID, MovieID},
    };
    frame.context = Some(PlaybackContext::Ordinary {
        binding: OrdinaryViewingBinding {
            version: 1,
            viewing_id: uuid::Uuid::new_v4(),
            media_id: MediaID::Movie(MovieID::new_uuid()),
            canonical_media_key: CanonicalMediaKey::Movie {
                provider: CanonicalProvider::Tmdb,
                movie_id: 550,
            },
            device_id: uuid::Uuid::new_v4(),
            delivery_id: uuid::Uuid::new_v4(),
            server_generation: 1,
            revision: 1,
            progress_policy: ChannelProgressPolicy::Ordinary,
        },
    });
    projector.advance_freshness(&mut frame, None).unwrap();
    assert_eq!(
        frame.native_observation_revision,
        Some(4),
        "context changes are ordered without moving position"
    );
    let sequence = frame.sequence;
    projector
        .advance_freshness(
            &mut frame,
            Some((SessionGeneration::INITIAL, EventSequence::new(9))),
        )
        .unwrap();
    assert_eq!(
        frame.sequence,
        sequence + 1,
        "a correlated no-op advances HTTP command evidence"
    );
    assert_eq!(
        frame.native_observation_revision,
        Some(4),
        "transport freshness cannot fabricate native change"
    );
    frame.fence.control_epoch += 1;
    projector.advance_freshness(&mut frame, None).unwrap();
    assert_eq!(
        frame.native_observation_revision,
        Some(4),
        "authority changes are independent of native facts"
    );
    frame.fence.local_generation += 1;
    projector.advance_freshness(&mut frame, None).unwrap();
    assert_eq!(
        frame.native_observation_revision,
        Some(1),
        "a new native generation starts a new scope"
    );
    projector.native_observation_protocol(false);
    projector.advance_freshness(&mut frame, None).unwrap();
    assert_eq!(frame.native_observation_revision, None);
    assert!(
        serde_json::to_value(&frame)
            .unwrap()
            .get("native_observation_revision")
            .is_none()
    );
    projector.native_observation_protocol(true);
    projector.advance_freshness(&mut frame, None).unwrap();
    assert_eq!(
        frame.native_observation_revision,
        Some(1),
        "negotiation never resets the frame counter"
    );
    projector.native_observation_revision = i64::MAX as u64;
    frame.state = RuntimeState::Playing;
    assert!(
        projector.advance_freshness(&mut frame, None).is_err(),
        "overflow must not wrap or publish"
    );
}
