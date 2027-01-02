//! One writer per output. Coalesce ticks while the last request is in
//! flight. An unacknowledged write keeps its change id across retries, and
//! repeats by itself while the server is away.
use super::*;
use ferrex_player_api::history::{Delivery, HistoryError};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Writer {
    pub revision: i64,
    pending: Option<Flight>,
    committed: Option<Fingerprint>,
    last_save: Option<Instant>,
    away: Option<Away>,
    pub failure: Option<Failure>,
}

/// The server did not answer a command.
#[derive(Clone, Copy)]
pub(super) struct Away {
    pub since: Instant,
    /// When it is asked again. Without a time, that is on its way.
    pub again: Option<Instant>,
}

impl Away {
    /// Ask again shortly. True once that takes too long to keep it from the
    /// viewer.
    pub(super) fn unanswered(away: &mut Option<Self>) -> bool {
        let now = Instant::now();
        let away = away.get_or_insert(Self {
            since: now,
            again: None,
        });
        let late = now.saturating_duration_since(away.since) >= PATIENCE;
        let pause = Duration::from_secs(if late { 20 } else { 5 });
        away.again = Some(now + pause);
        late
    }

    pub(super) fn due(self) -> bool {
        self.again.is_some_and(|at| at <= Instant::now())
    }
}

struct Flight {
    key: Uuid,
    expected: i64,
    sent: Fingerprint,
    action: Arc<OrderAction>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Fingerprint {
    shape: u64,
    cursor: Option<PlayCursor>,
    active: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Failure {
    Changed,
    Disconnected,
    Unavailable,
    Retry,
}

impl Failure {
    pub(super) fn explain(self) -> &'static str {
        match self {
            Self::Changed => {
                "The saved queue changed. Reload it or keep a separate copy on this device."
            }
            Self::Disconnected => "Queue sync is waiting for a connection.",
            Self::Unavailable => {
                "This queue is no longer available with the current library access."
            }
            Self::Retry => {
                "Couldn’t confirm the last save. Retry to keep the exact queue and position."
            }
        }
    }

    pub(super) fn from(error: HistoryError) -> Self {
        match error.status {
            Some(409 | 412) => Self::Changed,
            Some(403 | 404 | 426) => Self::Unavailable,
            _ if matches!(error.delivery, Delivery::NotDispatched) => {
                Self::Disconnected
            }
            _ => Self::Retry,
        }
    }
}

impl Queue {
    pub(super) fn readable(&self) -> bool {
        self.writer.revision > 0
            && !self.pending()
            && self.writer.failure.is_none()
            && self
                .writer
                .committed
                .is_some_and(|prior| prior.shape == self.shape)
    }

    pub(super) fn shared_revision(&self) -> bool {
        self.writer.pending.is_none() && self.can_checkpoint()
    }

    /// Position updates can be in flight. Promotion still waits for their
    /// acknowledgements, but a tick does not remove Add from every screen.
    pub(super) fn can_checkpoint(&self) -> bool {
        self.writer.revision > 0
            && self.writer.failure.is_none()
            && self.writer.committed.is_some_and(|prior| {
                prior.active
                    && prior.shape == self.shape
                    && prior.cursor.is_some_and(|then| {
                        !then.finished
                            && self.order.state().cursor.is_some_and(|now| {
                                !now.finished && then.play == now.play
                            })
                    })
            })
    }

    fn fingerprint(&self, active: bool) -> Fingerprint {
        Fingerprint {
            shape: self.shape,
            cursor: self.order.state().cursor,
            active,
        }
    }

    pub(super) fn clean(&self, active: bool) -> bool {
        self.writer.pending.is_none()
            && self.writer.committed == Some(self.fingerprint(active))
    }

    pub(super) fn pending(&self) -> bool {
        self.writer.pending.is_some()
    }

    fn begin_write(
        &mut self,
        output: Uuid,
        active: bool,
        force: bool,
    ) -> Option<Uuid> {
        if self.writer.failure.is_some()
            || self.writer.pending.is_some()
            || self.order.state().entries.is_empty()
        {
            return None;
        }
        let sent = self.fingerprint(active);
        let previous = self.writer.committed;
        let save_shape = previous.is_none_or(|old| {
            old.shape != sent.shape
                || old.cursor.map(|c| c.play) != sent.cursor.map(|c| c.play)
        });
        if let Some(old) = previous
            && !save_shape
            && old.active == active
        {
            let age = self
                .writer
                .last_save
                .map(|time| time.elapsed())
                .unwrap_or_default();
            // A paused output still owns its lease. An inactive, unchanged
            // queue must never renew itself in the Recent list.
            if sent == old {
                if !active || age < Duration::from_secs(60) {
                    return None;
                }
            } else if !force
                && age < Duration::from_secs(15)
                && old.cursor.map(|c| c.finished)
                    == sent.cursor.map(|c| c.finished)
            {
                return None;
            }
        }
        let key = Uuid::new_v4();
        let expected = self.writer.revision;
        let action = if !save_shape && let Some(cursor) = sent.cursor {
            OrderAction::Checkpoint {
                id: self.order.state().id,
                change: key,
                output,
                expected,
                cursor,
                active,
            }
        } else if active
            && let Some(old) = previous
            && old.active
            && self.advance_from == Some(old.shape)
            && let (Some(from), Some(cursor)) = (old.cursor, sent.cursor)
            && from.play != cursor.play
            && !cursor.finished
            && let Some(order_index) = self.order.state().current_index()
            && let Ok(index) = u16::try_from(order_index)
            && let Some(version) =
                self.order.state().entries[order_index].target.version
        {
            OrderAction::Advance {
                id: self.order.state().id,
                change: key,
                output,
                expected,
                index,
                cursor,
                version,
            }
        } else {
            OrderAction::Store {
                order: self.order.state().clone(),
                change: key,
                output,
                expected,
                active,
            }
        };
        self.writer.pending = Some(Flight {
            key,
            sent,
            expected,
            action: Arc::new(action),
        });
        Some(key)
    }

    pub(super) fn saved(
        &mut self,
        id: Uuid,
        result: Result<i64, Failure>,
    ) -> bool {
        let Some(flight) = self.writer.pending.as_ref().filter(|f| f.key == id)
        else {
            return false;
        };
        match result {
            Ok(revision)
                if revision.checked_sub(1) == Some(flight.expected) =>
            {
                self.writer.revision = revision;
                self.writer.committed = Some(flight.sent);
                self.writer.last_save = Some(Instant::now());
                self.writer.pending = None;
                self.writer.away = None;
                self.writer.failure = None;
            }
            Err(failure @ (Failure::Disconnected | Failure::Retry)) => {
                self.unanswered(failure);
            }
            Err(failure) => self.refused(failure),
            _ => self.refused(Failure::Changed),
        }
        true
    }

    fn refused(&mut self, failure: Failure) {
        self.writer.away = None;
        self.writer.failure = Some(failure);
    }

    /// The viewer hears of it only if it takes too long.
    fn unanswered(&mut self, failure: Failure) {
        if Away::unanswered(&mut self.writer.away) {
            self.writer.failure = Some(failure);
        }
    }

    /// When a save without an answer repeats.
    pub(super) fn saves_again(&self) -> Option<Instant> {
        self.writer.away.and_then(|away| away.again)
    }

    pub(super) fn recovered(loaded: &RecoveredOrder) -> Option<Self> {
        let order = PlayOrder::restore(loaded.order.clone())?;
        let mut queue = Self {
            order,
            titles: loaded.titles.clone(),
            ..Self::default()
        };
        queue.writer.revision = loaded.revision;
        if loaded.revision > 0 {
            queue.writer.committed = Some(queue.fingerprint(false));
        }
        queue.managed = true;
        Some(queue)
    }
}

pub(super) fn save(
    state: &mut State,
    force: bool,
    retry: bool,
) -> Task<DomainMessage> {
    if state.orders.station.active() {
        return programme::drive(state, false);
    }
    let output = state.orders.output;
    let releasing = state.orders.leaving();
    let Some(queue) = &mut state.orders.current else {
        return Task::none();
    };
    // A free-standing film already has a bookmark. Save a separate
    // queue only after an explicit switch, queue edit or transfer.
    if !releasing
        && state.orders.invitation.is_none()
        && !queue.managed
        && queue.writer.revision == 0
        && queue.writer.pending.is_none()
        && queue.order.state().source.is_none()
        && queue.order.state().entries.len() == 1
    {
        return Task::none();
    }
    let due = queue.writer.away.is_some_and(Away::due);
    let mut told = None;
    if retry {
        if !matches!(
            queue.writer.failure,
            Some(Failure::Retry | Failure::Disconnected)
        ) {
            return Task::none();
        }
        queue.writer.failure = None;
    } else if due {
        // What the viewer was told stands until the server answers.
        told = queue.writer.failure.take();
    } else if queue.writer.away.is_some() {
        return Task::none();
    }
    if !((retry || due) && queue.pending())
        && queue
            .begin_write(output, queue.running.is_some() && !releasing, force)
            .is_none()
    {
        // Nothing is left to save.
        queue.writer.away = None;
        return Task::none();
    }
    if let Some(away) = &mut queue.writer.away {
        away.again = None;
    }
    queue.writer.failure = told;
    let Some(flight) = &queue.writer.pending else {
        return Task::none();
    };
    let key = flight.key;
    let action = flight.action.clone();
    let Some((connection, grant)) = connection(state) else {
        if let Some(queue) = &mut state.orders.current {
            queue.unanswered(Failure::Disconnected);
        }
        return Task::none();
    };
    Task::perform(
        async move { dispatch(&connection, &grant, &action).await },
        move |answer| msg(Action::Saved(key, answer)),
    )
}

async fn dispatch(
    connection: &CatalogConnection,
    grant: &FeatureGrant,
    action: &OrderAction,
) -> Result<i64, Failure> {
    match connection
        .working_order(grant, action.clone())
        .await
        .map_err(Failure::from)?
    {
        OrderReply::Stored { revision } => Ok(revision),
        _ => Err(Failure::Retry),
    }
}

impl Queue {
    // A Join can overtake the writer's response. The same command and key
    // either acknowledge its original write or perform it exactly once.
    // Never issue a second checkpoint against the unconfirmed revision.
    fn retirement_write(
        &mut self,
        output: Uuid,
    ) -> Result<Option<(Uuid, Arc<OrderAction>)>, Failure> {
        if let Some(failure @ (Failure::Changed | Failure::Unavailable)) =
            self.writer.failure
        {
            return Err(failure);
        }
        self.writer.failure = None;
        if self.clean(false) || self.order.state().entries.is_empty() {
            return Ok(None);
        }
        if !self.pending() {
            self.begin_write(output, false, true);
        }
        let flight = self.writer.pending.as_ref().ok_or(Failure::Retry)?;
        Ok(Some((flight.key, flight.action.clone())))
    }
}

pub(super) fn retire(state: &mut State) -> Task<DomainMessage> {
    // The programme projection can outlive its output while the room
    // accepts an invitation. Never write it to Recent queues, even if
    // group admission races the ordinary decoder's retirement.
    if state.orders.station.active() {
        return Task::none();
    }
    let Some(mut queue) = state.orders.install(None) else {
        return Task::none();
    };
    let Some(authority) = state.orders.authority.clone() else {
        return Task::none();
    };
    let output = state.orders.output;
    let route = connection(state);
    Task::perform(
        async move {
            let (connection, grant) = route.ok_or(Failure::Disconnected)?;
            // At most one outstanding request plus the final inactive position.
            for _ in 0..2 {
                let Some((key, action)) = queue.retirement_write(output)?
                else {
                    return Ok(());
                };
                let revision = dispatch(&connection, &grant, &action).await?;
                if !queue.saved(key, Ok(revision)) {
                    return Err(Failure::Changed);
                }
            }
            if queue.clean(false) {
                Ok(())
            } else {
                Err(queue.writer.failure.unwrap_or(Failure::Retry))
            }
        },
        move |answer| {
            msg(Action::Released(Box::new(authority.clone()), answer))
        },
    )
}

pub(super) fn released(
    state: &mut State,
    authority: &ContentTaskAuthority,
    result: Result<(), Failure>,
) {
    if result.is_err()
        && state.is_authenticated
        && authority.is_current(state)
        && authority.server_url == state.server_url
    {
        state.domains.ui.state.toast_manager.push(
            crate::domains::ui::feedback_ui::ToastNotification::warning(
                "Couldn’t confirm the last position of your personal queue. Check Recent queues after leaving the group."),
            Duration::from_secs(8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_decoder_step_sends_one_position_unless_the_order_changed() {
        let mut q = Queue::default();
        let target = PlayTarget::catalog(ItemRef {
            library: LibraryId(Uuid::new_v4()),
            item: ferrex_core::api::types::catalog::ItemId(Uuid::new_v4()),
        });
        let selection = || Selection::single(target, "Repeat".into());
        for _ in 0..3 {
            assert!(q.append(selection(), Place::Append));
        }
        let first = q.order.resume().unwrap();
        assert!(q.order.acknowledge_selected(first, Uuid::new_v4()));
        let output = Uuid::new_v4();
        let key = q.begin_write(output, true, true).unwrap();
        assert!(q.saved(key, Ok(1)));
        let second = q.order.successor(true).unwrap();
        let chosen = Uuid::new_v4();
        assert!(q.order.acknowledge_selected(second, chosen));
        q.advanced();
        let key = q.begin_write(output, true, true).unwrap();
        assert!(matches!(q.writer.pending.as_ref().unwrap().action.as_ref(),
            OrderAction::Advance{expected:1,index:1,cursor,version,..}
                if *version==chosen && *cursor==second.cursor));
        assert!(q.saved(key, Ok(2)));
        assert!(q.append(selection(), Place::Next));
        let third = q.order.successor(true).unwrap();
        assert!(q.order.acknowledge_selected(third, Uuid::new_v4()));
        q.advanced();
        let _ = q.begin_write(output, true, true).unwrap();
        assert!(matches!(q.writer.pending.as_ref().unwrap().action.as_ref(),
            OrderAction::Store{expected:2,order,..} if order.entries.len()==4));
    }

    #[test]
    fn retiring_during_a_save_replays_that_exact_command_before_releasing_the_output()
     {
        let mut queue = Queue::default();
        let item = PlayTarget::catalog(ItemRef {
            library: LibraryId(Uuid::new_v4()),
            item: ferrex_core::api::types::catalog::ItemId(Uuid::new_v4()),
        });
        assert!(
            queue.append(Selection::single(item, "Song".into()), Place::Append)
        );
        let start = queue.order.resume().unwrap();
        assert!(queue.order.acknowledge(start));
        let output = Uuid::new_v4();
        let key = queue.begin_write(output, true, false).unwrap();
        let request = queue.writer.pending.as_ref().unwrap().action.clone();
        assert!(queue.order.checkpoint(start.cursor.play, 8900));
        assert!(queue.saved(key, Err(Failure::Retry)));
        let (replay, action) = queue.retirement_write(output).unwrap().unwrap();
        assert_eq!(replay, key);
        assert!(Arc::ptr_eq(&action, &request));
        assert!(queue.saved(replay, Ok(1)));
        let (release, action) =
            queue.retirement_write(output).unwrap().unwrap();
        assert_ne!(release, key);
        assert!(
            matches!(action.as_ref(),OrderAction::Checkpoint{expected:1,active:false,cursor,output:id,..}
            if cursor.position_ms==8900 && *id==output)
        );
        assert!(queue.saved(release, Ok(2)));
        assert!(queue.retirement_write(output).unwrap().is_none());
        queue.writer.failure = Some(Failure::Changed);
        assert!(matches!(
            queue.retirement_write(output),
            Err(Failure::Changed)
        ));
    }
    #[test]
    fn a_save_without_an_answer_repeats_in_silence() {
        let mut queue = Queue::default();
        let item = PlayTarget::catalog(ItemRef {
            library: LibraryId(Uuid::new_v4()),
            item: ferrex_core::api::types::catalog::ItemId(Uuid::new_v4()),
        });
        let song = Selection::single(item, "Song".into());
        assert!(queue.append(song, Place::Append));
        let start = queue.order.resume().unwrap();
        assert!(queue.order.acknowledge(start));
        let output = Uuid::new_v4();
        let key = queue.begin_write(output, true, false).unwrap();
        for failure in [Failure::Retry, Failure::Disconnected] {
            assert!(queue.saved(key, Err(failure)));
            assert!(queue.writer.failure.is_none());
            assert!(queue.saves_again().unwrap() > Instant::now());
            assert_eq!(queue.writer.pending.as_ref().unwrap().key, key);
            assert!(queue.begin_write(output, true, true).is_none());
        }
        let away = queue.writer.away.as_mut().unwrap();
        away.since = away.since.checked_sub(PATIENCE).unwrap();
        assert!(queue.saved(key, Err(Failure::Retry)));
        assert!(matches!(queue.writer.failure, Some(Failure::Retry)));
        assert!(queue.saves_again().is_some(), "it still goes on by itself");
        assert!(queue.saved(key, Ok(1)));
        assert!(queue.writer.failure.is_none());
        assert!(queue.saves_again().is_none());

        // A refusal does not pass.
        let key = queue.begin_write(output, false, true).unwrap();
        assert!(queue.saved(key, Err(Failure::Changed)));
        assert!(matches!(queue.writer.failure, Some(Failure::Changed)));
        assert!(queue.saves_again().is_none());
    }

    #[tokio::test]
    async fn a_lost_save_is_sent_again_when_its_pause_is_over() {
        let mut state = State::new("http://127.0.0.1:9".into());
        let mut queue = Queue::default();
        let item = PlayTarget::catalog(ItemRef {
            library: LibraryId(Uuid::new_v4()),
            item: ferrex_core::api::types::catalog::ItemId(Uuid::new_v4()),
        });
        let song = Selection::single(item, "Song".into());
        assert!(queue.append(song, Place::Append));
        state.orders.install(Some(queue));
        // Without a connection no save gets an answer.
        drop(save(&mut state, true, false));
        let now = |state: &State| {
            let queue = state.orders.current.as_ref().unwrap();
            let key = queue.writer.pending.as_ref().unwrap().key;
            (key, queue.saves_again().unwrap())
        };
        let (key, again) = now(&state);
        drop(save(&mut state, true, false));
        assert_eq!(now(&state), (key, again), "the pause is not over yet");
        let queue = state.orders.current.as_mut().unwrap();
        queue.writer.away.as_mut().unwrap().again = Some(Instant::now());
        drop(save(&mut state, false, false));
        let (same, later) = now(&state);
        assert_eq!(same, key);
        assert!(later > again);
    }

    #[test]
    fn old_completion_cannot_acknowledge_a_later_write_or_a_different_device() {
        let mut queue = Queue::default();
        let item = PlayTarget::catalog(ItemRef {
            library: LibraryId(Uuid::new_v4()),
            item: ferrex_core::api::types::catalog::ItemId(Uuid::new_v4()),
        });
        assert!(
            queue.append(Selection::single(item, "Song".into()), Place::Append)
        );
        let start = queue.order.resume().unwrap();
        assert!(queue.order.acknowledge(start));
        let output = Uuid::new_v4();
        let first = queue.begin_write(output, true, false).unwrap();
        assert!(queue.order.checkpoint(start.cursor.play, 600));
        assert!(queue.begin_write(output, true, true).is_none());
        assert!(!queue.saved(Uuid::new_v4(), Ok(1)));
        assert!(queue.saved(first, Err(Failure::Retry)));
        assert_eq!(queue.writer.pending.as_ref().unwrap().key, first);
        assert!(queue.saved(first, Ok(1)));
        assert!(!queue.clean(true));
        assert!(queue.shared_revision());
        assert!(queue.readable());
        let final_id = queue.begin_write(output, false, true).unwrap();
        assert_ne!(first, final_id);
        assert!(!queue.readable());
        assert!(matches!(&*queue.writer.pending.as_ref().unwrap().action,
            OrderAction::Checkpoint { cursor, active: false, .. } if cursor.position_ms == 600));
        assert!(!queue.saved(first, Ok(1)));
        assert!(queue.saved(final_id, Ok(2)));
        assert!(queue.clean(false));
        assert!(!queue.shared_revision());
        assert!(queue.begin_write(output, false, true).is_none());
        assert!(queue.readable());
        queue.edited();
        assert!(!queue.readable());
    }
}
