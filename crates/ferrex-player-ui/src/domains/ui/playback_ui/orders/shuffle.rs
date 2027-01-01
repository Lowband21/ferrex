//! Determine track positions only on an explicit shuffle. Browsing or
//! checkpointing never scans a large queue to distinguish songs from videos.
use super::*;
use crate::domains::ui::feedback_ui::ToastNotification;
use std::time::Duration;

pub(super) struct Request {
    order: Uuid,
    shape: u64,
    play: Option<Uuid>,
    nonce: Uuid,
    revision: Option<i64>,
    retried: bool,
    started: Instant,
}

impl Request {
    fn matches(&self, q: &Queue) -> bool {
        let order = q.order.state();
        self.order == order.id
            && self.shape == q.shape
            && self.play == order.cursor.map(|c| c.play)
    }
}

fn notice(state: &mut State, message: &'static str) {
    state.orders.shuffle = None;
    if state.orders.panel == Panel::Current {
        state.orders.notice = Some(message);
    } else {
        state
            .domains
            .ui
            .state
            .toast_manager
            .push(ToastNotification::info(message), Duration::from_secs(5));
    }
}

pub(super) fn request(state: &mut State) {
    let Some(queue) = state.orders.current.as_ref() else {
        return;
    };
    if state.orders.shuffle.is_some() || state.orders.station.active() {
        return;
    }
    let order = queue.order.state();
    if order.entries.len() < 2 {
        notice(state, "Add more songs to shuffle this queue.");
        return;
    }
    state.orders.notice = None;
    state.orders.shuffle = Some(Request {
        order: order.id,
        shape: queue.shape,
        play: order.cursor.map(|c| c.play),
        nonce: Uuid::new_v4(),
        revision: None,
        retried: false,
        started: Instant::now(),
    });
}

pub(super) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let Some(request) = state.orders.shuffle.as_ref() else {
        return Task::none();
    };
    if !player::offered(state)
        || state.orders.leaving()
        || state.orders.opening.is_some()
        || state.orders.prompt.is_some()
        || state.orders.invitation.is_some()
        || state.orders.preview.is_some()
        || state
            .orders
            .current
            .as_ref()
            .is_none_or(|q| !request.matches(q))
    {
        state.orders.shuffle = None;
        return Task::none();
    }
    let Some(queue) = state.orders.current.as_ref() else {
        return Task::none();
    };
    if queue.writer.failure.is_some()
        || request.started.elapsed() > Duration::from_secs(30)
    {
        notice(
            state,
            "Couldn’t check the current order. Try Shuffle again after the queue syncs.",
        );
        return Task::none();
    }
    if request.revision.is_some() || !queue.readable() {
        return Task::none();
    }
    let Some((connection, grant)) = connection(state) else {
        notice(state, "Reconnect to check which songs can be shuffled.");
        return Task::none();
    };
    let Some(request) = state.orders.shuffle.as_mut() else {
        return Task::none();
    };
    let revision = queue.writer.revision;
    request.revision = Some(revision);
    let nonce = request.nonce;
    let action = OrderAction::SongSlots {
        id: request.order,
        revision,
    };
    let len = queue.order.state().entries.len();
    Task::perform(
        async move {
            match connection
                .working_order(&grant, action)
                .await
                .map_err(Failure::from)?
            {
                OrderReply::SongSlots { total, slots, .. }
                    if usize::from(total) == len =>
                {
                    Ok(Arc::new(slots))
                }
                _ => Err(Failure::Changed),
            }
        },
        move |result| msg(Action::SongSlots(nonce, result)),
    )
}

pub(super) fn receive(
    state: &mut State,
    nonce: Uuid,
    result: Result<Arc<Vec<u16>>, Failure>,
) {
    if state
        .orders
        .shuffle
        .as_ref()
        .is_none_or(|r| r.nonce != nonce)
    {
        return;
    }
    let Some(mut request) = state.orders.shuffle.take() else {
        return;
    };
    if state.orders.leaving()
        || state.orders.opening.is_some()
        || state.orders.prompt.is_some()
        || state.orders.invitation.is_some()
        || state.orders.preview.is_some()
    {
        return;
    }
    let Some(q) = state.orders.current.as_mut().filter(|q| request.matches(q))
    else {
        return;
    };
    match result {
        Err(Failure::Changed)
            if !request.retried
                && (q.pending()
                    || request.revision != Some(q.writer.revision)) =>
        {
            request.revision = None;
            request.nonce = Uuid::new_v4();
            request.retried = true;
            state.orders.shuffle = Some(request);
        }
        Err(_) => notice(
            state,
            "The song order couldn’t be verified. Try Shuffle again.",
        ),
        Ok(slots) => {
            if q.writer.failure.is_none()
                && q.order
                    .shuffle_songs(&slots, Uuid::new_v4().as_u128() as u64)
            {
                q.edited();
                state.orders.failed = None;
            } else {
                notice(
                    state,
                    "Shuffle needs at least two upcoming songs. Videos and Play next stay in place.",
                );
            }
        }
    }
}
