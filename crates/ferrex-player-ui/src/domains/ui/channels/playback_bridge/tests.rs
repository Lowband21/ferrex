//! Cross-layer control delivery with copied snapshots; no decoder or HTTP proof.
use super::*;
use crate::domains::{
    player::messages::PlayerMessage, ui::messages::UiMessage,
};
use ferrex_core::{
    application::channels::apply_channel_command, player_prelude::EpisodeID,
};
use ferrex_player_playback::{
    channel_mode::PlaybackContext,
    contract::{
        EventSequence, PlaybackCapabilities, PlaybackSnapshot, PlaybackState,
        PlaybackTarget, SessionGeneration,
    },
    update::confirmed_channel_observation,
};
use futures::StreamExt;
use std::time::Duration;

pub(super) fn playing() -> (State, ChannelPlaybackTicket) {
    let device = Uuid::new_v4();
    let channel = Uuid::new_v4();
    let mut sessions = vec![ChannelSession {
        id: Uuid::new_v4(),
        channel_id: channel,
        revision: 0,
        lineup: ChannelLineup {
            id: Uuid::new_v4(),
            definition_revision: 1,
            content_hash: "control-fixture".into(),
            entries: (0..2)
                .map(|index| {
                    let media = MediaID::Episode(EpisodeID::new_uuid());
                    ChannelEntry {
                        occurrence_id: Uuid::new_v4(),
                        media_id: media,
                        source_media_id: media,
                        title: format!("Episode {index}"),
                        duration_ms: Some(300_000),
                        resume_position_ms: 0,
                        locked: false,
                    }
                })
                .collect(),
        },
        cursor: 0,
        position_ms: 123_000,
        duration_ms: Some(300_000),
        status: ChannelSessionStatus::Paused,
        has_started: false,
        ticket: None,
        last_engine_generation: None,
        last_event_sequence: None,
    }];
    let mut mode = ChannelMode::default();
    let started = apply_channel_command(
        &mut mode,
        &mut sessions,
        &ChannelCommandRequest {
            command_id: Uuid::new_v4(),
            expected_mode_revision: 0,
            expected_session_revision: Some(0),
            expected_definition_revision: None,
            device_id: device,
            command: ChannelCommand::Start {
                channel_id: channel,
            },
        },
    )
    .unwrap();
    let ticket = started.response.directive.unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    state.domains.ui.state.channels.epoch = Uuid::new_v4();
    state.domains.ui.state.channels.server_url = Some(state.server_url.clone());
    state.domains.ui.state.channels.device_id = device;
    state.domains.ui.state.channels.mode.mode = mode;
    state.domains.ui.state.channels.mode.sessions = sessions;
    let player = &mut state.domains.player.state;
    player.playback_context =
        PlaybackContext::Channel(engine_ticket(ticket.clone()));
    player.current_media_id = Some(ticket.media_id);
    player.playback_generation = SessionGeneration::new(7);
    player.pending_resume_position = Some(123.0);
    player.last_valid_position = 123.0;
    // A copied backend sample exercises the reducer boundary without opening a backend.
    let mut snapshot = PlaybackSnapshot::new(
        player.playback_generation,
        PlaybackTarget::MPV_NATIVE_WINDOW,
        PlaybackCapabilities::default(),
    );
    snapshot.state = PlaybackState::Playing;
    snapshot.position = Duration::from_secs(42);
    snapshot.duration = Some(Duration::from_secs(300));
    snapshot.last_position_sequence = Some(EventSequence::new(9));
    snapshot.last_sequence = Some(EventSequence::new(10));
    player.external_mpv_snapshot = Some(snapshot);
    (state, ticket)
}

enum DurableControl {
    Pause,
    Next,
    Exit,
}

async fn captured_control(
    state: &mut State,
    control: DurableControl,
) -> Vec<ChannelsMessage> {
    // Explicit domain suspension still retires a channel ticket. Ordinary
    // player pause no longer does; the linked native-control test covers it.
    let task = match control {
        DurableControl::Pause => {
            let observation =
                confirmed_channel_observation(&state.domains.player.state);
            let PlaybackContext::Channel(ticket) =
                state.domains.player.state.playback_context.clone()
            else {
                panic!("channel source required")
            };
            pause_engine(state);
            Task::done(DomainMessage::Ui(
                ChannelsMessage::Engine(engine::ChannelCommand::Pause {
                    ticket,
                    observation,
                })
                .into(),
            ))
        }
        DurableControl::Next => {
            crate::domains::player::update::update_player(
                state,
                PlayerMessage::NextEpisode,
            )
            .task
        }
        DurableControl::Exit => {
            crate::domains::player::update::update_player(
                state,
                PlayerMessage::Stop,
            )
            .task
        }
    };
    assert!(state.domains.player.state.channel_suspended);
    assert!(
        confirmed_channel_observation(&state.domains.player.state).is_none(),
        "suspension must continue rejecting later backend reads"
    );
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    let mut messages = Vec::new();
    while let Some(action) = stream.next().await {
        let iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Channels(message),
        )) = action
        else {
            panic!("control must pass through the production channel bridge");
        };
        messages.push(message);
    }
    messages
}

#[tokio::test]
async fn player_next_preserves_personal_viewing_identity_and_sample_in_one_skip_turn()
 {
    let (mut state, _) = playing();
    let wire:serde_json::Value=serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ferrex-server/tests/fixtures/channels/personal-needs-attention.json"
    ))).unwrap();
    let mut session: PersonalChannelSessionV2 =
        serde_json::from_value(wire["data"]["session"]["session"].clone())
            .unwrap();
    session.status = PersonalSessionStatus::Playing;
    let current = session.ticket.clone().unwrap();
    let definition = PersonalChannelDefinitionV2 {
        id: session.channel_id,
        schema_version: 2,
        revision: session.definition_revision,
        title: "Evenings".into(),
        archived: false,
        source_order: SourceOrder::Ordered,
        turn_length: TurnLength::OneItem,
        sources: vec![],
        follow_role: None,
    };
    state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .retain_queue(definition, session);
    let player = &mut state.domains.player.state;
    player.playback_context =
        PlaybackContext::Channel(current.ticket.clone().into());
    player.current_media_id = Some(current.ticket.media_id);
    player.identified_playback = Some(
        engine::IdentifiedPlaybackBinding::PersonalChannel(current.clone()),
    );
    let events = captured_control(&mut state, DurableControl::Next).await;
    let [
        ChannelsMessage::PersonalPlayback(personal_playback::Message::Engine(
            PersonalChannelCommand::SkipTurn {
                ticket,
                observation: Some(sample),
            },
        )),
    ] = events.as_slice()
    else {
        panic!("expected one skip with the viewing binding")
    };
    assert_eq!(ticket, &current);
    assert_eq!(sample.ticket, current);
    assert_eq!(sample.position_ms, 42_000);
}

#[tokio::test]
async fn player_next_rejects_a_replaced_occurrence_and_repeat_presses_before_delivery()
 {
    for replaced in [true, false] {
        let (mut state, _) = playing();
        if replaced {
            state.domains.ui.state.channels.mode.sessions[0]
                .ticket
                .as_mut()
                .unwrap()
                .directive_id = Uuid::new_v4();
        } else {
            let first =
                captured_control(&mut state, DurableControl::Next).await;
            assert_eq!(first.len(), 1);
        }
        let task = crate::domains::player::update::update_player(
            &mut state,
            PlayerMessage::NextEpisode,
        )
        .task;
        assert!(iced_runtime::task::into_stream(task).is_none());
        assert_eq!(state.domains.player.state.channel_suspended, !replaced);
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
    }
}

#[tokio::test]
async fn controls_carry_observed_position_through_suspension_into_authoritative_transition()
 {
    for (message, expected) in [
        (DurableControl::Pause, "pause"),
        (DurableControl::Next, "next"),
        (DurableControl::Exit, "exit"),
    ] {
        let (mut state, ticket) = playing();
        let deliveries = captured_control(&mut state, message).await;
        assert_eq!(deliveries.len(), 1, "one captured control envelope");
        let mut authoritative = state.domains.ui.state.channels.mode.clone();
        for delivery in deliveries {
            drop(super::super::update(&mut state, delivery));
        }
        let mut requests = Vec::new();
        let mut observations = Vec::new();
        let mut directive = None;
        while let Some(request) =
            state.domains.ui.state.channels.commands.pending.clone()
        {
            assert!(requests.len() < 2, "bounded control receipt chain");
            let transition = apply_channel_command(
                &mut authoritative.mode,
                &mut authoritative.sessions,
                &request,
            )
            .unwrap();
            if let Some(observation) = transition.watch_observation {
                observations.push(observation);
            }
            directive = transition.response.directive.clone();
            drop(super::super::update(
                &mut state,
                ChannelsMessage::CommandCompleted(
                    request.command_id,
                    Ok(transition.response),
                ),
            ));
            requests.push(request);
        }
        assert_eq!(
            observations.len(),
            1,
            "only the completed sample produces a watch effect"
        );
        let observed = observations.pop().unwrap();
        assert_eq!(observed.ticket, ticket);
        assert_eq!(
            observed.position_ms, 42_000,
            "requested 123-second resume hint must never be checkpointed"
        );
        assert_eq!(observed.local_engine_generation, 7);
        assert_eq!(observed.event_sequence, 9);
        if expected == "next" {
            assert_eq!(requests.len(), 2);
            assert!(matches!(
                requests[0].command,
                ChannelCommand::Checkpoint { .. }
            ));
        } else {
            assert_eq!(requests.len(), 1);
        }
        let request = requests.last().unwrap();
        let channels = &state.domains.ui.state.channels;
        let session = &channels.mode.sessions[0];
        match expected {
            "pause" => {
                assert!(matches!(
                    request.command,
                    ChannelCommand::Pause { .. }
                ));
                assert_eq!(session.status, ChannelSessionStatus::Paused);
                assert_eq!(session.position_ms, 42_000);
            }
            "next" => {
                assert!(matches!(
                    request.command,
                    ChannelCommand::Advance { .. }
                ));
                assert_eq!(session.cursor, 1);
                assert_ne!(
                    directive.unwrap().occurrence_id,
                    ticket.occurrence_id
                );
            }
            "exit" => {
                assert!(matches!(request.command, ChannelCommand::Exit { .. }));
                assert_eq!(session.status, ChannelSessionStatus::Paused);
                assert_eq!(session.position_ms, 42_000);
                assert!(channels.mode.mode.active_channel_id.is_none());
            }
            _ => unreachable!(),
        }
    }
}

#[tokio::test]
async fn captured_controls_cannot_escape_ticket_or_observation_fences() {
    let (mut state, _) = playing();
    let delivery = captured_control(&mut state, DurableControl::Pause).await;
    state.domains.ui.state.channels.mode.mode.active_channel_id =
        Some(Uuid::new_v4());
    for message in delivery {
        drop(super::super::update(&mut state, message));
    }
    assert!(state.domains.ui.state.channels.commands.pending.is_none());

    for change_context in [false, true] {
        let (mut state, _) = playing();
        let delivery =
            captured_control(&mut state, DurableControl::Pause).await;
        if change_context {
            state.domains.player.state.playback_context =
                PlaybackContext::Ordinary;
        } else {
            state.domains.player.state.playback_generation =
                SessionGeneration::new(8);
        }
        for message in delivery {
            drop(super::super::update(&mut state, message));
        }
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
    }
    let (mut state, _) = playing();
    let sample =
        confirmed_channel_observation(&state.domains.player.state).unwrap();
    state.domains.player.state.playback_generation = SessionGeneration::new(8);
    drop(command(
        &mut state,
        engine::ChannelCommand::Observation(sample),
    ));
    assert!(
        state.domains.ui.state.channels.commands.pending.is_none(),
        "old standalone checkpoint also rejected"
    );

    for malformed_kind in [false, true] {
        let (mut state, ticket) = playing();
        let mut sample =
            confirmed_channel_observation(&state.domains.player.state).unwrap();
        if malformed_kind {
            sample.kind = engine::ChannelObservationKind::Eof;
        } else {
            sample.ticket.occurrence_id = Uuid::new_v4();
        }
        drop(command(
            &mut state,
            engine::ChannelCommand::Pause {
                ticket: engine_ticket(ticket),
                observation: Some(sample),
            },
        ));
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
    }

    let (mut state, _) = playing();
    state.domains.player.state.external_mpv_snapshot = None;
    let delivery = captured_control(&mut state, DurableControl::Pause).await;
    for message in delivery {
        drop(super::super::update(&mut state, message));
    }
    assert!(state.domains.ui.state.channels.commands.pending.is_none());
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .error
            .as_ref()
            .unwrap()
            .contains("confirmed player position")
    );
}

#[tokio::test]
async fn guide_next_preserves_observed_checkpoint_before_authoritative_skip() {
    let (mut state, ticket) = playing();
    let mut authority = state.domains.ui.state.channels.mode.clone();
    drop(super::super::update(&mut state, ChannelsMessage::Next));
    assert!(state.domains.player.state.channel_suspended);
    let checkpoint = state
        .domains
        .ui
        .state
        .channels
        .commands
        .pending
        .clone()
        .unwrap();
    assert!(matches!(
        checkpoint.command,
        ChannelCommand::Checkpoint { .. }
    ));
    let transition = apply_channel_command(
        &mut authority.mode,
        &mut authority.sessions,
        &checkpoint,
    )
    .unwrap();
    assert_eq!(transition.watch_observation.unwrap().position_ms, 42_000);
    drop(super::super::update(
        &mut state,
        ChannelsMessage::CommandCompleted(
            checkpoint.command_id,
            Ok(transition.response),
        ),
    ));
    let skip = state
        .domains
        .ui
        .state
        .channels
        .commands
        .pending
        .clone()
        .unwrap();
    assert!(
        matches!(&skip.command, ChannelCommand::Advance { ticket: actual, observation: Some(sample), .. } if actual == &ticket && sample.position_ms == 42_000)
    );
    let transition = apply_channel_command(
        &mut authority.mode,
        &mut authority.sessions,
        &skip,
    )
    .unwrap();
    assert!(
        transition.watch_observation.is_none(),
        "Skip cannot fabricate another watch effect"
    );
    assert_eq!(authority.sessions[0].cursor, 1);
}

#[tokio::test]
async fn queued_control_rechecks_local_generation_without_changing_submitted_request()
 {
    let (mut state, _) = playing();
    let mut authority = state.domains.ui.state.channels.mode.clone();
    let mut prior =
        confirmed_channel_observation(&state.domains.player.state).unwrap();
    prior.event_sequence = 8;
    prior.position_ms = 41_000;
    drop(command(
        &mut state,
        engine::ChannelCommand::Observation(prior),
    ));
    let submitted = state
        .domains
        .ui
        .state
        .channels
        .commands
        .pending
        .clone()
        .unwrap();
    for message in captured_control(&mut state, DurableControl::Pause).await {
        drop(super::super::update(&mut state, message));
    }
    assert_eq!(state.domains.ui.state.channels.queued_commands.len(), 1);
    let channel_id = authority.sessions[0].channel_id;
    state
        .domains
        .ui
        .state
        .channels
        .queued_commands
        .push_back(ChannelCommand::Resume { channel_id });
    state.domains.player.state.playback_generation = SessionGeneration::new(8);
    assert_eq!(
        state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .as_ref()
            .unwrap(),
        &submitted,
        "already submitted retry payload remains immutable"
    );
    let accepted = apply_channel_command(
        &mut authority.mode,
        &mut authority.sessions,
        &submitted,
    )
    .unwrap();
    drop(super::super::update(
        &mut state,
        ChannelsMessage::CommandCompleted(
            submitted.command_id,
            Ok(accepted.response),
        ),
    ));
    assert!(
        matches!(&state.domains.ui.state.channels.commands.pending.as_ref().unwrap().command,
        ChannelCommand::Resume { channel_id: actual } if *actual == channel_id),
        "discarding a stale head must not strand the later valid control"
    );
    assert!(state.domains.ui.state.channels.queued_commands.is_empty());
    assert_eq!(authority.sessions[0].position_ms, 41_000);
    assert_eq!(authority.sessions[0].status, ChannelSessionStatus::Playing);
}

#[tokio::test]
async fn accepted_exhaustion_retires_only_its_local_decoder_and_preserves_guide_controls()
 {
    for change in [
        "none",
        "ordinary",
        "channel",
        "generation",
        "stale_response",
        "browse",
    ] {
        let (mut state, _) = playing();
        state.domains.ui.state.view = ViewState::Player;
        state.domains.ui.state.channels.mode.sessions[0]
            .lineup
            .entries
            .truncate(1);
        let mut authority = state.domains.ui.state.channels.mode.clone();
        let mut eof =
            confirmed_channel_observation(&state.domains.player.state).unwrap();
        eof.kind = engine::ChannelObservationKind::Eof;
        eof.position_ms = 300_000;
        drop(command(
            &mut state,
            engine::ChannelCommand::Observation(eof),
        ));
        let request = state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .clone()
            .unwrap();
        let transition = apply_channel_command(
            &mut authority.mode,
            &mut authority.sessions,
            &request,
        )
        .unwrap();
        assert_eq!(transition.watch_observation.unwrap().position_ms, 300_000);
        assert!(transition.response.directive.is_none());
        let media = state.domains.player.state.current_media_id;
        match change {
            "ordinary" => {
                state.domains.player.state.playback_context =
                    PlaybackContext::Ordinary
            }
            "channel" => {
                if let PlaybackContext::Channel(ticket) =
                    &mut state.domains.player.state.playback_context
                {
                    ticket.directive_id = Uuid::new_v4();
                }
            }
            "generation" => {
                state.domains.player.state.playback_generation =
                    SessionGeneration::new(8)
            }
            "stale_response" => {
                state.domains.ui.state.channels.mode.mode.revision =
                    transition.response.mode.revision + 1
            }
            "browse" => state.domains.ui.state.view = ViewState::Library,
            _ => {}
        }
        let result = super::super::update(
            &mut state,
            ChannelsMessage::CommandCompleted(
                request.command_id,
                Ok(transition.response),
            ),
        );
        if change == "none" || change == "browse" {
            assert!(matches!(
                state.domains.player.state.playback_context,
                PlaybackContext::Ordinary
            ));
            assert!(state.domains.player.state.current_media_id.is_none());
            assert!(result.events.iter().any(|e| matches!(
                e,
                crate::common::messages::CrossDomainEvent::PlaybackExited
            )));
            assert!(state.domains.ui.state.channels.commands.pending.is_none());
            if change == "none" {
                assert!(matches!(
                    state.domains.ui.state.view,
                    ViewState::Channels
                ));
                assert_eq!(
                    state.domains.ui.state.channels.selected,
                    authority.mode.active_channel_id
                );
                drop(super::super::update(&mut state, ChannelsMessage::Exit));
                let exit = state
                    .domains
                    .ui
                    .state
                    .channels
                    .commands
                    .pending
                    .clone()
                    .unwrap();
                assert!(matches!(
                    exit.command,
                    ChannelCommand::Exit { observation: None }
                ));
                let exited = apply_channel_command(
                    &mut authority.mode,
                    &mut authority.sessions,
                    &exit,
                )
                .unwrap();
                assert!(exited.watch_observation.is_none());
                assert!(authority.mode.active_channel_id.is_none());
            } else {
                assert!(
                    matches!(state.domains.ui.state.view, ViewState::Library),
                    "terminal receipt must not steal browsing"
                );
            }
        } else {
            assert_eq!(
                state.domains.player.state.current_media_id, media,
                "late terminal receipt cannot retire newer playback"
            );
            assert!(matches!(state.domains.ui.state.view, ViewState::Player));
            assert!(result.events.is_empty());
        }
    }
}

#[tokio::test]
async fn guide_next_after_acknowledged_pause_starts_next_without_reobserving_outgoing()
 {
    let (mut state, _) = playing();
    let mut authority = state.domains.ui.state.channels.mode.clone();
    for delivery in captured_control(&mut state, DurableControl::Pause).await {
        drop(super::super::update(&mut state, delivery));
    }
    let pause = state
        .domains
        .ui
        .state
        .channels
        .commands
        .pending
        .clone()
        .unwrap();
    let paused = apply_channel_command(
        &mut authority.mode,
        &mut authority.sessions,
        &pause,
    )
    .unwrap();
    assert_eq!(paused.watch_observation.unwrap().position_ms, 42_000);
    drop(super::super::update(
        &mut state,
        ChannelsMessage::CommandCompleted(
            pause.command_id,
            Ok(paused.response),
        ),
    ));
    drop(super::super::update(&mut state, ChannelsMessage::Next));
    let next = state
        .domains
        .ui
        .state
        .channels
        .commands
        .pending
        .clone()
        .unwrap();
    assert!(matches!(
        next.command,
        ChannelCommand::Advance {
            reason: ChannelAdvanceReason::UserSkip,
            observation: None,
            ..
        }
    ));
    assert!(state.domains.ui.state.channels.queued_commands.is_empty());
    let advanced = apply_channel_command(
        &mut authority.mode,
        &mut authority.sessions,
        &next,
    )
    .unwrap();
    assert!(advanced.watch_observation.is_none());
    assert_eq!(authority.sessions[0].status, ChannelSessionStatus::Playing);
    assert_eq!(authority.sessions[0].cursor, 1);
    assert_eq!(
        advanced.response.directive.unwrap().media_id,
        authority.sessions[0].lineup.entries[1].media_id
    );
}

#[tokio::test]
async fn accepted_stop_returns_to_guide_but_late_stop_cannot_close_new_playback()
 {
    for change in [
        "none",
        "ordinary",
        "channel",
        "generation",
        "stale_response",
        "browse",
    ] {
        let (mut state, _) = playing();
        state.domains.ui.state.view = ViewState::Player;
        let mut authority = state.domains.ui.state.channels.mode.clone();
        for delivery in captured_control(&mut state, DurableControl::Exit).await
        {
            drop(super::super::update(&mut state, delivery));
        }
        let request = state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .clone()
            .unwrap();
        let transition = apply_channel_command(
            &mut authority.mode,
            &mut authority.sessions,
            &request,
        )
        .unwrap();
        assert_eq!(transition.watch_observation.unwrap().position_ms, 42_000);
        assert!(transition.response.mode.active_channel_id.is_none());
        let media = state.domains.player.state.current_media_id;
        match change {
            "ordinary" => {
                state.domains.player.state.playback_context =
                    PlaybackContext::Ordinary
            }
            "channel" => {
                if let PlaybackContext::Channel(ticket) =
                    &mut state.domains.player.state.playback_context
                {
                    ticket.directive_id = Uuid::new_v4();
                }
            }
            "generation" => {
                state.domains.player.state.playback_generation =
                    SessionGeneration::new(8)
            }
            "stale_response" => {
                state.domains.ui.state.channels.mode.mode.revision =
                    transition.response.mode.revision + 1
            }
            "browse" => state.domains.ui.state.view = ViewState::Library,
            _ => {}
        }
        let result = super::super::update(
            &mut state,
            ChannelsMessage::CommandCompleted(
                request.command_id,
                Ok(transition.response),
            ),
        );
        if change == "none" || change == "browse" {
            assert!(state.domains.player.state.current_media_id.is_none());
            assert!(matches!(
                state.domains.player.state.playback_context,
                PlaybackContext::Ordinary
            ));
            assert!(result.events.iter().any(|e| matches!(
                e,
                crate::common::messages::CrossDomainEvent::PlaybackExited
            )));
            assert!(if change == "none" {
                matches!(state.domains.ui.state.view, ViewState::Channels)
            } else {
                matches!(state.domains.ui.state.view, ViewState::Library)
            });
        } else {
            assert_eq!(state.domains.player.state.current_media_id, media);
            assert!(matches!(state.domains.ui.state.view, ViewState::Player));
            assert!(result.events.is_empty());
        }
    }
}
