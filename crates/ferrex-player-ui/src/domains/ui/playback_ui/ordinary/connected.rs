//! Same normal queue and scoped prepared write, with a receiver-owned boundary.
use super::*;
use crate::companion_receiver_root::normal::{
    self, Ack, Boundary, Owner, Purpose, Response,
};
use crate::domains::companion_receiver::{
    driver::{PausedSource, TransferCheckpoint},
    journal::NormalObservationReceipt,
    runtime::{EofInput, SourceObservationInput},
};
use ferrex_core::api::types::companion::connected::{
    IdentifiedObservation, PlaybackContext as FullContext,
};
use ferrex_player_playback::{
    channel_mode::OrdinaryEngineObservation,
    companion_receiver::NativeEofBoundary,
};

pub(crate) fn can_receive(state: &State) -> bool {
    crate::companion_receiver_root::normal::capacity(
        &state.ordinary_playback.connected,
    )
}
pub(crate) fn hold_eof(
    state: &mut State,
    eof: NativeEofBoundary,
    context: FullContext,
) -> Result<(), NativeEofBoundary> {
    if state.ordinary_playback.connected.is_some() {
        return Err(eof);
    }
    let mut boundary = Boundary::new(Purpose::Eof, context);
    boundary.original_native = Some(eof.readback().binding.clone());
    boundary.original_owner = Some(eof.owner());
    boundary.native = Some(eof);
    state.ordinary_playback.connected = Some(boundary);
    Ok(())
}
fn freeze(
    state: &mut State,
    context: FullContext,
    purpose: Purpose,
    sample: OrdinaryEngineObservation,
) -> Option<SourceObservationInput> {
    let FullContext::Ordinary { binding } = context.clone() else {
        return None;
    };
    if let Some(boundary) = &state.ordinary_playback.connected {
        if boundary.purpose != purpose || boundary.context != context {
            return None;
        }
        if boundary.observation.is_some() {
            return boundary.source_input();
        }
    } else {
        state.ordinary_playback.connected =
            Some(Boundary::new(purpose, context.clone()));
    }
    state.ordinary_playback.connected.as_mut()?.sample =
        Some((sample.local_engine_generation, sample.event_sequence));
    if state.ordinary_playback.begin.is_some()
        || !state.ordinary_playback.writes.is_empty()
    {
        return None;
    }
    let queue = state
        .domains
        .player
        .state
        .ordinary_observations
        .get_mut(&binding.delivery_id)?;
    if queue.binding() != &binding {
        return None;
    }
    if queue.last_sample() != Some(&sample) && !queue.capture(sample.clone()) {
        return None;
    }
    let request = queue.dispatch()?;
    if request.local_engine_generation != sample.local_engine_generation
        || request.event_sequence != sample.event_sequence
        || request.terminal != sample.terminal
    {
        return None;
    }
    let api = capture_api(state).ok()?;
    let prepared = api.prepare_ordinary_observation(&request).ok()?;
    let boundary = state.ordinary_playback.connected.as_mut()?;
    boundary.bytes = prepared.body().to_vec();
    boundary.observation = Some(IdentifiedObservation::Ordinary {
        request: request.clone(),
    });
    let input = boundary.source_input();
    state.ordinary_playback.writes.insert(
        binding.delivery_id,
        Write {
            request,
            prepared,
            api,
            sending: false,
        },
    );
    input
}
pub(crate) fn holds(
    state: &State,
    request: &OrdinaryViewingObservationRequest,
) -> bool {
    state.ordinary_playback.connected.as_ref().is_some_and(|b| {
        let FullContext::Ordinary { binding } = &b.context else {
            return false;
        };
        request.binding == *binding
            && b.sample
                == Some((
                    request.local_engine_generation,
                    request.event_sequence,
                ))
            && request.terminal
                == match b.purpose {
                    Purpose::Eof => OrdinaryViewingTerminal::Eof,
                    Purpose::Source(_) => OrdinaryViewingTerminal::Stop,
                    Purpose::Transfer(_) => OrdinaryViewingTerminal::Heartbeat,
                }
    })
}
pub(crate) fn stage_source(
    state: &mut State,
    source: &PausedSource,
) -> Option<SourceObservationInput> {
    let context = source.snapshot().context.clone()?;
    let position = source.snapshot().position.as_ref()?;
    freeze(
        state,
        context,
        Purpose::Source(source.operation()),
        OrdinaryEngineObservation {
            local_engine_generation: source.native_binding().generation.get(),
            event_sequence: position.event_sequence,
            position_ms: position.position_ms,
            duration_ms: position.duration_ms,
            terminal: OrdinaryViewingTerminal::Stop,
        },
    )
}
pub(crate) fn stage_transfer(
    state: &mut State,
    source: &dyn TransferCheckpoint,
) -> Option<SourceObservationInput> {
    let context = source.snapshot().context.clone()?;
    let position = source.snapshot().position.as_ref()?;
    freeze(
        state,
        context,
        Purpose::Transfer(source.operation()),
        OrdinaryEngineObservation {
            local_engine_generation: source.native_binding().generation.get(),
            event_sequence: position.event_sequence,
            position_ms: position.position_ms,
            duration_ms: position.duration_ms,
            terminal: OrdinaryViewingTerminal::Heartbeat,
        },
    )
}
pub(crate) fn take_eof(state: &mut State) -> Option<EofInput> {
    let b = state.ordinary_playback.connected.as_ref()?;
    if b.purpose != Purpose::Eof {
        return None;
    }
    if b.observation.is_none() {
        let snapshot = &b.native.as_ref()?.readback().snapshot;
        let sample = OrdinaryEngineObservation {
            local_engine_generation: snapshot.generation.get(),
            event_sequence: snapshot.last_sequence?.get(),
            position_ms: snapshot.position.as_millis().min(u64::MAX as u128)
                as u64,
            duration_ms: snapshot
                .duration
                .map(|d| d.as_millis().min(u64::MAX as u128) as u64),
            terminal: OrdinaryViewingTerminal::Eof,
        };
        let context = b.context.clone();
        freeze(state, context, Purpose::Eof, sample);
    }
    state.ordinary_playback.connected.as_mut()?.take_eof()
}
pub(crate) fn restore_eof(state: &mut State, input: EofInput) {
    if let Some(b) = state.ordinary_playback.connected.as_mut() {
        b.returned_eof = Some(input)
    }
}
pub(crate) fn accepted(
    state: &mut State,
    value: crate::companion_receiver_root::normal::Accepted,
) {
    normal::retain_accepted(&mut state.ordinary_playback.connected, value);
    prepare_historical(state);
}
fn prepare_historical(state: &mut State) {
    let Some(b) = state.ordinary_playback.connected.as_ref().filter(|b| {
        b.historical
            && b.accepted
                .as_ref()
                .is_some_and(|value| normal::scope_current(state, &value.scope))
    }) else {
        return;
    };
    let Some(IdentifiedObservation::Ordinary { request }) =
        b.observation.clone()
    else {
        return;
    };
    if state
        .ordinary_playback
        .writes
        .contains_key(&request.binding.delivery_id)
    {
        return;
    }
    let bytes = b.bytes.clone();
    let Ok(api) = capture_api(state) else { return };
    let Ok(prepared) = api.prepare_ordinary_observation(&request) else {
        return;
    };
    if prepared.body() != bytes {
        state.ordinary_playback.error =
            Some(invalid(PersonalDelivery::Uncertain));
        return;
    }
    state.ordinary_playback.writes.insert(
        request.binding.delivery_id,
        Write {
            request,
            prepared,
            api,
            sending: false,
        },
    );
}
pub(crate) fn delegated(
    state: &mut State,
    value: crate::domains::companion_receiver::driver::NormalEofDelegation,
) {
    crate::companion_receiver_root::normal::retain_delegate(
        &mut state.ordinary_playback.connected,
        value,
    )
}
pub(crate) fn submit(state: &mut State) -> Task<DomainMessage> {
    prepare_historical(state);
    if state
        .ordinary_playback
        .connected
        .as_ref()
        .and_then(|b| b.accepted.as_ref())
        .is_some_and(|value| {
            !crate::companion_receiver_root::normal::scope_current(
                state,
                &value.scope,
            )
        })
    {
        return Task::none();
    }
    if state.endpoint.draining() {
        return Task::none();
    }
    let Some(b) = state.ordinary_playback.connected.as_ref() else {
        return Task::none();
    };
    if !b.submit || b.receipt.is_some() {
        return Task::none();
    }
    let Some(IdentifiedObservation::Ordinary { request }) = &b.observation
    else {
        return Task::none();
    };
    let delivery = request.binding.delivery_id;
    let Some(write) = state
        .ordinary_playback
        .writes
        .get_mut(&delivery)
        .filter(|write| write.request == *request)
    else {
        return Task::none();
    };
    if write.sending {
        return Task::none();
    };
    write.sending = true;
    state.ordinary_playback.connected.as_mut().unwrap().submit = false;
    let api = write.api.clone();
    let prepared = write.prepared.clone();
    let command = write.request.command_id;
    Task::perform(async move { api.execute(&prepared).await }, move |value| {
        normal::completed(Owner::Ordinary, command, Response::Ordinary(value))
    })
}
pub(crate) fn complete(
    state: &mut State,
    command: Uuid,
    response: Response,
) -> Task<DomainMessage> {
    let Response::Ordinary(response) = response else {
        return Task::none();
    };
    let Some(b) = state
        .ordinary_playback
        .connected
        .as_ref()
        .filter(|b| b.command() == Some(command))
    else {
        return Task::none();
    };
    let Some(IdentifiedObservation::Ordinary { request }) =
        b.observation.clone()
    else {
        return Task::none();
    };
    let Some(write) = state
        .ordinary_playback
        .writes
        .get_mut(&request.binding.delivery_id)
        .filter(|w| w.request == request)
    else {
        return Task::none();
    };
    write.sending = false;
    let receipt = match response {
        Ok(receipt) => receipt,
        Err(error) if outage::undecided(&error) => {
            return outage::wait(state, error, true);
        }
        Err(error) => {
            state.ordinary_playback.error = Some(error);
            return Task::none();
        }
    };
    let historical = state
        .ordinary_playback
        .connected
        .as_ref()
        .is_some_and(|b| b.historical && b.accepted.is_some());
    let accepted = if historical {
        receipt.command_id == request.command_id
            && receipt.viewing_id == request.binding.viewing_id
            && receipt.accepted_event_sequence == request.event_sequence
            && receipt.viewing_revision > request.expected_viewing_revision
    } else {
        state
            .domains
            .player
            .state
            .ordinary_observations
            .get_mut(&request.binding.delivery_id)
            .is_some_and(|q| q.acknowledge(&request, &receipt))
    };
    if !accepted {
        state.ordinary_playback.error =
            Some(invalid(PersonalDelivery::Uncertain));
        return Task::none();
    }
    state.ordinary_playback.watch_revision = state
        .ordinary_playback
        .watch_revision
        .max(receipt.ordinary_watch_revision);
    let b = state.ordinary_playback.connected.as_mut().unwrap();
    b.receipt = Some(NormalObservationReceipt::Ordinary { receipt });
    b.request_ack();
    outage::answered(state)
}
pub(crate) fn take_ack(state: &mut State) -> Option<(Uuid, Ack)> {
    let b = state.ordinary_playback.connected.as_mut()?;
    let command = b.command()?;
    Some((command, b.ack.take()?))
}
pub(crate) fn restore_ack(state: &mut State, ack: Ack) {
    if let Some(b) = state.ordinary_playback.connected.as_mut() {
        b.ack = Some(ack)
    }
}
pub(crate) fn ack_submitted(state: &mut State) {
    if let Some(b) = state.ordinary_playback.connected.as_mut() {
        b.ack_submitted = true
    }
}
pub(crate) fn ack_returned(
    state: &mut State,
    command: Uuid,
    ready: bool,
) -> Task<DomainMessage> {
    if !ready {
        return Task::none();
    }
    let Some(b) = state
        .ordinary_playback
        .connected
        .as_ref()
        .filter(|b| b.command() == Some(command) && b.receipt.is_some())
    else {
        return Task::none();
    };
    let Some(IdentifiedObservation::Ordinary { request }) = &b.observation
    else {
        return Task::none();
    };
    let delivery = request.binding.delivery_id;
    state.ordinary_playback.writes.remove(&delivery);
    state.ordinary_playback.connected = None;
    state.ordinary_playback.error = None;
    Task::none()
}
