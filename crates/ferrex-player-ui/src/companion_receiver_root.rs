//! Foundation-owned composition of the retained receiver. No effect/recovery reducer.
use crate::domains::companion_receiver::shell::Message;
use crate::{common::messages::DomainMessage, state::State};
use iced::Task;
fn inputs(
    state: &State,
) -> (
    Option<ferrex_core::api::types::companion::connected::PlaybackContext>,
    Option<
        ferrex_core::api::types::companion::connected::IdentifiedObservation,
    >,
) {
    crate::domains::ui::playback_ui::ordinary::connected_inputs(state)
}
pub(crate) fn tick(state: &mut State) -> Task<DomainMessage> {
    let (context, progress) = inputs(state);
    let Some(receiver) = state.domains.ui.state.companion_receiver.as_mut()
    else {
        return Task::none();
    };
    receiver
        .tick(
            state.is_authenticated,
            &mut state.domains.player.state,
            context,
            progress,
        )
        .map(DomainMessage::CompanionReceiver)
}
pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    let (context, _) = inputs(state);
    let Some(receiver) = state.domains.ui.state.companion_receiver.as_mut()
    else {
        return Task::none();
    };
    let task = receiver
        .update(message, &mut state.domains.player.state, context)
        .map(DomainMessage::CompanionReceiver);
    // Consume the same coordinator's original Started acknowledgement once,
    // synchronously after its update. No deferred relookup, Begin or new load.
    let started = receiver.take_started_ordinary();
    if let Some(started) = started {
        if crate::domains::ui::playback_ui::ordinary::accept_connected_start(
            state, started,
        ) {
            crate::domains::ui::playback_ui::origin::capture(state);
            ferrex_player_playback::update::PlaybackUiShell::set_player_view(
                &mut state.domains.ui.state,
            );
        } else {
            // The native effect already happened. Preserve original player and
            // reporter facts; never close, replay or describe it as not started.
            state.domains.ui.state.error_message =
                Some("Playback started. Watch record unavailable.".into());
        }
    }
    task
}
pub(crate) fn local_intent(state: &mut State) {
    if let Some(receiver) = state.domains.ui.state.companion_receiver.as_mut() {
        receiver.local_intent(&mut state.domains.player.state);
    }
}
pub(crate) fn revoke(state: &mut State) {
    state.companion_api.invalidate_companion_sessions();
    if let Some(receiver) = state.domains.ui.state.companion_receiver.as_mut() {
        receiver.revoke(&mut state.domains.player.state);
    } else {
        state.domains.player.state.invalidate_companion_execution();
    }
}

/// Close admission before the endpoint owner polls any asynchronous work.
pub fn begin_endpoint_drain(state: &mut State) -> Task<DomainMessage> {
    revoke(state);
    Task::none()
}
pub fn endpoint_drain_status(state: &State) -> crate::endpoint::DrainStatus {
    state
        .domains
        .ui
        .state
        .companion_receiver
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
        DomainMessage::CompanionReceiverTick => None,
        DomainMessage::CompanionReceiver(
            message @ (Message::Runtime(runtime::Message::Completed(_))
            | Message::Runtime(runtime::Message::Reenrolled(_))
            | Message::Bootstrapped(_)),
        ) => Some(message),
        _ => return None,
    };
    let Some(receiver) = state.domains.ui.state.companion_receiver.as_mut()
    else {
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
