//! Accepted personal receipts through the retained bridge and shared root queue.
//! No HTTP dispatch, renderer, media engine, or live channel is used.
use super::*;
use crate::domains::ui::{
    playback_ui::{Point, origin},
    windows::WindowKind,
};
use ferrex_core::player_prelude::AuthToken;
use ferrex_model::channels::{
    CanonicalProvider, ChannelProgressPolicy, ChannelViewingBinding,
};
use ferrex_player_api::{
    ApiClient, services::api::ApiService, testing::TestApiService,
};
use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
use ferrex_player_playback::{
    channel_mode::{IdentifiedPlaybackBinding, PlaybackContext},
    contract::{
        EventSequence, PlaybackCapabilities, PlaybackSnapshot, PlaybackState,
        PlaybackTarget, SessionGeneration,
    },
};
use futures::StreamExt;
use std::{sync::Arc, time::Duration};

fn task_message(state: &State, mut message: DomainMessage) -> DomainMessage {
    loop {
        message = match message {
            DomainMessage::ContentScoped { authority, message } => {
                assert!(authority.is_current(state));
                *message
            }
            DomainMessage::Ui(UiMessage::Channels(
                ChannelsMessage::Scoped(epoch, message),
            )) => {
                assert_eq!(epoch, state.domains.ui.state.channels.epoch);
                DomainMessage::Ui(UiMessage::Channels(*message))
            }
            other => return other,
        }
    }
}
#[derive(Clone, Copy, Debug)]
enum Case {
    Exit,
    ReplayExit,
    ForeignReplay,
    MismatchedReplay,
    Continuation,
    StaleAttempt,
    StaleAuthority,
    Pause,
}

async fn pending(case: Case) -> (State, bridge::Completion, Uuid) {
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    state.api_service = api;
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user: user.clone(),
        mode: AuthenticationMode::Online,
    };
    crate::connection::testing::bind(&mut state);
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    // Channels entry binds the authority epoch before capturing an origin.
    drop(super::super::personal_root::synchronize(&mut state));
    let channel = Uuid::new_v4();
    crate::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, ViewState::Channels],
    );
    let ui = &mut state.domains.ui.state;
    ui.channels.personal.authority = Some(personal::model::Authority {
        epoch: ui.channels.epoch,
        account_id: user.id,
        server: state.server_url.clone(),
        api_identity: Arc::as_ptr(&state.api_service) as *const () as usize,
    });
    ui.channels.personal.presentation.route =
        personal::model::Route::Board(channel);
    ui.channels.personal.presentation.board_scroll = 147.5;
    ui.channels.personal.presentation.focus =
        Some(personal::model::FocusKey::Play(channel));
    origin::capture(&mut state);

    let ticket = PersonalChannelPlaybackTicket {
        ticket: ChannelPlaybackTicket {
            directive_id: Uuid::new_v4(),
            channel_id: channel,
            session_id: Uuid::new_v4(),
            occurrence_id: Uuid::new_v4(),
            server_generation: 4,
            lease_epoch: None,
            media_id: MediaID::Movie(ferrex_model::MovieID::new_uuid()),
            resume_position_ms: 0,
        },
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
    let player = &mut state.domains.player.state;
    player.playback_context =
        PlaybackContext::Channel(ticket.ticket.clone().into());
    player.identified_playback =
        Some(IdentifiedPlaybackBinding::PersonalChannel(ticket.clone()));
    player.current_media_id = Some(ticket.ticket.media_id);
    player.playback_generation = SessionGeneration::new(7);
    let mut snapshot = PlaybackSnapshot::new(
        player.playback_generation,
        PlaybackTarget::MPV_VULKAN_COMPOSITED,
        PlaybackCapabilities::default(),
    );
    snapshot.state = PlaybackState::Playing;
    snapshot.position = Duration::from_millis(45_500);
    snapshot.duration = Some(Duration::from_secs(180));
    snapshot.last_position_sequence = Some(EventSequence::new(9));
    snapshot.last_sequence = Some(EventSequence::new(10));
    player.test_snapshot = Some(snapshot);
    state.domains.ui.state.view = ViewState::Player;
    state.domains.ui.state.channels.personal.presentation = Default::default();
    let command = Uuid::new_v4();
    let capture = if matches!(case, Case::Pause) {
        let observation = ferrex_player_playback::update::confirmed_personal_channel_observation(&state.domains.player.state).unwrap();
        bridge::Capture::engine(
            &mut state,
            command,
            PersonalChannelCommand::Pause { observation },
        )
        .unwrap()
    } else {
        bridge::Capture::intent(
            &mut state,
            command,
            personal::PlaybackIntent::Exit(channel),
        )
        .unwrap()
    };
    let client = ApiClient::new("http://127.0.0.1:9".into());
    client
        .set_token(Some(AuthToken {
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    let mut runtime =
        personal::runtime::Runtime::new(client.personal_channel_api().unwrap());
    let mode = ChannelMode {
        active_channel_id: Some(channel),
        generation: 4,
        revision: 3,
        ..Default::default()
    };
    let device = Uuid::new_v4();
    let pending = capture
        .prepare(
            &mut runtime,
            bridge::Context {
                device_id: device,
                mode: mode.clone(),
                session_revision: Some(3),
                definition_revision: Some(1),
                active_personal: Some(channel),
                active_ticket: Some(ticket.clone()),
                item_replay: false,
            },
        )
        .unwrap();
    state.domains.ui.state.channels.personal_runtime = Some(runtime);
    if matches!(
        case,
        Case::ReplayExit | Case::ForeignReplay | Case::MismatchedReplay
    ) {
        state
            .domains
            .ui
            .state
            .channels
            .personal_runtime
            .as_mut()
            .unwrap()
            .failed(&PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            ));
    }
    let c = &mut state.domains.ui.state.channels.personal_playback;
    c.pending = Some(pending);
    c.pending_target = Some(channel);
    c.mode = mode.clone();
    if matches!(case, Case::Continuation) {
        let fence = ContinuationFence::capture(&state);
        let c = &mut state.domains.ui.state.channels.personal_playback;
        c.transition = Some(Transition::Finite(
            ChannelCommand::Start {
                channel_id: channel,
            },
            None,
        ));
        c.continuation_fence = Some(fence);
    }
    if matches!(case, Case::StaleAttempt) {
        state.domains.player.state.begin_playback_attempt();
    }
    if matches!(case, Case::StaleAuthority) {
        state.server_url = "http://127.0.0.1:10".into();
    }
    let mode = if matches!(case, Case::Pause) {
        ChannelMode {
            revision: 4,
            ..mode
        }
    } else {
        ChannelMode {
            active_channel_id: None,
            generation: 5,
            revision: 4,
            ..Default::default()
        }
    };
    let session = PersonalChannelSessionV2 {
        id: if matches!(case, Case::ForeignReplay) {
            Uuid::new_v4()
        } else {
            ticket.ticket.session_id
        },
        channel_id: channel,
        schema_version: 2,
        revision: 4,
        definition_revision: 1,
        scheduler_revision: 1,
        status: PersonalSessionStatus::Paused,
        round: RoundState {
            round_id: Uuid::new_v4(),
            number: 1,
            source_ids: vec![],
            next_index: 0,
            visited_source_ids: vec![],
        },
        previous_item: None,
        next_item: None,
        item_replay: false,
        current_turn: None,
        item_index: 0,
        position_ms: 45_500,
        duration_ms: Some(180_000),
        ticket: None,
        source_states: vec![],
        future: ChannelForecastV2 {
            forecast_revision: "fixture".into(),
            definition_revision: 1,
            scheduler_revision: 1,
            watch_revision: 0,
            policy_revision: 1,
            corpus_revision: 1,
            evaluated_at: 1,
            refresh_after_ms: 1000,
            stale: false,
            turns: vec![],
            notices: vec![],
            has_more: false,
        },
    };
    let mut outgoing = session.clone();
    outgoing.revision = 3;
    outgoing.status = PersonalSessionStatus::Playing;
    outgoing.ticket = Some(ticket.clone());
    state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .sessions
        .insert(channel, outgoing);
    (
        state,
        bridge::Completion {
            command_id: command,
            result: Ok(PersonalChannelCommandResponse {
                mode,
                session: Some(session),
                directive: None,
                receipt: ChannelCommandReceipt {
                    command_id: command,
                    mode_revision: 4,
                    session_revision: Some(
                        if matches!(case, Case::MismatchedReplay) {
                            3
                        } else {
                            4
                        },
                    ),
                    replayed: matches!(
                        case,
                        Case::ReplayExit
                            | Case::ForeignReplay
                            | Case::MismatchedReplay
                    ),
                    directive_current: !matches!(
                        case,
                        Case::ReplayExit
                            | Case::ForeignReplay
                            | Case::MismatchedReplay
                    ),
                },
            }),
        },
        channel,
    )
}

#[tokio::test]
async fn an_expired_forecast_cannot_be_revived_by_a_replayed_receipt() {
    let (mut state, _, channel) = pending(Case::Exit).await;
    let controller = &mut state.domains.ui.state.channels.personal_playback;
    let mut active = controller.session(channel).unwrap();
    active.future.refresh_after_ms = 30_000;
    active.future.has_more = true;
    controller.retain_session(active.clone());
    assert!(!controller.queue_session(channel).unwrap().future.stale);
    controller
        .forecast_deadlines
        .insert(channel, std::time::Instant::now());
    controller.replace_sessions(vec![ChannelSessionDocument::Personal(
        active.clone(),
    )]);
    let view = controller.queue_session(channel).unwrap();
    assert!(view.future.stale && !view.future.has_more);
    assert_eq!(view.ticket, active.ticket);
    assert_eq!(controller.session(channel).unwrap(), active);
    active.future.evaluated_at += 1;
    controller.retain_session(active.clone());
    assert!(!controller.queue_session(channel).unwrap().future.stale);
    active.future.definition_revision += 1;
    controller.retain_session(active);
    assert!(controller.queue_session(channel).unwrap().future.stale);
    controller.replace_sessions(vec![]);
    assert!(controller.queue_session(channel).is_none());
    assert!(controller.forecast_deadlines.is_empty());
}

#[tokio::test]
async fn accepted_personal_exit_restores_retained_origin_without_stealing_continuations()
 {
    for case in [
        Case::Exit,
        Case::ReplayExit,
        Case::ForeignReplay,
        Case::MismatchedReplay,
        Case::Continuation,
        Case::StaleAttempt,
        Case::StaleAuthority,
        Case::Pause,
    ] {
        let (mut state, completion, channel) = pending(case).await;
        let main = state.windows.get(WindowKind::Main);
        let task = update(&mut state, Message::Completed(completion.clone()));
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .error
                .is_none(),
            "{case:?}"
        );
        assert_eq!(state.windows.get(WindowKind::Main), main);
        if matches!(case, Case::Exit | Case::ReplayExit) {
            assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
            assert!(
                state.domains.ui.state.navigation.depth() == 2
                    && matches!(
                        crate::domains::ui::shell_ui::navigation::below_view(
                            &state
                        ),
                        Some(ViewState::Library)
                    )
            );
            let presentation =
                &state.domains.ui.state.channels.personal.presentation;
            assert_eq!(
                presentation.route,
                personal::model::Route::Board(channel)
            );
            assert_eq!(presentation.board_scroll, 147.5);
            assert_eq!(
                presentation.focus,
                Some(personal::model::FocusKey::Play(channel))
            );
            assert!(!state.domains.ui.state.navigation.playing());
            assert!(state.domains.player.state.current_media_id.is_none());
            assert!(state.domains.player.state.identified_playback.is_none());
            assert!(
                task.units() > 0,
                "actual focus/scroll restoration must be queued"
            );
            state.domains.ui.state.view = ViewState::Library;
        } else {
            assert!(
                matches!(state.domains.ui.state.view, ViewState::Player),
                "{case:?}"
            );
            assert!(state.domains.ui.state.navigation.playing(), "{case:?}");
            if matches!(case, Case::Continuation) {
                let mut stream = iced_runtime::task::into_stream(task).unwrap();
                let mut continuations = 0;
                while let Some(action) = stream.next().await {
                    if matches!(action, iced_runtime::Action::Output(DomainMessage::Ui(UiMessage::Channels(ChannelsMessage::Command(ChannelCommand::Start { channel_id })))) if channel_id == channel)
                    {
                        continuations += 1;
                    } else {
                        panic!("unexpected navigation in valid continuation");
                    }
                }
                assert_eq!(continuations, 1);
            }
        }
        let before = state.domains.ui.state.view.clone();
        let duplicate = update(&mut state, Message::Completed(completion));
        assert_eq!(duplicate.units(), 0, "{case:?}");
        assert_eq!(
            std::mem::discriminant(&state.domains.ui.state.view),
            std::mem::discriminant(&before),
            "{case:?}"
        );
    }
}

/// A start that waits for the channel to close is still the start of whoever
/// asked. The party's title must not be offered back to the party, and the
/// title that another device sends must not cancel that device's request.
#[tokio::test]
async fn a_start_behind_a_closing_channel_keeps_who_asked_for_it() {
    use crate::domains::ui::playback_ui::{
        PlaybackMessage, Starter, update_playback_ui,
    };
    let title = MediaID::Movie(ferrex_model::MovieID::new_uuid());
    for starter in [Starter::Person, Starter::Party, Starter::Device] {
        let (mut state, completion, _) = pending(Case::Continuation).await;
        state.domains.ui.state.channels.personal_playback.transition =
            Some(Transition::Ordinary(
                PlaybackMessage::PlayMediaWithId(title),
                starter,
                Point::Saved,
            ));
        let task = update(&mut state, Message::Completed(completion));
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        let Some(iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Playback(start),
        ))) = stream.next().await
        else {
            panic!("{starter:?}: the start follows the channel")
        };
        assert!(
            matches!(&start, PlaybackMessage::AfterChannel { starter: asked, point: Point::Saved, .. }
                if *asked == starter),
            "{starter:?}: {start:?}"
        );
        if starter != Starter::Person {
            // Neither the party nor a device waits for this title any more.
            let before = state.domains.player.state.playback_attempt;
            drop(update_playback_ui(&mut state, start));
            assert_eq!(state.domains.player.state.playback_attempt, before);
        }
    }
}

#[tokio::test]
async fn channel_exit_preserves_a_cold_home_bookmark_and_manual_offsets() {
    use crate::domains::ui::playback_ui::{
        PlaybackMessage, Starter, update::launch_at,
    };
    let title = MediaID::Movie(ferrex_model::MovieID::new_uuid());
    for expected in [
        Point::Home(Some(7_200.)),
        Point::LastPosition,
        Point::Manual,
    ] {
        let (mut state, _, _) = pending(Case::Exit).await;
        state.domains.media.state.user_watch_state = None;
        drop(launch_at(&mut state, title, 7_150., expected));
        let waiting = state
            .domains
            .ui
            .state
            .channels
            .personal_playback
            .transition
            .take();
        assert!(matches!(&waiting,
            Some(Transition::Ordinary(
                PlaybackMessage::PlayMediaWithIdAt(id, position), Starter::Person, point,
            )) if *id == title && *position == 7_150. && *point == expected
        ));
        // Complete the accepted exit through its normal continuation fence.
        let (mut state, completion, _) = pending(Case::Continuation).await;
        state.domains.ui.state.channels.personal_playback.transition = waiting;
        let task = update(&mut state, Message::Completed(completion));
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        let Some(iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Playback(PlaybackMessage::AfterChannel {
                starter: Starter::Person,
                point,
                start,
            }),
        ))) = stream.next().await
        else {
            panic!("missing continuation for {expected:?}");
        };
        assert_eq!(point, expected);
        assert!(matches!(*start, PlaybackMessage::PlayMediaWithIdAt(id, at)
            if id == title && at == 7_150.));
    }
}

/// A title that another device sends waits for that device's word to play.
#[tokio::test]
async fn a_start_behind_a_closing_channel_comes_back_as_it_was_asked() {
    use crate::domains::ui::playback_ui::{
        PlaybackMessage, Starter, update::start,
    };
    // Nothing else waits for this channel to close.
    let (mut state, _, _) = pending(Case::Exit).await;
    let sent = PlaybackMessage::PlayMediaWithOptions {
        id: MediaID::Movie(ferrex_model::MovieID::new_uuid()),
        position: 45.0,
        start_paused: true,
    };
    drop(start(&mut state, sent, Starter::Device));
    let waiting = &state.domains.ui.state.channels.personal_playback.transition;
    assert!(
        matches!(
            waiting,
            Some(Transition::Ordinary(
                PlaybackMessage::PlayMediaWithOptions {
                    start_paused: true,
                    ..
                },
                Starter::Device,
                Point::Manual,
            ))
        ),
        "{waiting:?}"
    );
}

/// Whatever a channel closed for can be withdrawn before it has closed. The
/// empty player does not stay on screen then.
#[tokio::test]
async fn a_channel_that_closed_for_nothing_leaves_the_player() {
    use crate::domains::ui::playback_ui::{PlaybackMessage, Starter};
    let title = MediaID::Movie(ferrex_model::MovieID::new_uuid());
    for withdrawn in [
        Transition::Ordinary(
            PlaybackMessage::PlayMediaWithId(title),
            Starter::Device,
            Point::Manual,
        ),
        Transition::Party(Uuid::new_v4()),
    ] {
        let what = format!("{withdrawn:?}");
        let (mut state, completion, _) = pending(Case::Continuation).await;
        state.domains.ui.state.channels.personal_playback.transition =
            Some(withdrawn);
        let mut tasks =
            vec![update(&mut state, Message::Completed(completion))];
        while let Some(task) = tasks.pop() {
            let Some(mut stream) = iced_runtime::task::into_stream(task) else {
                continue;
            };
            while let Some(action) = stream.next().await {
                if let iced_runtime::Action::Output(message) = action {
                    tasks.push(crate::update::update(&mut state, message));
                }
            }
        }
        assert!(!state.domains.ui.state.navigation.playing(), "{what}");
        assert!(
            matches!(state.domains.ui.state.view, ViewState::Channels),
            "{what}: {:?}",
            state.domains.ui.state.view
        );
    }
}

#[tokio::test]
async fn suspended_personal_request_is_visible_in_flight_and_retries_only_after_failure()
 {
    let (mut state, _, _) = pending(Case::Exit).await;
    let original = state
        .domains
        .ui
        .state
        .channels
        .personal_runtime
        .as_ref()
        .unwrap()
        .commands
        .pending
        .clone();
    let stale = update(&mut state, Message::RecoverControl { skip: true });
    assert_eq!(stale.units(), 0);
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .personal_playback
            .recovery_after_settlement
            .is_none()
    );
    for sending in [true, false] {
        let c = &mut state.domains.ui.state.channels.personal_playback;
        c.sending = sending;
        c.error =
            Some(PersonalChannelError::protocol(PersonalDelivery::Uncertain));
        assert!(super::super::player_recovery_visible(&state));
        let background: iced::Element<'_, DomainMessage> =
            iced::widget::button("Play")
                .on_press(DomainMessage::Player(
                    crate::domains::player::messages::PlayerMessage::PlayPause,
                ))
                .into();
        let mut ui = iced_test::Simulator::new(
            super::super::with_player_recovery(&state, background),
        );
        ui.tap_key(iced::keyboard::key::Named::Escape);
        ui.tap_key(iced::keyboard::key::Named::Enter);
        let messages = ui.into_messages().collect::<Vec<_>>();
        let actions: Vec<_> = messages
            .iter()
            .filter_map(|message| match message {
                DomainMessage::Ui(UiMessage::Channels(message)) => {
                    Some(message)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            actions
                .iter()
                .filter(|message| matches!(
                    message,
                    ChannelsMessage::PlayerRecovery(PlayerRecovery::Exit(_))
                ))
                .count(),
            1,
            "Back requests the exact channel Exit"
        );
        assert_eq!(
            actions
                .iter()
                .filter(|message| matches!(
                    message,
                    ChannelsMessage::PlayerRecovery(PlayerRecovery::Retry(_))
                ))
                .count(),
            usize::from(!sending),
            "only failed/inactive submission admits Retry"
        );
        assert_eq!(
            actions.len(),
            if sending { 1 } else { 2 },
            "no underlying player control: {messages:?}"
        );
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .personal_runtime
                .as_ref()
                .unwrap()
                .commands
                .pending,
            original
        );
    }
}

#[tokio::test]
async fn channel_retry_and_skip_at_the_end_refuse_a_replacement() {
    for (replaced, skip) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let (mut state, _, channel) = pending(Case::Pause).await;
        let ticket = bridge::retained_ticket(&state).unwrap().clone();
        let channels = &mut state.domains.ui.state.channels;
        channels
            .personal_runtime
            .as_mut()
            .unwrap()
            .discard_pending();
        let playback = &mut channels.personal_playback;
        playback.pending = None;
        playback.pending_target = None;
        playback.error = Some(invalid());
        channels.personal.item_navigation = true;
        let session = playback.sessions.get_mut(&channel).unwrap();
        session.position_ms = 178_800;
        session.status = PersonalSessionStatus::NeedsAttention;
        let mut refreshed = session.clone();
        if replaced {
            refreshed.ticket.as_mut().unwrap().ticket.directive_id =
                Uuid::new_v4();
            refreshed.revision += 1;
        }
        let context = Context {
            mode: NegotiatedChannelModeResponse {
                mode: playback.mode.clone(),
                sessions: vec![ChannelSessionDocument::Personal(refreshed)],
            },
            definition: PersonalChannelDefinitionV2 {
                id: channel,
                schema_version: 2,
                revision: 1,
                title: "Playback recovery".into(),
                archived: false,
                source_order: SourceOrder::Ordered,
                turn_length: TurnLength::OneItem,
                sources: vec![],
                follow_role: None,
            },
            device_id: Uuid::new_v4(),
        };
        if skip {
            use iced::keyboard::key::Named;
            let mut ui =
                iced_test::Simulator::new(super::super::with_player_recovery(
                    &state,
                    iced::widget::text("Behind recovery").into(),
                ));
            assert!(ui.find("Skip title").is_ok());
            assert!(ui.find("Next turn").is_ok());
            ui.tap_key(Named::Tab);
            ui.tap_key(Named::Enter);
            let message = ui
                .into_messages()
                .find_map(|message| match message {
                    DomainMessage::Ui(UiMessage::Channels(m)) => Some(m),
                    _ => None,
                })
                .unwrap();
            drop(super::super::update(&mut state, message.clone()));
            assert_eq!(
                super::super::update(&mut state, message).task.units(),
                0
            );
        } else {
            drop(update(&mut state, Message::Retry));
        }
        let id = state
            .domains
            .ui
            .state
            .channels
            .personal_playback
            .preparing
            .as_ref()
            .unwrap()
            .capture
            .command_id;
        drop(update(&mut state, Message::Context(id, Ok(context))));
        let request = state
            .domains
            .ui
            .state
            .channels
            .personal_runtime
            .as_ref()
            .unwrap()
            .commands
            .pending
            .as_ref();
        if replaced {
            assert!(
                request.is_none(),
                "Recovery must never act on a different delivery"
            );
        } else if skip {
            assert_eq!(
                request.unwrap().command,
                PersonalChannelCommand::NextItem {
                    ticket,
                    observation: None
                }
            );
        } else {
            assert_eq!(
                request.unwrap().command,
                PersonalChannelCommand::RetryCurrent { ticket }
            );
        }
    }
}

#[tokio::test]
async fn one_back_drains_stale_checkpoint_context_and_keeps_original_exit() {
    use crate::domains::player::{
        messages::PlayerMessage, update::update_player,
    };

    for context_failed in [false, true] {
        let (mut state, completion, channel) = pending(Case::Pause).await;
        let ticket = bridge::retained_ticket(&state).unwrap().clone();
        let mut terminal = completion.result.unwrap();
        let mut playing = terminal.session.clone().unwrap();
        playing.revision = 3;
        playing.status = PersonalSessionStatus::Playing;
        playing.ticket = Some(ticket.clone());
        let mode = ChannelMode {
            active_channel_id: Some(channel),
            generation: 4,
            revision: 3,
            ..Default::default()
        };
        let context = Context {
            mode: NegotiatedChannelModeResponse {
                mode: mode.clone(),
                sessions: vec![ChannelSessionDocument::Personal(playing)],
            },
            definition: PersonalChannelDefinitionV2 {
                id: channel,
                schema_version: 2,
                revision: 1,
                title: "Return fixture".into(),
                archived: false,
                source_order: SourceOrder::Ordered,
                turn_length: TurnLength::OneItem,
                sources: vec![],
                follow_role: None,
            },
            device_id: Uuid::new_v4(),
        };
        let client = ApiClient::new("http://127.0.0.1:9".into());
        client
            .set_token(Some(AuthToken {
                access_token: "fixture".into(),
                refresh_token: "fixture".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        state.domains.ui.state.channels.personal_runtime =
            Some(personal::runtime::Runtime::new(
                client.personal_channel_api().unwrap(),
            ));
        state.domains.ui.state.channels.personal_playback =
            Controller::default();
        state.domains.ui.state.channels.mode.mode = mode.clone();
        state.domains.player.state.channel_suspended = false;
        let observation = ferrex_player_playback::update::confirmed_personal_channel_observation(&state.domains.player.state).unwrap();
        assert_eq!(observation.position_ms, 45_500);
        let checkpoint_id = Uuid::new_v4();
        let capture = bridge::Capture::engine(
            &mut state,
            checkpoint_id,
            PersonalChannelCommand::Checkpoint { observation },
        )
        .unwrap();
        let c = &mut state.domains.ui.state.channels.personal_playback;
        c.mode = mode;
        c.preparing = Some(Queued {
            capture,
            target: channel,
            checkpoint: true,
            ticket: Some(ticket.clone()),
            intent: None,
            receiver: false,
        });
        c.sending = true;

        // One production Back captures before suspension. Its real output goes
        // through the root queue while the earlier checkpoint Context is in flight.
        let mut late_sample = state
            .domains
            .player
            .state
            .playback_snapshot()
            .unwrap()
            .clone();
        let back = update_player(&mut state, PlayerMessage::NavigateBack);
        assert!(back.events.is_empty());
        assert!(state.domains.player.state.channel_suspended);
        let mut stream = iced_runtime::task::into_stream(back.task).unwrap();
        let Some(iced_runtime::Action::Output(message)) = stream.next().await
        else {
            panic!("Back must emit its output");
        };
        let DomainMessage::Ui(UiMessage::Channels(
            ChannelsMessage::PersonalPlayback(Message::Engine(command)),
        )) = task_message(&state, message)
        else {
            panic!("Back must produce the typed personal Exit");
        };
        assert!(
            matches!(&command, PersonalChannelCommand::Exit { observation: Some(sample) } if sample.position_ms == 45_500)
        );
        assert!(stream.next().await.is_none());
        drop(update(&mut state, Message::Engine(command)));
        let c = &state.domains.ui.state.channels.personal_playback;
        assert_eq!(
            c.preparing.as_ref().unwrap().capture.command_id,
            checkpoint_id
        );
        assert!(!c.preparing.as_ref().unwrap().capture.is_current(&state));
        assert_eq!(c.queue.len(), 1);
        let exit_id = c.queue.front().unwrap().capture.command_id;

        // Repeated real Back while that Exit waits must keep both its attempt
        // fence and original request/sample, rather than queue a replacement.
        let exit_attempt = state.domains.player.state.playback_attempt;
        let repeated = update_player(&mut state, PlayerMessage::NavigateBack);
        assert_eq!(state.domains.player.state.playback_attempt, exit_attempt);
        let mut repeated_stream =
            iced_runtime::task::into_stream(repeated.task).unwrap();
        let Some(iced_runtime::Action::Output(message)) =
            repeated_stream.next().await
        else {
            panic!("Repeated Back must emit its output");
        };
        let DomainMessage::Ui(UiMessage::Channels(
            ChannelsMessage::PersonalPlayback(Message::Engine(command)),
        )) = task_message(&state, message)
        else {
            panic!("Back retains the personal Exit port");
        };
        drop(update(&mut state, Message::Engine(command)));
        assert!(repeated_stream.next().await.is_none());
        let c = &state.domains.ui.state.channels.personal_playback;
        assert_eq!(c.queue.len(), 1);
        assert_eq!(c.queue.front().unwrap().capture.command_id, exit_id);

        // A late success AND a late failure must discard this stale checkpoint,
        // admitting the already captured Exit without another click or new UUID.
        let stale = if context_failed {
            Err(invalid())
        } else {
            Ok(context.clone())
        };
        drop(update(&mut state, Message::Context(checkpoint_id, stale)));
        let c = &state.domains.ui.state.channels.personal_playback;
        assert!(c.queue.is_empty(), "stale Context must not strand Exit");
        assert_eq!(c.preparing.as_ref().unwrap().capture.command_id, exit_id);
        assert!(c.preparing.as_ref().unwrap().capture.is_current(&state));
        assert!(
            c.error.is_none(),
            "obsolete checkpoint failure is not the current Exit failure"
        );
        assert!(state.domains.ui.state.navigation.playing());

        // No network task is polled: admission uses the existing Runtime and
        // later engine state cannot replace the payload captured by that Back.
        assert!(state.domains.player.state.playback_snapshot().is_none());
        late_sample.position = Duration::from_secs(99);
        state.domains.player.state.test_snapshot = Some(late_sample);
        drop(update(
            &mut state,
            Message::Context(exit_id, Ok(context.clone())),
        ));
        let channels = &state.domains.ui.state.channels;
        assert_eq!(
            channels
                .personal_playback
                .pending
                .as_ref()
                .unwrap()
                .command_id(),
            exit_id
        );
        let request = channels
            .personal_runtime
            .as_ref()
            .unwrap()
            .commands
            .pending
            .as_ref()
            .unwrap();
        assert_eq!(request.command_id, exit_id);
        assert!(
            matches!(&request.command, PersonalChannelCommand::Exit { observation: Some(sample) } if sample.position_ms == 45_500)
        );
        let original = request.clone();
        let duplicate_context =
            update(&mut state, Message::Context(checkpoint_id, Ok(context)));
        assert_eq!(duplicate_context.units(), 0);
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .personal_runtime
                .as_ref()
                .unwrap()
                .commands
                .pending
                .as_ref(),
            Some(&original)
        );

        terminal.mode.active_channel_id = None;
        terminal.mode.generation = 5;
        terminal.receipt.command_id = exit_id;
        drop(update(
            &mut state,
            Message::Completed(bridge::Completion {
                command_id: exit_id,
                result: Ok(terminal),
            }),
        ));
        assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
        assert_eq!(
            state.domains.ui.state.channels.personal.presentation.route,
            personal::model::Route::Board(channel)
        );
        assert!(!state.domains.ui.state.navigation.playing());
        assert!(state.domains.player.state.current_media_id.is_none());
    }
}

#[tokio::test]
async fn definitive_personal_refusal_can_return_but_unknown_then_rejected_keeps_original()
 {
    for unknown_first in [false, true] {
        let (mut state, success, channel) = pending(Case::Exit).await;
        let original = state
            .domains
            .ui
            .state
            .channels
            .personal_runtime
            .as_ref()
            .unwrap()
            .commands
            .pending
            .clone();
        if unknown_first {
            drop(update(
                &mut state,
                Message::Completed(bridge::Completion {
                    command_id: success.command_id,
                    result: Err(PersonalChannelError::protocol(
                        PersonalDelivery::Uncertain,
                    )),
                }),
            ));
        }
        drop(update(
            &mut state,
            Message::Completed(bridge::Completion {
                command_id: success.command_id,
                result: Err(PersonalChannelError::protocol(
                    PersonalDelivery::Rejected,
                )),
            }),
        ));
        let c = &state.domains.ui.state.channels.personal_playback;
        assert_eq!(c.can_return(&state), !unknown_first);
        assert!(super::super::player_recovery_visible(&state));
        let background: iced::Element<'_, DomainMessage> =
            iced::widget::button("Play")
                .on_press(DomainMessage::Player(
                    crate::domains::player::messages::PlayerMessage::PlayPause,
                ))
                .into();
        let mut ui = iced_test::Simulator::new(
            super::super::with_player_recovery(&state, background),
        );
        ui.tap_key(iced::keyboard::key::Named::Enter);
        let messages = ui.into_messages().collect::<Vec<_>>();
        assert!(
            !messages
                .iter()
                .any(|message| matches!(message, DomainMessage::Player(_))),
            "recovery must isolate the underlying player: {messages:?}"
        );
        let actions = messages
            .iter()
            .filter(|message| {
                matches!(message, DomainMessage::Ui(UiMessage::Channels(_)))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            actions.len(),
            1,
            "exactly one channel recovery action: {messages:?}"
        );
        if unknown_first {
            assert!(matches!(
                actions[0],
                DomainMessage::Ui(UiMessage::Channels(
                    ChannelsMessage::PlayerRecovery(PlayerRecovery::Retry(_))
                ))
            ));
            drop(update(&mut state, Message::ReturnToChannel));
            assert!(matches!(state.domains.ui.state.view, ViewState::Player));
            assert_eq!(
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal_runtime
                    .as_ref()
                    .unwrap()
                    .commands
                    .pending,
                original
            );
        } else {
            assert!(matches!(
                actions[0],
                DomainMessage::Ui(UiMessage::Channels(
                    ChannelsMessage::PlayerRecovery(PlayerRecovery::Retry(_))
                ))
            ));
            drop(update(&mut state, Message::ReturnToChannel));
            assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
            assert_eq!(
                state.domains.ui.state.channels.personal.presentation.route,
                personal::model::Route::Board(channel)
            );
            assert_eq!(
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal
                    .presentation
                    .board_scroll,
                147.5
            );
            assert!(state.domains.player.state.identified_playback.is_none());
            drop(update(&mut state, Message::Completed(success)));
            assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
            assert!(state.domains.player.state.identified_playback.is_none());
        }
    }
}

#[tokio::test]
async fn cancelled_remote_advance_receipt_cannot_install_after_back_or_new_local_play()
 {
    for replace in [false, true] {
        let (mut state, completion, channel) =
            pending(Case::Continuation).await;
        let operation = completion.command_id;
        let before = state.domains.player.state.playback_attempt;
        state.domains.ui.state.channels.remote_operation =
            Some(super::super::remote_playback::Operation {
                id: operation,
                channel,
                personal: true,
                exiting: false,
                start_paused: false,
                settled: false,
                cancelled: false,
                submitted: true,
                ..Default::default()
            });
        drop(super::super::remote_playback::cancel(&mut state, operation));
        if replace {
            state.domains.player.state.begin_playback_attempt();
            state.domains.player.state.playback_context =
                PlaybackContext::Ordinary;
            state.domains.player.state.identified_playback = None;
            state.domains.player.state.current_media_id =
                Some(MediaID::Movie(ferrex_model::MovieID::new_uuid()));
            state.domains.player.state.channel_suspended = false;
        }
        let expected = (
            state.domains.player.state.playback_attempt,
            state.domains.player.state.current_media_id,
        );
        drop(complete(&mut state, completion));
        assert_eq!(
            (
                state.domains.player.state.playback_attempt,
                state.domains.player.state.current_media_id
            ),
            expected
        );
        assert_eq!(
            state.domains.player.state.playback_attempt,
            before + u64::from(replace)
        );
    }
}

#[tokio::test]
async fn nonapplicable_acknowledgement_updates_the_next_control_revisions() {
    let (mut state, completion, channel) = pending(Case::StaleAttempt).await;
    let response = completion.result.as_ref().unwrap().clone();
    drop(complete(&mut state, completion));
    let controller = &state.domains.ui.state.channels.personal_playback;
    assert_eq!(controller.mode.revision, response.mode.revision);
    assert_eq!(
        controller.sessions.get(&channel).map(|s| s.revision),
        response.session.as_ref().map(|s| s.revision)
    );
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .personal_runtime
            .as_ref()
            .unwrap()
            .commands
            .pending
            .is_none()
    );
}

#[tokio::test]
async fn cancelled_personal_receipt_uses_personal_cleanup_before_native_install()
 {
    super::super::desktop_rework_tests::personal_cancelled_cleanup_executes_http().await;
}

#[tokio::test]
async fn cancelled_context_read_does_not_admit_or_dispatch_a_resume() {
    for cancel in [false, true] {
        let mut state = State::new("http://127.0.0.1:9".into());
        let channel = Uuid::new_v4();
        let operation = Uuid::new_v4();
        let device = Uuid::new_v4();
        state.domains.ui.state.channels.remote_operation =
            Some(super::super::remote_playback::Operation {
                id: operation,
                channel,
                personal: false,
                exiting: false,
                start_paused: false,
                settled: false,
                cancelled: false,
                submitted: false,
                ..Default::default()
            });
        if cancel {
            drop(super::super::remote_playback::cancel(&mut state, operation));
        }
        let task = super::super::remote_playback::update(
            &mut state,
            super::super::remote_playback::Message::Context {
                id: operation,
                response: Ok((
                    ChannelModeResponse {
                        mode: ChannelMode {
                            revision: 17,
                            ..Default::default()
                        },
                        sessions: vec![],
                    },
                    vec![],
                    device,
                )),
            },
        );
        assert_eq!(task.units() == 0, cancel);
        assert_eq!(
            state.domains.ui.state.channels.commands.pending.is_none(),
            cancel
        );
        assert_eq!(
            state.domains.ui.state.channels.mode.mode.revision,
            if cancel { 0 } else { 17 }
        );
    }
}

#[tokio::test]
async fn cancellation_never_reports_exited_from_an_inactive_read_before_its_receipt()
 {
    let mut state = State::new("http://127.0.0.1:9".into());
    let channel = Uuid::new_v4();
    let operation = Uuid::new_v4();
    let cleanup = Uuid::new_v4();
    state.domains.ui.state.channels.remote_operation =
        Some(super::super::remote_playback::Operation {
            id: operation,
            channel,
            submitted: true,
            ..Default::default()
        });
    drop(super::super::remote_playback::cancel_and_exit(
        &mut state, channel, operation, cleanup,
    ));
    assert_eq!(
        super::super::remote_playback::status(&state, channel),
        Ok(super::super::remote_playback::ChannelRemoteStatus::Pending)
    );
    // No unrelated helper, cleanup dispatch or mode snapshot can stand in for
    // the original receipt. The HTTP ordering regression drives both responses.
    state.domains.ui.state.channels.mode.mode.active_channel_id = Some(channel);
    assert_eq!(
        super::super::remote_playback::status(&state, channel),
        Ok(super::super::remote_playback::ChannelRemoteStatus::Pending)
    );
    state.domains.ui.state.channels.mode.mode.active_channel_id = None;
    assert_eq!(
        super::super::remote_playback::status(&state, channel),
        Ok(super::super::remote_playback::ChannelRemoteStatus::Pending)
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .channels
            .remote_operation
            .as_ref()
            .unwrap()
            .id,
        operation
    );
}

#[tokio::test]
async fn no_effect_remote_source_exit_restores_only_its_captured_native_intent()
{
    fn newer_owner(state: &mut State, channel: Uuid, different: bool) {
        let ticket = bridge::retained_ticket(state).unwrap().clone();
        let attempt = state.domains.player.state.playback_attempt;
        let context = state.domains.player.state.playback_context.clone();
        let generation = state.domains.player.state.playback_generation;
        drop(super::super::update(
            state,
            ChannelsMessage::ModeLoaded(Ok(ChannelModeResponse {
                mode: ChannelMode {
                    revision: 12,
                    active_channel_id: Some(if different {
                        Uuid::new_v4()
                    } else {
                        channel
                    }),
                    device_id: Some(Uuid::new_v4()),
                    generation: ticket.ticket.server_generation + 1,
                },
                sessions: vec![],
            })),
        ));
        assert_eq!(state.domains.player.state.playback_attempt, attempt);
        assert_eq!(state.domains.player.state.playback_context, context);
        assert_eq!(state.domains.player.state.playback_generation, generation);
        assert_eq!(
            bridge::retained_ticket(state),
            Some(&ticket),
            "only authoritative ownership changed"
        );
    }
    for paused in [false, true] {
        for case in [
            "rejected",
            "undispatched",
            "context_not_dispatched",
            "context_uncertain",
            "context_prepare_failed",
            "uncertain",
            "replacement",
            "newer_same_owner_channel",
            "newer_different_channel",
            "prior_newer_same_channel",
            "prior_newer_different_channel",
            "local_resume",
        ] {
            let (mut state, response, channel) = pending(Case::Pause).await;
            let native_commands =
                std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let commands = native_commands.clone();
            bridge::source_restore_test_port(
                &mut state,
                move |player, paused| {
                    commands.lock().unwrap().push(paused);
                    let snapshot = player.test_snapshot.as_mut().unwrap();
                    snapshot.state = if paused {
                        PlaybackState::Paused
                    } else {
                        PlaybackState::Playing
                    };
                    snapshot.last_sequence = Some(EventSequence::new(
                        snapshot.last_sequence.map(|s| s.get()).unwrap_or(0)
                            + 1,
                    ));
                    true
                },
            );
            state
                .domains
                .ui
                .state
                .channels
                .personal_runtime
                .as_mut()
                .unwrap()
                .discard_pending();
            let c = &mut state.domains.ui.state.channels.personal_playback;
            c.pending = None;
            c.sending = false;
            state.domains.player.state.channel_suspended = false;
            state
                .domains
                .player
                .state
                .test_snapshot
                .as_mut()
                .unwrap()
                .state = if paused {
                PlaybackState::Paused
            } else {
                PlaybackState::Playing
            };
            if case.starts_with("prior_newer_") {
                newer_owner(
                    &mut state,
                    channel,
                    case == "prior_newer_different_channel",
                );
            }
            let id = Uuid::new_v4();
            drop(super::super::remote_playback::exit(&mut state, channel, id));
            assert!(state.domains.player.state.channel_suspended);
            assert_eq!(*native_commands.lock().unwrap(), vec![true]);
            if case == "undispatched" {
                drop(super::super::remote_playback::cancel(&mut state, id));
            } else if case == "context_not_dispatched"
                || case == "context_uncertain"
                || case.starts_with("prior_newer_")
            {
                let delivery = if case == "context_uncertain" {
                    PersonalDelivery::Uncertain
                } else {
                    PersonalDelivery::NotDispatched
                };
                drop(update(
                    &mut state,
                    Message::Context(
                        id,
                        Err(PersonalChannelError::protocol(delivery)),
                    ),
                ));
                let status = super::super::remote_playback::status_for_command(
                    &state, channel, id,
                );
                if case != "context_uncertain" {
                    assert!(
                        status.is_err(),
                        "positive non-dispatch must settle the original outcome"
                    );
                    assert!(
                        state
                            .domains
                            .ui
                            .state
                            .channels
                            .personal_playback
                            .preparing
                            .is_none()
                    );
                    assert_eq!(
                        update(&mut state, Message::Retry).units(),
                        0,
                        "failed original cannot dispatch through Retry"
                    );
                    assert_eq!(
                        update(
                            &mut state,
                            Message::Context(id, Err(invalid()))
                        )
                        .units(),
                        0,
                        "delayed context cannot revive the failed original"
                    );
                } else {
                    assert_eq!(status.unwrap(), super::super::remote_playback::ChannelRemoteStatus::Pending);
                    assert!(
                        state
                            .domains
                            .ui
                            .state
                            .channels
                            .personal_playback
                            .preparing
                            .is_some()
                    );
                }
            } else {
                let c = &state.domains.ui.state.channels.personal_playback;
                let queued = c.preparing.clone().unwrap();
                let context = Context {
                    mode: NegotiatedChannelModeResponse {
                        mode: c.mode.clone(),
                        sessions: c
                            .sessions
                            .values()
                            .cloned()
                            .map(ChannelSessionDocument::Personal)
                            .collect(),
                    },
                    definition: PersonalChannelDefinitionV2 {
                        id: channel,
                        schema_version: 2,
                        revision: 1,
                        title: "Source fixture".into(),
                        archived: false,
                        source_order: SourceOrder::Ordered,
                        turn_length: TurnLength::OneItem,
                        sources: vec![],
                        follow_role: None,
                    },
                    device_id: if case == "context_prepare_failed" {
                        Uuid::nil()
                    } else {
                        Uuid::new_v4()
                    },
                };
                assert_eq!(queued.capture.command_id, id);
                drop(update(&mut state, Message::Context(id, Ok(context))));
                if case == "context_prepare_failed" {
                    assert!(
                        super::super::remote_playback::status_for_command(
                            &state, channel, id
                        )
                        .is_err()
                    );
                    assert!(
                        state
                            .domains
                            .ui
                            .state
                            .channels
                            .personal_playback
                            .pending
                            .is_none()
                    );
                    assert_eq!(update(&mut state, Message::Retry).units(), 0);
                } else {
                    if case == "uncertain" {
                        drop(update(
                            &mut state,
                            Message::Completed(bridge::Completion {
                                command_id: id,
                                result: Err(PersonalChannelError::protocol(
                                    PersonalDelivery::Uncertain,
                                )),
                            }),
                        ));
                    }
                    drop(update(
                        &mut state,
                        Message::Completed(bridge::Completion {
                            command_id: id,
                            result: Err(PersonalChannelError::protocol(
                                PersonalDelivery::Rejected,
                            )),
                        }),
                    ));
                }
            }
            if case.starts_with("newer_") {
                newer_owner(
                    &mut state,
                    channel,
                    case == "newer_different_channel",
                );
            }
            if case == "replacement" {
                state.domains.player.state.begin_playback_attempt();
                state.domains.player.state.playback_context =
                    PlaybackContext::Ordinary;
                state.domains.player.state.identified_playback = None;
            }
            if case == "local_resume" {
                let authority = state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal
                    .authority
                    .clone()
                    .unwrap();
                drop(control(
                    &mut state,
                    authority,
                    Uuid::new_v4(),
                    personal::PlaybackIntent::Resume(channel),
                ));
            }
            let before = state.domains.player.state.playback_attempt;
            let outcome = super::super::remote_playback::restore_no_effect(
                &mut state, id,
            );
            let restored =
                matches!(outcome, bridge::SourceRestoreStatus::Restored(_));
            assert_eq!(
                restored,
                matches!(
                    case,
                    "rejected"
                        | "undispatched"
                        | "context_not_dispatched"
                        | "context_prepare_failed"
                ),
                "{case}, paused={paused}"
            );
            assert_eq!(state.domains.player.state.playback_attempt, before);
            assert_eq!(
                *native_commands.lock().unwrap(),
                if restored {
                    vec![true, paused]
                } else {
                    vec![true]
                },
                "{case}, paused={paused}"
            );
            if restored {
                assert!(!state.domains.player.state.channel_suspended);
                assert_eq!(
                    state
                        .domains
                        .player
                        .state
                        .test_snapshot
                        .as_ref()
                        .unwrap()
                        .state,
                    if paused {
                        PlaybackState::Paused
                    } else {
                        PlaybackState::Playing
                    }
                );
            }
            drop(response);
        }
    }
}

#[tokio::test]
async fn failed_actual_context_get_settles_undispatched_exit_and_waits_for_fresh_native_restore()
 {
    use super::super::{
        desktop_rework_tests::{Exchange, drain_http, first_output, fixture},
        remote_playback,
    };
    for paused in [false, true] {
        let (client, mut observed, server) = fixture(vec![Exchange {
            status: 500,
            response: serde_json::json!({"error":{"code":"read_failed","status":500,"message":"context unavailable"}}),
            gate: None,
        }]).await;
        let (mut state, _, channel) = pending(Case::Pause).await;
        state
            .domains
            .ui
            .state
            .channels
            .personal_runtime
            .as_mut()
            .unwrap()
            .discard_pending();
        let c = &mut state.domains.ui.state.channels.personal_playback;
        c.pending = None;
        c.sending = false;
        c.context_valid = false;
        c.api = Some(client.personal_channel_api().unwrap());
        let late_context = Context {
            mode: NegotiatedChannelModeResponse {
                mode: c.mode.clone(),
                sessions: c
                    .sessions
                    .values()
                    .cloned()
                    .map(ChannelSessionDocument::Personal)
                    .collect(),
            },
            definition: PersonalChannelDefinitionV2 {
                id: channel,
                schema_version: 2,
                revision: 1,
                title: "Context read fixture".into(),
                archived: false,
                source_order: SourceOrder::Ordered,
                turn_length: TurnLength::OneItem,
                sources: vec![],
                follow_role: None,
            },
            device_id: Uuid::new_v4(),
        };
        state.domains.player.state.channel_suspended = false;
        state
            .domains
            .player
            .state
            .test_snapshot
            .as_mut()
            .unwrap()
            .state = if paused {
            PlaybackState::Paused
        } else {
            PlaybackState::Playing
        };
        let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
        let admitted = commands.clone();
        bridge::source_restore_test_port(&mut state, move |player, paused| {
            let mut commands = admitted.lock().unwrap();
            commands.push(paused);
            if commands.len() == 1 {
                let snapshot = player.test_snapshot.as_mut().unwrap();
                snapshot.state = PlaybackState::Paused;
                snapshot.last_sequence = Some(EventSequence::new(
                    snapshot.last_sequence.unwrap().get() + 1,
                ));
            }
            true
        });
        let id = Uuid::new_v4();
        let work = remote_playback::exit(&mut state, channel, id);
        assert_eq!(*commands.lock().unwrap(), vec![true]);
        let result = task_message(&state, first_output(work).await);
        let DomainMessage::Ui(UiMessage::Channels(
            ChannelsMessage::PersonalPlayback(Message::Context(
                got,
                Err(error),
            )),
        )) = result
        else {
            panic!(
                "actual GET must fail before preparing the Exit: {result:?}"
            );
        };
        assert_eq!(got, id);
        assert_eq!(error.delivery, PersonalDelivery::ReadOnly);
        let follow = update(&mut state, Message::Context(got, Err(error)));
        drain_http(&mut state, follow).await;
        server.await.unwrap();
        let (route, body) = observed.recv().await.unwrap();
        assert!(
            route.starts_with("GET "),
            "only context reads reach HTTP: {route}"
        );
        assert!(body.is_null());
        assert!(observed.try_recv().is_err(), "no Exit POST");
        assert!(
            remote_playback::status_for_command(&state, channel, id).is_err()
        );
        assert!(
            !state
                .domains
                .ui
                .state
                .channels
                .remote_operation
                .as_ref()
                .unwrap()
                .submitted
        );
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .preparing
                .is_none()
        );
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .personal_playback
                .pending
                .is_none()
        );
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .personal_runtime
                .as_ref()
                .unwrap()
                .commands
                .pending
                .is_none()
        );
        assert_eq!(update(&mut state, Message::Retry).units(), 0);
        assert_eq!(
            update(&mut state, Message::Context(id, Ok(late_context))).units(),
            0,
            "late successful Context cannot revive Exit"
        );
        drop(remote_playback::cancel(&mut state, id));
        assert_eq!(
            remote_playback::cancellation_status(&state, channel, id),
            remote_playback::CancellationStatus::NoEffect
        );
        let attempt = state.domains.player.state.playback_attempt;
        let bridge::SourceRestoreStatus::Pending(expected) =
            remote_playback::restore_no_effect(&mut state, id)
        else {
            panic!("admission alone cannot restore Playing or Paused");
        };
        assert_eq!(*commands.lock().unwrap(), vec![true, paused]);
        assert_eq!(state.domains.player.state.playback_attempt, attempt);
        let snapshot =
            state.domains.player.state.test_snapshot.as_mut().unwrap();
        snapshot.state = if paused {
            PlaybackState::Paused
        } else {
            PlaybackState::Playing
        };
        snapshot.last_sequence =
            Some(EventSequence::new(expected.after_sequence.unwrap() + 1));
        assert_eq!(
            remote_playback::restore_no_effect(&mut state, id),
            bridge::SourceRestoreStatus::Restored(expected)
        );
        assert_eq!(
            *commands.lock().unwrap(),
            vec![true, paused],
            "restoration setter is idempotent"
        );
        assert!(!state.domains.player.state.channel_suspended);
    }
}
