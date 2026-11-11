//! Foundation-owned composition of the retained receiver. No effect/recovery reducer.
use crate::domains::companion_receiver::shell::Message;
use crate::{common::messages::DomainMessage, state::State};
use iced::Task;
pub(crate) mod normal;
use crate::domains::ui::{channels, playback_ui::ordinary};
use ferrex_core::api::types::{
    channels::*, companion::connected::PlaybackContext,
};
use normal::{Accepted, Ack, AckKind, Owner, Purpose};
pub(crate) fn inputs(
    state: &State,
) -> (
    Option<ferrex_core::api::types::companion::connected::PlaybackContext>,
    Option<
        ferrex_core::api::types::companion::connected::IdentifiedObservation,
    >,
) {
    normal::inputs(state)
}
pub(crate) fn tick(state: &mut State) -> Task<DomainMessage> {
    let (context, progress) = inputs(state);
    let Some(receiver) = state.playback_runtime.operations.as_mut() else {
        return Task::none();
    };
    receiver.live_presence(
        state
            .live_target
            .target
            .as_ref()
            .map(|t| t.receiver.incarnation),
    );
    receiver.native_observation_protocol(
        state.live_target.native_observation_protocol(),
    );
    receiver.process_lifetime(
        state.live_target.process_lease.clone(),
        state.live_target.reliable_protocol(),
    );
    let task = receiver
        .tick(
            state.is_authenticated,
            &mut state.domains.player.state,
            context,
            progress,
        )
        .map(DomainMessage::CompanionReceiver);
    Task::batch([task, pump(state)])
}
pub(crate) fn receiver_update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    let (context, _) = inputs(state);
    state.playback_runtime.operations.as_mut().map_or_else(
        Task::none,
        |receiver| {
            receiver
                .update(message, &mut state.domains.player.state, context)
                .map(DomainMessage::CompanionReceiver)
        },
    )
}
pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    let task = receiver_update(state, message);
    Task::batch([task, pump(state)])
}
/// Runs on the same coordinator, after its original update/tick. Each SDK keeps
/// its own pending request, captured bytes, native return and factual receipt.
pub(crate) fn pump(state: &mut State) -> Task<DomainMessage> {
    let Some(mut receiver) = state.playback_runtime.operations.take() else {
        return Task::none();
    };
    if let Some(authority) = receiver.take_stopped_authority() {
        crate::live_target::accept_native_stop_authority(state, authority);
    }
    if let Some(error) = receiver.take_failure() {
        let message = match error.code.as_deref() {
            Some("receiver_state_unavailable") => {
                "The selected device has not published its playback status. Reconnect it, then select it again."
            }
            Some("context_changed") => {
                "Playback status changed on the selected device. Refresh the device selection and try again."
            }
            Some(
                "positive_executor_closure_required"
                | "executor_closure_changed",
            ) => {
                "The previous desktop session has not been confirmed closed. Close any other Ferrex desktop instance, then reconnect this desktop."
            }
            Some("destination_readiness_required") => {
                "Waiting for the other device to prepare playback."
            }
            Some("destination_closure_required") => {
                "The other device may still be playing. Stop it before restoring playback here."
            }
            Some("source_closure_required" | "source_execution_unresolved") => {
                "The source may still be playing. Reconnect it to finish the move, or choose a separate playback session."
            }
            Some("session_owner_changed" | "session_fence_required") => {
                "Playback moved to another session. Refresh the selected device."
            }
            Some("receiver_busy") => {
                "This device has an unresolved playback operation. Open its recovery options."
            }
            Some("reliable_receiver_upgrade_required") => {
                "Update the other device to move playback reliably."
            }
            _ => {
                "Remote playback could not finish. Its outcome is retained; check the selected device before starting again."
            }
        };
        state.domains.ui.state.error_message = Some(message.into());
    }
    receiver.apply_process_recovery_notice(
        &mut state.domains.ui.state.error_message,
    );
    let mut tasks = Vec::new();
    if !state.endpoint.draining() {
        let capability_current = state
            .domains
            .ui
            .state
            .channels
            .connected_capability
            .as_ref()
            .is_some_and(|(api, _)| api.check_current().is_ok());
        if !capability_current
            && !state.domains.ui.state.channels.connected_capability_loading
        {
            if let Ok(api) = state.api_service.personal_channel_api() {
                state.domains.ui.state.channels.connected_capability_loading =
                    true;
                let captured = api.clone();
                tasks.push(Task::perform(
                    async move {
                        (
                            captured.clone(),
                            captured.receipt_only_supported().await,
                        )
                    },
                    |value| {
                        DomainMessage::CompanionBoundary(
                            normal::Message::capabilities(normal::Once::new(
                                value,
                            )),
                        )
                    },
                ));
            }
        }
        if state
            .domains
            .ui
            .state
            .channels
            .connected_capability
            .as_ref()
            .is_some_and(|(api, supported)| {
                *supported && api.check_current().is_ok()
            })
        {
            receiver.normal_boundary_reporters_installed(
                &mut state.domains.player.state,
            );
        }
        if let Some(source) = receiver.source_observation_needed() {
            let input = match source.snapshot().context.as_ref() {
                Some(PlaybackContext::Ordinary { .. }) => {
                    ordinary::connected::stage_source(state, source)
                }
                Some(PlaybackContext::FiniteChannel { .. }) => {
                    channels::stage_connected_source(state, source)
                }
                Some(PlaybackContext::PersonalChannel { .. }) => {
                    channels::personal_playback::stage_connected_source(
                        state, source,
                    )
                }
                None => None,
            };
            if let Some(input) = input {
                let _ = receiver.offer_source_observation(
                    input,
                    &mut state.domains.player.state,
                );
            }
        }
        if let Some(source) = receiver.transfer_source_observation_needed() {
            let input = match source.snapshot().context.as_ref() {
                Some(PlaybackContext::Ordinary { .. }) => {
                    ordinary::connected::stage_transfer(state, source)
                }
                Some(PlaybackContext::FiniteChannel { .. }) => {
                    channels::stage_connected_transfer(state, source)
                }
                Some(PlaybackContext::PersonalChannel { .. }) => {
                    channels::personal_playback::stage_connected_transfer(
                        state, source,
                    )
                }
                None => None,
            };
            if let Some(input) = input {
                let _ = receiver.offer_transfer_checkpoint(
                    input,
                    &mut state.domains.player.state,
                );
            }
        }
        // Preserve the original full context while the non-cloneable seal waits.
        if state.ordinary_playback.connected.is_none() {
            let context = state
                .ordinary_playback
                .connected_eof
                .as_ref()
                .and_then(|eof| normal::deferred_context(state, eof));
            if context.is_some()
                && let Some(eof) = state.ordinary_playback.connected_eof.take()
            {
                let context = context.unwrap();
                let original = eof.context;
                if let Err(native) =
                    ordinary::connected::hold_eof(state, eof.native, context)
                {
                    normal::defer_eof(state, native, original)
                }
            }
        }
        if state.domains.ui.state.channels.connected_finite.is_none() {
            let context = state
                .domains
                .ui
                .state
                .channels
                .connected_eof
                .as_ref()
                .and_then(|eof| normal::deferred_context(state, eof));
            if context.is_some()
                && let Some(eof) =
                    state.domains.ui.state.channels.connected_eof.take()
            {
                let original = eof.context;
                if let Err(native) = channels::hold_connected_eof(
                    state,
                    eof.native,
                    context.unwrap(),
                ) {
                    normal::defer_eof(state, native, original)
                }
            }
        }
        channels::personal_playback::replay_connected_eof(state);
        for owner in [Owner::Ordinary, Owner::Finite, Owner::Personal] {
            let input = match owner {
                Owner::Ordinary => ordinary::connected::take_eof(state),
                Owner::Finite => channels::take_connected_eof(state),
                Owner::Personal => {
                    channels::personal_playback::take_connected_eof(state)
                }
            };
            if let Some(input) = input
                && let Err(input) =
                    receiver.offer_eof(input, &state.domains.player.state)
            {
                match owner {
                    Owner::Ordinary => {
                        ordinary::connected::restore_eof(state, input)
                    }
                    Owner::Finite => {
                        channels::restore_connected_eof(state, input)
                    }
                    Owner::Personal => {
                        channels::personal_playback::restore_connected_eof(
                            state, input,
                        )
                    }
                }
            }
        }
    }
    // Do not extract another once value until all bounded handoff slots have
    // capacity. Cold/unmatched original facts remain visibly unresolved.
    if ordinary::connected::can_receive(state)
        && channels::can_receive_connected(state)
        && channels::personal_playback::can_receive_connected(state)
    {
        if let Some(value) = receiver.take_accepted_source() {
            accept(
                state,
                Accepted {
                    purpose: Purpose::Source(value.operation),
                    operation: value.operation,
                    scope: value.scope,
                    observation: value.observation,
                    bytes: value.normal_request_bytes,
                },
            );
        }
    }
    if ordinary::connected::can_receive(state)
        && channels::can_receive_connected(state)
        && channels::personal_playback::can_receive_connected(state)
    {
        if let Some(value) = receiver.take_accepted_transfer_source() {
            accept(
                state,
                Accepted {
                    purpose: Purpose::Transfer(value.operation),
                    operation: value.operation,
                    scope: value.scope,
                    observation: value.observation,
                    bytes: value.normal_request_bytes,
                },
            );
        }
    }
    if ordinary::connected::can_receive(state)
        && channels::can_receive_connected(state)
        && channels::personal_playback::can_receive_connected(state)
    {
        if let Some(value) = receiver.take_accepted_eof() {
            accept(
                state,
                Accepted {
                    purpose: Purpose::Eof,
                    operation: value.operation,
                    scope: value.scope,
                    observation: value.eof,
                    bytes: value.normal_request_bytes,
                },
            );
        }
    }
    if ordinary::connected::can_receive(state)
        && channels::can_receive_connected(state)
        && channels::personal_playback::can_receive_connected(state)
    {
        if let Some(value) = receiver.take_normal_eof_delegate() {
            match normal::owner(value.eof()) {
                Owner::Ordinary => ordinary::connected::delegated(state, value),
                Owner::Finite => channels::delegate_connected_eof(state, value),
                Owner::Personal => {
                    channels::personal_playback::delegate_connected_eof(
                        state, value,
                    )
                }
            }
        }
    }
    for owner in [Owner::Ordinary, Owner::Finite, Owner::Personal] {
        tasks.push(match owner {
            Owner::Ordinary => ordinary::connected::submit(state),
            Owner::Finite => channels::submit_connected(state),
            Owner::Personal => {
                channels::personal_playback::submit_connected(state)
            }
        });
        let work = match owner {
            Owner::Ordinary => ordinary::connected::take_ack(state),
            Owner::Finite => channels::take_connected_ack(state),
            Owner::Personal => {
                channels::personal_playback::take_connected_ack(state)
            }
        };
        if let Some((command, ack)) = work {
            let result = match ack.kind {
                AckKind::Source(operation) => receiver
                    .acknowledge_source_observation(operation, ack.receipt)
                    .map_err(|receipt| Ack {
                        kind: AckKind::Source(operation),
                        receipt,
                    }),
                AckKind::Transfer(operation) => receiver
                    .acknowledge_transfer_checkpoint(operation, ack.receipt)
                    .map_err(|receipt| Ack {
                        kind: AckKind::Transfer(operation),
                        receipt,
                    }),
                AckKind::AcceptedEof(operation) => receiver
                    .acknowledge_accepted_eof(operation, ack.receipt)
                    .map_err(|receipt| Ack {
                        kind: AckKind::AcceptedEof(operation),
                        receipt,
                    }),
                AckKind::Delegated(delegate) => receiver
                    .acknowledge_normal_eof(delegate, ack.receipt)
                    .map_err(|(delegate, receipt)| Ack {
                        kind: AckKind::Delegated(delegate),
                        receipt,
                    }),
            };
            match result {
                Ok(task) => {
                    match owner {
                        Owner::Ordinary => {
                            ordinary::connected::ack_submitted(state)
                        }
                        Owner::Finite => {
                            channels::connected_ack_submitted(state)
                        }
                        Owner::Personal => {
                            channels::personal_playback::connected_ack_submitted(
                                state,
                            )
                        }
                    }
                    tasks.push(task.map(move |message| {
                        DomainMessage::CompanionBoundary(
                            normal::Message::ack_returned(normal::Once::new(
                                normal::AckReturn {
                                    owner,
                                    command,
                                    message,
                                },
                            )),
                        )
                    }));
                }
                Err(ack) => match owner {
                    Owner::Ordinary => {
                        ordinary::connected::restore_ack(state, ack)
                    }
                    Owner::Finite => {
                        channels::restore_connected_ack(state, ack)
                    }
                    Owner::Personal => {
                        channels::personal_playback::restore_connected_ack(
                            state, ack,
                        )
                    }
                },
            }
        }
    }
    if !state.endpoint.draining() {
        if let Some(continuation) =
            receiver.take_normal_eof_continuation(&state.domains.player.state)
        {
            if normal::scope_current(state, continuation.scope()) {
                let result=crate::domains::player::update::update_player(state,crate::domains::player::messages::PlayerMessage::EndOfStream);
                tasks.push(normal::finish(state, result));
            }
        }
        if let Some(started) = receiver.take_started_ordinary() {
            if ordinary::accept_connected_start(state, started) {
                show_started(state)
            } else {
                state.domains.ui.state.error_message =
                    Some("Playback started. Watch record unavailable.".into());
            }
        }
        if let Some(started) = receiver.take_started_channel() {
            show_started(state);
            if let (Ok(native), Some(owner), Ok(api)) = (
                state.domains.player.state.companion_readback(),
                state.domains.player.state.native_owner_identity(),
                state.api_service.personal_channel_api(),
            ) {
                let target = match &started.context {
                    PlaybackContext::FiniteChannel { ticket, .. } => {
                        Some((ticket.channel_id, false))
                    }
                    PlaybackContext::PersonalChannel { ticket, .. } => {
                        Some((ticket.ticket.channel_id, true))
                    }
                    _ => None,
                };
                if let Some((channel, personal)) = target {
                    state.domains.ui.state.channels.connected_start =
                        Some((started, native.binding, owner));
                    let auth = state.domains.auth.state.auth_service.clone();
                    let captured = api.clone();
                    tasks.push(Task::perform(async move{
                        let result=async{
                            let mode=captured.mode().await?;
                            let definition=if personal{match captured.definition(channel).await?{ChannelDocument::Personal(d)=>Some(d),_=>return Err(ferrex_player_api::channels::PersonalChannelError::protocol(ferrex_player_api::channels::PersonalDelivery::ReadOnly))}}else{None};
                            let device=auth.current_device_id().await.map_err(|_|ferrex_player_api::channels::PersonalChannelError::protocol(ferrex_player_api::channels::PersonalDelivery::ReadOnly))?;
                            captured.check_current()?;Ok((mode,definition,device))
                        }.await;normal::ChannelRead{api:captured,owner,result}
                    },|value|DomainMessage::CompanionBoundary(normal::Message::channel_read(normal::Once::new(value)))));
                }
            }
        }
        if let Some(idle) = receiver.take_transfer_source_idle() {
            if normal::scope_current(state, &idle.scope)
                && state.domains.player.state.native_owner_identity()
                    == Some(idle.idle_owner)
                && state
                    .domains
                    .player
                    .state
                    .capture_empty_companion_runtime()
                    .is_ok_and(|allocation| {
                        state
                            .domains
                            .player
                            .state
                            .read_empty_companion_runtime(&allocation)
                            .is_ok()
                    })
            {
                let layer =
                    crate::domains::ui::shell_ui::navigation::stopped_layer(
                        state,
                    );
                tasks.push(
                    crate::domains::ui::shell_ui::navigation::playback_ended(
                        state, layer,
                    ),
                );
            }
        }
    }
    state.playback_runtime.operations = Some(receiver);
    Task::batch(tasks)
}
fn accept(state: &mut State, value: Accepted) {
    match normal::owner(&value.observation) {
        Owner::Ordinary => ordinary::connected::accepted(state, value),
        Owner::Finite => channels::accept_connected_packet(state, value),
        Owner::Personal => {
            channels::personal_playback::accept_connected_packet(state, value)
        }
    }
}
fn show_started(state: &mut State) {
    crate::domains::ui::playback_ui::origin::capture(state);
    ferrex_player_playback::update::PlaybackUiShell::set_player_view(
        &mut state.domains.ui.state,
    );
}
pub(crate) fn channel_read(
    state: &mut State,
    value: normal::ChannelRead,
) -> Task<DomainMessage> {
    if state.endpoint.draining() || value.api.check_current().is_err() {
        return Task::none();
    }
    let c = &state.domains.ui.state.channels;
    let Some((start, native, owner)) = c
        .connected_start
        .as_ref()
        .filter(|(_, _, owner)| *owner == value.owner)
    else {
        return Task::none();
    };
    if state.domains.player.state.native_owner_identity() != Some(*owner)
        || !state
            .domains
            .player
            .state
            .companion_readback()
            .is_ok_and(|readback| native.admits_current(&readback.binding))
    {
        return Task::none();
    }
    let Ok((mode, definition, device)) = value.result else {
        state.domains.ui.state.error_message =
            Some("Playback started. Channel record unavailable.".into());
        return Task::none();
    };
    let context = start.context.clone();
    let valid=match context{
        PlaybackContext::FiniteChannel{mode_revision,session_revision,ticket}=>{
            if mode.mode.revision<mode_revision||mode.mode.revision<c.mode.mode.revision||mode.mode.active_channel_id!=Some(ticket.channel_id)||mode.mode.device_id!=Some(device)||device.is_nil()||!mode.sessions.iter().any(|s|matches!(s,ChannelSessionDocument::Finite(s) if s.id==ticket.session_id&&s.revision>=session_revision&&s.ticket.as_ref()==Some(&ticket))){false}else{
                let c=&mut state.domains.ui.state.channels;c.mode=ChannelModeResponse{mode:mode.mode,sessions:mode.sessions.into_iter().filter_map(|s|match s{ChannelSessionDocument::Finite(s)=>Some(s),_=>None}).collect()};c.device_id=device;c.ordinary_selected=false;true
            }
        }
        PlaybackContext::PersonalChannel{mode_revision,session_revision,ticket}=>{
            mode.mode.revision>=mode_revision&&mode.sessions.iter().any(|s|matches!(s,ChannelSessionDocument::Personal(s) if s.id==ticket.ticket.session_id&&s.revision>=session_revision&&s.ticket.as_ref()==Some(&ticket)))&&definition.is_some_and(|d|channels::personal_playback::adopt_connected_start(state,mode,d,device,&ticket))
        }
        _=>false,
    };
    if valid {
        state.domains.ui.state.channels.connected_start = None;
    } else {
        state.domains.ui.state.error_message =
            Some("Playback started. Channel record needs refresh.".into());
    }
    pump(state)
}
pub(crate) fn local_intent(state: &mut State) {
    if let Some(receiver) = state.playback_runtime.operations.as_mut() {
        receiver.local_intent(&mut state.domains.player.state);
    }
}
pub(crate) fn revoke(state: &mut State) {
    state.companion_api.invalidate_companion_sessions();
    if let Some(receiver) = state.playback_runtime.operations.as_mut() {
        receiver.revoke(&mut state.domains.player.state);
    } else {
        state.domains.player.state.invalidate_companion_execution();
    }
}

/// Close admission before the endpoint owner polls any asynchronous work.
pub fn begin_endpoint_drain(state: &mut State) -> Task<DomainMessage> {
    let cleanup = crate::remote::revoke(state);
    revoke(state);
    cleanup
}
pub fn endpoint_drain_status(state: &State) -> crate::endpoint::DrainStatus {
    state
        .playback_runtime
        .operations
        .as_ref()
        .map_or(crate::endpoint::DrainStatus::NoExecutorJoined, |receiver| {
            receiver.endpoint_drain_status()
        })
}
/// Only original once-consumed returns and the existing tick drive drain.
/// Revoked tick reads original native retirement itself; normal reducers stay fenced.
pub fn endpoint_drain_message(
    state: &mut State,
    message: DomainMessage,
) -> Option<Task<DomainMessage>> {
    use crate::domains::companion_receiver::runtime;
    let completion = match message {
        DomainMessage::CompanionBoundary(message)
            if message.is_dispatched_return() =>
        {
            return Some(normal::update(state, message));
        }
        DomainMessage::CompanionReceiverTick => None,
        DomainMessage::CompanionReceiver(
            message @ (Message::Runtime(runtime::Message::Completed(_))
            | Message::Runtime(runtime::Message::Reenrolled(_))
            | Message::Bootstrapped(_)),
        ) => Some(message),
        _ => return None,
    };
    let Some(receiver) = state.playback_runtime.operations.as_mut() else {
        return Some(Task::none());
    };
    Some(
        match completion {
            Some(message) => {
                receiver.update(message, &mut state.domains.player.state, None)
            }
            None => receiver.tick(
                false,
                &mut state.domains.player.state,
                None,
                None,
            ),
        }
        .map(DomainMessage::CompanionReceiver),
    )
}
