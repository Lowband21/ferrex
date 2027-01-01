//! A private picker supplies a target only. Confirmation is bound to the
//! programme visible when the picker opened, including repeat plays.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Destination {
    Invite,
    Devices,
    Receiver,
    Idle,
}

#[derive(Clone)]
pub(super) struct Start {
    pub destination: Destination,
    pub session: Option<Uuid>,
    attempt: u64,
    generation: SessionGeneration,
    pub joined_group: fn(&mut State) -> Task<DomainMessage>,
}

impl Start {
    pub fn capture(
        state: &State,
        destination: Destination,
        joined_group: fn(&mut State) -> Task<DomainMessage>,
    ) -> Self {
        let player = &state.domains.player.state;
        Self {
            destination,
            session: session(state),
            attempt: player.playback_attempt,
            generation: player.playback_generation,
            joined_group,
        }
    }

    pub fn current(&self, state: &State) -> bool {
        let p = &state.domains.player.state;
        self.attempt == p.playback_attempt
            && self.generation == p.playback_generation
            && self.session == session(state)
            && match self.destination {
                Destination::Idle => {
                    state.remote.party.receiver.is_none() && p.idle()
                }
                Destination::Receiver => state.remote.party.receiver.is_some(),
                _ => true,
            }
    }
}

#[derive(Clone)]
pub(super) enum Offer {
    Invitation(PartyRequest),
    List(Uuid, u64),
    Join(Uuid, bool, Instant),
    Output(DevicePrompt, Instant),
    Promote(DevicePrompt, Instant),
}

impl Offer {
    pub fn expired(&self) -> bool {
        matches!(self, Self::Promote(_,at) | Self::Output(_, at) | Self::Join(_, _, at) if at.elapsed() >= Duration::from_secs(30))
    }

    pub fn action(&self) -> &'static str {
        match self {
            Self::Promote(..) => "Add device",
            Self::List(..) => "Play together",
            Self::Join(..) => "Join group",
            _ => "Replace and join",
        }
    }

    pub fn question(&self) -> &'static str {
        match self {
            Self::List(..) => {
                "Play this collection from the beginning? This replaces playback here. People with access can join from the collection page."
            }
            Self::Join(_, true, _) => {
                "Replace playback here and join the group? You’ll wait during items you can’t access."
            }
            Self::Join(..) => {
                "Replace playback here and join this collection’s group?"
            }
            Self::Invitation(PartyRequest::JoinOrder { .. }) => {
                "Some items are unavailable to you. Replace playback here and wait during those items?"
            }
            Self::Invitation(_) => {
                "Replace what’s playing here and join the group?"
            }
            Self::Promote(..) => {
                "Play this queue on another device on your account too? Playback continues here."
            }
            Self::Output(..) => {
                "Another device wants to play a group queue here. Replace what’s playing?"
            }
        }
    }

    pub fn decline(self, state: &mut State) -> Task<DomainMessage> {
        if let Self::Output(prompt, _) | Self::Promote(prompt, _) = self {
            return request(
                state,
                PartyRequest::DeclineDevice {
                    ticket: prompt.ticket,
                },
            );
        }
        Task::none()
    }
}

pub(super) fn receiver(state: &State, offer: Offer) -> Option<Confirm> {
    let retire = state.remote.party.receiver?;
    let start = Start::capture(state, Destination::Receiver, retire);
    Some(Confirm::Receiver {
        id: Uuid::new_v4(),
        start,
        offer,
    })
}

pub(super) fn accept(state: &mut State, clicked: Uuid) -> Task<DomainMessage> {
    if !matches!(&state.remote.party.confirm, Some(Confirm::Receiver { id, .. }) if *id == clicked)
    {
        return Task::none();
    }
    let Some(Confirm::Receiver { start, offer, .. }) =
        state.remote.party.confirm.take()
    else {
        return Task::none();
    };
    if active(state)
        || view(state).joining
        || !start.current(state)
        || offer.expired()
    {
        state.remote.party.notice =
            Some("Playback changed. Try joining again.");
        return offer.decline(state);
    }
    match offer {
        Offer::Invitation(input) => request(state, input),
        Offer::List(collection, revision) => request(
            state,
            PartyRequest::ListCollection {
                collection,
                revision,
            },
        ),
        Offer::Join(ticket, ..) => {
            request(state, PartyRequest::JoinCollection { ticket })
        }
        Offer::Promote(prompt, at) => promotion::begin(state, prompt, at),
        Offer::Output(prompt, _) => prepare(state, prompt, true),
    }
}

pub(super) struct Admission {
    pub room: Uuid,
    pub occurrence: Uuid,
    pub destination: Destination,
    pub retire: Option<Start>,
}

pub(super) fn adopting(state: &State) -> bool {
    state
        .remote
        .party
        .order_panel
        .as_ref()
        .is_some_and(|a| a.retire.is_some())
}

impl Admission {
    pub fn current(&self, state: &State) -> bool {
        current(state).is_some_and(|s| {
            s.room == self.room
                && s.occurrence() == Some(self.occurrence)
                && s.order().is_some()
        })
    }
}

// Keep both catalog leases until the output swap has succeeded. Other
// transitions flush the private renderer just before starting its successor.
pub(super) fn before_swap(
    state: &mut State,
    catalog: bool,
) -> Option<Task<DomainMessage>> {
    let Some(admission) = &state.remote.party.order_panel else {
        return Some(Task::none());
    };
    if !admission.current(state) {
        return None;
    }
    let Some(start) = &admission.retire else {
        return Some(Task::none());
    };
    if !start.current(state) {
        return None;
    }
    if catalog && start.session.is_some() {
        return Some(Task::none());
    }
    let start = state.remote.party.order_panel.as_mut()?.retire.take()?;
    Some((start.joined_group)(state))
}

pub(super) fn session(state: &State) -> Option<Uuid> {
    guest_playback::remote_item(state).map(|item| item.id)
}

pub(super) fn can_leave(room: &PartySnapshot) -> bool {
    !room.host()
        || room.members.len() == 1
        || room.members.iter().any(|s| !s.yours && s.can_host)
}

/// A private picker calls this before it mutates its own order. The callback
/// runs only when this screen explicitly chooses independent playback.
pub fn group_insert(
    state: &mut State,
    target: PlayTarget,
    play_own: fn(&mut State, PlayTarget) -> Task<DomainMessage>,
) -> Option<Task<DomainMessage>> {
    let (room, revision) = order_scope(state)?;
    let task = open(state);
    if current(state).is_some_and(PartySnapshot::listed)
        && !supports_programme_share(state)
    {
        state.remote.party.notice = Some(
            "This group follows the saved collection. Leave to play your own queue.",
        );
        return Some(task);
    }
    if view(state).reconnecting {
        return Some(task);
    }
    confirm(
        state,
        Confirm::Insert {
            id: Uuid::new_v4(),
            room,
            revision,
            target,
            play_own,
        },
        "party-find",
    );
    Some(task)
}

pub(super) fn insert(
    state: &mut State,
    id: Uuid,
    own: bool,
) -> Task<DomainMessage> {
    let Some(Confirm::Insert {
        id: nonce,
        room,
        revision,
        target,
        play_own,
    }) = state.remote.party.confirm.as_ref()
    else {
        return Task::none();
    };
    let Some(active) = current(state) else {
        return Task::none();
    };
    if *nonce != id
        || active.room != *room
        || active.revision != *revision
        || active.order().is_none()
        || view(state).reconnecting
    {
        return Task::none();
    }
    if own && can_leave(active) {
        let target = target.to_owned();
        let play_own = *play_own;
        let leave = withdraw(state);
        let start = play_own(state, target);
        return Task::batch([leave, start]);
    }
    if !own
        && (!active.listed() || supports_programme_share(state))
        && active.can_control()
        && let Some(occurrence) = active.occurrence()
    {
        let command = PartyRequest::OrderInsert {
            room: *room,
            revision: *revision,
            occurrence,
            library: target.reference.library.0,
            item: target.reference.item.0,
            version: target.version,
            episode: match target.kind {
                QueueMedia::Movie => Some(false),
                QueueMedia::Episode => Some(true),
                QueueMedia::Catalog => None,
            },
        };
        state.remote.party.confirm = None;
        state.remote.party.page = Page::Queue;
        return request(state, command);
    }
    Task::none()
}

pub(super) fn navigate(
    state: &mut State,
    command: PartyRequest,
    action: OrderAction,
) -> Task<DomainMessage> {
    let question = match action {
        OrderAction::Skip | OrderAction::Continue => {
            return request(state, command);
        }
        OrderAction::Previous => "Play the previous item for everyone?",
        OrderAction::Next => "Play the next item for everyone?",
    };
    let panel = open(state);
    confirm(
        state,
        Confirm::Playlist {
            id: Uuid::new_v4(),
            question: question.into(),
            request: command,
        },
        "party-people",
    );
    panel
}

pub(super) fn solo_action(
    room: &PartySnapshot,
    choice: &PartyChoice,
) -> Option<Input> {
    room.order()?;
    let PartyChoice::Item { target } = choice else {
        return None;
    };
    can_leave(room).then_some(Input::OwnItem(room.room, room.revision, *target))
}

pub(super) fn play_item(
    state: &mut State,
    room: Uuid,
    revision: u64,
    target: PartyTarget,
) -> Task<DomainMessage> {
    let Some(active) = current(state) else {
        return Task::none();
    };
    let Page::Selection(item) = &state.remote.party.page else {
        return Task::none();
    };
    if view(state).reconnecting
        || !matches!(solo_action(active,&item.choice),
        Some(Input::OwnItem(r,v,t)) if (r,v,t)==(room,revision,target))
    {
        return Task::none();
    }
    let id = if target.episode {
        MediaID::Episode(EpisodeID(target.item))
    } else {
        MediaID::Movie(MovieID(target.item))
    };
    let leave = withdraw(state);
    let start = crate::domains::ui::playback_ui::update::start(
        state,
        PlaybackMessage::PlayMediaWithId(id),
        crate::domains::ui::playback_ui::Starter::Person,
    );
    Task::batch([leave, start.task])
}
