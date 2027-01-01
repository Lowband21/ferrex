//! A collection page supplies only its identity and reviewed revision.
//! The server constructs the order and checks the reader for every offer.
use super::*;

pub fn collection_groups(state: &State) -> bool {
    state.remote.party.client.collection_groups()
}

pub(super) fn capture(state: &State) -> Option<orders::Start> {
    if let Some(retire) = state.remote.party.receiver {
        Some(orders::Start::capture(
            state,
            orders::Destination::Receiver,
            retire,
        ))
    } else if state.domains.player.state.idle()
        && orders::session(state).is_none()
    {
        Some(orders::Start::capture(
            state,
            orders::Destination::Idle,
            |_| Task::none(),
        ))
    } else {
        None
    }
}

pub(super) fn ask(state: &mut State, offer: orders::Offer) {
    let Some(start) = capture(state) else {
        state.remote.party.notice = Some(
            "Stop playback on this screen before joining a collection group.",
        );
        return;
    };
    confirm(
        state,
        Confirm::Receiver {
            id: Uuid::new_v4(),
            start,
            offer,
        },
        "party-open",
    );
}

fn available(state: &State, collection: Uuid, revision: u64) -> bool {
    collection_groups(state)
        && !collection.is_nil()
        && i64::try_from(revision).is_ok()
        && !view(state).joining
        && !active(state)
}

pub fn list_collection(
    state: &mut State,
    collection: Uuid,
    revision: u64,
) -> Task<DomainMessage> {
    if !available(state, collection, revision) {
        return Task::none();
    }
    let panel = open(state);
    ask(state, orders::Offer::List(collection, revision));
    panel
}

pub fn find_collection_group(
    state: &mut State,
    collection: Uuid,
    revision: u64,
) -> Task<DomainMessage> {
    if !available(state, collection, revision) {
        return Task::none();
    }
    let panel = open(state);
    Task::batch([
        panel,
        request(
            state,
            PartyRequest::FindCollection {
                collection,
                revision,
            },
        ),
    ])
}

/// A page refresh may learn just whether to draw Join. It must never
/// open the party panel, start playback or reuse a ticket on a later click.
pub(super) struct Probe {
    page: (Uuid, u64),
    sent: Instant,
    request: Option<Uuid>,
    confirmed: Option<Instant>,
}

pub fn collection_group_available(
    state: &State,
    collection: Uuid,
    revision: u64,
) -> bool {
    available(state, collection, revision)
        && state.remote.party.probe.as_ref().is_some_and(|p| {
            p.page == (collection, revision)
                && p.confirmed
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(20))
        })
}

fn send(state: &mut State, request: PartyRequest) -> Uuid {
    let id = Uuid::new_v4();
    state.remote.send(ClientFrame::Intent {
        id,
        intent: Intent::Party { request },
    });
    id
}

fn clear(state: &mut State) {
    if let Some(admission) =
        state.remote.party.probe.take().and_then(|p| p.request)
    {
        send(state, PartyRequest::Cancel { admission });
    }
}

pub fn refresh_collection_group(
    state: &mut State,
    collection: Uuid,
    revision: u64,
) -> Task<DomainMessage> {
    if !available(state, collection, revision)
        || state.remote.party.confirm.is_some()
        || view(state).routing.is_some()
        || state.remote.party.probe.as_ref().is_some_and(|p| {
            p.page == (collection, revision)
                && p.sent.elapsed() < Duration::from_secs(12)
        })
    {
        return Task::none();
    }
    let confirmed = state
        .remote
        .party
        .probe
        .as_ref()
        .filter(|p| p.page == (collection, revision))
        .and_then(|p| p.confirmed);
    clear(state);
    let request = send(
        state,
        PartyRequest::FindCollection {
            collection,
            revision,
        },
    );
    state.remote.party.probe = Some(Probe {
        page: (collection, revision),
        sent: Instant::now(),
        request: Some(request),
        confirmed,
    });
    Task::none()
}

pub(super) fn observe(state: &mut State, input: &PartyInput) -> bool {
    let Some(probe) = &mut state.remote.party.probe else {
        return false;
    };
    match input {
        PartyInput::Received { event } => {
            let (request, found) = match event {
                PartyEvent::CollectionOffer { request, .. } => (request, true),
                PartyEvent::Refused { request, .. } => (request, false),
                _ => return false,
            };
            if probe.request == Some(*request) {
                probe.confirmed = found.then_some(probe.sent);
                probe.request = None;
                return true;
            }
        }
        PartyInput::Welcome { .. } | PartyInput::Disconnected => {
            state.remote.party.probe = None
        }
        PartyInput::Request {
            request: PartyRequest::Discover,
        } => {}
        PartyInput::Request { .. } | PartyInput::Prepare { .. } => clear(state),
        _ => {}
    }
    false
}

pub(super) fn label(group: &CollectionGroup) -> String {
    let name = group.screen.as_ref().unwrap_or(&group.host);
    format!(
        "Group {} · {} · {} listening",
        group.ordinal,
        name.as_str(),
        group.listening
    )
}

pub(super) fn choose(state: &mut State, choices: Vec<CollectionGroup>) {
    let received = Instant::now();
    if let [choice] = choices.as_slice() {
        ask(
            state,
            orders::Offer::Join(choice.ticket, choice.partial, received),
        );
    } else if !choices.is_empty() {
        let Some(start) = capture(state) else {
            state.remote.party.notice = Some(
                "Stop playback on this screen before joining a collection group.",
            );
            return;
        };
        confirm(
            state,
            Confirm::Groups {
                choices,
                received,
                start,
            },
            "party-open",
        );
    }
}

pub(super) fn select(state: &mut State, ticket: Uuid) -> Task<DomainMessage> {
    if let Some(Confirm::Groups {
        choices,
        received,
        start,
    }) = &state.remote.party.confirm
        && let Some(group) = choices.iter().find(|g| g.ticket == ticket)
        && received.elapsed() < Duration::from_secs(30)
        && start.current(state)
        && state.remote.linked
    {
        let offer = orders::Offer::Join(ticket, group.partial, *received);
        ask(state, offer);
    }
    Task::none()
}
