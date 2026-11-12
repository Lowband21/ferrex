//! D→B source Exit settlement through controlled HTTP and the native setter port.
//! The fake acknowledges admitted setters through the real playback event reducer.
use super::*;
use crate::remote::{self, Message as RemoteMessage};
use ferrex_core::player_prelude::MediaIDLike;
use ferrex_player_playback::contract::{
    EventSequence, PlaybackEvent, PlaybackEventEnvelope, reduce_event,
};
use ferrex_remote_core::wire as remote_wire;
use std::{collections::VecDeque, time::Instant};
type Controls = Arc<std::sync::Mutex<(Vec<bool>, VecDeque<bool>)>>;
fn observe(
    state: &mut State,
    paused: bool,
    sequence: u64,
    generation: Option<u64>,
) {
    let snapshot = state
        .domains
        .player
        .state
        .external_mpv_snapshot
        .as_mut()
        .unwrap();
    let generation = generation
        .map(SessionGeneration::new)
        .unwrap_or(snapshot.generation);
    reduce_event(
        snapshot,
        PlaybackEventEnvelope {
            generation,
            sequence: EventSequence::new(sequence),
            event: PlaybackEvent::StateChanged(if paused {
                PlaybackState::Paused
            } else {
                PlaybackState::Playing
            }),
        },
    );
}
fn acknowledge(state: &mut State, controls: &Controls, sequence: u64) {
    let paused = controls
        .lock()
        .unwrap()
        .1
        .pop_front()
        .expect("actual native setter awaiting acknowledgement");
    observe(state, paused, sequence, None);
    let snapshot = state
        .domains
        .player
        .state
        .external_mpv_snapshot
        .as_mut()
        .unwrap();
    let requested = Instant::now();
    snapshot.native_sample =
        Some(ferrex_player_playback::contract::NativePositionSample {
            requested_at: requested,
            sampled_at: requested,
            position: snapshot.position,
            uncertainty: std::time::Duration::ZERO,
        });
}
async fn drain_actual(state: &mut State, task: Task<DomainMessage>) {
    let mut tasks = vec![task];
    let mut count = 0;
    while let Some(task) = tasks.pop() {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            continue;
        };
        while let Some(action) = stream.next().await {
            count += 1;
            assert!(count < 128, "bounded real returned-Task drainage");
            if let iced_runtime::Action::Output(message) = action {
                tasks.push(match message {
                    DomainMessage::Ui(UiMessage::Channels(message)) => {
                        update(state, message).task
                    }
                    DomainMessage::Player(message) => {
                        crate::domains::player::update::update_player(
                            state, message,
                        )
                        .task
                    }
                    DomainMessage::Remote(message) => {
                        remote::update(state, message)
                    }
                    DomainMessage::NoOp => Task::none(),
                    other => crate::update::update(state, other),
                });
            }
        }
    }
}
async fn results(
    frames: &Arc<tokio::sync::Mutex<mpsc::Receiver<remote_wire::ClientFrame>>>,
    id: Uuid,
) -> Vec<remote_wire::CommandResult> {
    let mut frames = frames.lock().await;
    let mut values = vec![];
    while let Ok(frame) = frames.try_recv() {
        if let remote_wire::ClientFrame::Result { command, result } = frame
            && command == id
        {
            values.push(result)
        }
    }
    values
}
#[tokio::test]
async fn failed_source_exit_waits_for_actual_native_restore_and_respects_input_uncertainty_and_deadline()
 {
    for paused in [false, true] {
        for failure in ["not-dispatched", "read-only", "rejected", "uncertain"]
        {
            let dispatched = matches!(failure, "rejected" | "uncertain");
            for replacement in [
                "none",
                "back",
                "ordinary",
                "same-channel",
                "expired",
                "remote-same-channel",
                "remote-other-channel",
                "before-same-channel",
                "before-other-channel",
            ] {
                if dispatched && replacement.starts_with("before-") {
                    continue;
                }
                let mut wire: NegotiatedChannelCommandResponse = serde_json::from_value(
                    serde_json::from_str::<Value>(include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../ferrex-server/tests/fixtures/channels/personal-needs-attention.json"
                    )))
                    .unwrap()["data"]
                        .clone(),
                )
                .unwrap();
                let Some(ChannelSessionDocument::Personal(mut active)) =
                    wire.session.take()
                else {
                    panic!()
                };
                // Start.Paused retains a Playing server session while the
                // captured native source is actually paused.
                active.status = PersonalSessionStatus::Playing;
                let installed = active.ticket.clone().unwrap();
                let channel = active.channel_id;
                let device = Uuid::new_v4();
                let mode = ChannelMode {
                    revision: active.revision,
                    active_channel_id: Some(channel),
                    device_id: Some(device),
                    generation: installed.ticket.server_generation,
                };
                let definition = PersonalChannelDefinitionV2 {
                    id: channel,
                    schema_version: 2,
                    revision: active.definition_revision,
                    title: "Personal fixture".into(),
                    archived: false,
                    source_order: SourceOrder::Ordered,
                    turn_length: TurnLength::OneItem,
                    sources: vec![],
                    follow_role: None,
                };
                let (release, gate) = oneshot::channel();
                let exchanges = if dispatched {
                    let mut first = if failure == "uncertain" {
                        Exchange {
                            status: 500,
                            response: json!({"error":{"code":"unknown_failure","status":500,"delivery":"uncertain"}}),
                            gate: None,
                        }
                    } else {
                        rejected("channel_session_revision_changed")
                    };
                    first.gate = Some(gate);
                    let mut exchanges = vec![first];
                    // Critical Exit retries keep the original request even
                    // after rejection. Every submission needs its own rejection;
                    // a mode-read response must never be consumed by a POST.
                    exchanges.extend(
                        (1..4).map(|_| {
                            rejected("channel_session_revision_changed")
                        }),
                    );
                    if replacement == "none"
                        || replacement == "expired"
                        || replacement.starts_with("remote-")
                    {
                        exchanges.push(ok(NegotiatedChannelModeResponse {
                            mode: mode.clone(),
                            sessions: vec![ChannelSessionDocument::Personal(
                                active.clone(),
                            )],
                        }));
                    }
                    exchanges
                } else {
                    drop(gate);
                    vec![]
                };
                let (client, mut observed, server) = fixture(exchanges).await;
                let mut state = channel_state(client.clone());
                state.domains.ui.state.channels.personal_runtime =
                    Some(authoring::personal::runtime::Runtime::new(
                        client.personal_channel_api().unwrap(),
                    ));
                state.domains.ui.state.channels.personal.authority =
                    Some(authoring::personal::model::Authority {
                        epoch: state.domains.ui.state.channels.epoch,
                        account_id: Uuid::new_v4(),
                        server: state.server_url.clone(),
                        api_identity: Arc::as_ptr(&state.api_service)
                            as *const ()
                            as usize,
                    });
                native(&mut state, &installed.ticket);
                observe(&mut state, paused, 1, None);
                state.domains.player.state.identified_playback=Some(ferrex_player_playback::channel_mode::IdentifiedPlaybackBinding::PersonalChannel(installed.clone()));
                state.domains.ui.state.channels.mode.mode = mode.clone();
                state.domains.ui.state.channels.device_id = device;
                // A real installed source already has its authoritative
                // personal document; the descriptor must not fall back to finite.
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal_playback
                    .retain_queue(definition.clone(), active.clone());
                assert!(
                    matches!(remote_playback::descriptor(&state),Some((id,true,_)) if id==channel)
                );
                let frames: Vec<remote_wire::ServerFrame> =
                    serde_json::from_str(include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../fixtures/remote/server-v1.json"
                    )))
                    .unwrap();
                let mut source = frames
                    .into_iter()
                    .find_map(|frame| {
                        if let remote_wire::ServerFrame::Roster(roster) = frame
                        {
                            roster.devices[0].state.session.clone()
                        } else {
                            None
                        }
                    })
                    .unwrap();
                source.item.id = installed.ticket.media_id.to_uuid();
                source.rendering = if paused {
                    remote_wire::Rendering::Paused
                } else {
                    remote_wire::Rendering::Playing
                };
                source.channel = Some(remote_wire::ChannelSession {
                    channel_id: channel,
                    kind: remote_wire::ChannelKind::Personal,
                    title: remote_wire::Text::new("Personal fixture").unwrap(),
                });
                source.timeline.clock_id = Uuid::nil();
                let account = state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal
                    .authority
                    .as_ref()
                    .unwrap()
                    .account_id;
                let frames = remote::retain_test_source(
                    &mut state,
                    source.clone(),
                    remote_wire::DeviceKey {
                        account_id: account,
                        client_device_id: device,
                    },
                );
                let controls = Arc::new(std::sync::Mutex::new((
                    Vec::<bool>::new(),
                    VecDeque::<bool>::new(),
                )));
                let port = controls.clone();
                playback_bridge::personal::source_restore_test_port(
                    &mut state,
                    move |_, paused| {
                        let mut port = port.lock().unwrap();
                        port.0.push(paused);
                        port.1.push_back(paused);
                        true
                    },
                );
                if replacement.starts_with("before-") {
                    state.domains.ui.state.channels.mode.mode = ChannelMode {
                        revision: mode.revision + 10,
                        active_channel_id: Some(
                            if replacement == "before-same-channel" {
                                channel
                            } else {
                                Uuid::new_v4()
                            },
                        ),
                        device_id: Some(Uuid::new_v4()),
                        generation: mode.generation + 2,
                    };
                }
                let intent = remote_wire::IntentKey {
                    controller: remote_wire::DeviceKey {
                        account_id: account,
                        client_device_id: Uuid::new_v4(),
                    },
                    id: Uuid::new_v4(),
                };
                let exit_id = remote_wire::command_id(
                    Uuid::nil(),
                    intent,
                    b"exit-channel",
                );
                let exit = remote_wire::Command {
                    id: exit_id,
                    intent: Some(intent),
                    body: remote_wire::CommandBody::ExitChannel {
                        session: source.id,
                        channel: source.channel.clone().unwrap(),
                    },
                };
                // Supply the factual read context explicitly; the actual production
                // personal command/HTTP/receipt and D tick paths run below.
                drop(remote::update(
                    &mut state,
                    RemoteMessage::Wire {
                        frame: remote_wire::ServerFrame::Command(exit),
                        received: Instant::now(),
                    },
                ));
                assert!(
                    state
                        .domains
                        .ui
                        .state
                        .channels
                        .remote_operation
                        .as_ref()
                        .is_some_and(|operation| operation.id == exit_id
                            && operation.personal
                            && operation.exiting)
                );
                if replacement.starts_with("before-") {
                    if !controls.lock().unwrap().1.is_empty() {
                        acknowledge(&mut state, &controls, 2);
                    }
                } else {
                    assert!(state.domains.player.state.channel_suspended);
                    assert_eq!(
                        controls.lock().unwrap().0,
                        vec![true],
                        "real source suspension setter admission"
                    );
                    acknowledge(&mut state, &controls, 2);
                }
                let task = if dispatched {
                    personal_playback::update(
                        &mut state,
                        personal_playback::Message::Context(
                            exit_id,
                            Ok(personal_playback::Context {
                                mode: NegotiatedChannelModeResponse {
                                    mode: mode.clone(),
                                    sessions: vec![
                                        ChannelSessionDocument::Personal(
                                            active,
                                        ),
                                    ],
                                },
                                definition,
                                device_id: device,
                            }),
                        ),
                    )
                } else {
                    Task::none()
                };
                let mut submissions = Vec::new();
                let response = if dispatched {
                    let response = tokio::spawn(first_output(task));
                    let (route, body) = observed.recv().await.unwrap();
                    assert!(route.starts_with("POST "));
                    assert_eq!(body["command_id"], exit_id.to_string());
                    assert_eq!(body["command"]["kind"], "exit");
                    submissions.push(body);
                    Some(response)
                } else {
                    None
                };
                if replacement == "expired" {
                    remote::expire_test_command(&mut state, exit_id);
                } else if replacement.starts_with("remote-") {
                    // Authoritative ownership can change before a displaced
                    // native/input event. The captured native IDs stay identical.
                    state.domains.ui.state.channels.mode.mode = ChannelMode {
                        revision: mode.revision + 10,
                        active_channel_id: Some(
                            if replacement == "remote-same-channel" {
                                channel
                            } else {
                                Uuid::new_v4()
                            },
                        ),
                        device_id: Some(Uuid::new_v4()),
                        generation: mode.generation + 2,
                    };
                } else if replacement != "none"
                    && !replacement.starts_with("before-")
                {
                    let task = remote::local_start(&mut state);
                    drain_actual(&mut state, task).await;
                    if replacement == "back" {
                        let task=crate::update::update(&mut state,DomainMessage::Player(crate::domains::player::messages::PlayerMessage::Stop));
                        drain_actual(&mut state, task).await;
                    } else {
                        state.domains.player.state.begin_playback_attempt();
                        let mut ticket = installed.ticket.clone();
                        ticket.directive_id = Uuid::new_v4();
                        ticket.server_generation += 1;
                        native(&mut state, &ticket);
                        state.domains.player.state.identified_playback = None;
                        if replacement == "ordinary" {
                            state.domains.player.state.playback_context =
                                PlaybackContext::Ordinary;
                            state.domains.player.state.current_media_id =
                                Some(MediaID::default());
                        }
                        state.domains.player.state.channel_suspended = false;
                    }
                }
                let expected = (
                    state.domains.player.state.playback_attempt,
                    state.domains.player.state.current_media_id,
                    state.domains.player.state.playback_context.clone(),
                );
                let admitted_before = controls.lock().unwrap().0.len();
                if let Some(response) = response {
                    release.send(()).unwrap();
                    let task = reduce(&mut state, response.await.unwrap());
                    drain_actual(&mut state, task).await;
                } else {
                    drop(release);
                    let delivery = if failure == "read-only" {
                        ferrex_player_api::channels::PersonalDelivery::ReadOnly
                    } else {
                        ferrex_player_api::channels::PersonalDelivery::NotDispatched
                    };
                    let error=ferrex_player_api::channels::PersonalChannelError::protocol(delivery);
                    let task = personal_playback::update(
                        &mut state,
                        personal_playback::Message::Context(
                            exit_id,
                            Err(error),
                        ),
                    );
                    drain_actual(&mut state, task).await;
                }
                let task = remote::update(&mut state, RemoteMessage::Tick);
                drain_actual(&mut state, task).await;
                server.await.unwrap();
                let mut ownership_reads = 0;
                while let Ok((route, body)) = observed.try_recv() {
                    if route.starts_with("POST ") {
                        assert_eq!(
                            body, submissions[0],
                            "immutable Exit retry"
                        );
                        submissions.push(body);
                    } else {
                        assert!(route.starts_with("GET "));
                        assert!(body.is_null());
                        ownership_reads += 1;
                    }
                }
                assert_eq!(submissions.len(), if dispatched { 4 } else { 0 });
                assert_eq!(
                    ownership_reads,
                    usize::from(
                        dispatched
                            && (replacement == "none"
                                || replacement == "expired"
                                || replacement.starts_with("remote-"))
                    )
                );
                if replacement == "none" && failure != "uncertain" {
                    let early = results(&frames, exit_id).await;
                    assert!(
                        early.is_empty(),
                        "old Paused/Playing facts cannot finish the retained Exit error: failure={failure}, replacement={replacement}, paused={paused}; receipts={early:?}; setters={controls:?}; source={:?}; mode={:?}; current_player={:?}; snapshot={:?}",
                        state
                            .domains
                            .ui
                            .state
                            .channels
                            .remote_operation
                            .as_ref()
                            .and_then(|op| op.source_continuation.as_ref()),
                        personal_playback::authoritative_mode(
                            &state.domains.ui.state.channels
                        ),
                        (
                            state.domains.player.state.playback_attempt,
                            state.domains.player.state.playback_generation,
                            state.domains.player.state.playback_context.clone(),
                            state.domains.player.state.current_media_id,
                            state
                                .domains
                                .player
                                .state
                                .identified_playback
                                .clone(),
                            state
                                .domains
                                .player
                                .state
                                .pending_identified_playback
                                .clone(),
                            state.focus.input_generation()
                        ),
                        state.domains.player.state.playback_snapshot()
                    );
                    assert_eq!(
                        controls.lock().unwrap().0.len(),
                        admitted_before + 1
                    );
                    assert_eq!(
                        controls.lock().unwrap().1.front(),
                        Some(&paused)
                    );
                    // A queued observation may have a later sequence while its
                    // actual query predates restore admission. It is not proof.
                    observe(&mut state, paused, 3, None);
                    let task = remote::update(&mut state, RemoteMessage::Tick);
                    drain_actual(&mut state, task).await;
                    assert!(results(&frames, exit_id).await.is_empty());
                    // Wrong generation and duplicate native sequence are real reducer negatives.
                    observe(&mut state, paused, 4, Some(999));
                    observe(&mut state, paused, 2, None);
                    let task = remote::update(&mut state, RemoteMessage::Tick);
                    drain_actual(&mut state, task).await;
                    assert!(results(&frames, exit_id).await.is_empty());
                    acknowledge(&mut state, &controls, 4);
                    let task = remote::update(&mut state, RemoteMessage::Tick);
                    drain_actual(&mut state, task).await;
                    assert!(!state.domains.player.state.channel_suspended);
                    assert_eq!(
                        state
                            .domains
                            .player
                            .state
                            .playback_snapshot()
                            .unwrap()
                            .state,
                        if paused {
                            PlaybackState::Paused
                        } else {
                            PlaybackState::Playing
                        }
                    );
                } else {
                    assert_eq!(
                        controls.lock().unwrap().0.len(),
                        admitted_before,
                        "no restore after {failure}/{replacement}"
                    );
                }
                let receipt = results(&frames, exit_id).await;
                assert!(
                    receipt.iter().any(|result| matches!(
                        result,
                        remote_wire::CommandResult::Err { .. }
                    )),
                    "original Exit terminal Err: {failure}/{replacement}/paused={paused}"
                );
                assert_eq!(
                    (
                        state.domains.player.state.playback_attempt,
                        state.domains.player.state.current_media_id,
                        state.domains.player.state.playback_context.clone()
                    ),
                    expected,
                    "newer native owner preserved: {replacement}"
                );
            }
        }
    }
}
