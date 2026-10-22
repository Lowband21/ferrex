use super::*;
use crate::api::types::channels::{CanonicalMediaKey, CanonicalProvider};
use crate::domain::watch::OrdinaryViewingBinding;
use ferrex_model::MovieID;

#[path = "connected_queue_tests.rs"]
mod queue;

fn snapshot() -> ReceiverSnapshot {
    ReceiverSnapshot {
        native_observation_revision: None,
        version: 1,
        fence: ReceiverFence {
            incarnation: Uuid::new_v4(),
            control_epoch: 2,
            local_generation: 7,
        },
        sequence: 1,
        context: Some(PlaybackContext::Ordinary {
            binding: OrdinaryViewingBinding {
                version: 1,
                viewing_id: Uuid::new_v4(),
                media_id: MediaID::Movie(MovieID::new_uuid()),
                canonical_media_key: CanonicalMediaKey::Movie {
                    provider: CanonicalProvider::Tmdb,
                    movie_id: 550,
                },
                device_id: Uuid::new_v4(),
                delivery_id: Uuid::new_v4(),
                server_generation: 1,
                revision: 1,
                progress_policy: ChannelProgressPolicy::Ordinary,
            },
        }),
        state: RuntimeState::Playing,
        position: Some(ConfirmedPosition {
            event_sequence: 10,
            position_ms: 42_000,
            duration_ms: Some(100_000),
        }),
        volume: Some(PlayerVolume {
            level: 500,
            muted: false,
        }),
        audio_tracks: vec![Track {
            id: "audio:1".into(),
            label: "English".into(),
            language: Some("en".into()),
        }],
        subtitle_tracks: vec![Track {
            id: "sub:1".into(),
            label: "English".into(),
            language: Some("en".into()),
        }],
        selected_audio: Some("audio:1".into()),
        selected_subtitle: None,
        capabilities: ReceiverCapabilities {
            contexts: vec![ContextKind::Ordinary],
            actions: vec![
                ActionKind::Play,
                ActionKind::Pause,
                ActionKind::Seek,
                ActionKind::SetVolume,
                ActionKind::SetMuted,
                ActionKind::SelectAudio,
                ActionKind::SelectSubtitle,
            ],
        },
    }
}
fn request(
    s: &ReceiverSnapshot,
    action: Action,
    now: DateTime<Utc>,
) -> SubmitCommand {
    SubmitCommand {
        version: 1,
        operation_id: Uuid::new_v4(),
        issued_at: now,
        expires_at: now + Duration::seconds(30),
        grant_id: Uuid::new_v4(),
        grant_revision: 1,
        expected: s.expected(),
        action,
    }
}
#[test]
fn connected_passive_ticks_do_not_invalidate_but_local_control_does() {
    let initial = snapshot();
    let now = Utc::now();
    let r = request(&initial, Action::Pause, now);
    let mut latest = initial.clone();
    latest.sequence = 2;
    latest.position.as_mut().unwrap().event_sequence += 1;
    latest.position.as_mut().unwrap().position_ms += 1000;
    assert_eq!(latest.admit_after(&initial), Ok(true));
    let caps = latest.capabilities.clone();
    let mut op = ConnectedOperation::accept(r, &latest, &caps, now).unwrap();
    let permit = op.authorize(Uuid::new_v4(), &latest, &caps, now).unwrap();
    assert_eq!(permit.expected.snapshot_sequence, 2);
    let mut local = latest.clone();
    local.fence.control_epoch += 1;
    local.sequence += 1;
    let report = ObservedCommand {
        progress: None,
        execution_id: permit.execution_id,
        effect: ObservedEffect::PlaybackState { playing: false },
        snapshot: local,
    };
    assert_eq!(
        op.observe(report).unwrap_err(),
        ConnectedError::ObservationMismatch
    );
}
#[test]
fn connected_accepted_is_not_observed_and_permit_is_never_reissued() {
    let s = snapshot();
    let now = Utc::now();
    let r = request(&s, Action::Pause, now);
    let caps = s.capabilities.clone();
    let mut op = ConnectedOperation::accept(r.clone(), &s, &caps, now).unwrap();
    assert_eq!(op.receipt().execution, Execution::Pending);
    assert!(op.receipt().execution_id.is_none());
    let permit = op.authorize(Uuid::new_v4(), &s, &caps, now).unwrap();
    assert_eq!(op.replay(&r).unwrap().execution, Execution::Authorized);
    assert_eq!(
        op.authorize(Uuid::new_v4(), &s, &caps, now).unwrap_err(),
        ConnectedError::AlreadyAuthorized
    );
    assert_eq!(op.cancel().unwrap_err(), ConnectedError::NotPending);
    assert_eq!(
        op.expire(now + Duration::seconds(16)).unwrap().execution,
        Execution::Unknown
    );
    assert_eq!(
        op.authorize(Uuid::new_v4(), &s, &caps, now).unwrap_err(),
        ConnectedError::AlreadyAuthorized
    );
    let mut observed = s;
    observed.sequence += 1;
    observed.state = RuntimeState::Paused;
    let report = ObservedCommand {
        progress: None,
        execution_id: permit.execution_id,
        effect: ObservedEffect::PlaybackState { playing: false },
        snapshot: observed,
    };
    assert_eq!(
        op.observe(report.clone()).unwrap().execution,
        Execution::Observed
    );
    let seq = op.receipt().sequence;
    assert_eq!(op.observe(report).unwrap().sequence, seq);
    let mut changed = r;
    changed.action = Action::Play;
    assert_eq!(
        op.replay(&changed).unwrap_err(),
        ConnectedError::CommandIdReused
    );
}
#[test]
fn connected_seek_requires_new_actual_sample_and_matching_readback() {
    let s = snapshot();
    let now = Utc::now();
    let caps = s.capabilities.clone();
    let mut op = ConnectedOperation::accept(
        request(
            &s,
            Action::Seek {
                position_ms: 60_000,
            },
            now,
        ),
        &s,
        &caps,
        now,
    )
    .unwrap();
    let permit = op.authorize(Uuid::new_v4(), &s, &caps, now).unwrap();
    let mut observed = s;
    observed.sequence += 1;
    let stale = observed.position.clone().unwrap();
    assert!(
        op.observe(ObservedCommand {
            progress: None,
            execution_id: permit.execution_id,
            effect: ObservedEffect::Seek { position: stale },
            snapshot: observed.clone()
        })
        .is_err()
    );
    observed.position.as_mut().unwrap().position_ms = 60_000;
    assert!(
        op.observe(ObservedCommand {
            progress: None,
            execution_id: permit.execution_id,
            effect: ObservedEffect::Seek {
                position: observed.position.clone().unwrap()
            },
            snapshot: observed.clone()
        })
        .is_err()
    );
    observed.position.as_mut().unwrap().event_sequence += 1;
    assert_eq!(
        op.observe(ObservedCommand {
            progress: None,
            execution_id: permit.execution_id,
            effect: ObservedEffect::Seek {
                position: observed.position.clone().unwrap()
            },
            snapshot: observed
        })
        .unwrap()
        .execution,
        Execution::Observed
    );
}
#[test]
fn connected_context_policy_and_track_identity_cannot_be_downgraded() {
    let mut s = snapshot();
    let caps = s.capabilities.clone();
    assert!(admit_action(&Action::NextEpisode, &s, &caps).is_err());
    assert!(
        admit_action(
            &Action::SelectAudio {
                track_id: "old-generation:1".into()
            },
            &s,
            &caps
        )
        .is_err()
    );
    if let Some(PlaybackContext::Ordinary { binding }) = &mut s.context {
        binding.progress_policy = ChannelProgressPolicy::Independent;
    }
    assert!(s.validate().is_err());
    let malformed =
        serde_json::json!({"kind":"ordinary","binding":{"version":1}});
    assert!(serde_json::from_value::<PlaybackContext>(malformed).is_err());
    assert!(!service_capabilities().command_lifecycle);
    assert!(service_capabilities().actions.is_empty());
    assert!(!service_capabilities().transfer);
}
#[test]
fn connected_stale_snapshots_and_conflicting_duplicate_sequences_are_refused() {
    let s = snapshot();
    assert_eq!(s.admit_after(&s), Ok(false));
    let mut changed = s.clone();
    changed.state = RuntimeState::Paused;
    assert_eq!(
        changed.admit_after(&s).unwrap_err(),
        ConnectedError::ContextChanged
    );
    changed.sequence += 1;
    changed.fence.local_generation -= 1;
    assert_eq!(
        changed.admit_after(&s).unwrap_err(),
        ConnectedError::ContextChanged
    );
    let mut restored = s.clone();
    restored.sequence += 1;
    if let Some(PlaybackContext::Ordinary { binding }) = &mut restored.context {
        binding.delivery_id = Uuid::new_v4();
    }
    assert_eq!(
        restored.admit_after(&s).unwrap_err(),
        ConnectedError::ContextChanged
    );
}

#[test]
fn connected_freshness_position_gap_cannot_erase_generation_watermark() {
    let actual = snapshot(); // actual event 10
    let mut gap = actual.clone();
    gap.sequence += 1;
    gap.state = RuntimeState::Seeking;
    gap.position = None;
    assert_eq!(
        gap.admit_after(&actual),
        Err(ConnectedError::ContextChanged)
    );
    // A control epoch is not a new engine generation and cannot reset evidence.
    gap.fence.control_epoch += 1;
    assert_eq!(
        gap.admit_after(&actual),
        Err(ConnectedError::ContextChanged)
    );
    let mut stale = actual.clone();
    stale.sequence += 2;
    stale.position.as_mut().unwrap().event_sequence = 9;
    assert_eq!(
        stale.admit_after(&actual),
        Err(ConnectedError::ContextChanged)
    );
    // During seeking, retain the same last actual sample; it is not a requested
    // offset or seek-completion claim. Only a new generation can start empty.
    let mut retained = actual.clone();
    retained.sequence += 1;
    retained.state = RuntimeState::Seeking;
    assert_eq!(retained.admit_after(&actual), Ok(true));
    let mut later = retained.clone();
    later.sequence += 1;
    later.state = RuntimeState::Playing;
    later.position.as_mut().unwrap().event_sequence = 11;
    assert_eq!(later.admit_after(&retained), Ok(true));
    gap.fence.local_generation += 1;
    assert_eq!(gap.admit_after(&actual), Ok(true));
    let mut fresh_generation = gap.clone();
    fresh_generation.sequence += 1;
    fresh_generation.state = RuntimeState::Playing;
    fresh_generation.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 0,
        duration_ms: None,
    });
    assert_eq!(fresh_generation.admit_after(&gap), Ok(true));
}

#[test]
fn connected_freshness_seek_requires_actual_authorization_baseline() {
    let actual = snapshot();
    let now = Utc::now();
    let caps = actual.capabilities.clone();
    let action = Action::Seek {
        position_ms: 60_000,
    };
    let mut absent = actual.clone();
    absent.position = None;
    assert_eq!(
        admit_action(&action, &absent, &caps),
        Err(ConnectedError::Invalid)
    );
    assert!(
        ConnectedOperation::accept(
            request(&absent, action.clone(), now),
            &absent,
            &caps,
            now
        )
        .is_err()
    );
    let mut op = ConnectedOperation::accept(
        request(&actual, action, now),
        &actual,
        &caps,
        now,
    )
    .unwrap();
    absent.sequence += 1;
    assert_eq!(
        op.authorize(Uuid::new_v4(), &absent, &caps, now),
        Err(ConnectedError::Invalid)
    );
    assert_eq!(op.receipt().execution, Execution::Pending);
    assert!(op.receipt().execution_id.is_none());
    // Passive position advance before authorization is valid. Even if that
    // sample already equals the requested target, it cannot certify this seek.
    let mut baseline = actual;
    baseline.sequence += 1;
    baseline.position.as_mut().unwrap().event_sequence = 11;
    baseline.position.as_mut().unwrap().position_ms = 60_000;
    let permit = op.authorize(Uuid::new_v4(), &baseline, &caps, now).unwrap();
    let mut observed = baseline.clone();
    observed.sequence += 1;
    let report = ObservedCommand {
        progress: None,
        execution_id: permit.execution_id,
        effect: ObservedEffect::Seek {
            position: observed.position.clone().unwrap(),
        },
        snapshot: observed.clone(),
    };
    assert_eq!(op.observe(report), Err(ConnectedError::ObservationMismatch));
    observed.position.as_mut().unwrap().event_sequence = 12;
    let report = ObservedCommand {
        progress: None,
        execution_id: permit.execution_id,
        effect: ObservedEffect::Seek {
            position: observed.position.clone().unwrap(),
        },
        snapshot: observed,
    };
    // Defend against an older persisted authorization that lacked a baseline.
    let mut old_authorization = op.clone();
    old_authorization
        .authorization_snapshot
        .as_mut()
        .unwrap()
        .position = None;
    assert_eq!(
        old_authorization.observe(report.clone()),
        Err(ConnectedError::ObservationMismatch)
    );
    assert_eq!(op.observe(report).unwrap().execution, Execution::Observed);
}

#[test]
fn connected_review_elapsed_authority_cannot_mint_execution() {
    let s = snapshot();
    let now = Utc::now();
    let caps = s.capabilities.clone();
    let mut operation = ConnectedOperation::accept(
        request(&s, Action::Pause, now),
        &s,
        &caps,
        now,
    )
    .unwrap();
    assert_eq!(
        operation.authorize_until(Uuid::new_v4(), &s, &caps, now, now),
        Err(ConnectedError::Expired)
    );
    assert_eq!(operation.receipt().execution, Execution::Pending);
    assert!(operation.receipt().execution_id.is_none());
    assert!(operation.execution_deadline.is_none());
}

#[path = "connected_transfer_tests.rs"]
mod transfer_deadline;

#[test]
fn connected_native_observation_stamp_covers_context_across_authority_epoch_changes()
 {
    let mut baseline = snapshot();
    baseline.native_observation_revision = Some(10);
    let mut changed = baseline.clone();
    changed.sequence += 1;
    changed.fence.control_epoch += 1;
    let Some(PlaybackContext::Ordinary { binding }) = &mut changed.context
    else {
        unreachable!()
    };
    binding.revision += 1;
    assert_eq!(
        changed.admit_after(&baseline),
        Err(ConnectedError::ContextChanged)
    );
    changed.native_observation_revision = Some(11);
    assert_eq!(changed.admit_after(&baseline), Ok(true));
    changed.native_observation_revision = None;
    assert_eq!(
        changed.admit_after(&baseline),
        Err(ConnectedError::ContextChanged)
    );
}

#[test]
fn connected_stamped_native_order_is_independent_of_both_transport_cursor_scales()
 {
    let mut baseline = snapshot();
    baseline.sequence = 10_000;
    baseline.native_observation_revision = Some(100);
    let mut next = baseline.clone();
    next.sequence = 2;
    next.native_observation_revision = Some(101);
    next.state = RuntimeState::Paused;
    assert_eq!(next.admit_after(&baseline), Ok(true));
    assert!(next.observed_after(&baseline));
    assert!(next.observed_at_least_as_recent_as(&baseline));
    assert!(!next.observed_after(&next));
    assert!(next.observed_for_quiescence_after(&next));
    let mut stale = baseline.clone();
    stale.sequence = 50_000;
    assert_eq!(
        stale.admit_after(&next),
        Err(ConnectedError::ContextChanged)
    );
    let mut equal_changed = next.clone();
    equal_changed.sequence += 1;
    equal_changed.state = RuntimeState::Playing;
    assert_eq!(
        equal_changed.admit_after(&next),
        Err(ConnectedError::ContextChanged)
    );
    baseline.native_observation_revision = None;
    next.native_observation_revision = None;
    assert_eq!(
        next.admit_after(&baseline),
        Err(ConnectedError::ContextChanged),
        "legacy cursor fences stay intact"
    );
}
