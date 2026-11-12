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

struct Exchange {
    status: u16,
    response: Value,
    gate: Option<oneshot::Receiver<()>>,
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
async fn fixture(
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
async fn first_output(task: Task<DomainMessage>) -> DomainMessage {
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
        _ => Task::none(),
    }
}
async fn drain_http(state: &mut State, task: Task<DomainMessage>) {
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
fn ticket(channel: Uuid, generation: u64) -> ChannelPlaybackTicket {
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
fn session(ticket: ChannelPlaybackTicket, revision: u64) -> ChannelSession {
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
    state.domains.ui.state.channels.personal_playback =
        personal_playback::Controller::new(
            client.personal_channel_api().unwrap(),
        );
    state.domains.ui.state.channels.device_id = Uuid::new_v4();
    state
}
fn native(state: &mut State, ticket: &ChannelPlaybackTicket) {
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
    state.domains.player.state.external_mpv_snapshot = Some(snapshot);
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
    let mut cleanup = ok(ChannelCommandResponse {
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
    drop(reduce(&mut state, message));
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
            .contains("Play this channel here")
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
                    (ChannelsMessage::RetryCommand, 0) => true,
                    (ChannelsMessage::RecoverControl { skip: true }, 1) => true,
                    (ChannelsMessage::RecoverControl { skip: false }, 2) =>
                        true,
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
