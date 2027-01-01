//! Offline playback has its own time-limited local authorization. A
//! library receipt can expire first. Only the exact downloaded copy can
//! be checked or handed over here. The online queue stays unavailable.
use super::*;

fn local_only(state: &State) -> bool {
    !state.interface_mode.is_tenfoot()
        && !state.endpoint.draining()
        && !crate::remote::party::active(state)
        && state.orders.current.is_none()
        && state.orders.authority.is_none()
        && state.orders.opening.is_none()
        && state.orders.admission.is_none()
}

pub(crate) fn can_switch_copy(state: &State) -> bool {
    player::can_offer_switch(state)
        || (local_only(state)
            && state.orders.prompt.is_none()
            && !state.orders.leaving()
            && catalog::downloads::offline_player(state)
            && state.domains.player.state.has_internal_session())
}

pub(super) fn admit(state: &mut State, message: &catalog::Message) -> bool {
    if !matches!(message, catalog::Message::Device(..))
        || !can_switch_copy(state)
    {
        return false;
    }
    let Some(title) = bridge::launch_title(state, message) else {
        return false;
    };
    let launch = Launch::Catalog(Box::new(message.clone()));
    state.orders.ask(
        state.domains.player.state.playback_attempt,
        title,
        Confirmation::Switch(launch),
    );
    true
}

fn copy(launch: &Launch) -> Option<&catalog::Message> {
    let Launch::Catalog(event) = launch else {
        return None;
    };
    matches!(event.as_ref(), catalog::Message::Device(..))
        .then_some(event.as_ref())
}

pub(super) fn prompt(state: &State) -> bool {
    local_only(state) && catalog::downloads::offline_player(state)
        && state.orders.prompt.as_ref().is_some_and(|p|{
            p.attempt==state.domains.player.state.playback_attempt &&
                matches!(&p.request,Confirmation::Switch(l)|Confirmation::Checking(l,_) if copy(l).is_some_and(|m|bridge::launch_title(state,m).is_some()))
        })
}

/// Only the three responses to the switch dialog can pass this gate.
/// Each still has to match the random prompt ID and playback attempt.
pub(super) fn answers(state: &State, action: &Action) -> bool {
    matches!(
        action,
        Action::Cancel(_) | Action::Confirm(_) | Action::Preflight(..)
    ) && prompt(state)
}

pub(super) fn synchronize(state: &mut State) -> Option<Task<DomainMessage>> {
    if !local_only(state) {
        return None;
    }
    if state.orders.prompt.is_some() {
        if !prompt(state) {
            state.orders.prompt = None;
        }
        return Some(Task::none());
    }
    let message = copy(state.orders.pending.as_ref()?)?;
    // The reader may have settled by now. The request still needs the
    // same device, account, list, page, entry, and unexpired pin.
    if bridge::launch_title(state, message).is_none() {
        state.orders = Controller::default();
        return Some(Task::none());
    }
    Some(player::handoff(state))
}
