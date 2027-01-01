//! A controller may ask the rendering desktop to promote its private
//! order. Only that desktop can supply the play, cursor and prior receipt.
use super::*;
use ferrex_remote_core::devices::DeviceSession;

type Begin = fn(&mut State) -> Task<DomainMessage>;

#[derive(Default)]
pub(super) struct Promotion {
    begin: Option<Begin>,
    pub advertised: Option<DeviceSession>,
    pending: Option<(DevicePrompt, Instant, orders::Start)>,
}

pub fn order_add(state: &mut State, begin: Option<Begin>) {
    state.remote.party.promotion.begin = begin;
    publish(state);
}

pub(super) fn active(state: &State) -> bool {
    let p = &state.remote.party.promotion;
    p.advertised.is_some() || p.begin.is_some() || p.pending.is_some()
}

pub(super) fn current_session(state: &State) -> Option<DeviceSession> {
    let session = state.remote.state.session.as_ref()?;
    if state.remote.party.promotion.begin.is_none()
        || state.remote.party.receiver.is_none()
        || !state.remote.linked
        || !collection_groups(state)
        || super::active(state)
        || (orders::session(state) != Some(session.item.id)
            && !state
                .domains
                .player
                .state
                .current_media_id
                .is_some_and(|id| *id.as_uuid() == session.item.id))
    {
        return None;
    }
    Some(session.into())
}

pub(super) fn publish(state: &mut State) {
    let session = current_session(state);
    if state.remote.party.promotion.advertised != session {
        state.remote.party.promotion.advertised = session;
        if collection_groups(state) {
            state.remote.send(ClientFrame::Intent {
                id: Uuid::new_v4(),
                intent: Intent::Party {
                    request: PartyRequest::OrderOutput { session },
                },
            });
        }
    }
}

fn decline(state: &mut State, prompt: DevicePrompt) -> Task<DomainMessage> {
    request(
        state,
        PartyRequest::DeclineDevice {
            ticket: prompt.ticket,
        },
    )
}

pub fn cancel_order_add(state: &mut State) -> Task<DomainMessage> {
    if let Some((prompt, ..)) = state.remote.party.promotion.pending.take() {
        return decline(state, prompt);
    }
    Task::none()
}

pub(super) fn prepare(
    state: &mut State,
    prompt: DevicePrompt,
    session: Option<&Session>,
) -> Task<DomainMessage> {
    if session.map(DeviceSession::from) != prompt.expected
        || current_session(state) != prompt.expected
        || state.remote.party.confirm.is_some()
        || view(state).joining
        || state.remote.party.promotion.pending.is_some()
    {
        return decline(state, prompt);
    }
    let at = Instant::now();
    if prompt.local_request.is_some() {
        return if state.remote.party.client.local_device_prompt(prompt) {
            begin(state, prompt, at)
        } else {
            decline(state, prompt)
        };
    }
    if !state.remote.state.accepts_remote_start
        && !session.is_some_and(|s| s.control_only)
    {
        return decline(state, prompt);
    }
    let panel = open(state);
    state.remote.party.confirm =
        orders::receiver(state, orders::Offer::Promote(prompt, at));
    panel
}

pub(super) fn begin(
    state: &mut State,
    prompt: DevicePrompt,
    at: Instant,
) -> Task<DomainMessage> {
    let Some(start) = state
        .remote
        .party
        .promotion
        .begin
        .filter(|_| current_session(state) == prompt.expected)
    else {
        return decline(state, prompt);
    };
    let guard =
        orders::Start::capture(state, orders::Destination::Receiver, |_| {
            Task::none()
        });
    state.remote.party.promotion.pending = Some((prompt, at, guard));
    start(state)
}

pub(super) fn take(state: &mut State) -> Result<Option<Uuid>, ()> {
    let Some((prompt, at, guard)) = state.remote.party.promotion.pending.take()
    else {
        return Ok(None);
    };
    if at.elapsed() >= Duration::from_secs(30)
        || !guard.current(state)
        || current_session(state) != prompt.expected
    {
        drop(decline(state, prompt));
        return Err(());
    }
    Ok(Some(prompt.ticket))
}
