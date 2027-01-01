//! Keep the existing gapless engine for an unmodified sequence. Reuse the
//! same occurrence keys while mirroring edits, preloads and queued repeats.
use super::*;
use crate::domains::ui::catalog::order_bridge as bridge;

pub(crate) struct CatalogOrder {
    pub key: Uuid,
    pub rows: Vec<(u64, PlayTarget, String, Option<Uuid>)>,
    pub index: usize,
    pub repeat: QueueRepeat,
    pub original: Vec<u64>,
    pub source: Option<OrderSource>,
    pub block: Option<PlayBlock>,
}

pub(crate) fn prepared(
    start: Start,
    opened: Option<Arc<bridge::Active>>,
) -> DomainMessage {
    msg(Action::Prepared(start, opened))
}

pub(crate) fn selected(
    ticket: Uuid,
    place: Place,
    items: Option<Selection>,
) -> DomainMessage {
    msg(Action::Resolved(ticket, place, items.map(Box::new)))
}

pub(super) fn mirror(state: &mut State) {
    let Some((key, number, total, shuffled, repeat)) = bridge::identity(state)
    else {
        return;
    };
    let attempt = state.domains.player.state.playback_attempt;
    if let Some(queue) = &state.orders.current {
        if queue.managed && queue.running.is_some() {
            return;
        }
        let order = queue.order.state();
        if queue.source_key == Some(key)
            && queue.running.is_some_and(|r| r.attempt == attempt)
            && order.entries.len() == total.max(1)
            && order.original.is_empty() != shuffled
            && order.repeat == repeat
            && order.cursor.is_some_and(|c| {
                Some(&c.occurrence) == queue.numbers.get(&number)
            })
            && !state.orders.changed
        {
            return;
        }
    }
    if let Some(snapshot) = bridge::snapshot(state) {
        state.orders.changed = false;
        if let Some(queue) =
            rebuild(state.orders.current.as_mut(), snapshot, attempt)
        {
            state.orders.install(Some(queue));
        }
    }
}

fn rebuild(
    old: Option<&mut Queue>,
    snapshot: CatalogOrder,
    attempt: u64,
) -> Option<Queue> {
    use ferrex_core::api::types::catalog::WorkingOrder;
    let CatalogOrder {
        key,
        rows,
        index,
        repeat,
        original,
        source,
        mut block,
    } = snapshot;
    let previous = old.filter(|q| {
        q.source_key == Some(key) && q.order.state().source == source
    });
    let mut numbers = HashMap::new();
    let mut titles = HashMap::new();
    let mut entries = Vec::with_capacity(rows.len());
    if let Some(b) = &mut block
        && let Some(prior) = previous
            .as_ref()
            .and_then(|q| q.order.state().blocks.first())
        && b.parent == prior.parent
    {
        b.id = prior.id;
    }
    let prior_versions: HashMap<_, _> = previous
        .as_ref()
        .into_iter()
        .flat_map(|q| q.order.state().entries.iter())
        .filter(|e| e.target.version.is_some())
        .map(|e| (e.occurrence, e.target))
        .collect();
    for (number, mut target, title, member) in rows {
        let occurrence = previous
            .as_ref()
            .and_then(|q| q.numbers.get(&number))
            .copied()
            .unwrap_or_else(Uuid::new_v4);
        if target.version.is_none()
            && let Some(prior) = prior_versions.get(&occurrence)
            && prior.reference == target.reference
            && prior.kind == target.kind
        {
            target.version = prior.version;
        }
        let mut entry = play_order::entry(target, EntryStart::Beginning);
        entry.occurrence = occurrence;
        // A legacy station-only restore has no editable collection. Use a
        // local marker for its stream policy. Never invent a saved member
        // for an insertion or for an order with an editable source.
        entry.source_entry = member.or_else(|| {
            source
                .filter(|binding| {
                    binding.collection.is_none() && binding.station.is_some()
                })
                .map(|_| occurrence)
        });
        entry.block = block.map(|b| b.id);
        entries.push(entry);
        numbers.insert(number, occurrence);
        titles.insert(occurrence, title);
    }
    let original = original
        .iter()
        .map(|key| numbers.get(key).copied())
        .collect::<Option<Vec<_>>>()?;
    let occurrence = entries.get(index)?.occurrence;
    let cursor = previous
        .as_ref()
        .filter(|q| q.running.is_some_and(|r| r.attempt == attempt))
        .and_then(|q| q.order.state().cursor)
        .filter(|c| c.occurrence == occurrence)
        .unwrap_or_else(|| PlayCursor {
            occurrence,
            play: Uuid::new_v4(),
            position_ms: 0,
            finished: false,
        });
    let order = PlayOrder::restore(WorkingOrder {
        id: previous
            .as_ref()
            .map(|q| q.order.state().id)
            .unwrap_or_else(Uuid::new_v4),
        source,
        entries,
        original,
        repeat,
        cursor: Some(cursor),
        blocks: block.into_iter().collect(),
    })?;
    // Mirroring can also mean a reorder or an extended album. Limit a
    // compact advance to unchanged entries apart from the opened rendition.
    let advance_from = previous
        .as_ref()
        .filter(|q| {
            let old = q.order.state();
            let new = order.state();
            old.entries.len() == new.entries.len()
                && old.blocks == new.blocks
                && old.repeat == new.repeat
                && old.original == new.original
                && old.entries.iter().zip(&new.entries).enumerate().all(
                    |(i, (before, after))| {
                        let mut expected = *before;
                        if i == index && expected.target.version.is_none() {
                            expected.target.version = after.target.version;
                        }
                        expected == *after
                    },
                )
        })
        .map(|q| q.shape);
    let (writer, shape) = previous
        .map(|q| (std::mem::take(&mut q.writer), q.shape.wrapping_add(1)))
        .unwrap_or_default();
    // The ordinary music decoder can still make contiguous album cuts.
    // Season boundaries are always owned by the working order so that the
    // next season requires a choice, even when the premiere is playable.
    let managed = block.is_some_and(|b| b.kind != PlayBlockKind::Album);
    Some(Queue {
        after_open: None,
        writer,
        shape,
        advance_from,
        titles,
        numbers,
        order,
        managed,
        source_key: Some(key),
        running: Some(Running {
            attempt,
            play: cursor.play,
        }),
    })
}

/// A timed pause belongs to the output and working order. It survives a
/// song boundary, a switch into an episode, or a decoder replacement. We
/// never persist it to a recent queue or inherit it on another device.
#[derive(Clone, Copy)]
pub(super) struct Timer {
    order: Uuid,
    minutes: u32,
    deadline: Instant,
}

fn sleep(state: &mut State, minutes: Option<u32>) -> bool {
    let Some(minutes @ (15 | 30 | 60)) = minutes else {
        if matches!(minutes, None | Some(0)) {
            state.orders.timer = None;
        }
        // Finish this item is owned by its actual decoder.
        return false;
    };
    if !player::running_here(state) {
        return false;
    }
    let Some(queue) = state.orders.current.as_ref() else {
        return false;
    };
    let order = queue.order.state().id;
    bridge::clear_sleep(state);
    state.orders.timer = Some(Timer {
        order,
        minutes,
        deadline: Instant::now()
            + std::time::Duration::from_secs(u64::from(minutes) * 60),
    });
    true
}

pub(super) fn pause_due(state: &mut State) -> Option<Task<DomainMessage>> {
    let timer = state.orders.timer?;
    if state.orders.current.as_ref().is_none_or(|q| {
        q.order.state().id != timer.order || q.running.is_none()
    }) {
        state.orders.timer = None;
        return None;
    }
    if Instant::now() < timer.deadline
        || !player::running_here(state)
        || !player::ready(state)
    {
        return None;
    }
    state.orders.timer = None;
    Some(
        crate::domains::player::update::update_player(
            state,
            PlayerMessage::Pause,
        )
        .task,
    )
}

pub(crate) fn project(
    state: &State,
    window: &mut ferrex_player_api::catalog::CatalogWindow,
) {
    use ferrex_player_api::catalog::CatalogRepeat;
    let Some(q) = &state.orders.current else {
        return;
    };
    if let Some(timer) =
        state.orders.timer.filter(|t| t.order == q.order.state().id)
    {
        window.sleep_minutes = Some(timer.minutes);
    }
    if !owns(state) {
        return;
    }
    let order = q.order.state();
    window.total = order.entries.len() as u32;
    window.index = order.current_index().unwrap_or_default() as u32;
    window.shuffled = !order.original.is_empty();
    window.can_undo = q.order.can_undo();
    window.repeat = match order.repeat {
        QueueRepeat::All => CatalogRepeat::All,
        QueueRepeat::One => CatalogRepeat::One,
        QueueRepeat::Off => CatalogRepeat::Off,
    };
}

pub(crate) fn catalog_transport(
    state: &mut State,
    message: &catalog::Transport,
) -> Option<DomainUpdateResult> {
    use catalog::Transport;
    if !player::offered(state) {
        return None;
    }
    if state.orders.station.active()
        && matches!(
            message,
            Transport::Shuffle
                | Transport::Repeat
                | Transport::Alternatives
                | Transport::Alternative(_)
                | Transport::Choose(_)
                | Transport::Earlier(..)
                | Transport::PlayNext(_)
                | Transport::Undo
                | Transport::Remove(_)
        )
    {
        return Some(DomainUpdateResult::task(Task::none()));
    }
    if let Transport::Sleep(minutes) = message
        && sleep(state, *minutes)
    {
        return Some(DomainUpdateResult::task(Task::none()));
    }
    if matches!(message, Transport::OpenQueue) && state.orders.has_items() {
        return Some(super::apply(state, Action::Open));
    }
    if !owns(state) {
        if matches!(
            message,
            Transport::Choose(_)
                | Transport::Remove(_)
                | Transport::PlayNext(_)
                | Transport::Earlier(..)
                | Transport::Undo
                | Transport::Shuffle
                | Transport::Repeat
        ) {
            state.orders.changed = true;
        }
        return None;
    }
    let action = match message {
        Transport::Alternative(item) => return cuts::select(state, item),
        Transport::Step(back) => Action::Step(!*back),
        Transport::Shuffle => Action::Shuffle,
        Transport::Repeat => Action::Repeat,
        Transport::Undo => Action::Undo,
        Transport::Choose(_)
        | Transport::Remove(_)
        | Transport::PlayNext(_)
        | Transport::Earlier(..)
        | Transport::QueuePage(_) => {
            return Some(DomainUpdateResult::task(Task::none()));
        }
        _ => return None,
    };
    Some(super::apply(state, action))
}
