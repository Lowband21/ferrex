//! A confirmed change of presentation is still one queue occurrence.
//! Never reconstruct a mixed order from a one-track catalog surface.
use super::*;
use std::time::Duration;

pub(super) struct Cut {
    surface: Uuid,
    order: Uuid,
    play: Uuid,
    previous: u64,
    incoming: Option<u64>,
    from: ItemRef,
    to: ItemRef,
    label: String,
    started: Instant,
}

pub(super) fn select(
    state: &mut State,
    item: &str,
) -> Option<DomainUpdateResult> {
    let decline = || Some(DomainUpdateResult::task(Task::none()));
    if state.orders.cut.is_some() || !can_offer_switch(state) {
        return decline();
    }
    let Some((surface, from, to, label, aligned)) =
        bridge::related(state, item)
    else {
        return decline();
    };
    let Some(queue) = state.orders.current.as_ref() else {
        return decline();
    };
    let Some(run) = queue.running else {
        return decline();
    };
    let order = queue.order.state();
    if order.current().is_none_or(|e| e.target.reference != from) {
        return decline();
    }
    if !aligned {
        // An alternate edit has a different clock. Keep the existing order
        // recoverable and use the usual confirmed switch and history policy.
        let mut selection =
            Selection::single(PlayTarget::catalog(to), label.clone());
        selection.source = order.source;
        let mut separate = Queue::default();
        if separate.append(selection, Place::Entire) {
            player::request(
                state,
                Launch::Replace(Box::new(separate), true),
                format!("“{label}”"),
            );
        }
        return decline();
    }
    state.orders.cut = Some(Cut {
        surface,
        order: order.id,
        play: run.play,
        previous: run.attempt,
        incoming: None,
        from,
        to,
        label,
        started: Instant::now(),
    });
    // Let CatalogLineup prepare the link and ask the server to continue the lease.
    None
}

impl Controller {
    /// Apply Independent before the first observation of a new decoder.
    pub(crate) fn presented(
        &mut self,
        surface: Uuid,
        subject: Option<ItemRef>,
        attempt: u64,
    ) -> bool {
        let Some(cut) = self.cut.as_mut() else {
            return false;
        };
        if cut.surface != surface
            || Some(cut.to) != subject
            || cut.previous == attempt
        {
            return false;
        }
        cut.incoming = Some(attempt);
        self.independent()
    }
}

pub(super) fn accept(state: &mut State) -> Task<DomainMessage> {
    let Some(cut) = state.orders.cut.as_ref() else {
        return Task::none();
    };
    let player = &state.domains.player.state;
    let attempt = player.playback_attempt;
    if cut.incoming == Some(attempt)
        && player::ready(state)
        && bridge::playing(state) == Some(cut.to)
    {
        if let Some(version) = bridge::selected_version(state)
            && let Some(queue) = state.orders.current.as_mut()
            && queue.order.state().id == cut.order
            && queue
                .order
                .follow_presentation(cut.play, cut.from, cut.to, version)
            && let Some(cursor) = queue.order.state().cursor
        {
            queue.running = Some(Running {
                play: cut.play,
                attempt,
            });
            queue.titles.insert(cursor.occurrence, cut.label.clone());
            queue.edited();
            state.orders.cut = None;
            player::sample(state);
            return persistence::save(state, true, false);
        }
        return player::withdraw(state, true);
    }
    let failed = cut.incoming.is_some_and(|installed| {
        installed != attempt
            || player.idle()
            || player.playback_snapshot().is_some_and(|s| {
                s.generation == player.playback_generation
                    && s.last_error.is_some()
            })
    }) || cut.incoming.is_none()
        && !bridge::presenting(state, cut.surface)
        || cut.started.elapsed() >= Duration::from_secs(45);
    if failed {
        state.orders.cut = None;
        if let Some(q) = state.orders.current.as_mut() {
            q.running = None;
        }
        state.orders.notice = Some(
            "Couldn’t switch versions. Resume from the previous queue position.",
        );
        state.orders.reveal();
        return persistence::save(state, true, false);
    }
    Task::none()
}
