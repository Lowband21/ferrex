//! Resolve all UI continuations against the currently admitted output.
//! Neither selecting a row nor receiving a late reply may create a play.
use super::*;

fn insert(state: &mut State, selection: Selection, place: Place) {
    if state.orders.opening.is_some()
        || state.orders.leaving()
        || state.orders.prompt.is_some()
    {
        return;
    }
    let Some(entry) = selection.entries.first() else {
        return;
    };
    let Some(title) = selection.titles.first().cloned() else {
        return;
    };
    if place == Place::Next && state.orders.station.active() {
        return programme::interrupt_offer(state, selection);
    }
    if place == Place::Entire || state.orders.station.active() {
        let mut queue = Queue::default();
        if queue.append(selection, place) {
            player::request(
                state,
                Launch::Replace(Box::new(queue), true),
                format!("“{title}”"),
            );
        }
    } else if let Some(ms) = match entry.start {
        EntryStart::Beginning => library::bookmark(state, entry.target),
        EntryStart::Resume(ms) => Some(ms),
    } {
        state.orders.ask(
            state.domains.player.state.playback_attempt,
            title,
            Confirmation::Insertion(selection, ms, place),
        );
    } else {
        state.orders.insert(selection, place);
    }
}

fn select(
    state: &mut State,
    item: ItemRef,
    place: Place,
) -> Task<DomainMessage> {
    let key = Uuid::new_v4();
    if let Some(task) = bridge::select(state, item, place, key) {
        state.orders.load = Some(key);
        state.orders.notice = None;
        state.orders.panel = Panel::Current;
        task
    } else {
        unavailable(state);
        Task::none()
    }
}

fn unavailable(state: &mut State) {
    state.orders.notice = Some(
        "Couldn’t load all requested items. Check access, library availability and the selected order.",
    );
    state.orders.panel = Panel::Current;
}

fn previous_index(queue: &Queue) -> Option<usize> {
    let order = queue.order.state();
    let index = order.current_index()?;
    if index == 0 && order.repeat == QueueRepeat::All {
        return order.entries.len().checked_sub(1);
    }
    index.checked_sub(1)
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn directions(queue: &Queue) -> (bool, bool) {
    let order = queue.order.state();
    let forward = order.current_index().is_some_and(|i| {
        i + 1 < order.entries.len() || order.repeat == QueueRepeat::All
    });
    (previous_index(queue).is_some(), forward)
}

#[cfg(all(feature = "desktop-integration", target_os = "linux"))]
pub(crate) fn steps(state: &State) -> Option<(bool, bool)> {
    if !owns(state) {
        return None;
    }
    let q = &state.orders;
    if q.leaving()
        || q.opening.is_some()
        || q.prompt.is_some()
        || !offered(state)
    {
        return Some((false, false));
    }
    q.current.as_ref().map(directions)
}

pub(super) fn next(queue: &Queue, action: &Action) -> Option<Start> {
    match action {
        Action::Resume if queue.running.is_none() => queue.order.resume(),
        Action::Play(key) => queue.order.start(*key),
        Action::Step(true) => queue.order.successor(false),
        Action::Step(false) => {
            let order = queue.order.state();
            let previous = previous_index(queue)?;
            queue.order.start(order.entries.get(previous)?.occurrence)
        }
        _ => None,
    }
}

// A failed launch has not consumed the previous play. Retry only the exact
// occurrence, or explicitly advance to the next unmodified occurrence.
pub(super) fn retry_order(
    queue: &Queue,
    failed: Start,
    skip: bool,
) -> Option<Start> {
    let order = queue.order.state();
    if failed.order != order.id
        || failed.previous != order.cursor.map(|c| c.play)
    {
        return None;
    }
    let index = order.entries.iter().position(|e| {
        e.occurrence == failed.entry.occurrence
            && e.target == failed.entry.target
    })?;
    if skip {
        return queue.order.start(order.entries.get(index + 1)?.occurrence);
    }
    Some(failed)
}

fn edit(queue: &mut Queue, action: Action) -> bool {
    let changed = match action {
        Action::Repeat => {
            queue.order.set_repeat(match queue.order.state().repeat {
                QueueRepeat::Off => QueueRepeat::All,
                QueueRepeat::All => QueueRepeat::One,
                QueueRepeat::One => QueueRepeat::Off,
            });
            true
        }
        Action::EditRun(keys, place) => queue.order.edit_run(&keys, place),
        Action::PlayNext(key) => queue.order.play_next(key),
        Action::Move(key, before) => queue.order.move_before(key, before),
        Action::Remove(key) => queue.order.remove(key),
        Action::Undo => queue.order.undo(),
        Action::Clear if queue.order.state().cursor.is_some() => {
            queue.order.clear_upcoming()
        }
        _ => false,
    };
    if changed {
        queue.edited();
    }
    changed
}

pub(super) fn take_prompt(state: &mut State, id: Uuid) -> Option<Confirmation> {
    let p = state.orders.prompt.as_ref()?;
    if p.id != id || p.attempt != state.domains.player.state.playback_attempt {
        return None;
    }
    state.orders.prompt.take().map(|p| p.request)
}

pub(crate) fn apply(state: &mut State, action: Action) -> DomainUpdateResult {
    if let Action::GroupItem(target, scope) = action {
        return DomainUpdateResult::task(group::offer_item(
            state, target, scope,
        ));
    }
    if let Action::Released(authority, result) = action {
        persistence::released(state, &authority, result);
        return DomainUpdateResult::task(Task::none());
    }
    if let Action::Station(event) = &action
        && event.guide()
        && player::browsing_allowed(state)
    {
        return DomainUpdateResult::task(reduce(state, action));
    }
    if matches!(action, Action::Saved(..))
        && player::bound(state)
        && state.is_authenticated
    {
        return DomainUpdateResult::task(reduce(state, action));
    }
    if state.orders.admission.is_some()
        || (!player::offered(state) && !saved_switch::answers(state, &action))
    {
        return DomainUpdateResult::task(Task::none());
    }
    DomainUpdateResult::task(reduce(state, action))
}

fn reduce(state: &mut State, action: Action) -> Task<DomainMessage> {
    match action {
        Action::Station(event) => return programme::update(state, *event),
        Action::ChannelChoice(key, in_channel) => {
            if let Some(Confirmation::ChannelNext(items, request)) =
                take_prompt(state, key)
            {
                if in_channel {
                    if let Ok((id, target)) = request {
                        return programme::interrupt(state, id, target);
                    }
                } else {
                    let mut queue = Queue::default();
                    if queue.append(*items, Place::Entire) {
                        player::sample(state);
                        state.orders.browsing = false;
                        state.orders.replacing_attempt =
                            Some(state.domains.player.state.playback_attempt);
                        state.orders.pending =
                            Some(Launch::Replace(Box::new(queue), true));
                    }
                }
            }
        }
        Action::Cards(nonce, answer) => cards::received(state, nonce, answer),
        Action::SongSlots(nonce, answer) => {
            shuffle::receive(state, nonce, answer)
        }
        Action::Saved(id, result) => {
            if let Some(queue) = state.orders.current.as_mut()
                && queue.saved(id, result)
                && matches!(result, Err(Failure::Unavailable))
                && queue.order.state().source.is_some()
            {
                return player::withdraw(state, true);
            }
        }
        Action::Preflight(key, answer) => {
            return switch::finish(state, key, answer);
        }
        Action::Verified(start, answer) => {
            return player::verified(state, start, answer);
        }
        Action::Prepared(start, answer) => {
            return player::resolved(state, start, answer);
        }
        Action::FoundQueue(key, row) => {
            if let Some((expected, source)) = state.orders.lookup
                && key == expected
            {
                state.orders.lookup = None;
                state.orders.shortcut =
                    (*row).filter(|item| item.collection == Some(source));
            }
        }
        Action::ResumeSource(source, id, revision) => {
            return recent::shortcut(state, source, id, revision);
        }
        Action::Received(key, rows) if state.orders.query == Some(key) => {
            state.orders.query = None;
            match rows {
                Ok(list) => state.orders.recents = list,
                Err(failure) => state.orders.notice = Some(failure.explain()),
            }
        }
        Action::Discarded(key, result) if state.orders.query == Some(key) => {
            state.orders.query = None;
            match result {
                Ok(id) => {
                    state.orders.recents.retain(|q| q.id != id);
                    if state
                        .orders
                        .shortcut
                        .as_ref()
                        .is_some_and(|r| r.id == id)
                    {
                        state.orders.shortcut = None;
                    }
                    if state.orders.current.as_ref().is_some_and(|q| {
                        q.order.state().id == id && q.running.is_none()
                    }) {
                        state.orders.install(None);
                    }
                }
                Err(failure) => state.orders.notice = Some(failure.explain()),
            }
        }
        Action::Restored(key, result) if state.orders.query == Some(key) => {
            state.orders.query = None;
            match result.and_then(|order| {
                Queue::recovered(&order).ok_or(Failure::Unavailable)
            }) {
                Ok(queue) => {
                    let Some(start) = queue.order.resume() else {
                        return Task::none();
                    };
                    let title =
                        format!("“{}”", queue.label(start.entry.occurrence));
                    player::request(
                        state,
                        Launch::Replace(Box::new(queue), true),
                        title,
                    );
                }
                Err(failure) => state.orders.notice = Some(failure.explain()),
            }
        }
        Action::Resolved(key, place, selection)
            if state.orders.load == Some(key) =>
        {
            state.orders.load = None;
            if let Some(items) = selection {
                insert(state, *items, place);
            } else {
                unavailable(state);
            }
        }
        Action::SeasonChoice(key, library, id, items)
            if state.orders.load == Some(key) =>
        {
            state.orders.load = None;
            if let Some(task) =
                items.and_then(|s| collections::season_choice(library, id, *s))
            {
                return task;
            }
            unavailable(state);
        }
        Action::AddToPlaylist(id) if state.orders.load.is_none() => {
            if let Some(task) = collections::add_video(state, id) {
                return task;
            }
            unavailable(state);
        }
        Action::ExpandedGroup(key, visit, target, season, result)
            if state.orders.load == Some(key) =>
        {
            state.orders.load = None;
            if bridge::saving_detail(state, target) != Some(visit) {
                return Task::none();
            }
            return super::collections::group(state, target, season, result);
        }
        Action::SelectCollection(id, revision, entry, place) => {
            return collections::select(
                state,
                id,
                revision,
                Some(entry),
                place,
            )
            .task;
        }
        Action::SkipUnavailable(id) => {
            if let Some(Confirmation::Unavailable(loaded, _)) =
                take_prompt(state, id)
            {
                return collections::resolved(state, Uuid::new_v4(), &loaded);
            }
        }
        Action::GroupReady(key, destination, result)
            if state.orders.load == Some(key) =>
        {
            state.orders.load = None;
            let Some(selection) = result else {
                unavailable(state);
                return Task::none();
            };
            if !group::can_join(state) {
                unavailable(state);
                return Task::none();
            }
            let mut queue = Queue::default();
            if !queue.append(*selection, Place::Entire) {
                unavailable(state);
                return Task::none();
            }
            let Some(first) = queue.order.state().entries.first() else {
                return Task::none();
            };
            let where_to = match destination {
                group::Destination::Invite => "with an invitation code",
                group::Destination::Devices => "on your devices",
            };
            let title =
                format!("“{}” {where_to}", queue.label(first.occurrence));
            queue.after_open = Some(destination);
            player::request(
                state,
                Launch::Replace(Box::new(queue), true),
                title,
            );
        }
        Action::CollectionReady(key, entry, result)
            if state.orders.load == Some(key) =>
        {
            state.orders.load = None;
            let Some(selection) = result else {
                unavailable(state);
                return Task::none();
            };
            let mut queue = Queue::default();
            if !queue.append(*selection, Place::Entire) {
                unavailable(state);
                return Task::none();
            }
            let Some(item) = queue
                .order
                .state()
                .entries
                .iter()
                .find(|e| e.source_entry == Some(entry))
            else {
                unavailable(state);
                return Task::none();
            };
            let occurrence = item.occurrence;
            let title = format!("“{}”", queue.label(occurrence));
            player::request(
                state,
                Launch::From(Box::new(queue), occurrence),
                title,
            );
        }
        Action::LoadedCollection(key, result)
            if state.orders.load == Some(key) =>
        {
            state.orders.load = None;
            return super::collections::expand(state, key, result);
        }
        Action::Cancel(key) => {
            take_prompt(state, key);
        }
        Action::Choose(key, resume) => {
            if let Some(Confirmation::Insertion(mut items, ms, place)) =
                take_prompt(state, key)
            {
                if let Some(item) = items.entries.first_mut() {
                    item.start = if resume {
                        EntryStart::Resume(ms)
                    } else {
                        EntryStart::Beginning
                    };
                }
                state.orders.insert(items, place);
            }
        }
        Action::Confirm(key) => {
            if let Some(Confirmation::Switch(launch)) = take_prompt(state, key)
            {
                if let Launch::Discard(id, revision) = launch {
                    return recent::discard(state, id, revision);
                }
                return switch::prepare(state, launch);
            }
        }
        _ if state.orders.prompt.is_some() => {}
        Action::Preview(id, tail, page) => {
            preview::choose(state, id, tail, page)
        }
        Action::SourceChecked(key, answer) => {
            if let Some(p) =
                state.orders.preview.as_mut().filter(|p| p.id == key)
            {
                p.source = answer;
            }
        }
        Action::ReviewOrder(id) => preview::review::show(state, id),
        Action::ComparisonPage(id, offset) => {
            preview::review::turn(state, id, offset)
        }
        Action::ReplaceSource(id) => return preview::review::apply(state, id),
        Action::SavePreview(id) => return preview::submit(state, id),
        Action::ExitPreview(id)
            if state.orders.preview.as_ref().is_some_and(|p| p.id == id) =>
        {
            state.orders.preview = None;
        }
        _ if state.orders.preview.is_some() => {}
        Action::JoinCode => return group::join_code(state),
        Action::Close => {
            state.orders.moving = None;
            state.orders.query = None;
            state.orders.load = None;
            state.orders.panel = Panel::Closed;
            return group::abandon(state);
        }
        Action::Open => {
            state.orders.query = None;
            state.orders.notice = None;
            state.orders.reveal();
        }
        Action::CancelSwitch if state.orders.held() => {
            player::cancel_hold(state);
        }
        Action::CancelSwitch if !state.orders.stopping => {
            state.orders.pending = None;
            state.orders.replacing_attempt = None;
        }
        Action::RetryViewing(id) => {
            return player::answer_viewing(state, id, true);
        }
        Action::CancelViewing(id) => {
            return player::answer_viewing(state, id, false);
        }
        Action::Retry => return persistence::save(state, true, true),
        Action::SaveCopy => {
            if let Some(queue) = &mut state.orders.current
                && matches!(queue.writer.failure, Some(Failure::Changed))
            {
                queue.copy();
            }
        }
        _ if state.orders.leaving()
            || state.orders.opening.is_some()
            || state.orders.load.is_some() => {}
        Action::FromDevices => {
            let close = crate::remote::update(
                state,
                crate::remote::Message::CloseController,
            );
            return Task::batch([close, recent::list(state)]);
        }
        Action::Arrange { .. }
        | Action::MoveBefore(..)
        | Action::RowNumber(..)
        | Action::ShowRow(..)
            if state.orders.station.active() => {}
        Action::Arrange {
            queue,
            shape,
            at,
            first,
            last,
        } => state.orders.arrange(queue, shape, at, first, last),
        Action::MoveBefore(ticket, before) => {
            state.orders.before(ticket, before)
        }
        Action::CancelMove(ticket) => {
            if let Some(pick) =
                state.orders.moving().filter(|m| m.ticket == ticket)
            {
                state.orders.page = pick.origin;
                state.orders.moving = None;
            }
        }
        Action::RowNumber(ticket, value) => {
            if let Some(pick) =
                state.orders.moving.as_mut().filter(|m| m.ticket == ticket)
                && value.len() <= 6
                && value.bytes().all(|b| b.is_ascii_digit())
            {
                pick.jump = value;
            }
        }
        Action::ShowRow(ticket) => state.orders.seek_row(ticket),
        Action::Share(destination) => return group::begin(state, destination),
        Action::Recent => {
            state.orders.moving = None;
            return Task::batch([group::abandon(state), recent::list(state)]);
        }
        Action::Page(page) => {
            state.orders.page = page;
        }
        Action::Restore(id, revision, copy) => {
            return recent::restore(state, id, revision, copy);
        }
        Action::Discard(id, revision) => {
            recent::ask_discard(state, id, revision)
        }
        Action::Expand(id) => {
            if !state.orders.expanded.remove(&id) {
                state.orders.expanded.insert(id);
            }
            state.orders.cards = Default::default();
        }
        Action::AddVideo(id, place) => {
            let autoplay = state.domains.settings.playback.auto_play_next
                && !(place == Place::Next && state.orders.station.active());
            if matches!(id, MediaID::Season(_) | MediaID::Series(_))
                || autoplay && matches!(id, MediaID::Episode(_))
            {
                if let Some(library) = episodes::owner(state, id)
                    && let Some(task) = episodes::add(state, library, id, place)
                {
                    return task;
                }
                unavailable(state);
            } else if let Some(chosen) = library::selection(state, id, false) {
                insert(state, chosen, place);
            } else {
                unavailable(state);
            }
        }
        Action::AddCatalog(item, place) => return select(state, item, place),
        Action::Step(next) if state.orders.station.active() => {
            state.orders.browsing = super::super::background::browsing(state);
            return programme::navigate(state, next);
        }
        _ if state.orders.station.active() => {}
        Action::NextSeason(item) if state.orders.season == Some(item) => {
            return following(state, item);
        }
        Action::RetryItem(key) | Action::SkipItem(key) => {
            let Some(previous) =
                state.orders.failed.filter(|s| s.cursor.play == key)
            else {
                return Task::none();
            };
            if let Some(start) = state.orders.current.as_ref().and_then(|q| {
                retry_order(q, previous, matches!(action, Action::SkipItem(_)))
            }) {
                state.orders.pending = Some(Launch::Start(start));
                state.orders.failed = None;
                state.orders.notice = None;
            }
        }
        remove
            if state.orders.current.as_ref().is_some_and(|q| {
                let order = q.order.state();
                order.cursor.is_none()
                    && !order.entries.is_empty()
                    && match &remove {
                        Action::Remove(key) => {
                            order.entries.len() == 1
                                && order.entries[0].occurrence == *key
                        }
                        Action::EditRun(keys, None) => order
                            .entries
                            .iter()
                            .map(|e| e.occurrence)
                            .eq(keys.iter().copied()),
                        _ => false,
                    }
            }) =>
        {
            let queue = state.orders.current.as_ref().unwrap();
            let key = queue.order.state().entries[0].occurrence;
            if queue.pending() {
                state.orders.notice = Some(
                    "Finish syncing this queue before discarding its last entry.",
                );
            } else if queue.writer.revision == 0 {
                state.orders.install(None);
            } else {
                let discard = Launch::Discard(
                    queue.order.state().id,
                    queue.writer.revision,
                );
                let name = queue.label(key).to_owned();
                state.orders.ask(
                    state.domains.player.state.playback_attempt,
                    name,
                    Confirmation::Switch(discard),
                );
            }
        }
        Action::Play(_) | Action::Step(_) | Action::Resume => {
            if let Some(queue) = &state.orders.current
                && let Some(start) = next(queue, &action)
            {
                if player::running_here(state) {
                    return switch::prepare(state, Launch::Start(start));
                }
                player::sample(state);
                state.orders.browsing =
                    super::super::background::browsing(state);
                state.orders.pending = Some(Launch::Start(start));
            }
        }
        Action::SaveCollection => return preview::open(state),
        Action::Shuffle => shuffle::request(state),
        edit_action => {
            if let Some(queue) = &mut state.orders.current
                && edit(queue, edit_action)
            {
                state.orders.notice = None;
                state.orders.failed = None;
            }
        }
    }
    Task::none()
}

fn following(state: &mut State, item: ItemRef) -> Task<DomainMessage> {
    let Some(block) = state
        .orders
        .current
        .as_ref()
        .and_then(|q| {
            q.order
                .state()
                .blocks
                .iter()
                .find(|b| b.following == Some(item))
        })
        .copied()
    else {
        return Task::none();
    };
    let ordinary = state.orders.current.as_ref().is_some_and(|q| {
        q.order.state().entries.iter().any(|e| {
            e.block == Some(block.id) && e.target.kind == QueueMedia::Episode
        })
    });
    if ordinary {
        if let Some(task) = episodes::next(state, item) {
            return task;
        }
        unavailable(state);
        return Task::none();
    }
    let Some((session, connection)) = bridge::session_pair(state) else {
        unavailable(state);
        return Task::none();
    };
    let key = Uuid::new_v4();
    state.orders.load = Some(key);
    let scheme = (block.kind == PlayBlockKind::Story).then_some("story");
    Task::perform(
        bridge::expand(session, connection, block.parent, scheme, Some(item)),
        move |items| selected(key, Place::Append, items),
    )
}
