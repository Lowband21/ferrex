//! Only an admitted room can retire a personal renderer. A failed
//! invitation leaves the local queue, its writer and playback untouched.
use super::*;
use ferrex_player_playback::channel_mode::PlaybackContext;

pub(crate) fn admit_here(
    state: &mut State,
    arrival: crate::remote::controller::Arrival,
    name: String,
) -> bool {
    if !player::can_offer_switch(state)
        || state.orders.prompt.is_some()
        || state.orders.admission.is_some()
        || state.orders.invitation.is_some()
        || state.orders.preview.is_some()
        || state.orders.load.is_some()
        || state.orders.query.is_some()
        || state.orders.pending.is_some()
    {
        return false;
    }
    player::request(state, Launch::Receive(Box::new(arrival)), name);
    state.orders.prompt.is_some()
}

fn candidate(state: &State) -> Option<Invitation> {
    // A projected channel order can transfer to the owner's devices.
    if !state.is_authenticated
        || !player::bound(state)
        || state.endpoint.draining()
        || state.orders.leaving()
        || state.orders.opening.is_some()
        || !player::running_here(state)
        || !matches!(
            state.domains.player.state.playback_context,
            PlaybackContext::Ordinary
        )
    {
        return None;
    }
    Invitation::at(
        state.orders.current.as_ref()?,
        state.domains.player.state.playback_attempt,
    )
}

// The source owns its live order. A remote screen can request an Add
// without learning the personal queue ID or its contents.
fn ready_to_add(state: &State) -> bool {
    candidate(state).is_some()
        && devices(state).is_some()
        && !bridge::uncertain(state)
        && (state.orders.station.active()
            || state
                .orders
                .current
                .as_ref()
                .is_some_and(Queue::can_checkpoint))
}

fn accept_add(state: &mut State) -> Task<DomainMessage> {
    if !ready_to_add(state) {
        return crate::remote::party::cancel_order_add(state);
    }
    begin(state, Destination::Devices)
}

pub(super) fn register(state: &mut State) {
    if state.orders.admission.is_some()
        || state
            .orders
            .invitation
            .is_some_and(|pending| pending.destination == Destination::Devices)
    {
        return;
    }
    let accept = ready_to_add(state)
        .then_some(accept_add as fn(&mut State) -> Task<DomainMessage>);
    crate::remote::party::order_add(state, accept);
    if candidate(state).is_some()
        && (!state.orders.station.active() || state.orders.invitation.is_some())
    {
        crate::remote::party::order_receiver(state, Some(joined_group));
    } else {
        crate::remote::party::order_receiver(state, None);
    }
}

pub(crate) fn code_action(state: &State) -> Option<UiMessage> {
    can_join(state).then(|| ui(Action::JoinCode))
}

pub(super) fn can_join(state: &State) -> bool {
    if state.orders.station.active() {
        return false;
    }
    player::offered(state)
        && state.orders.prompt.is_none()
        && state.orders.preview.is_none()
        && !state.orders.leaving()
        && state.orders.opening.is_none()
        && state.orders.admission.is_none()
        && state.orders.invitation.is_none()
        && !crate::remote::party::sharing_order(state)
        && !crate::remote::party::adopting_queue(state)
}

pub(super) fn join_code(state: &mut State) -> Task<DomainMessage> {
    if !can_join(state) {
        return Task::none();
    }
    state.orders.panel = Panel::Closed;
    state.orders.query = None;
    state.orders.load = None;
    let open = crate::remote::update(
        state,
        crate::remote::Message::Party(Box::new(
            crate::remote::party::Input::Open,
        )),
    );
    // The general party shortcut focuses Start when something is playing.
    // This entry point explicitly requests the invitation field.
    open.chain(iced::advanced::widget::operate(
        iced::advanced::widget::operation::focusable::focus(
            iced::widget::Id::from("party-code"),
        ),
    ))
}

/// The room can exist before its player is ready. Preserve the original
/// controller through that interval. A refusal resumes its writer. Holding
/// a revision steady also prevents a clock tick racing the room's CAS.
pub(super) fn holding(state: &mut State) -> bool {
    let admitting = crate::remote::party::sharing_order(state)
        || crate::remote::party::adopting_queue(state);
    if admitting && state.orders.admission.is_none() {
        state.orders.admission = candidate(state);
    }
    let Some(request) = state.orders.admission else {
        return false;
    };
    if state.is_authenticated
        && player::bound(state)
        && !state.endpoint.draining()
        && !state.orders.leaving()
        && state.orders.opening.is_none()
        && admitting
        && state.orders.current.as_ref().is_some_and(|q| {
            request.matches(q, state.domains.player.state.playback_attempt)
        })
    {
        player::sample(state);
        return true;
    }
    state.orders.admission = None;
    false
}

fn joined_group(state: &mut State) -> Task<DomainMessage> {
    let Some(request) = state.orders.admission.take() else {
        return Task::none();
    };
    if !state.is_authenticated
        || !player::bound(state)
        || state.orders.opening.is_some()
        || state.orders.leaving()
    {
        return Task::none();
    }
    if !state
        .orders
        .current
        .as_ref()
        .is_some_and(|q| request.matches(q, request.attempt))
    {
        return Task::none();
    };
    // Catalog admission calls back *after* start_guest has installed its
    // decoder. Stopping it or copying its clock would target the new room.
    // Ordinary video calls back while the private player is still current.
    let handed_over =
        state.domains.player.state.playback_attempt != request.attempt;
    if !handed_over {
        if !player::running_here(state)
            || !matches!(
                state.domains.player.state.playback_context,
                PlaybackContext::Ordinary
            )
        {
            return Task::none();
        }
        player::sample(state);
    }
    state.orders.stopping = true;
    crate::remote::party::order_add(state, None);
    crate::remote::party::order_receiver(state, None);
    // A channel's admitted room now owns its renderer. A late private
    // Stop would release that very same selection. It also must never
    // appear as an unrelated recoverable personal queue.
    let checkpoint = if state.orders.station.active() {
        Task::none()
    } else {
        persistence::retire(state)
    };
    let stop = if handed_over {
        Task::none()
    } else {
        super::super::ordinary::update_player(state, PlayerMessage::Stop)
    };
    state.orders = Controller::default();
    Task::batch([checkpoint, stop])
}

/// The party has finished leaving on this output. Re-resolve the selected
/// item against this account. Never inherit a room ticket or group clock.
pub(crate) fn play_own(
    state: &mut State,
    target: PlayTarget,
) -> Task<DomainMessage> {
    if !player::offered(state)
        || state.orders.opening.is_some()
        || state.orders.leaving()
        || state.orders.prompt.is_some()
        || state.content_access.as_ref().is_none_or(|access| {
            !access
                .permitted_library_ids
                .contains(&target.reference.library)
        })
        || target.reference.item.0.is_nil()
        || target.version.is_some_and(|v| v.is_nil())
    {
        return Task::none();
    }
    let title = target
        .video_id()
        .and_then(|id| video(state, id))
        .filter(|(item, _)| item.reference == target.reference)
        .map(|(_, name)| name)
        .unwrap_or_else(|| "Selected item".into());
    let mut choice = Selection::single(target, title.clone());
    if let Some(ms) = library::bookmark(state, target) {
        choice.entries[0].start = EntryStart::Resume(ms);
    }
    let mut queue = Queue::default();
    if !queue.append(choice, Place::Entire) {
        return Task::none();
    }
    player::request(state, Launch::Replace(Box::new(queue), true), title);
    player::synchronize(state)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Invite,
    Devices,
}

pub(crate) fn devices(state: &State) -> Option<DomainMessage> {
    (available(state) && state.orders.invitation.is_none())
        .then(|| msg(Action::Share(Destination::Devices)))
}

/// Capture the playback identity, never just the highlighted row or its
/// position. Local playback continues while the server commits this order.
#[derive(Copy, Clone)]
pub(super) struct Invitation {
    id: Uuid,
    shape: u64,
    attempt: u64,
    play: Uuid,
    started: Instant,
    destination: Destination,
}

impl Invitation {
    fn at(queue: &Queue, attempt: u64) -> Option<Self> {
        let running = queue.running.filter(|r| r.attempt == attempt)?;
        let order = queue.order.state();
        order
            .cursor
            .filter(|c| !c.finished && c.play == running.play)?;
        Some(Self {
            id: order.id,
            shape: queue.shape,
            play: running.play,
            attempt,
            started: Instant::now(),
            destination: Destination::Invite,
        })
    }

    fn matches(self, queue: &Queue, attempt: u64) -> bool {
        Self::at(queue, attempt).is_some_and(|now| {
            now.id == self.id
                && now.shape == self.shape
                && now.attempt == self.attempt
                && now.play == self.play
        })
    }
}

pub(super) fn available(state: &State) -> bool {
    (!state.orders.station.active()
        || (crate::remote::party::supports_programme_share(state)
            && candidate(state).is_some_and(|r| {
                state
                    .orders
                    .current
                    .as_ref()
                    .and_then(|q| state.orders.station.offer(q, r.play))
                    .is_some()
            })))
        && player::offered(state)
        && player::ready(state)
        && player::running_here(state)
        && !state.orders.leaving()
        && state.orders.prompt.is_none()
        && state.orders.opening.is_none()
        && state.orders.preview.is_none()
        && state.orders.load.is_none()
        && state.orders.admission.is_none()
        && !bridge::downloaded(state)
        && !crate::remote::party::sharing_order(state)
        && state.orders.current.as_ref().is_some_and(|q| {
            q.writer.failure.is_none()
                && Invitation::at(
                    q,
                    state.domains.player.state.playback_attempt,
                )
                .is_some()
        })
}

pub(super) fn begin(
    state: &mut State,
    destination: Destination,
) -> Task<DomainMessage> {
    if !available(state)
        || state.orders.invitation.is_some()
        || state.orders.station.active() && destination != Destination::Devices
    {
        return Task::none();
    }
    player::sample(state);
    state.orders.notice = None;
    state.orders.invitation = state
        .orders
        .current
        .as_ref()
        .and_then(|q| {
            Invitation::at(q, state.domains.player.state.playback_attempt)
        })
        .map(|invitation| Invitation {
            destination,
            ..invitation
        });
    state.orders.panel = Panel::Current;
    advance(state)
}

pub(super) fn abandon(state: &mut State) -> Task<DomainMessage> {
    if state
        .orders
        .invitation
        .take()
        .is_some_and(|pending| pending.destination == Destination::Devices)
    {
        crate::remote::party::cancel_order_add(state)
    } else {
        Task::none()
    }
}

fn cancel(state: &mut State, why: &'static str) -> Task<DomainMessage> {
    state.orders.notice = Some(why);
    abandon(state)
}

pub(super) fn advance(state: &mut State) -> Task<DomainMessage> {
    let Some(request) = state.orders.invitation else {
        return Task::none();
    };
    if !available(state)
        || state.orders.panel != Panel::Current
        || state.orders.current.as_ref().is_none_or(|q| {
            !request.matches(q, state.domains.player.state.playback_attempt)
        })
    {
        return cancel(
            state,
            "The queue or playback changed. Choose the current queue again.",
        );
    }
    if request.started.elapsed().as_secs() > 30 || bridge::uncertain(state) {
        return cancel(
            state,
            "Couldn’t confirm personal playback. Check the connection and try again.",
        );
    }
    let Some(queue) = state.orders.current.as_ref() else {
        return Task::none();
    };
    // A position alone can change continuously. Synchronize the shape
    // and current play, then pass the latest live position separately.
    let station = state.orders.station.offer(queue, request.play);
    if station.is_none() && state.orders.station.active() {
        return cancel(
            state,
            "The channel changed. Choose the current item again.",
        );
    }
    if station.is_some() && state.orders.station.waiting() {
        return Task::none();
    }
    if station.is_none() && !queue.shared_revision() {
        return persistence::save(state, true, false);
    }
    let Some(cursor) = queue.order.state().cursor else {
        return Task::none();
    };
    let revision = queue.writer.revision;
    if state.domains.player.state.dragging || state.domains.player.state.seeking
    {
        return Task::none();
    }
    if !bridge::allow_transfer(state) {
        return Task::none();
    }
    let prior = match bridge::prior_sample(state) {
        Ok(prior) => prior,
        Err(task) => return task,
    };
    let playing =
        state
            .domains
            .player
            .state
            .playback_snapshot()
            .is_some_and(|p| {
                p.state
                    == ferrex_player_playback::contract::PlaybackState::Playing
            });
    state.orders.invitation = None;
    state.orders.panel = Panel::Closed;
    if let Some((channel, directive)) = station {
        state.orders.admission = Some(request);
        return crate::remote::party::share_programme(
            state,
            channel,
            directive,
            cursor.position_ms,
            playing,
            prior,
            joined_group,
        );
    }
    let start = match request.destination {
        Destination::Invite => crate::remote::party::share_order,
        Destination::Devices => crate::remote::party::share_order_on_devices,
    };
    state.orders.admission = Some(request);
    start(
        state,
        request.id,
        revision,
        request.play,
        cursor.position_ms,
        playing,
        prior,
        joined_group,
    )
}

/// Room control always opens the participant's decision first. Never fall
/// through to a private queue edit after a room has ended.
pub(crate) fn offer_item(
    state: &mut State,
    target: PlayTarget,
    scope: (Uuid, u64),
) -> Task<DomainMessage> {
    if crate::remote::party::order_scope(state) != Some(scope)
        || !player::bound(state)
        || state.content_access.as_ref().is_none_or(|a| {
            !a.permitted_library_ids.contains(&target.reference.library)
        })
    {
        return Task::none();
    }
    crate::remote::party::group_insert(state, target, play_own)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn admission_does_not_follow_edits_repeated_songs_or_new_attempts() {
        let mut q = Queue::default();
        let target = PlayTarget::catalog(ItemRef {
            library: LibraryId(Uuid::new_v4()),
            item: ferrex_core::api::types::catalog::ItemId(Uuid::new_v4()),
        });
        for _ in 0..2 {
            assert!(q.append(
                Selection::single(target, "Song".into()),
                Place::Append
            ));
        }
        let first = q.order.resume().unwrap();
        assert!(q.order.acknowledge(first));
        q.running = Some(Running {
            play: first.cursor.play,
            attempt: 3,
        });
        let ticket = Invitation::at(&q, 3).unwrap();
        assert!(q.order.checkpoint(ticket.play, 1400));
        assert!(ticket.matches(&q, 3));
        assert!(!ticket.matches(&q, 4));
        let next = q.order.successor(true).unwrap();
        assert!(q.order.acknowledge(next));
        q.running = Some(Running {
            play: next.cursor.play,
            attempt: 3,
        });
        assert!(!ticket.matches(&q, 3));
        let next = Invitation::at(&q, 3).unwrap();
        q.shape += 1;
        assert!(!next.matches(&q, 3));
    }
}
