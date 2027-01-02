//! Controlled HTTP and patched native-input regressions for the desktop repairs.
use super::*;
use ferrex_core::{api::types::ApiResponse, player_prelude::AuthToken};
use ferrex_player_api::{ApiClient, ApiClientAdapter};
use ferrex_player_playback::{
    channel_mode::PlaybackContext,
    contract::{
        PlaybackCapabilities, PlaybackSnapshot, PlaybackState, PlaybackTarget,
        SessionGeneration,
    },
};
use futures::StreamExt;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{mpsc, oneshot},
};

pub(super) struct Exchange {
    pub(super) status: u16,
    pub(super) response: Value,
    pub(super) gate: Option<oneshot::Receiver<()>>,
}
fn ok(response: impl serde::Serialize) -> Exchange {
    Exchange {
        status: 200,
        response: serde_json::to_value(ApiResponse::success(response)).unwrap(),
        gate: None,
    }
}
fn rejected(code: &str) -> Exchange {
    Exchange {
        status: 409,
        response: json!({"error":{"status":409,"delivery":"rejected","code":code,"message":"fixture rejection"}}),
        gate: None,
    }
}
pub(super) async fn fixture(
    exchanges: Vec<Exchange>,
) -> (
    Arc<ApiClient>,
    mpsc::UnboundedReceiver<(String, Value)>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = Arc::new(ApiClient::new(format!(
        "http://{}",
        listener.local_addr().unwrap()
    )));
    client
        .set_token(Some(AuthToken {
            access_token: "desktop-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 900,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    let (sent, observed) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        for mut exchange in exchanges {
            let (mut socket, _) = tokio::time::timeout(
                std::time::Duration::from_secs(15),
                listener.accept(),
            )
            .await
            .unwrap()
            .unwrap();
            let mut bytes = Vec::new();
            let end = loop {
                let mut buffer = [0; 4096];
                let count = socket.read(&mut buffer).await.unwrap();
                assert!(count > 0 && bytes.len() < 65536);
                bytes.extend_from_slice(&buffer[..count]);
                if let Some(end) =
                    bytes.windows(4).position(|v| v == b"\r\n\r\n")
                {
                    let header = String::from_utf8_lossy(&bytes[..end]);
                    let length = header
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        break end + 4;
                    }
                }
            };
            let header = String::from_utf8_lossy(&bytes[..end]);
            let route = header.lines().next().unwrap().to_string();
            let body = if bytes.len() == end {
                Value::Null
            } else {
                serde_json::from_slice(&bytes[end..]).unwrap()
            };
            if exchange
                .response
                .pointer("/data/receipt/command_id")
                .and_then(Value::as_str)
                == Some("__request_command__")
            {
                exchange.response["data"]["receipt"]["command_id"] =
                    body["command_id"].clone();
            }
            sent.send((route, body)).unwrap();
            if let Some(gate) = exchange.gate.take() {
                gate.await.unwrap();
            }
            let body = exchange.response.to_string();
            socket.write_all(format!("HTTP/1.1 {} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", exchange.status, body.len()).as_bytes()).await.unwrap();
        }
    });
    (client, observed, server)
}
pub(super) async fn first_output(task: Task<DomainMessage>) -> DomainMessage {
    let mut stream =
        iced_runtime::task::into_stream(task).expect("HTTP task exists");
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(message) = action {
            return message;
        }
    }
    panic!("HTTP task produced no result");
}
fn reduce(state: &mut State, message: DomainMessage) -> Task<DomainMessage> {
    match message {
        DomainMessage::Ui(UiMessage::Channels(message)) => {
            update(state, message).task
        }
        DomainMessage::Player(message) => {
            crate::domains::player::update::update_player(state, message).task
        }
        _ => Task::none(),
    }
}
pub(super) async fn drain_http(state: &mut State, task: Task<DomainMessage>) {
    let mut tasks = vec![task];
    let mut count = 0;
    while let Some(task) = tasks.pop() {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            continue;
        };
        while let Some(action) = stream.next().await {
            count += 1;
            assert!(count < 64, "bounded HTTP/reducer drainage");
            if let iced_runtime::Action::Output(message) = action {
                tasks.push(reduce(state, message));
            }
        }
    }
}
pub(crate) fn ticket(channel: Uuid, generation: u64) -> ChannelPlaybackTicket {
    ChannelPlaybackTicket {
        channel_id: channel,
        session_id: Uuid::new_v4(),
        directive_id: Uuid::new_v4(),
        occurrence_id: Uuid::new_v4(),
        server_generation: generation,
        lease_epoch: None,
        media_id: MediaID::default(),
        resume_position_ms: 42_000,
    }
}
pub(crate) fn session(
    ticket: ChannelPlaybackTicket,
    revision: u64,
) -> ChannelSession {
    ChannelSession {
        id: ticket.session_id,
        channel_id: ticket.channel_id,
        revision,
        lineup: ChannelLineup {
            id: Uuid::new_v4(),
            definition_revision: 1,
            content_hash: "desktop-fixture".into(),
            entries: vec![ChannelEntry {
                occurrence_id: ticket.occurrence_id,
                media_id: ticket.media_id,
                source_media_id: ticket.media_id,
                title: "Fixture episode".into(),
                duration_ms: Some(60000),
                resume_position_ms: 42000,
                locked: false,
            }],
        },
        cursor: 0,
        has_started: true,
        position_ms: 42000,
        duration_ms: Some(60000),
        status: ChannelSessionStatus::Playing,
        ticket: Some(ticket),
        last_engine_generation: None,
        last_event_sequence: None,
    }
}
fn channel_state(client: Arc<ApiClient>) -> State {
    let mut state = State::new("http://127.0.0.1:9".into());
    state.api_service = Arc::new(ApiClientAdapter::new(client.clone()));
    // Returned HTTP Tasks are epoch/server scoped through the production root.
    state.domains.ui.state.channels.epoch = Uuid::new_v4();
    state.domains.ui.state.channels.server_url = Some(state.server_url.clone());
    state.domains.ui.state.channels.personal_playback =
        personal_playback::Controller::new(
            client.personal_channel_api().unwrap(),
        );
    state.domains.ui.state.channels.device_id = Uuid::new_v4();
    state
}
#[tokio::test]
async fn channel_shortcuts_only_request_source_access() {
    let mut page = json!({
        "version": 1, "now": 10, "start": 0, "end": 600, "total": 0,
        "channels": [], "sources": [],
    });
    let disabled = ok(&page);
    page["sources"] = json!([{
        "id": Uuid::new_v4(), "name": "Local", "in_use": 0, "can_record": false
    }]);
    // A viewing-only source on an older server may have neither listings
    // nor the newer recordings_available field.
    let available = ok(&page);
    let late = ok(&page);
    page["sources"] = json!([]);
    page["recordings_available"] = json!(true);
    let archive = ok(&page);
    let missing = Exchange {
        status: 404,
        response: json!({}),
        gate: None,
    };
    let (client, mut requests, server) =
        fixture(vec![disabled, available, archive, missing, late]).await;
    let mut state = channel_state(client);
    state.domains.ui.state.view = ViewState::Channels;
    let inactive = broadcast::check_access(&mut state);
    assert!(iced_runtime::task::into_stream(inactive).is_none());
    state.domains.ui.state.channels.personal.visible = true;
    for (live, saved) in
        [(false, false), (true, true), (false, true), (false, false)]
    {
        let read = broadcast::check_access(&mut state);
        drain_http(&mut state, read).await;
        let request = requests.recv().await.unwrap().0;
        assert!(request.starts_with("GET /api/v1/live/guide?"));
        assert!(request.contains("limit=0"));
        assert!(request.contains(&format!("channel={}", Uuid::nil())));
        let mut screen = iced_test::Simulator::new(view(&state));
        assert_eq!(screen.find("Live TV").is_ok(), live);
        assert_eq!(screen.find("Recordings").is_ok(), saved);
        assert!(state.domains.ui.state.channels.error.is_none());
    }
    let response = first_output(broadcast::check_access(&mut state)).await;
    state.domains.ui.state.channels.epoch = Uuid::new_v4();
    drop(reduce(&mut state, response));
    let mut screen = iced_test::Simulator::new(view(&state));
    assert!(screen.find("Live TV").is_err());
    assert!(screen.find("Recordings").is_err());
    server.await.unwrap();
}

pub(crate) fn native(state: &mut State, ticket: &ChannelPlaybackTicket) {
    state.domains.player.state.playback_context =
        PlaybackContext::Channel(ticket.clone().into());
    state.domains.player.state.current_media_id = Some(ticket.media_id);
    state.domains.ui.state.view = ViewState::Player;
    let generation = SessionGeneration::new(7);
    state.domains.player.state.playback_generation = generation;
    let mut snapshot = PlaybackSnapshot::new(
        generation,
        PlaybackTarget::MPV_VULKAN_COMPOSITED,
        PlaybackCapabilities::default(),
    );
    snapshot.state = PlaybackState::Playing;
    state.domains.player.state.test_snapshot = Some(snapshot);
}

#[tokio::test]
async fn cancelled_original_http_stays_pending_until_receipt_then_matching_cleanup()
 {
    let channel = Uuid::new_v4();
    let id = Uuid::new_v4();
    let cleanup_id = Uuid::new_v4();
    let device = Uuid::new_v4();
    let acquired = ChannelMode {
        revision: 10,
        active_channel_id: Some(channel),
        device_id: Some(device),
        generation: 2,
    };
    let granted = ticket(channel, 2);
    let response = ChannelCommandResponse {
        mode: acquired.clone(),
        session: Some(session(granted.clone(), 5)),
        directive: Some(granted),
    };
    let released = ChannelMode {
        revision: 11,
        generation: 3,
        ..Default::default()
    };
    let (original_release, held_original) = oneshot::channel();
    let (cleanup_release, held_cleanup) = oneshot::channel();
    let mut original = ok(response);
    original.gate = Some(held_original);
    let mut cleanup = ok(ChannelCommandResponse::<MediaID> {
        mode: released,
        session: None,
        directive: None,
    });
    cleanup.gate = Some(held_cleanup);
    let (client, mut observed, server) = fixture(vec![original, cleanup]).await;
    let mut state = channel_state(client);
    state.domains.ui.state.channels.device_id = device;
    state.domains.ui.state.channels.remote_operation =
        Some(remote_playback::Operation {
            id,
            channel,
            ..Default::default()
        });
    let task = send_command_with_id(
        &mut state,
        ChannelCommand::Resume {
            channel_id: channel,
        },
        Some(id),
    );
    let original = tokio::spawn(first_output(task));
    let (_, request) = observed.recv().await.unwrap();
    assert_eq!(request["command_id"], id.to_string());
    drop(remote_playback::cancel_and_exit(
        &mut state, channel, id, cleanup_id,
    ));
    assert_eq!(
        remote_playback::cancellation_status(&state, channel, id),
        remote_playback::CancellationStatus::Pending
    );
    // Replace the visible operation and install independent ordinary playback.
    // An empty mode read is not evidence about the still-held original POST.
    drop(remote_playback::resume(
        &mut state,
        Uuid::new_v4(),
        false,
        false,
        Uuid::new_v4(),
    ));
    state.domains.player.state.begin_playback_attempt();
    state.domains.player.state.playback_context = PlaybackContext::Ordinary;
    let replacement = MediaID::default();
    state.domains.player.state.current_media_id = Some(replacement);
    let attempt = state.domains.player.state.playback_attempt;
    assert_eq!(
        remote_playback::cancellation_status(&state, channel, id),
        remote_playback::CancellationStatus::Pending
    );
    original_release.send(()).unwrap();
    let task = reduce(&mut state, original.await.unwrap());
    let cleanup = tokio::spawn(first_output(task));
    let (_, request) = observed.recv().await.unwrap();
    assert_eq!(request["command_id"], cleanup_id.to_string());
    assert_eq!(request["expected_mode_revision"], 10);
    assert_eq!(request["expected_session_revision"], 5);
    assert_eq!(
        request["command"],
        json!({"kind":"exit","observation":null})
    );
    assert_eq!(
        remote_playback::cancellation_status(&state, channel, id),
        remote_playback::CancellationStatus::Pending
    );
    cleanup_release.send(()).unwrap();
    let task = reduce(&mut state, cleanup.await.unwrap());
    drain_http(&mut state, task).await;
    server.await.unwrap();
    assert_eq!(
        remote_playback::cancellation_status(&state, channel, id),
        remote_playback::CancellationStatus::Released
    );
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    assert_eq!(
        state.domains.player.state.current_media_id,
        Some(replacement)
    );
    assert!(matches!(
        state.domains.player.state.playback_context,
        PlaybackContext::Ordinary
    ));
}

#[tokio::test]
async fn executed_cleanup_cannot_exit_a_newer_same_or_different_channel_owner()
{
    for (same, personal) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let channel = Uuid::new_v4();
        let id = Uuid::new_v4();
        let cleanup_id = Uuid::new_v4();
        let device = Uuid::new_v4();
        let acquired = ChannelMode {
            revision: 10,
            active_channel_id: Some(channel),
            device_id: Some(device),
            generation: 2,
        };
        let newer_channel = if same { channel } else { Uuid::new_v4() };
        let newer = ChannelMode {
            revision: 20,
            active_channel_id: Some(newer_channel),
            device_id: Some(device),
            generation: 4,
        };
        let (client, mut observed, server) = fixture(vec![
            rejected("channel_mode_revision_changed"),
            ok(ChannelModeResponse {
                mode: newer.clone(),
                sessions: vec![],
            }),
        ])
        .await;
        let mut state = channel_state(client);
        state.domains.ui.state.channels.mode.mode = acquired.clone();
        state.domains.ui.state.channels.remote_operation =
            Some(remote_playback::Operation {
                id,
                channel,
                submitted: true,
                personal,
                ..Default::default()
            });
        remote_playback::accepted(
            &mut state.domains.ui.state.channels,
            id,
            &acquired,
            Some(5),
            None,
        );
        let task = remote_playback::cancel_and_exit(
            &mut state, channel, id, cleanup_id,
        );
        // The immutable cleanup was already prepared. Newer native/server input
        // appears before its actual HTTP dispatch; the CAS must preserve it.
        let newer_ticket = ticket(newer_channel, 4);
        native(&mut state, &newer_ticket);
        state.domains.ui.state.channels.mode.mode = newer.clone();
        let before = state.domains.player.state.playback_attempt;
        drain_http(&mut state, task).await;
        server.await.unwrap();
        let (_, request) = observed.recv().await.unwrap();
        assert_eq!(request["expected_mode_revision"], 10);
        assert_eq!(request["command_id"], cleanup_id.to_string());
        let (read, _) = observed.recv().await.unwrap();
        assert!(read.starts_with("GET "));
        assert!(observed.try_recv().is_err());
        assert_eq!(
            remote_playback::cancellation_status(&state, channel, id),
            remote_playback::CancellationStatus::Superseded
        );
        assert_eq!(state.domains.ui.state.channels.mode.mode, newer);
        assert_eq!(state.domains.player.state.playback_attempt, before);
        assert_eq!(
            state.domains.player.state.playback_context,
            PlaybackContext::Channel(newer_ticket.into())
        );
    }
}

#[tokio::test]
async fn definite_finite_resume_rejection_admits_exactly_one_explicit_takeover()
{
    let channel = Uuid::new_v4();
    let device = Uuid::new_v4();
    let granted = ticket(channel, 4);
    let mode = ChannelMode {
        revision: 7,
        active_channel_id: Some(channel),
        device_id: Some(device),
        generation: 4,
    };
    let response = ChannelCommandResponse {
        mode: mode.clone(),
        session: Some(session(granted.clone(), 9)),
        directive: Some(granted.clone()),
    };
    let (client, mut observed, server) = fixture(vec![
        rejected("channel_playback_owned_by_another_device"),
        ok(response),
    ])
    .await;
    let mut state = channel_state(client);
    state.domains.ui.state.channels.device_id = device;
    let task = update(
        &mut state,
        ChannelsMessage::Command(ChannelCommand::Resume {
            channel_id: channel,
        }),
    )
    .task;
    let message = first_output(task).await;
    // The failure schedules an ownership read only for a matching native old
    // observation, so this no-player refusal has no unrelated GET.
    let refused = state
        .domains
        .ui
        .state
        .channels
        .commands
        .pending
        .as_ref()
        .unwrap()
        .command_id;
    drop(reduce(&mut state, message));
    assert_eq!(
        state.domains.ui.state.channels.takeover_offer,
        Some((channel, refused))
    );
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
            .contains("Moving playback here will stop it there")
    );
    let task = update(
        &mut state,
        ChannelsMessage::Command(ChannelCommand::TakeOver {
            channel_id: channel,
        }),
    )
    .task;
    let message = first_output(task).await;
    // Admit the accepted response; native metadata installation is a separate gate.
    drop(reduce(&mut state, message));
    server.await.unwrap();
    let (_, resume) = observed.recv().await.unwrap();
    let (_, takeover) = observed.recv().await.unwrap();
    assert_eq!(resume["command"]["kind"], "resume");
    assert_eq!(takeover["command"]["kind"], "take_over");
    assert_ne!(resume["command_id"], takeover["command_id"]);
    assert!(observed.try_recv().is_err());
    assert_eq!(
        state.domains.ui.state.channels.mode.sessions[0]
            .ticket
            .as_ref(),
        Some(&granted)
    );
    assert!(state.domains.ui.state.channels.commands.pending.is_none());
}

#[tokio::test]
async fn ending_a_failed_run_takes_a_fresh_confirmation_for_the_same_delivery()
{
    use iced::keyboard::key::Named;
    fn key(state: &State, keys: &[Named]) -> ChannelsMessage {
        let mut ui = iced_test::Simulator::new(with_player_recovery(
            state,
            text("Behind recovery").into(),
        ));
        for key in keys {
            ui.tap_key(*key);
        }
        let mut commands = ui.into_messages().filter_map(|m| match m {
            DomainMessage::Ui(UiMessage::Channels(message)) => Some(message),
            _ => None,
        });
        let first = commands.next().expect("one recovery action");
        assert!(commands.next().is_none());
        first
    }
    for tenfoot in [false, true] {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.interface_mode = if tenfoot {
            crate::state::InterfaceMode::TenFoot
        } else {
            crate::state::InterfaceMode::Desktop
        };
        let current = ticket(Uuid::new_v4(), 2);
        native(&mut state, &current);
        let channels = &mut state.domains.ui.state.channels;
        channels.mode.mode.active_channel_id = Some(current.channel_id);
        channels.mode.sessions = vec![session(current, 5)];
        channels.error = Some("Playback failed".into());
        let saved = "Fixture episode · Saved at 0:42";
        {
            let mut recovery = iced_test::Simulator::new(with_player_recovery(
                &state,
                text("Background").into(),
            ));
            assert!(recovery.find(saved).is_ok());
        }
        let skip = key(&state, &[Named::Tab, Named::Enter]);
        drop(update(&mut state, skip.clone()));
        assert!(state.domains.ui.state.channels.recovery_end.is_some());
        drop(update(&mut state, skip.clone()));
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        let confirm = key(&state, &[Named::Tab, Named::Enter]);
        let cancel = key(&state, &[Named::Enter]);
        assert!(matches!(
            cancel,
            ChannelsMessage::PlayerRecovery(PlayerRecovery::Cancel(_))
        ));
        drop(update(&mut state, cancel));
        drop(update(&mut state, skip));
        drop(update(&mut state, confirm));
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        let confirm = key(&state, &[Named::Tab, Named::Enter]);
        assert!(matches!(
            confirm,
            ChannelsMessage::PlayerRecovery(PlayerRecovery::Finish(_))
        ));
        // Same programme, newer delivery. A delayed OK cannot end it.
        state.domains.ui.state.channels.mode.sessions[0]
            .ticket
            .as_mut()
            .unwrap()
            .directive_id = Uuid::new_v4();
        assert_eq!(update(&mut state, confirm).task.units(), 0);
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        assert!(matches!(
            key(&state, &[Named::Enter]),
            ChannelsMessage::PlayerRecovery(PlayerRecovery::Retry(_))
        ));
        let mut recovery = iced_test::Simulator::new(with_player_recovery(
            &state,
            text("Background").into(),
        ));
        assert!(recovery.find(saved).is_err());
        assert!(recovery.find("Skip last title").is_err());
    }
}

#[tokio::test]
async fn lost_navigation_reply_cannot_queue_a_skip_of_the_next_title() {
    let mut state = State::new("http://127.0.0.1:9".into());
    let current = ticket(Uuid::new_v4(), 2);
    native(&mut state, &current);
    let request = ChannelCommandRequest {
        command_id: Uuid::new_v4(),
        expected_mode_revision: 1,
        expected_session_revision: Some(5),
        expected_definition_revision: None,
        device_id: Uuid::new_v4(),
        command: ChannelCommand::PreviousItem {
            ticket: current.clone(),
            observation: None,
        },
    };
    let channels = &mut state.domains.ui.state.channels;
    channels.mode.sessions = vec![session(current, 5)];
    channels.mode.mode.active_channel_id =
        Some(channels.mode.sessions[0].channel_id);
    channels.commands.begin(request.clone()).unwrap();
    channels.error = Some("The reply was lost.".into());
    let mut ui = iced_test::Simulator::new(with_player_recovery(
        &state,
        text("Background").into(),
    ));
    assert!(ui.find("Skip last title").is_err());
    ui.tap_key(iced::keyboard::key::Named::Tab);
    ui.tap_key(iced::keyboard::key::Named::Enter);
    assert!(ui.into_messages().any(|m| matches!(
        m,
        DomainMessage::Ui(UiMessage::Channels(
            ChannelsMessage::PlayerRecovery(PlayerRecovery::Exit(_))
        ))
    )));
    let stale =
        update(&mut state, ChannelsMessage::RecoverControl { skip: true });
    assert_eq!(stale.task.units(), 0);
    let channels = &state.domains.ui.state.channels;
    assert!(channels.recovery_after_settlement.is_none());
    assert_eq!(channels.commands.pending.as_ref(), Some(&request));
}

#[tokio::test]
async fn recovery_native_keys_activate_each_action_and_isolate_the_player() {
    use iced::keyboard::key::Named;
    for tenfoot in [false, true] {
        for (keys, expected) in [
            (vec![Named::Enter], 0),
            (vec![Named::Tab, Named::Enter], 1),
            (vec![Named::ArrowRight, Named::ArrowRight, Named::Enter], 2),
            (vec![Named::Escape], 2),
            (vec![Named::Tab, Named::Tab, Named::Tab, Named::Enter], 0),
        ] {
            let mut state = State::new("http://127.0.0.1:9".into());
            state.interface_mode = if tenfoot {
                crate::state::InterfaceMode::TenFoot
            } else {
                crate::state::InterfaceMode::Desktop
            };
            let current = ticket(Uuid::new_v4(), 2);
            native(&mut state, &current);
            state.domains.ui.state.channels.mode.mode.active_channel_id =
                Some(current.channel_id);
            state.domains.ui.state.channels.mode.sessions =
                vec![session(current, 5)];
            state.domains.ui.state.channels.error =
                Some("Could not advance the channel.".into());
            let underlying: Element<'_, DomainMessage> = crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                button("Underlying play").on_press(UiMessage::from(ChannelsMessage::Start).into()),
                UiMessage::from(ChannelsMessage::Start).into(), 1.0, "underlying-play");
            let mut ui = iced_test::Simulator::new(with_player_recovery(
                &state, underlying,
            ));
            for key in keys {
                assert_eq!(ui.tap_key(key), iced::event::Status::Captured);
            }
            let actions: Vec<_> = ui
                .into_messages()
                .filter_map(|m| match m {
                    DomainMessage::Ui(UiMessage::Channels(m)) => Some(m),
                    _ => None,
                })
                .collect();
            assert_eq!(actions.len(), 1);
            assert!(
                match (&actions[0], expected) {
                    (
                        ChannelsMessage::PlayerRecovery(PlayerRecovery::Retry(
                            _,
                        )),
                        0,
                    )
                    | (
                        ChannelsMessage::PlayerRecovery(PlayerRecovery::Skip(
                            _,
                        )),
                        1,
                    )
                    | (
                        ChannelsMessage::PlayerRecovery(PlayerRecovery::Exit(
                            _,
                        )),
                        2,
                    ) => true,
                    _ => false,
                },
                "tenfoot={tenfoot}: {actions:?}"
            );
        }
    }
}

pub(super) async fn personal_cancelled_cleanup_executes_http() {
    let channel = Uuid::new_v4();
    let id = Uuid::new_v4();
    let cleanup = Uuid::new_v4();
    let device = Uuid::new_v4();
    let acquired = ChannelMode {
        revision: 10,
        active_channel_id: Some(channel),
        device_id: Some(device),
        generation: 2,
    };
    let released = ChannelMode {
        revision: 11,
        generation: 3,
        ..Default::default()
    };
    let response = NegotiatedChannelCommandResponse {
        mode: released,
        session: None,
        directive: None,
        receipt: ChannelCommandReceipt {
            command_id: cleanup,
            mode_revision: 11,
            session_revision: None,
            replayed: false,
            directive_current: false,
        },
    };
    let (client, mut observed, server) = fixture(vec![ok(response)]).await;
    let mut state = channel_state(client);
    state.domains.ui.state.channels.mode.mode = acquired.clone();
    state.domains.ui.state.channels.remote_operation =
        Some(remote_playback::Operation {
            id,
            channel,
            personal: true,
            submitted: true,
            ..Default::default()
        });
    remote_playback::accepted(
        &mut state.domains.ui.state.channels,
        id,
        &acquired,
        Some(5),
        None,
    );
    state.domains.player.state.playback_context = PlaybackContext::Ordinary;
    let before = state.domains.player.state.playback_attempt;
    let task =
        remote_playback::cancel_and_exit(&mut state, channel, id, cleanup);
    drain_http(&mut state, task).await;
    server.await.unwrap();
    let (route, request) = observed.recv().await.unwrap();
    assert!(route.contains("personal_channels_version=1"));
    assert_eq!(request["command_id"], cleanup.to_string());
    assert_eq!(request["expected_mode_revision"], 10);
    assert_eq!(request["expected_session_revision"], 5);
    assert_eq!(
        request["command"],
        json!({"kind":"exit","observation":null})
    );
    assert_eq!(
        remote_playback::cancellation_status(&state, channel, id),
        remote_playback::CancellationStatus::Released
    );
    assert!(state.domains.ui.state.channels.commands.pending.is_none());
    assert_eq!(state.domains.player.state.playback_attempt, before);
    assert!(matches!(
        state.domains.player.state.playback_context,
        PlaybackContext::Ordinary
    ));
}

fn cached_movie(state: &mut State, ticket: &mut ChannelPlaybackTicket) {
    use ferrex_model::{LibraryId, Media, MovieBatchId};
    let library = LibraryId(Uuid::new_v4());
    let movie = ferrex_player_api::testing::media_fixtures::movie_reference(
        library,
        MovieBatchId::new(1).unwrap(),
        1,
    );
    ticket.media_id = MediaID::Movie(movie.id);
    *state.media_repo.write() =
        Some(ferrex_player_repository::MediaRepo::new_empty());
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(Media::Movie(Box::new(movie)), &library)
        .unwrap();
}
#[tokio::test]
async fn cancelled_remote_ticket_does_not_suppress_fresh_same_channel_local_resume()
 {
    let mut state = State::new("http://127.0.0.1:9".into());
    let channel = Uuid::new_v4();
    let mut fresh = ticket(channel, 4);
    cached_movie(&mut state, &mut fresh);
    let mut old = fresh.clone();
    old.directive_id = Uuid::new_v4();
    old.server_generation = 2;
    let old_id = Uuid::new_v4();
    state
        .domains
        .ui
        .state
        .channels
        .retained_remote_operations
        .insert(
            old_id,
            remote_playback::Operation {
                id: old_id,
                channel,
                submitted: true,
                cancelled: true,
                directive_id: Some(old.directive_id),
                ..Default::default()
            },
        );
    state.domains.ui.state.channels.mode.sessions =
        vec![session(fresh.clone(), 10)];
    state.domains.ui.state.channels.mode.mode = ChannelMode {
        revision: 12,
        active_channel_id: Some(channel),
        device_id: Some(state.domains.ui.state.channels.device_id),
        generation: 4,
    };
    let before = state.domains.player.state.playback_attempt;
    drop(update(
        &mut state,
        ChannelsMessage::PlayAcknowledged(fresh.clone()),
    ));
    assert_eq!(
        state.domains.player.state.playback_context,
        PlaybackContext::Channel(fresh.clone().into())
    );
    assert!(state.domains.player.state.playback_attempt > before);
    let installed = state.domains.player.state.playback_attempt;
    drop(update(
        &mut state,
        ChannelsMessage::PlayAcknowledged(old.clone()),
    ));
    drop(update(
        &mut state,
        ChannelsMessage::MetadataReady(old, Err("late old hydration".into())),
    ));
    assert_eq!(state.domains.player.state.playback_attempt, installed);
    assert_eq!(
        state.domains.player.state.playback_context,
        PlaybackContext::Channel(fresh.into())
    );
}
#[tokio::test]
async fn authoritative_owner_read_stops_only_the_captured_old_native_attempt() {
    for replacement in [false, true] {
        let mut state = State::new("http://127.0.0.1:9".into());
        let current = ticket(Uuid::new_v4(), 2);
        native(&mut state, &current);
        let local = Uuid::new_v4();
        let other = Uuid::new_v4();
        state.domains.ui.state.channels.device_id = local;
        state
            .domains
            .ui
            .state
            .channels
            .device_names
            .insert(other, "Living room".into());
        state.domains.ui.state.channels.mode.mode = ChannelMode {
            revision: 4,
            active_channel_id: Some(current.channel_id),
            device_id: Some(local),
            generation: 2,
        };
        let captured = state.domains.player.state.playback_attempt;
        if replacement {
            state.domains.player.state.begin_playback_attempt();
            state.domains.player.state.playback_context =
                PlaybackContext::Ordinary;
        }
        let before = state.domains.player.state.playback_attempt;
        drop(update(
            &mut state,
            ChannelsMessage::OwnershipRead {
                attempt: captured,
                response: Ok(NegotiatedChannelModeResponse {
                    mode: ChannelMode {
                        revision: 6,
                        active_channel_id: Some(current.channel_id),
                        device_id: Some(other),
                        generation: 3,
                    },
                    sessions: vec![],
                }),
            },
        ));
        assert_eq!(state.domains.player.state.playback_attempt, before);
        if replacement {
            assert!(matches!(state.domains.ui.state.view, ViewState::Player));
            assert!(!state.domains.player.state.channel_suspended);
        } else {
            assert!(
                matches!(&state.domains.ui.state.view, ViewState::VideoError { message, .. } if message.contains("Living room"))
            );
            assert!(state.domains.player.state.channel_suspended);
            assert!(state.domains.player.state.test_snapshot.is_none());
        }
    }
}

#[tokio::test]
async fn personal_remote_resume_and_exit_settle_the_exact_http_operation_with_native_facts()
 {
    use ferrex_player_playback::channel_mode::IdentifiedPlaybackBinding;
    for paused in [false, true] {
        let id = Uuid::new_v4();
        let exit_id = Uuid::new_v4();
        let mut wire: NegotiatedChannelCommandResponse = serde_json::from_value(
            serde_json::from_str::<Value>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../ferrex-server/tests/fixtures/channels/personal-needs-attention.json"))).unwrap()["data"].clone()).unwrap();
        let Some(ChannelSessionDocument::Personal(mut active)) =
            wire.session.take()
        else {
            panic!()
        };
        active.status = PersonalSessionStatus::Playing;
        active.revision = 5;
        active.future.notices.clear();
        let mut installed = active.ticket.clone().unwrap();
        let channel = active.channel_id;
        let device = Uuid::new_v4();
        let mode = ChannelMode {
            revision: 5,
            active_channel_id: Some(channel),
            device_id: Some(device),
            generation: installed.ticket.server_generation,
        };
        // The acknowledged session/ticket/committed item retain all binding relationships.
        let mut seed = State::new("http://127.0.0.1:9".into());
        cached_movie(&mut seed, &mut installed.ticket);
        installed.viewing_binding.canonical_media_key =
            CanonicalMediaKey::Movie {
                provider: ferrex_model::channels::CanonicalProvider::Tmdb,
                movie_id: 1,
            };
        let item = &mut active.current_turn.as_mut().unwrap().items
            [usize::from(active.item_index)];
        item.media_id = installed.ticket.media_id;
        item.canonical_media_key =
            installed.viewing_binding.canonical_media_key.clone();
        item.canonical_series_key = None;
        item.notice = None;
        active.ticket = Some(installed.clone());
        let response = NegotiatedChannelCommandResponse {
            mode: mode.clone(),
            session: Some(ChannelSessionDocument::Personal(active.clone())),
            directive: Some(ChannelPlaybackDirective::Personal(
                installed.clone(),
            )),
            receipt: ChannelCommandReceipt {
                command_id: id,
                mode_revision: 5,
                session_revision: Some(5),
                replayed: false,
                directive_current: true,
            },
        };
        let mut exited = active.clone();
        exited.revision = 6;
        exited.ticket = None;
        exited.status = PersonalSessionStatus::Paused;
        let release = NegotiatedChannelCommandResponse {
            mode: ChannelMode {
                revision: 6,
                generation: mode.generation + 1,
                ..Default::default()
            },
            session: Some(ChannelSessionDocument::Personal(exited)),
            directive: None,
            receipt: ChannelCommandReceipt {
                command_id: exit_id,
                mode_revision: 6,
                session_revision: Some(6),
                replayed: false,
                directive_current: true,
            },
        };
        let (client, mut observed, server) =
            fixture(vec![ok(response), ok(release)]).await;
        let mut state = channel_state(client.clone());
        *state.media_repo.write() = seed.media_repo.write().take();
        state.domains.ui.state.channels.personal_runtime =
            Some(authoring::personal::runtime::Runtime::new(
                client.personal_channel_api().unwrap(),
            ));
        let authority = authoring::personal::model::Authority {
            epoch: state.domains.ui.state.channels.epoch,
            account_id: Uuid::new_v4(),
            server: state.server_url.clone(),
            api_identity: Arc::as_ptr(&state.api_service) as *const () as usize,
        };
        state.domains.ui.state.channels.personal.authority = Some(authority);
        drop(remote_playback::resume(
            &mut state, channel, true, paused, id,
        ));
        assert_eq!(
            remote_playback::status_for_command(&state, channel, id),
            Ok(remote_playback::ChannelRemoteStatus::Pending)
        );
        let mut previous = active.clone();
        previous.revision = 4;
        previous.ticket = None;
        previous.status = PersonalSessionStatus::Paused;
        let task = personal_playback::update(
            &mut state,
            personal_playback::Message::Context(
                id,
                Ok(personal_playback::Context {
                    mode: NegotiatedChannelModeResponse {
                        mode: ChannelMode {
                            revision: 3,
                            ..Default::default()
                        },
                        sessions: vec![ChannelSessionDocument::Personal(
                            previous,
                        )],
                    },
                    definition: PersonalChannelDefinitionV2 {
                        id: channel,
                        schema_version: 2,
                        revision: 1,
                        title: "Personal fixture".into(),
                        archived: false,
                        source_order: SourceOrder::Ordered,
                        turn_length: TurnLength::OneItem,
                        sources: vec![],
                        follow_role: None,
                    },
                    device_id: device,
                }),
            ),
        );
        let message = first_output(task).await;
        let task = reduce(&mut state, message);
        drop(task); // native source resolution is intentionally outside this copied-fact test
        assert_eq!(
            state.domains.player.state.playback_context,
            PlaybackContext::Channel(installed.ticket.clone().into())
        );
        assert!(
            matches!(&state.domains.player.state.identified_playback, Some(IdentifiedPlaybackBinding::PersonalChannel(t)) if t == &installed)
        );
        assert_eq!(state.domains.player.state.start_paused, paused);
        assert_eq!(
            remote_playback::status_for_command(&state, channel, id),
            Ok(remote_playback::ChannelRemoteStatus::Pending),
            "HTTP admission is not native readiness"
        );
        let mut snapshot = PlaybackSnapshot::new(
            state.domains.player.state.playback_generation,
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            PlaybackCapabilities::default(),
        );
        snapshot.state = if paused {
            PlaybackState::Paused
        } else {
            PlaybackState::Playing
        };
        state.domains.player.state.test_snapshot = Some(snapshot);
        assert_eq!(
            remote_playback::status_for_command(&state, channel, id),
            Ok(if paused {
                remote_playback::ChannelRemoteStatus::Paused
            } else {
                remote_playback::ChannelRemoteStatus::Playing
            })
        );
        let task = remote_playback::exit(&mut state, channel, exit_id);
        drain_http(&mut state, task).await;
        assert_eq!(
            remote_playback::status_for_command(&state, channel, exit_id),
            Ok(remote_playback::ChannelRemoteStatus::Exited)
        );
        assert!(matches!(
            state.domains.player.state.playback_context,
            PlaybackContext::Ordinary
        ));
        assert!(state.domains.player.state.current_media_id.is_none());
        server.await.unwrap();
        let (_, resume) = observed.recv().await.unwrap();
        let (_, exit) = observed.recv().await.unwrap();
        assert_eq!(resume["command_id"], id.to_string());
        assert_eq!(resume["command"]["kind"], "resume");
        assert_eq!(exit["command_id"], exit_id.to_string());
        assert_eq!(exit["command"]["kind"], "exit");
        assert!(observed.try_recv().is_err());
    }
}
#[tokio::test]
async fn cancellation_marker_survives_completed_history_pressure_and_late_metadata_task()
 {
    let channel = Uuid::new_v4();
    let old_id = Uuid::new_v4();
    let old = ticket(channel, 1);
    let device = Uuid::new_v4();
    let cleanup_id = Uuid::new_v4();
    let acquired = ChannelMode {
        revision: 1,
        active_channel_id: Some(channel),
        device_id: Some(device),
        generation: 1,
    };
    let mut responses: Vec<_> = vec![ok(ChannelCommandResponse::<MediaID> {
        mode: ChannelMode {
            revision: 2,
            generation: 2,
            ..Default::default()
        },
        session: None,
        directive: None,
    })];
    responses.extend(
        (0..82)
            .map(|i| {
                ok(ChannelCommandResponse::<MediaID> {
                    mode: ChannelMode {
                        revision: i + 3,
                        active_channel_id: None,
                        device_id: Some(device),
                        generation: i + 3,
                    },
                    session: None,
                    directive: None,
                })
            })
            .collect::<Vec<_>>(),
    );
    let (client, mut observed, server) = fixture(responses).await;
    let mut state = channel_state(client);
    state.domains.ui.state.channels.remote_operation =
        Some(remote_playback::Operation {
            id: old_id,
            channel,
            submitted: true,
            cancelled: true,
            directive_id: Some(old.directive_id),
            ..Default::default()
        });
    // A real delayed callback remains reachable while newer operations complete.
    let held = Task::done(DomainMessage::Ui(
        ChannelsMessage::MetadataReady(
            old.clone(),
            Err("held old hydration".into()),
        )
        .into(),
    ));
    remote_playback::metadata(
        &mut state.domains.ui.state.channels,
        old.directive_id,
        true,
    );
    state.domains.ui.state.channels.mode.mode = acquired.clone();
    remote_playback::accepted(
        &mut state.domains.ui.state.channels,
        old_id,
        &acquired,
        Some(1),
        Some(old.directive_id),
    );
    let cleanup = remote_playback::cancel_and_exit(
        &mut state, channel, old_id, cleanup_id,
    );
    drain_http(&mut state, cleanup).await;
    assert_eq!(
        remote_playback::cancellation_status(&state, channel, old_id),
        remote_playback::CancellationStatus::Released
    );
    for i in 0..81 {
        let id = Uuid::new_v4();
        let target = Uuid::from_u128(1000 + i);
        drop(remote_playback::exit(&mut state, target, id));
        let mode = state.domains.ui.state.channels.mode.clone();
        let task = remote_playback::update(
            &mut state,
            remote_playback::Message::Context {
                id,
                response: Ok((mode, vec![], device)),
            },
        );
        drain_http(&mut state, task).await;
        assert_eq!(
            remote_playback::status_for_command(&state, target, id),
            Ok(remote_playback::ChannelRemoteStatus::Exited)
        );
    }
    assert_eq!(
        remote_playback::cancellation_status(&state, channel, old_id),
        remote_playback::CancellationStatus::Released
    );
    assert!(remote_playback::cancelled(&state, old_id));
    assert!(remote_playback::cancelled_ticket(&state, &old));
    assert_eq!(
        state
            .domains
            .ui
            .state
            .channels
            .retained_remote_operations
            .len(),
        1
    );
    let before = state.domains.player.state.playback_attempt;
    drain_http(&mut state, held).await;
    assert_eq!(state.domains.player.state.playback_attempt, before);
    assert!(
        !matches!(&state.domains.player.state.playback_context, PlaybackContext::Channel(t) if t.directive_id == old.directive_id)
    );
    let final_id = Uuid::new_v4();
    let final_channel = Uuid::new_v4();
    drop(remote_playback::exit(&mut state, final_channel, final_id));
    let mode = state.domains.ui.state.channels.mode.clone();
    let task = remote_playback::update(
        &mut state,
        remote_playback::Message::Context {
            id: final_id,
            response: Ok((mode, vec![], device)),
        },
    );
    drain_http(&mut state, task).await;
    server.await.unwrap();
    assert!(
        !state
            .domains
            .ui
            .state
            .channels
            .retained_remote_operations
            .contains_key(&old_id),
        "terminal observed metadata record retires only after its callback ends"
    );
    assert!(!remote_playback::receiver_allowed(
        &state.domains.ui.state.channels,
        old_id
    ));
    let mut completed = 0;
    while observed.try_recv().is_ok() {
        completed += 1;
    }
    assert_eq!(completed, 83);
}

#[tokio::test]
async fn cleanup_rebases_only_after_definite_rejection_and_same_generation_readback()
 {
    for personal in [false, true] {
        for uncertain in [false, true] {
            let channel = Uuid::new_v4();
            let id = Uuid::new_v4();
            let cleanup_id = Uuid::new_v4();
            let device = Uuid::new_v4();
            let acquired = ChannelMode {
                revision: 10,
                active_channel_id: Some(channel),
                device_id: Some(device),
                generation: 2,
            };
            let checkpoint = ChannelMode {
                revision: 12,
                ..acquired.clone()
            };
            let current = ticket(channel, 2);
            let session = session(current, 7);
            let read = if personal {
                let mut response: NegotiatedChannelCommandResponse = serde_json::from_value(
                    serde_json::from_str::<Value>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../ferrex-server/tests/fixtures/channels/personal-needs-attention.json"))).unwrap()["data"].clone()).unwrap();
                let Some(ChannelSessionDocument::Personal(mut session)) =
                    response.session.take()
                else {
                    panic!()
                };
                session.channel_id = channel;
                session.revision = 7;
                ok(NegotiatedChannelModeResponse {
                    mode: checkpoint.clone(),
                    sessions: vec![ChannelSessionDocument::Personal(session)],
                })
            } else {
                ok(NegotiatedChannelModeResponse {
                    mode: checkpoint.clone(),
                    sessions: vec![ChannelSessionDocument::Finite(session)],
                })
            };
            let release_mode = ChannelMode {
                revision: 13,
                generation: 3,
                ..Default::default()
            };
            let mut release = if personal {
                ok(NegotiatedChannelCommandResponse {
                    mode: release_mode,
                    session: None,
                    directive: None,
                    receipt: ChannelCommandReceipt {
                        command_id: Uuid::nil(),
                        mode_revision: 13,
                        session_revision: None,
                        replayed: false,
                        directive_current: false,
                    },
                })
            } else {
                ok(ChannelCommandResponse::<MediaID> {
                    mode: release_mode,
                    session: None,
                    directive: None,
                })
            };
            if personal {
                release.response["data"]["receipt"]["command_id"] =
                    Value::String("__request_command__".into());
            }
            let exchanges = if uncertain {
                vec![
                    Exchange {
                        status: 500,
                        response: json!({"error":{"code":"unknown_failure","status":500,"delivery":"uncertain"}}),
                        gate: None,
                    },
                    rejected("channel_mode_revision_changed"),
                    rejected("channel_mode_revision_changed"),
                    rejected("channel_mode_revision_changed"),
                    read,
                ]
            } else {
                vec![rejected("channel_mode_revision_changed"), read, release]
            };
            let (client, mut observed, server) = fixture(exchanges).await;
            let mut state = channel_state(client);
            state.domains.ui.state.channels.mode.mode = checkpoint;
            state.domains.ui.state.channels.remote_operation =
                Some(remote_playback::Operation {
                    id,
                    channel,
                    personal,
                    submitted: true,
                    ..Default::default()
                });
            remote_playback::accepted(
                &mut state.domains.ui.state.channels,
                id,
                &acquired,
                Some(5),
                None,
            );
            let task = remote_playback::cancel_and_exit(
                &mut state, channel, id, cleanup_id,
            );
            assert_eq!(
                remote_playback::cancel_and_exit(
                    &mut state, channel, id, cleanup_id
                )
                .units(),
                0,
                "repeated cancel joins the dispatched phase"
            );
            drain_http(&mut state, task).await;
            server.await.unwrap();
            let mut posts = vec![];
            while let Ok((route, body)) = observed.try_recv() {
                if route.starts_with("POST ") {
                    posts.push(body);
                }
            }
            assert_eq!(posts[0]["command_id"], cleanup_id.to_string());
            assert_eq!(posts[0]["expected_mode_revision"], 10);
            assert_eq!(posts[0]["expected_session_revision"], 5);
            if uncertain {
                assert_eq!(posts.len(), 4);
                assert!(
                    posts.iter().all(|request| request == &posts[0]),
                    "later rejections cannot rewrite an uncertain cleanup"
                );
                assert_eq!(
                    remote_playback::cancellation_status(&state, channel, id),
                    remote_playback::CancellationStatus::Pending
                );
            } else {
                assert_eq!(posts.len(), 2);
                assert_ne!(posts[1]["command_id"], posts[0]["command_id"]);
                assert_eq!(posts[1]["expected_mode_revision"], 12);
                assert_eq!(posts[1]["expected_session_revision"], 7);
                assert_eq!(
                    posts[1]["command"],
                    json!({"kind":"exit","observation":null})
                );
                assert_eq!(
                    remote_playback::cancellation_status(&state, channel, id),
                    remote_playback::CancellationStatus::Released
                );
                assert_eq!(
                    remote_playback::cancel_and_exit(
                        &mut state, channel, id, cleanup_id
                    )
                    .units(),
                    0
                );
            }
        }
    }
}

#[tokio::test]
async fn finite_automatic_critical_retry_keeps_the_original_request_after_later_rejection()
 {
    for case in ["uncertain_rejected", "uncertain_accepted", "all_rejected"] {
        let release = || {
            ok(ChannelCommandResponse::<MediaID> {
                mode: ChannelMode {
                    revision: 1,
                    generation: 1,
                    ..Default::default()
                },
                session: None,
                directive: None,
            })
        };
        let uncertain = || Exchange {
            status: 500,
            response: json!({"error":{"code":"unknown_failure","status":500,"delivery":"uncertain"}}),
            gate: None,
        };
        let rollback = || Exchange {
            status: 503,
            response: json!({"error":{"code":"channel_retry","status":503,"delivery":"rejected","message":"retry budget"}}),
            gate: None,
        };
        let exchanges = match case {
            "uncertain_rejected" => {
                vec![uncertain(), rollback(), rollback(), rollback(), release()]
            }
            "uncertain_accepted" => vec![uncertain(), release()],
            _ => vec![rollback(), rollback(), rollback(), rollback()],
        };
        let (client, mut observed, server) = fixture(exchanges).await;
        let mut state = channel_state(client);
        let id = Uuid::new_v4();
        let channel = Uuid::new_v4();
        state.domains.ui.state.channels.remote_operation =
            Some(remote_playback::Operation {
                id,
                channel,
                exiting: true,
                ..Default::default()
            });
        let task = send_command_with_id(
            &mut state,
            ChannelCommand::Exit { observation: None },
            Some(id),
        );
        let original = state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .clone()
            .unwrap();
        let message = first_output(task).await;
        drop(reduce(&mut state, message));
        if case == "uncertain_rejected" {
            assert_eq!(
                state.domains.ui.state.channels.commands.pending.as_ref(),
                Some(&original)
            );
            assert_eq!(
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .command_failure
                    .as_ref()
                    .unwrap()
                    .delivery,
                ferrex_player_api::channels::PersonalDelivery::Uncertain
            );
            let task = retry_command(&mut state);
            let message = first_output(task).await;
            drop(reduce(&mut state, message));
            assert!(state.domains.ui.state.channels.commands.pending.is_none());
            assert_eq!(
                remote_playback::status_for_command(&state, channel, id),
                Ok(remote_playback::ChannelRemoteStatus::Exited)
            );
        } else {
            assert!(state.domains.ui.state.channels.commands.pending.is_none());
        }
        server.await.unwrap();
        let mut attempts = vec![];
        while let Ok((route, body)) = observed.try_recv() {
            assert!(route.starts_with("POST "));
            attempts.push(body);
        }
        assert_eq!(
            attempts.len(),
            match case {
                "uncertain_rejected" => 5,
                "uncertain_accepted" => 2,
                _ => 4,
            }
        );
        assert!(attempts.iter().all(|request| request == &attempts[0]));
        assert_eq!(attempts[0]["command_id"], id.to_string());
    }
}

#[tokio::test]
async fn historical_cleanup_receipt_preserves_current_newer_owner_and_wrong_receipt_stays_unknown()
 {
    for case in [
        "same",
        "different",
        "inactive",
        "wrong",
        "held_same",
        "held_different",
        "after_same",
        "after_different",
    ] {
        let channel = Uuid::new_v4();
        let id = Uuid::new_v4();
        let cleanup = Uuid::new_v4();
        let device = Uuid::new_v4();
        let acquired = ChannelMode {
            revision: 10,
            active_channel_id: Some(channel),
            device_id: Some(device),
            generation: 2,
        };
        let newer_channel = if case.contains("different") {
            Uuid::new_v4()
        } else {
            channel
        };
        let current = if case == "inactive" {
            ChannelMode {
                revision: 12,
                generation: 4,
                ..Default::default()
            }
        } else {
            ChannelMode {
                revision: 12,
                active_channel_id: Some(newer_channel),
                device_id: Some(device),
                generation: 4,
            }
        };
        let receipt = || {
            ok(NegotiatedChannelCommandResponse {
                mode: if case == "wrong"
                    || case.starts_with("held_")
                    || case.starts_with("after_")
                {
                    ChannelMode {
                        revision: 11,
                        generation: 3,
                        ..Default::default()
                    }
                } else {
                    current.clone()
                },
                session: None,
                directive: None,
                receipt: ChannelCommandReceipt {
                    command_id: if case == "wrong" {
                        Uuid::new_v4()
                    } else {
                        cleanup
                    },
                    mode_revision: 11,
                    session_revision: None,
                    replayed: !case.starts_with("held_")
                        && !case.starts_with("after_"),
                    directive_current: false,
                },
            })
        };
        let uncertain = Exchange {
            status: 500,
            response: json!({"error":{"code":"unknown_failure","status":500,"delivery":"uncertain"}}),
            gate: None,
        };
        let (release, held) = oneshot::channel();
        let mut replay = receipt();
        replay.gate = Some(held);
        let exchanges = if case == "wrong" {
            vec![
                uncertain,
                replay,
                receipt(),
                receipt(),
                ok(NegotiatedChannelModeResponse {
                    mode: acquired.clone(),
                    sessions: vec![],
                }),
            ]
        } else {
            vec![uncertain, replay]
        };
        let (client, mut observed, server) = fixture(exchanges).await;
        let mut state = channel_state(client);
        state.domains.ui.state.channels.mode.mode = acquired.clone();
        state.domains.ui.state.channels.remote_operation =
            Some(remote_playback::Operation {
                id,
                channel,
                personal: true,
                submitted: true,
                ..Default::default()
            });
        remote_playback::accepted(
            &mut state.domains.ui.state.channels,
            id,
            &acquired,
            Some(5),
            None,
        );
        let task =
            remote_playback::cancel_and_exit(&mut state, channel, id, cleanup);
        let completion = tokio::spawn(first_output(task));
        let (_, first) = observed.recv().await.unwrap();
        let (_, second) = observed.recv().await.unwrap();
        assert_eq!(first, second);
        assert_eq!(first["command_id"], cleanup.to_string());
        let newer_ticket = ticket(newer_channel, 4);
        native(&mut state, &newer_ticket);
        let before = state.domains.player.state.playback_attempt;
        if case.starts_with("held_") {
            drop(update(
                &mut state,
                ChannelsMessage::ModeLoaded(Ok(ChannelModeResponse {
                    mode: current.clone(),
                    sessions: vec![],
                })),
            ));
        }
        release.send(()).unwrap();
        let task = reduce(&mut state, completion.await.unwrap());
        drain_http(&mut state, task).await;
        server.await.unwrap();
        if case.starts_with("after_") {
            // The release fact is already retained, but it has not been consumed.
            assert!(
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .remote_operation
                    .as_ref()
                    .unwrap()
                    .cleanup_settled
            );
            drop(update(
                &mut state,
                ChannelsMessage::ModeLoaded(Ok(ChannelModeResponse {
                    mode: current.clone(),
                    sessions: vec![],
                })),
            ));
        }
        let outcome = remote_playback::cancellation_status(&state, channel, id);
        assert_eq!(
            outcome,
            match case {
                "inactive" => remote_playback::CancellationStatus::Released,
                "wrong" => remote_playback::CancellationStatus::Pending,
                _ => remote_playback::CancellationStatus::Superseded,
            }
        );
        assert_eq!(state.domains.player.state.playback_attempt, before);
        assert_eq!(
            state.domains.player.state.playback_context,
            PlaybackContext::Channel(newer_ticket.into())
        );
        if case != "wrong" {
            assert_eq!(state.domains.ui.state.channels.mode.mode, current);
        }
        if case != "inactive" && case != "wrong" {
            assert_eq!(
                remote_playback::cancel_and_exit(
                    &mut state, channel, id, cleanup
                )
                .units(),
                0
            );
            assert_eq!(
                remote_playback::restore_no_effect(&mut state, id),
                playback_bridge::personal::SourceRestoreStatus::NotApplicable
            );
        }
    }
}

#[tokio::test]
async fn terminal_observed_record_waits_for_actual_native_source_callback_before_retirement()
 {
    let channel = Uuid::new_v4();
    let id = Uuid::new_v4();
    let cleanup = Uuid::new_v4();
    let device = Uuid::new_v4();
    let acquired = ChannelMode {
        revision: 1,
        active_channel_id: Some(channel),
        device_id: Some(device),
        generation: 1,
    };
    let mut exchanges = vec![ok(ChannelCommandResponse::<MediaID> {
        mode: ChannelMode {
            revision: 2,
            generation: 2,
            ..Default::default()
        },
        session: None,
        directive: None,
    })];
    exchanges.extend((0..82).map(|i| {
        ok(ChannelCommandResponse::<MediaID> {
            mode: ChannelMode {
                revision: i + 3,
                generation: i + 3,
                ..Default::default()
            },
            session: None,
            directive: None,
        })
    }));
    let (client, mut observed, server) = fixture(exchanges).await;
    let mut state = channel_state(client);
    let mut old = ticket(channel, 1);
    cached_movie(&mut state, &mut old);
    state.domains.ui.state.channels.mode.mode = acquired.clone();
    state.domains.ui.state.channels.mode.sessions =
        vec![session(old.clone(), 1)];
    state.domains.ui.state.channels.remote_operation =
        Some(remote_playback::Operation {
            id,
            channel,
            submitted: true,
            ..Default::default()
        });
    remote_playback::accepted(
        &mut state.domains.ui.state.channels,
        id,
        &acquired,
        Some(1),
        Some(old.directive_id),
    );
    let held_native =
        update(&mut state, ChannelsMessage::PlayAcknowledged(old.clone())).task;
    let old_attempt =
        state.domains.player.state.pending_source_attempt.unwrap();
    let task =
        remote_playback::cancel_and_exit(&mut state, channel, id, cleanup);
    drain_http(&mut state, task).await;
    assert_eq!(
        remote_playback::cancellation_status(&state, channel, id),
        remote_playback::CancellationStatus::Released
    );
    for _ in 0..81 {
        let next = Uuid::new_v4();
        let target = Uuid::new_v4();
        drop(remote_playback::exit(&mut state, target, next));
        let mode = state.domains.ui.state.channels.mode.clone();
        let task = remote_playback::update(
            &mut state,
            remote_playback::Message::Context {
                id: next,
                response: Ok((mode, vec![], device)),
            },
        );
        drain_http(&mut state, task).await;
        assert_eq!(
            remote_playback::status_for_command(&state, target, next),
            Ok(remote_playback::ChannelRemoteStatus::Exited)
        );
    }
    assert_eq!(
        remote_playback::cancellation_status(&state, channel, id),
        remote_playback::CancellationStatus::Released
    );
    assert!(
        state
            .domains
            .ui
            .state
            .channels
            .retained_remote_operations
            .get(&id)
            .unwrap()
            .native_pending
            .get()
    );
    let before = state.domains.player.state.playback_attempt;
    drain_http(&mut state, held_native).await;
    assert_eq!(state.domains.player.state.playback_attempt, before);
    assert_ne!(
        state.domains.player.state.pending_source_attempt,
        Some(old_attempt)
    );
    let next = Uuid::new_v4();
    let target = Uuid::new_v4();
    drop(remote_playback::exit(&mut state, target, next));
    let mode = state.domains.ui.state.channels.mode.clone();
    let task = remote_playback::update(
        &mut state,
        remote_playback::Message::Context {
            id: next,
            response: Ok((mode, vec![], device)),
        },
    );
    drain_http(&mut state, task).await;
    server.await.unwrap();
    assert!(
        !state
            .domains
            .ui
            .state
            .channels
            .retained_remote_operations
            .contains_key(&id)
    );
    let mut count = 0;
    while observed.try_recv().is_ok() {
        count += 1;
    }
    assert_eq!(count, 83);
}

// D owns this regression; nesting keeps existing transport fixtures test-private.
#[cfg(test)]
#[path = "../../../remote/channel_source_tests.rs"]
mod remote_source_tests;
