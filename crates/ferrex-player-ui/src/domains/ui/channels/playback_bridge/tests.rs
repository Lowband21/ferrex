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
    Previous,
    Turn(Uuid),
    Finish(Uuid),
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
        DurableControl::Previous => {
            crate::domains::player::update::update_player(
                state,
                PlayerMessage::PreviousEpisode,
            )
            .task
        }
        DurableControl::Finish(token) => {
            crate::domains::player::update::update_player(
                state,
                PlayerMessage::FinishLineup(token),
            )
            .task
        }
        DurableControl::Turn(id) => {
            crate::domains::player::update::update_player(
                state,
                PlayerMessage::SkipChannelTurn(id),
            )
            .task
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

fn personal_turn() -> (State, PersonalChannelPlaybackTicket) {
    let (mut state, _) = playing();
    let wire:serde_json::Value=serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ferrex-server/tests/fixtures/channels/personal-needs-attention.json"
    ))).unwrap();
    let mut session: PersonalChannelSessionV2 =
        serde_json::from_value(wire["data"]["session"]["session"].clone())
            .unwrap();
    session.status = PersonalSessionStatus::Playing;
    let items = &mut session.current_turn.as_mut().unwrap().items;
    items[1].notice = None;
    session.previous_item = Some(items[0].clone());
    session.next_item = Some(items[2].clone());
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
    (state, current)
}

#[tokio::test]
async fn player_next_preserves_personal_viewing_identity_and_sample_in_one_skip_turn()
 {
    let (mut state, current) = personal_turn();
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
async fn a_notice_on_either_copy_hides_the_same_delivery_in_guide_and_player() {
    use crate::domains::ui::channels::authoring::personal::commands;
    for adjacent in [false, true] {
        let (mut state, ticket) = personal_turn();
        let channels = &mut state.domains.ui.state.channels;
        channels.personal.item_navigation = true;
        let id = ticket.ticket.channel_id;
        let mut session = channels.personal_playback.session(id).unwrap();
        let definition = channels.personal_playback.definition(id).unwrap();
        let withdrawn = ChannelItemNotice {
            code: "unavailable".into(),
            message: "Access changed".into(),
        };
        if adjacent {
            session.previous_item.as_mut().unwrap().notice =
                Some(withdrawn.clone());
            session.next_item.as_mut().unwrap().notice = Some(withdrawn);
        } else {
            let items = &mut session.current_turn.as_mut().unwrap().items;
            items[0].notice = Some(withdrawn.clone());
            items[2].notice = Some(withdrawn);
        }
        // The same identity can also be duplicated in the directory snapshot.
        let mut facts = crate::domains::ui::channels::authoring::personal::guide::Facts::default();
        facts.personal(&session, true);
        assert!(facts.title.is_some());
        let mut directory = session.clone();
        let mut duplicate =
            directory.current_turn.as_ref().unwrap().items[1].clone();
        duplicate.notice = Some(ChannelItemNotice {
            code: "unavailable".into(),
            message: "No access".into(),
        });
        directory.next_item = Some(duplicate);
        facts.personal(&directory, true);
        assert!(facts.title.is_none() && facts.duration.is_none());
        assert_eq!(facts.position, 0);
        assert_eq!(facts.note, Some("Needs attention"));
        let board =
            commands::board(&definition, Some(&session), &Default::default())
                .unwrap();
        let items = board.current.unwrap().items;
        assert!(items[1].occurrence_id.is_some());
        for i in [0, 2] {
            assert!(
                items[i].occurrence_id.is_none()
                    && items[i].duration_ms.is_none()
            );
            assert_eq!(items[i].title, "Unavailable programme");
        }
        channels.personal_playback.retain_queue(definition, session);
        crate::domains::player::queue::refresh(&mut state);
        let player = &state.domains.player.state;
        let queue = player.queue.as_ref().unwrap();
        assert!(queue.facts.previous.is_none());
        assert!(
            queue
                .facts
                .up_next
                .as_ref()
                .is_some_and(|item| item.media_id.is_none())
        );
        assert!(player.queue_items[1].media_id.is_some());
        for i in [0, 2] {
            assert!(player.queue_items[i].media_id.is_none());
        }
        state.domains.ui.state.channels.error =
            Some("Playback interrupted".into());
        let mut recovery = iced_test::Simulator::new(with_player_recovery(
            &state,
            text("Background").into(),
        ));
        assert!(recovery.find("Up next · Unavailable programme").is_ok());
        assert!(recovery.find("Up next · Episode 3").is_err());
        drop(recovery);
        directory.current_turn.as_mut().unwrap().items[1].title =
            "Previously visible".into();
        directory.position_ms = 34_000;
        let channels = &mut state.domains.ui.state.channels;
        let definition = channels.personal_playback.definition(id).unwrap();
        channels
            .personal_playback
            .retain_queue(definition, directory);
        let mut recovery = iced_test::Simulator::new(with_player_recovery(
            &state,
            text("Background").into(),
        ));
        assert!(recovery.find("Previously visible · Saved at 0:34").is_err());
        assert!(recovery.find("Previously visible").is_err());
    }
}

#[tokio::test]
async fn a_last_title_can_be_deferred_until_replaying_the_same_programme() {
    use crate::domains::ui::channels::authoring::personal::commands;
    for (replaying, next) in [(false, false), (true, true), (true, false)] {
        let (mut state, ticket) = personal_turn();
        let channels = &mut state.domains.ui.state.channels;
        channels.personal.item_navigation = true;
        let channel = ticket.ticket.channel_id;
        let mut session = channels.personal_playback.session(channel).unwrap();
        let definition =
            channels.personal_playback.definition(channel).unwrap();
        let turn = session.current_turn.as_mut().unwrap();
        turn.items = vec![turn.items[usize::from(session.item_index)].clone()];
        session.item_index = 0;
        session.item_replay = replaying;
        if !next {
            session.next_item = None;
        }
        let item = &turn.items[0];
        channels.mode.mode.active_channel_id = Some(channel);
        session.future.turns = vec![ForecastTurn {
            preview_turn_key: "expired".into(),
            source_id: turn.source_id,
            progress_policy: turn.progress_policy,
            items: vec![ForecastItem {
                media_id: item.media_id,
                canonical_media_key: item.canonical_media_key,
                title: "Withdrawn prediction".into(),
                duration_ms: None,
                resume_position_ms: 0,
            }],
            partial: false,
        }];
        session.future.stale = !replaying;
        session.future.refresh_after_ms = 0;
        session.future.evaluated_at += 1;
        let board =
            commands::board(&definition, Some(&session), &Default::default())
                .unwrap();
        assert_eq!(board.replaying, replaying);
        assert!(board.future.is_stale());
        let actual = board.current.unwrap().items;
        assert_eq!(actual.len(), if next { 2 } else { 1 });
        let successor =
            session.next_item.as_ref().map(|item| item.occurrence_id);
        assert_eq!(
            actual.get(1).and_then(|item| item.occurrence_id),
            successor
        );
        channels.personal_playback.retain_queue(definition, session);
        crate::domains::player::queue::refresh(&mut state);
        let player = &state.domains.player.state;
        let queue = player.queue.as_ref().unwrap();
        assert!(queue.can_next);
        assert_eq!(
            queue.facts.up_next.as_ref().map(|i| i.key.clone()),
            successor.map(|id| id.to_string())
        );
        assert_eq!(player.skip_turn_id().is_some(), !replaying);
        state.domains.ui.state.channels.error =
            Some("Playback interrupted".into());
        let mut recovery = iced_test::Simulator::new(with_player_recovery(
            &state,
            text("Background").into(),
        ));
        assert_eq!(recovery.find("Up next · Episode 3").is_ok(), next);
        assert!(
            recovery
                .find("Next turn preview · Withdrawn prediction")
                .is_err()
        );
        assert_eq!(recovery.find("Next turn").is_ok(), !replaying);
        assert_eq!(recovery.find("Next title").is_ok(), replaying);
    }
}

#[tokio::test]
async fn item_controls_use_the_committed_turn_and_the_exact_personal_viewing() {
    for action in ["next", "previous", "turn"] {
        let (mut state, current) = personal_turn();
        state.domains.ui.state.channels.personal.item_navigation = true;
        crate::domains::player::queue::refresh(&mut state);
        let player = &state.domains.player.state;
        let queue = player.queue.as_ref().unwrap();
        assert!(
            queue.can_previous
                && queue.can_next
                && !queue.facts.channel_next_turn
        );
        let id = player.skip_turn_id().unwrap();
        let stale = crate::domains::player::update::update_player(
            &mut state,
            PlayerMessage::SkipChannelTurn(Uuid::new_v4()),
        );
        assert!(iced_runtime::task::into_stream(stale.task).is_none());
        assert!(!state.domains.player.state.channel_suspended);
        let message = match action {
            "next" => DurableControl::Next,
            "previous" => DurableControl::Previous,
            _ => DurableControl::Turn(id),
        };
        let events = captured_control(&mut state, message).await;
        let [
            ChannelsMessage::PersonalPlayback(
                personal_playback::Message::Engine(command),
            ),
        ] = events.as_slice()
        else {
            panic!("Expected one action with its viewing binding")
        };
        let (ticket, sample) = match (action, command) {
            (
                "next",
                PersonalChannelCommand::NextItem {
                    ticket,
                    observation: Some(sample),
                },
            )
            | (
                "previous",
                PersonalChannelCommand::PreviousItem {
                    ticket,
                    observation: Some(sample),
                },
            )
            | (
                "turn",
                PersonalChannelCommand::SkipTurn {
                    ticket,
                    observation: Some(sample),
                },
            ) => (ticket, sample),
            _ => panic!("Incorrect action for {action}"),
        };
        assert_eq!(ticket, &current);
        assert_eq!(sample.ticket, current);
        assert_eq!(sample.position_ms, 42_000);
        let capture = personal::Capture::engine(
            &mut state,
            Uuid::new_v4(),
            command.clone(),
        )
        .unwrap();
        assert!(capture.is_current(&state));
    }
}

#[tokio::test]
async fn previous_replays_the_actual_lineup_occurrence_with_no_series_handoff()
{
    let (mut state, original) = playing();
    state.domains.ui.state.channels.personal.item_navigation = true;
    let mut authority = state.domains.ui.state.channels.mode.clone();
    let denied = crate::domains::player::update::update_player(
        &mut state,
        PlayerMessage::PreviousEpisode,
    );
    assert!(iced_runtime::task::into_stream(denied.task).is_none());
    assert!(!state.domains.player.state.channel_suspended);
    let mut active = original.clone();
    for (forward, cursor) in [(true, 1), (false, 0)] {
        let control = if forward {
            DurableControl::Next
        } else {
            DurableControl::Previous
        };
        let events = captured_control(&mut state, control).await;
        assert_eq!(events.len(), 1);
        for event in events {
            drop(super::super::update(&mut state, event));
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
        let (ticket, sample) = match (&request.command, forward) {
            (
                ChannelCommand::NextItem {
                    ticket,
                    observation: Some(sample),
                },
                true,
            )
            | (
                ChannelCommand::PreviousItem {
                    ticket,
                    observation: Some(sample),
                },
                false,
            ) => (ticket, sample),
            _ => panic!("A deliberate step never reports completion"),
        };
        assert_eq!(*ticket, active);
        assert_eq!(sample.position_ms, 42_000);
        let transition = apply_channel_command(
            &mut authority.mode,
            &mut authority.sessions,
            &request,
        )
        .unwrap();
        let target = transition.response.directive.clone().unwrap();
        drop(super::super::update(
            &mut state,
            ChannelsMessage::CommandCompleted(
                request.command_id,
                Ok(transition.response),
            ),
        ));
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        let session = &state.domains.ui.state.channels.mode.sessions[0];
        assert_eq!(session.cursor, cursor);
        assert_eq!(session.ticket.as_ref(), Some(&target));
        if !forward {
            assert_eq!(target.media_id, original.media_id);
            assert_ne!(target.occurrence_id, original.occurrence_id);
            assert_eq!(target.resume_position_ms, 0);
        }
        let player = &mut state.domains.player.state;
        player.channel_suspended = false;
        player.playback_context =
            PlaybackContext::Channel(engine_ticket(target.clone()));
        player.current_media_id = Some(target.media_id);
        active = target;
    }
}

#[tokio::test]
async fn finishing_the_last_title_needs_the_current_question_and_never_credits_eof()
 {
    use crate::domains::player::update::update_player;
    let (mut state, ticket) = playing();
    state.domains.ui.state.channels.personal.item_navigation = true;
    state.domains.ui.state.channels.mode.sessions[0]
        .lineup
        .entries
        .truncate(1);
    let mut saved = state.domains.ui.state.channels.mode.clone();
    let ask = PlayerMessage::ReviewLineupEnd(ticket.directive_id);
    drop(update_player(&mut state, PlayerMessage::ToggleQueue));
    drop(update_player(&mut state, ask.clone()));
    let first = state.domains.player.state.reviewing_lineup_end().unwrap();
    drop(update_player(
        &mut state,
        PlayerMessage::CancelLineupEnd(first),
    ));
    drop(update_player(&mut state, ask));
    let prompt = state.domains.player.state.reviewing_lineup_end().unwrap();
    assert_ne!(prompt, first);
    for ignored in [
        PlayerMessage::FinishLineup(first),
        PlayerMessage::NextEpisode,
    ] {
        let denied = update_player(&mut state, ignored);
        assert!(iced_runtime::task::into_stream(denied.task).is_none());
        assert!(!state.domains.player.state.channel_suspended);
    }
    assert!(state.domains.ui.state.channels.commands.pending.is_none());
    let deliveries =
        captured_control(&mut state, DurableControl::Finish(prompt)).await;
    assert!(state.domains.player.state.reviewing_lineup_end().is_none());
    assert_eq!(deliveries.len(), 1);
    for delivery in deliveries {
        drop(super::super::update(&mut state, delivery));
    }
    for checkpoint in [true, false] {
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
            &mut saved.mode,
            &mut saved.sessions,
            &request,
        )
        .unwrap();
        if checkpoint {
            assert_eq!(
                transition.watch_observation.unwrap().position_ms,
                42_000
            );
        } else {
            assert!(matches!(
                request.command,
                ChannelCommand::Advance {
                    reason: ChannelAdvanceReason::UserSkip,
                    ..
                }
            ));
            assert!(
                transition.watch_observation.is_none()
                    && transition.response.directive.is_none()
            );
        }
        drop(super::super::update(
            &mut state,
            ChannelsMessage::CommandCompleted(
                request.command_id,
                Ok(transition.response),
            ),
        ));
    }
    assert_eq!(saved.sessions[0].status, ChannelSessionStatus::Exhausted);
    assert!(state.domains.ui.state.channels.commands.pending.is_none());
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
async fn progress_writes_keep_the_current_prompt_and_serialize_a_confirmed_skip()
 {
    use crate::domains::player::{queue, update::update_player};
    let (mut state, ticket) = playing();
    state.domains.ui.state.channels.mode.sessions[0]
        .lineup
        .entries
        .truncate(1);
    let mut authority = state.domains.ui.state.channels.mode.clone();
    drop(update_player(&mut state, PlayerMessage::ToggleQueue));
    drop(update_player(
        &mut state,
        PlayerMessage::ReviewLineupEnd(ticket.directive_id),
    ));
    let prompt = state.domains.player.state.reviewing_lineup_end().unwrap();
    let mut prior =
        confirmed_channel_observation(&state.domains.player.state).unwrap();
    prior.event_sequence = 8;
    prior.position_ms = 41_000;
    drop(command(
        &mut state,
        engine::ChannelCommand::Observation(prior),
    ));
    let original = state
        .domains
        .ui
        .state
        .channels
        .commands
        .pending
        .clone()
        .unwrap();
    queue::refresh(&mut state);
    assert_eq!(
        state.domains.player.state.reviewing_lineup_end(),
        Some(prompt)
    );
    let deliveries =
        captured_control(&mut state, DurableControl::Finish(prompt)).await;
    assert_eq!(deliveries.len(), 1);
    for message in deliveries {
        drop(super::super::update(&mut state, message));
    }
    assert_eq!(
        state.domains.ui.state.channels.commands.pending.as_ref(),
        Some(&original)
    );
    assert!(!super::super::remote_playback::queue_can_next(&state));
    for position in [Some(41_000), Some(42_000), None] {
        let request = state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .clone()
            .unwrap();
        let accepted = apply_channel_command(
            &mut authority.mode,
            &mut authority.sessions,
            &request,
        )
        .unwrap();
        assert_eq!(
            accepted.watch_observation.map(|sample| sample.position_ms),
            position
        );
        if position.is_none() {
            assert!(matches!(
                request.command,
                ChannelCommand::Advance {
                    reason: ChannelAdvanceReason::UserSkip,
                    ..
                }
            ));
        }
        drop(super::super::update(
            &mut state,
            ChannelsMessage::CommandCompleted(
                request.command_id,
                Ok(accepted.response),
            ),
        ));
    }
    assert_eq!(
        authority.sessions[0].status,
        ChannelSessionStatus::Exhausted
    );
    assert!(state.domains.ui.state.channels.queued_commands.is_empty());
}

#[tokio::test]
async fn personal_progress_does_not_hide_turn_controls_or_admit_a_second_command()
 {
    let (mut state, ticket) = personal_turn();
    state.domains.ui.state.channels.personal.item_navigation = true;
    let observation =
        ferrex_player_playback::update::confirmed_personal_channel_observation(
            &state.domains.player.state,
        )
        .unwrap();
    drop(personal_playback::update(
        &mut state,
        personal_playback::Message::Engine(
            PersonalChannelCommand::Checkpoint { observation },
        ),
    ));
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .personal_playback
            .is_sending()
    );
    crate::domains::player::queue::refresh(&mut state);
    let id = state.domains.player.state.skip_turn_id().unwrap();
    let events = captured_control(&mut state, DurableControl::Turn(id)).await;
    assert!(
        matches!(events.as_slice(),[ChannelsMessage::PersonalPlayback(
        personal_playback::Message::Engine(PersonalChannelCommand::SkipTurn{ticket:active,..})
    )] if active==&ticket)
    );
    assert!(!super::super::remote_playback::queue_can_next(&state));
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
