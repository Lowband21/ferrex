use super::*;
use ferrex_model::channels::{
    CanonicalProvider, ChannelProgressPolicy, ChannelViewingBinding,
};

fn playing() -> (State, PersonalChannelPlaybackTicket) {
    let (mut state, ticket) = super::super::tests::playing();
    let ticket = PersonalChannelPlaybackTicket {
        ticket,
        viewing_binding: ChannelViewingBinding {
            version: 1,
            turn_id: Uuid::new_v4(),
            source_id: Uuid::new_v4(),
            viewing_id: Uuid::new_v4(),
            canonical_media_key: CanonicalMediaKey::Movie {
                provider: CanonicalProvider::Tmdb,
                movie_id: 1,
            },
            progress_policy: ChannelProgressPolicy::Independent,
            cursor_id: Some(Uuid::new_v4()),
            cursor_cycle: Some(0),
        },
    };
    state.domains.player.state.identified_playback = Some(
        engine::IdentifiedPlaybackBinding::PersonalChannel(ticket.clone()),
    );
    (state, ticket)
}

#[tokio::test]
async fn personal_bridge_skip_captures_actual_position_before_its_own_suspension()
 {
    let (mut state, ticket) = playing();
    let before = state.domains.player.state.playback_attempt;
    let capture = Capture::intent(
        &mut state,
        Uuid::new_v4(),
        PlaybackIntent::NextTurn(ticket.ticket.channel_id),
    )
    .unwrap();
    assert_eq!(capture.observation.as_ref().unwrap().position_ms, 42_000);
    assert_ne!(capture.observation.as_ref().unwrap().position_ms, 123_000);
    assert_eq!(state.domains.player.state.playback_attempt, before + 1);
    assert!(capture.is_current(&state));
    assert!(
        ferrex_player_playback::update::confirmed_personal_channel_observation(
            &state.domains.player.state
        )
        .is_none()
    );
    assert_eq!(capture.observation.as_ref().unwrap().ticket, ticket);
}

#[tokio::test]
async fn personal_bridge_exit_during_loading_preserves_no_confirmed_sample() {
    let (mut state, ticket) = playing();
    state.domains.player.state.channel_suspended = true;
    state.domains.player.state.pending_resume_position = Some(599.0);
    let capture = Capture::intent(
        &mut state,
        Uuid::new_v4(),
        PlaybackIntent::Exit(ticket.ticket.channel_id),
    )
    .unwrap();
    assert!(capture.observation.is_none());
    assert_eq!(capture.ticket, Some(ticket));
}

#[tokio::test]
async fn personal_bridge_delayed_engine_samples_cannot_cross_generation_or_viewing()
 {
    let (mut state, _) = playing();
    let actual =
        ferrex_player_playback::update::confirmed_personal_channel_observation(
            &state.domains.player.state,
        )
        .unwrap();
    let mut old = actual.clone();
    old.local_engine_generation += 1;
    let attempt = state.domains.player.state.playback_attempt;
    assert!(
        Capture::engine(
            &mut state,
            Uuid::new_v4(),
            PersonalChannelCommand::Checkpoint { observation: old }
        )
        .is_err()
    );
    let mut different_viewing = actual;
    different_viewing.ticket.viewing_binding.viewing_id = Uuid::new_v4();
    assert!(
        Capture::engine(
            &mut state,
            Uuid::new_v4(),
            PersonalChannelCommand::Pause {
                observation: different_viewing
            }
        )
        .is_err()
    );
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
}

#[tokio::test]
async fn personal_bridge_receipt_guard_rejects_new_attempt_and_api_authority() {
    let (mut state, ticket) = playing();
    let capture = Capture::intent(
        &mut state,
        Uuid::new_v4(),
        PlaybackIntent::Exit(ticket.ticket.channel_id),
    )
    .unwrap();
    state.domains.player.state.begin_playback_attempt();
    assert!(!capture.is_current(&state));
    let capture = Capture::intent(
        &mut state,
        Uuid::new_v4(),
        PlaybackIntent::Exit(ticket.ticket.channel_id),
    )
    .unwrap();
    state.domains.ui.state.channels.epoch = Uuid::new_v4();
    assert!(!capture.is_current(&state));
}

#[tokio::test]
async fn personal_bridge_full_wrapper_cannot_fall_through_finite_skip_or_observation()
 {
    let (mut state, ticket) = playing();
    let sample = engine::ChannelObservation {
        ticket: ticket.ticket.clone().into(),
        local_engine_generation: state
            .domains
            .player
            .state
            .playback_generation
            .get(),
        event_sequence: 8,
        position_ms: 299_000,
        duration_ms: Some(300_000),
        kind: engine::ChannelObservationKind::ConfirmedPosition,
    };
    let attempt = state.domains.player.state.playback_attempt;
    drop(super::super::next(&mut state));
    drop(super::super::command(
        &mut state,
        engine::ChannelCommand::Observation(sample),
    ));
    assert!(state.domains.ui.state.channels.commands.pending.is_none());
    assert!(state.domains.ui.state.channels.queued_commands.is_empty());
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
}

#[tokio::test]
async fn personal_bridge_queued_control_does_not_discard_accepted_checkpoint_revision()
 {
    let (mut state, ticket) = playing();
    let observation =
        ferrex_player_playback::update::confirmed_personal_channel_observation(
            &state.domains.player.state,
        )
        .unwrap();
    let checkpoint = Capture::engine(
        &mut state,
        Uuid::new_v4(),
        PersonalChannelCommand::Checkpoint { observation },
    )
    .unwrap();
    let _next = Capture::intent(
        &mut state,
        Uuid::new_v4(),
        PlaybackIntent::NextTurn(ticket.ticket.channel_id),
    )
    .unwrap();
    let mut mode = state.domains.ui.state.channels.mode.mode.clone();
    mode.revision += 1;
    let acknowledged = Acknowledged {
        response: PersonalChannelCommandResponse {
            mode: mode.clone(),
            session: None,
            directive: None,
            receipt: ChannelCommandReceipt {
                command_id: checkpoint.command_id,
                mode_revision: mode.revision,
                session_revision: Some(2),
                replayed: false,
                directive_current: true,
            },
        },
        directive: None,
        capture: checkpoint,
        current: true,
    };
    // This exercises the engine/application guard after Runtime admission;
    // receipt validation belongs to the concrete command port's checks.
    assert!(acknowledged.may_apply(&state));
    assert!(!acknowledged.capture.is_current(&state));
    let attempt = state.domains.player.state.playback_attempt;
    let (_, failure) = acknowledged.apply(&mut state, &mode, None);
    assert!(failure.is_none());
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert_eq!(retained_ticket(&state), Some(&ticket));
}

#[tokio::test]
async fn personal_bridge_uncertain_retry_preserves_request_and_late_receipt_cannot_load()
 {
    let client = ferrex_player_api::ApiClient::new("http://127.0.0.1:9".into());
    client
        .set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    let mut runtime = Runtime::new(client.personal_channel_api().unwrap());
    let (mut state, ticket) = playing();
    let context = Context {
        active_personal: Some(ticket.ticket.channel_id),
        device_id: state.domains.ui.state.channels.device_id,
        mode: state.domains.ui.state.channels.mode.mode.clone(),
        session_revision: Some(3),
        definition_revision: Some(1),
        active_ticket: Some(ticket.clone()),
        item_replay: false,
    };
    let capture = Capture::intent(
        &mut state,
        Uuid::new_v4(),
        PlaybackIntent::NextTurn(ticket.ticket.channel_id),
    )
    .unwrap();
    // The same guide button on a replay must advance one delivery
    // with the exact outgoing sample, never suspend the original turn again.
    let mut replay = Runtime::new(client.personal_channel_api().unwrap());
    capture
        .clone()
        .prepare(
            &mut replay,
            Context {
                item_replay: true,
                ..context.clone()
            },
        )
        .unwrap();
    assert!(
        matches!(replay.commands.pending.as_ref().map(|r| &r.command),
        Some(PersonalChannelCommand::NextItem { ticket: bound, observation: Some(sample) })
            if bound == &ticket && sample.position_ms == 42_000)
    );
    let pending = capture
        .clone()
        .prepare(&mut runtime, context.clone())
        .unwrap();
    let original = runtime.commands.pending.clone();
    assert!(
        matches!(original.as_ref().map(|r| &r.command), Some(PersonalChannelCommand::SkipTurn { observation: Some(sample), .. }) if sample.position_ms == 42_000)
    );
    state.domains.player.state.reset();
    assert!(!capture.is_current(&state));
    // Recapturing the same UUID must not give the original bytes a new fence.
    let recaptured = Capture::intent(
        &mut state,
        pending.command_id(),
        PlaybackIntent::NextTurn(ticket.ticket.channel_id),
    )
    .unwrap();
    assert!(recaptured.prepare(&mut runtime, context.clone()).is_err());
    for delivery in [PersonalDelivery::Uncertain, PersonalDelivery::Rejected] {
        assert!(pending.failed(
            &mut runtime,
            &Completion {
                command_id: pending.command_id(),
                result: Err(PersonalChannelError::protocol(delivery)),
            }
        ));
        assert_eq!(runtime.commands.pending, original);
    }
    assert!(!pending.failed(
        &mut runtime,
        &Completion {
            command_id: Uuid::new_v4(),
            result: Err(PersonalChannelError::unsupported()),
        }
    ));
    let mut mode = context.mode;
    mode.revision += 1;
    let response = PersonalChannelCommandResponse {
        mode: mode.clone(),
        session: None,
        directive: None,
        receipt: ChannelCommandReceipt {
            command_id: pending.command_id(),
            mode_revision: mode.revision,
            session_revision: Some(4),
            replayed: true,
            directive_current: false,
        },
    };
    let ack = pending
        .acknowledge(&mut runtime, &state, response, mode.revision)
        .unwrap()
        .unwrap();
    assert!(runtime.commands.pending.is_none());
    assert!(!ack.may_apply(&state));
    let attempt = state.domains.player.state.playback_attempt;
    let (_, failure) = ack.apply(&mut state, &mode, None);
    assert!(failure.is_none());
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert!(state.domains.player.state.identified_playback.is_none());
}

#[tokio::test]
async fn personal_bridge_cannot_start_over_finite_before_its_exit_is_acknowledged()
 {
    let (mut state, finite) = super::super::tests::playing();
    let before = state.domains.player.state.playback_attempt;
    assert!(
        Capture::intent(
            &mut state,
            Uuid::new_v4(),
            PlaybackIntent::Play(Uuid::new_v4())
        )
        .is_err()
    );
    assert_eq!(state.domains.player.state.playback_attempt, before);
    assert!(!state.domains.player.state.channel_suspended);
    let outgoing = super::super::outgoing_observation(&state).unwrap();
    assert_eq!(outgoing.ticket, finite);
    assert_eq!(outgoing.position_ms, 42_000);
}

#[tokio::test]
async fn personal_bridge_exit_omits_only_an_exact_acknowledged_checkpoint() {
    let (mut state, ticket) = playing();
    let id = Uuid::new_v4();
    let capture = Capture::intent(
        &mut state,
        id,
        PlaybackIntent::Exit(ticket.ticket.channel_id),
    )
    .unwrap();
    let original = capture.observation.clone().unwrap();
    assert_eq!(
        capture
            .clone()
            .omit_acknowledged_checkpoint(None)
            .observation
            .as_ref(),
        Some(&original)
    );
    let mut different = original.clone();
    different.event_sequence += 1;
    assert_eq!(
        capture
            .clone()
            .omit_acknowledged_checkpoint(Some(&different))
            .observation
            .as_ref(),
        Some(&original)
    );
    let confirmed = capture.omit_acknowledged_checkpoint(Some(&original));
    assert_eq!(confirmed.command_id, id);
    assert!(confirmed.observation.is_none());
    assert!(confirmed.is_current(&state));
    assert_eq!(confirmed.ticket.as_ref(), Some(&ticket));
}
