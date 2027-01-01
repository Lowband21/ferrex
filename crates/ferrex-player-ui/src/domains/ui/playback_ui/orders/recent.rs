//! Recent is an explicit read. A different output's running queue can be
//! opened as a private copy. A stale response cannot dismiss a newer list.
use super::*;

/// Collection playback always uses the canonical order. An acknowledged
/// working copy gets a separate shortcut, scoped to the current reader.
pub(crate) fn check_source(
    state: &mut State,
    source: Uuid,
) -> Task<DomainMessage> {
    state.orders.shortcut = None;
    state.orders.lookup = None;
    if !player::offered(state) {
        return Task::none();
    }
    let Some((connection, grant)) = connection(state) else {
        return Task::none();
    };
    let key = Uuid::new_v4();
    state.orders.lookup = Some((key, source));
    Task::perform(
        async move {
            let Ok(OrderReply::Recent(rows)) =
                connection.working_order(&grant, OrderAction::Recent).await
            else {
                return None;
            };
            rows.into_iter().find(|row| {
                row.collection == Some(source)
                    && row.cursor.is_some()
                    && !row.active
            })
        },
        move |row| msg(Action::FoundQueue(key, Box::new(row))),
    )
}

pub(crate) fn resume_source(
    state: &State,
    source: Uuid,
) -> Option<(&'static str, UiMessage)> {
    if !player::offered(state) {
        return None;
    }
    if state.orders.current.as_ref().is_some_and(|queue| {
        queue.order.state().source.and_then(|s| s.collection) == Some(source)
            && queue.order.state().cursor.is_some_and(|c| !c.finished)
            && queue.running.is_some()
    }) {
        return Some(("Playing queue", ui(Action::Open)));
    }
    let row = state
        .orders
        .shortcut
        .as_ref()
        .filter(|r| r.collection == Some(source))?;
    Some((
        "Resume recent queue",
        ui(Action::ResumeSource(source, row.id, row.revision)),
    ))
}

pub(super) fn shortcut(
    state: &mut State,
    source: Uuid,
    id: Uuid,
    revision: i64,
) -> Task<DomainMessage> {
    if state.orders.query.is_some()
        || state.orders.load.is_some()
        || state.orders.prompt.is_some()
        || state.orders.leaving()
        || state.orders.opening.is_some()
    {
        return Task::none();
    }
    let Some(row) = state
        .orders
        .shortcut
        .as_ref()
        .filter(|row| {
            row.collection == Some(source)
                && row.id == id
                && row.revision == revision
                && !row.active
        })
        .cloned()
    else {
        return Task::none();
    };
    if let Some(queue) = state
        .orders
        .current
        .as_ref()
        .filter(|q| q.order.state().id == id)
    {
        if queue.running.is_none() && queue.writer.revision == revision {
            return super::apply(state, Action::Resume).task;
        }
        state.orders.reveal();
        return Task::none();
    }
    state.orders.panel = Panel::Recent;
    state.orders.recents = vec![row];
    restore(state, id, revision, false)
}

pub(super) fn list(state: &mut State) -> Task<DomainMessage> {
    state.orders.panel = Panel::Recent;
    state.orders.recents.clear();
    state.orders.notice = None;
    let Some((connection, grant)) = connection(state) else {
        state.orders.notice =
            Some("Connect to this server to open Recent queues.");
        return Task::none();
    };
    let key = Uuid::new_v4();
    state.orders.query = Some(key);
    Task::perform(
        async move {
            match connection.working_order(&grant, OrderAction::Recent).await {
                Ok(OrderReply::Recent(rows)) => Ok(rows),
                Ok(_) => Err(Failure::Retry),
                Err(error) => Err(Failure::from(error)),
            }
        },
        move |items| msg(Action::Received(key, items)),
    )
}

pub(super) fn restore(
    state: &mut State,
    id: Uuid,
    revision: i64,
    copy: bool,
) -> Task<DomainMessage> {
    if state.orders.query.is_some() || state.orders.panel != Panel::Recent {
        return Task::none();
    }
    if state
        .orders
        .current
        .as_ref()
        .is_some_and(|q| q.order.state().id == id)
        && !copy
    {
        state.orders.reveal();
        return Task::none();
    }
    let Some(row) = state
        .orders
        .recents
        .iter()
        .find(|item| item.id == id && item.revision == revision)
    else {
        return Task::none();
    };
    if !copy && row.active {
        return Task::none();
    }
    let Some((connection, grant)) = connection(state) else {
        state.orders.notice = Some(Failure::Disconnected.explain());
        return Task::none();
    };
    let key = Uuid::new_v4();
    state.orders.query = Some(key);
    state.orders.notice = None;
    Task::perform(
        async move {
            let mut value = connection
                .recover_order(&grant, id, revision)
                .await
                .map_err(Failure::from)?;
            if copy {
                let queue =
                    PlayOrder::restore(value.order).ok_or(Failure::Changed)?;
                value.order = queue.independent_copy().state().clone();
                value.revision = 0;
            }
            Ok(Arc::new(value))
        },
        move |result| msg(Action::Restored(key, result)),
    )
}

pub(super) fn ask_discard(state: &mut State, id: Uuid, revision: i64) {
    if state.orders.panel != Panel::Recent
        || state.orders.query.is_some()
        || state.orders.current.as_ref().is_some_and(|q| {
            q.order.state().id == id && (q.running.is_some() || q.pending())
        })
    {
        return;
    }
    let Some(row) = state.orders.recents.iter().find(|item| {
        item.id == id && item.revision == revision && !item.active
    }) else {
        return;
    };
    let title = row.title.clone();
    state.orders.ask(
        state.domains.player.state.playback_attempt,
        title,
        Confirmation::Switch(Launch::Discard(id, revision)),
    );
}

pub(super) fn discard(
    state: &mut State,
    id: Uuid,
    expected: i64,
) -> Task<DomainMessage> {
    let Some((connection, grant)) = connection(state) else {
        state.orders.notice = Some(Failure::Disconnected.explain());
        return Task::none();
    };
    let key = Uuid::new_v4();
    state.orders.query = Some(key);
    let output = state.orders.output;
    Task::perform(
        async move {
            let result = connection
                .working_order(
                    &grant,
                    OrderAction::Discard {
                        id,
                        expected,
                        output,
                    },
                )
                .await;
            match result {
                Ok(OrderReply::Discarded) => Ok(id),
                Ok(_) => Err(Failure::Changed),
                Err(error) => Err(Failure::from(error)),
            }
        },
        move |result| msg(Action::Discarded(key, result)),
    )
}
