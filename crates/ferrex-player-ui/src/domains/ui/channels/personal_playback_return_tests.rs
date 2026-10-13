//! Accepted personal receipts through the retained bridge and shared root queue.
//! No HTTP dispatch, renderer, media engine, or live channel is used.
use super::*;
use crate::domains::ui::{playback_ui::origin, windows::WindowKind};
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

#[derive(Clone, Copy, Debug)]
enum Case {
    Exit,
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
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    // Channels entry binds the authority epoch before capturing an origin.
    drop(super::super::personal_root::synchronize(&mut state));
    let channel = Uuid::new_v4();
    let ui = &mut state.domains.ui.state;
    ui.view = ViewState::Channels;
    ui.navigation_history = vec![ViewState::Library];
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
    player.external_mpv_snapshot = Some(snapshot);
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
                active_ticket: Some(ticket.clone()),
            },
        )
        .unwrap();
    state.domains.ui.state.channels.personal_runtime = Some(runtime);
    let c = &mut state.domains.ui.state.channels.personal_playback;
    c.pending = Some(pending);
    c.pending_target = Some(channel);
    c.mode = mode.clone();
    if matches!(case, Case::Continuation) {
        let fence = ContinuationFence::capture(&state);
        let c = &mut state.domains.ui.state.channels.personal_playback;
        c.transition = Some(Transition::Finite(ChannelCommand::Start {
            channel_id: channel,
        }));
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
        id: ticket.ticket.session_id,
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
                    session_revision: Some(4),
                    replayed: false,
                    directive_current: true,
                },
            }),
        },
        channel,
    )
}

#[tokio::test]
async fn accepted_personal_exit_restores_retained_origin_without_stealing_continuations()
 {
    for case in [
        Case::Exit,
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
        if matches!(case, Case::Exit) {
            assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
            assert!(matches!(
                state.domains.ui.state.navigation_history.as_slice(),
                [ViewState::Library]
            ));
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
            assert!(state.domains.ui.state.playback_origin.is_none());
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
            assert!(
                state.domains.ui.state.playback_origin.is_some(),
                "{case:?}"
            );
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
        });
        c.sending = true;

        // One production Back captures before suspension. Its real output goes
        // through the root queue while the earlier checkpoint Context is in flight.
        let back = update_player(&mut state, PlayerMessage::NavigateBack);
        assert!(back.events.is_empty());
        assert!(state.domains.player.state.channel_suspended);
        let mut stream = iced_runtime::task::into_stream(back.task).unwrap();
        let Some(iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Channels(ChannelsMessage::PersonalPlayback(
                Message::Engine(command),
            )),
        ))) = stream.next().await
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
        assert!(state.domains.ui.state.playback_origin.is_some());

        // No network task is polled: admission uses the existing Runtime and
        // later engine state cannot replace the payload captured by that Back.
        state
            .domains
            .player
            .state
            .external_mpv_snapshot
            .as_mut()
            .unwrap()
            .position = Duration::from_secs(99);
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
        assert!(state.domains.ui.state.playback_origin.is_none());
        assert!(state.domains.player.state.current_media_id.is_none());
    }
}
