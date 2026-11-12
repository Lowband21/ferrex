//! D→B source Exit settlement through the real personal port and controlled HTTP.
//! Native snapshots are factual fixture samples; no physical output is claimed.
use super::*;
use crate::remote::{self, Message as RemoteMessage};
use ferrex_core::player_prelude::MediaIDLike;
use ferrex_remote_core::wire as remote_wire;
use std::time::Instant;

#[tokio::test]
async fn rejected_or_not_dispatched_source_exit_preserves_only_the_current_native_source()
 {
    for paused in [false, true] {
        for dispatched in [false, true] {
            for replacement in ["none", "back", "ordinary", "same-channel"] {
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
                active.status = if paused {
                    PersonalSessionStatus::Paused
                } else {
                    PersonalSessionStatus::Playing
                };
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
                    let mut reject =
                        rejected("channel_session_revision_changed");
                    reject.gate = Some(gate);
                    let mut values = vec![reject];
                    if replacement == "none" {
                        values.push(ok(NegotiatedChannelModeResponse {
                            mode: mode.clone(),
                            sessions: vec![ChannelSessionDocument::Personal(
                                active.clone(),
                            )],
                        }));
                    }
                    values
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
                state
                    .domains
                    .player
                    .state
                    .external_mpv_snapshot
                    .as_mut()
                    .unwrap()
                    .state = if paused {
                    PlaybackState::Paused
                } else {
                    PlaybackState::Playing
                };
                state.domains.player.state.identified_playback=Some(ferrex_player_playback::channel_mode::IdentifiedPlaybackBinding::PersonalChannel(installed.clone()));
                state.domains.ui.state.channels.mode.mode = mode.clone();
                state.domains.ui.state.channels.device_id = device;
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
                let frames =
                    remote::retain_test_source(&mut state, source.clone());
                let exit_id = Uuid::new_v4();
                let exit = remote_wire::Command {
                    id: exit_id,
                    intent: None,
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
                assert!(state.domains.player.state.channel_suspended);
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
                let response = if dispatched {
                    let response = tokio::spawn(first_output(task));
                    let (_, body) = observed.recv().await.unwrap();
                    assert_eq!(body["command_id"], exit_id.to_string());
                    assert_eq!(body["command"]["kind"], "exit");
                    Some(response)
                } else {
                    None
                };
                if replacement != "none" {
                    drop(remote::local_start(&mut state));
                    if replacement == "back" {
                        drop(crate::update::update(
                            &mut state,
                            DomainMessage::Player(
                                crate::domains::player::messages::PlayerMessage::Stop,
                            ),
                        ));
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
                if let Some(response) = response {
                    release.send(()).unwrap();
                    let task = reduce(&mut state, response.await.unwrap());
                    drain_http(&mut state, task).await;
                } else {
                    drop(release);
                    let error = ferrex_player_api::channels::PersonalChannelError::protocol(
                        ferrex_player_api::channels::PersonalDelivery::NotDispatched,
                    );
                    let task = personal_playback::update(
                        &mut state,
                        personal_playback::Message::Context(
                            exit_id,
                            Err(error),
                        ),
                    );
                    drain_http(&mut state, task).await;
                }
                drop(remote::update(&mut state, RemoteMessage::Tick));
                server.await.unwrap();
                let mut frames = frames.lock().await;
                let mut rejected = false;
                while let Ok(frame) = frames.try_recv() {
                    if matches!(frame,remote_wire::ClientFrame::Result {command,result:remote_wire::CommandResult::Err {..}} if command==exit_id)
                    {
                        rejected = true;
                    }
                }
                assert!(
                    rejected,
                    "D must report the exact failed source Exit: dispatched={dispatched}, replacement={replacement}"
                );
                assert_eq!(
                    (
                        state.domains.player.state.playback_attempt,
                        state.domains.player.state.current_media_id,
                        state.domains.player.state.playback_context.clone()
                    ),
                    expected,
                    "replacement={replacement}"
                );
                if replacement == "none" {
                    assert!(
                        !state.domains.player.state.channel_suspended,
                        "unchanged source must resume its intended native state: paused={paused},dispatched={dispatched}"
                    );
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
                }
            }
        }
    }
}
