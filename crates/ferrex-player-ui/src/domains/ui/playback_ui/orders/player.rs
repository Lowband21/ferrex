//! Session admission is separate from navigation. An explicit transition
//! commits only after the requested decoder reports its own first frame.
use super::*;
use crate::domains::ui::playback_ui::{Starter, background, update};
use ferrex_player_playback::{
    channel_mode::PlaybackContext,
    contract::{EndReason, PlaybackState},
};
use std::time::Duration;

pub(super) fn bound(state: &State) -> bool {
    let Some(current) = state
        .content_access
        .as_ref()
        .filter(|v| v.is_current(crate::host_now()))
    else {
        return false;
    };
    state.orders.authority.as_ref().is_none_or(|scope| {
        scope.is_current(state)
            && scope.server_url == state.server_url
            && scope.account_id == current.account_id
            && scope.snapshot.as_ref().is_some_and(|prior| {
                prior.server_id == current.server_id
                    && prior.account_id == current.account_id
                    && prior.policy_revision == current.policy_revision
                    && prior.corpus_revision == current.corpus_revision
            })
    })
}

pub(super) fn browsing_allowed(state: &State) -> bool {
    state.is_authenticated
        && bound(state)
        && !state.interface_mode.is_tenfoot()
        && !state.endpoint.draining()
}

pub(crate) fn offered(state: &State) -> bool {
    browsing_allowed(state) && !crate::remote::party::active(state)
}

pub(crate) fn owns_attempt(state: &State, attempt: u64) -> bool {
    state.orders.current.as_ref().is_some_and(|q| {
        q.managed && q.running.is_some_and(|r| r.attempt == attempt)
    })
}

pub(crate) fn owns(state: &State) -> bool {
    let p = &state.domains.player.state;
    owns_attempt(state, p.playback_attempt)
        && matches!(p.playback_context, PlaybackContext::Ordinary)
        && !crate::remote::party::active(state)
}

pub(super) fn running_here(state: &State) -> bool {
    state.domains.player.state.has_internal_session()
        && state.orders.current.as_ref().is_some_and(|q| {
            q.running.is_some_and(|r| {
                r.attempt == state.domains.player.state.playback_attempt
            })
        })
}

pub(crate) fn can_offer_switch(state: &State) -> bool {
    offered(state)
        && state.orders.opening.is_none()
        && !state.orders.leaving()
        && (running_here(state) || session::return_hint(state).is_some())
}

pub(super) fn request(state: &mut State, launch: Launch, title: String) {
    if state.orders.leaving() || state.orders.opening.is_some() {
        return;
    }
    if can_offer_switch(state)
        || state.orders.draft()
        || state.orders.station.active()
    {
        state.orders.ask(
            state.domains.player.state.playback_attempt,
            title,
            Confirmation::Switch(launch),
        );
    } else {
        state.orders.pending = Some(launch);
    }
}

/// Gating is synchronous, before any ordinary intent allocates an operation.
pub(crate) fn admit_video(
    state: &mut State,
    message: &PlaybackMessage,
    point: Point,
) -> bool {
    if !offered(state) || state.orders.opening.is_some() || state.orders.bypass
    {
        return false;
    }
    let title = match message {
        PlaybackMessage::PlayMediaWithId(id)
        | PlaybackMessage::PlayMediaWithIdAt(id, _)
        | PlaybackMessage::PlayMediaWithIdFromStart(id)
        | PlaybackMessage::PlayMediaWithOptions { id, .. } => video(state, *id)
            .map(|(_, name)| name)
            .unwrap_or_else(|| "the selected video".into()),
        PlaybackMessage::PlaySeriesNextEpisode(_) => "the next episode".into(),
        PlaybackMessage::CatchUp(_) => "the selected episode".into(),
        _ => return false,
    };
    if !can_offer_switch(state) && !state.orders.draft() {
        return false;
    }
    request(
        state,
        Launch::Video(Box::new(message.clone()), point),
        title,
    );
    true
}

pub(crate) fn admit_catalog(
    state: &mut State,
    message: &catalog::Message,
) -> bool {
    if state.orders.bypass {
        return false;
    }
    if !offered(state) {
        return saved_switch::admit(state, message);
    }
    if !can_offer_switch(state) && !state.orders.draft() {
        return false;
    }
    let Some(title) = bridge::launch_title(state, message) else {
        return false;
    };
    request(state, Launch::Catalog(Box::new(message.clone())), title);
    true
}

pub(super) fn wait_for_episode(q: &Queue, autoplay: bool) -> bool {
    if autoplay {
        return false;
    }
    let order = q.order.state();
    let Some(current) = order.current() else {
        return false;
    };
    let Some(block) = current.block else {
        return false;
    };
    order.blocks.iter().any(|b| {
        b.id == block
            && matches!(b.kind, PlayBlockKind::Season | PlayBlockKind::Story)
    }) && q.order.successor(true).is_some_and(|next| {
        next.entry.block == Some(block)
            && !next.entry.priority
            && next.entry.occurrence != current.occurrence
    })
}

/// Take the same correlated EOF as the existing history writer. The player
/// still finishes its observation and shuts down normally. Only its automatic
/// choice of a successor is replaced for a managed private order.
pub(crate) fn observe(state: &mut State, message: &PlayerMessage) {
    if !offered(state) || state.orders.leaving() {
        return;
    }
    let p = &state.domains.player.state;
    if let PlayerMessage::VideoLoadCompleted {
        attempt,
        generation,
        success: false,
    } = message
        && *attempt == p.playback_attempt
        && *generation == p.playback_generation
        && let Some(media) = p.current_media_id
    {
        failed_video(state, *attempt, media);
        return;
    }
    let PlayerMessage::PlaybackEnded {
        attempt,
        generation,
        sequence,
    } = message
    else {
        return;
    };
    if !p.admits_playback_end(*attempt, *generation, *sequence)
        || !p.playback_snapshot().is_some_and(|snapshot| {
            snapshot.generation == *generation
                && snapshot.end_reason == Some(EndReason::Eof)
                && snapshot.first_playing_position.is_some()
        })
    {
        return;
    }
    if !owns(state) {
        return;
    }
    if state.orders.station.active() {
        programme::observe(state, true);
        return;
    }
    let autoplay = !bridge::sleep_after(state);
    let Some(queue) = state.orders.current.as_mut() else {
        return;
    };
    let Some(running) = queue.running else { return };
    let autoplay = autoplay
        && !wait_for_episode(
            queue,
            state.domains.settings.playback.auto_play_next,
        );
    let Some(boundary) = queue.order.ended(running.play, autoplay) else {
        return;
    };
    state.orders.browsing = background::browsing(state);
    if let Some(next) = boundary.season {
        state.orders.season = Some(next);
    }
    if let Some(start) = boundary.start {
        state.orders.pending = Some(Launch::Start(start));
        state.orders.stopping = true; // the backend owns the terminal reset
    } else if state.orders.season.is_some() || !autoplay {
        state.orders.reveal();
    }
}

pub(super) fn sample(state: &mut State) {
    let p = &state.domains.player.state;
    let Some(q) = &mut state.orders.current else {
        return;
    };
    let Some(running) = q.running.filter(|r| p.playback_attempt == r.attempt)
    else {
        return;
    };
    if !p.dragging
        && !p.seeking
        && let Some(s) = p.playback_snapshot()
        && s.generation == p.playback_generation
        && s.first_playing_position.is_some()
        && matches!(s.state, PlaybackState::Playing | PlaybackState::Paused)
    {
        let ms = s.position.as_millis().min(i64::MAX as u128) as u64;
        q.order.checkpoint(running.play, ms);
    }
}

fn opens_video(state: &State, attempt: u64, media: MediaID) -> bool {
    state.domains.player.state.playback_attempt == attempt
        && state.orders.opening.as_ref().is_some_and(|o| {
            o.start.entry.target.video_id() == Some(media)
                && o.dispatched.is_none_or(|a| a == attempt)
        })
}

pub(crate) fn failed_video(
    state: &mut State,
    attempt: u64,
    media: MediaID,
) -> bool {
    let opens = opens_video(state, attempt, media);
    if opens {
        fail(state);
    }
    opens
}

/// The server answered, and the answer was no.
pub(crate) fn refused_video(state: &mut State, attempt: u64, media: MediaID) {
    if opens_video(state, attempt, media) {
        give_up(state);
    }
}

/// The server is out of reach, or says that it is about to be.
fn server_away(state: &State) -> bool {
    !state.connection.network_actions()
        || state.ordinary_playback.server_away()
        || crate::remote::server_restarts(state)
}

/// How long an item waits before it looks for the server again.
const PAUSE: Duration = Duration::from_secs(3);

/// A server that is away decides nothing about the item. Keep it, and try it
/// again once the server is back.
fn hold(state: &mut State) -> bool {
    let now = Instant::now();
    let away = server_away(state);
    let Some(opening) = state.orders.opening.as_mut().filter(|_| away) else {
        return false;
    };
    let waits = opening.waits(now);
    if waits {
        opening.again = Some(now + PAUSE);
    }
    waits
}

fn fail(state: &mut State) {
    if !hold(state) {
        give_up(state);
    }
}

fn give_up(state: &mut State) {
    programme::failed(state);
    if let Some(q) = &mut state.orders.current {
        q.after_open = None;
    }
    state.orders.failed = state.orders.opening.take().map(|o| o.start);
    state.orders.bypass = false;
    state.orders.notice = Some(
        "Couldn’t open this item. Check access and the selected version, or choose another item.",
    );
    state.orders.reveal();
}

fn launch(state: &mut State, next: Launch) -> Task<DomainMessage> {
    state.orders.panel = Panel::Closed;
    let previous = state.orders.replacing_attempt.take();
    state.orders.failed = None;
    state.orders.stopping = false;
    state.orders.notice = None;
    match next {
        Launch::Channel(admission) => {
            return programme::begin(state, *admission);
        }
        Launch::Discard(id, revision) => {
            return recent::discard(state, id, revision);
        }
        Launch::Station { station, visit } => {
            if !offered(state)
                || catalog::playlist_station(state, visit) != Some(station)
            {
                return session::changed(state);
            }
            state.orders.install(None);
            return crate::remote::party::listen_together(
                state, station, visit,
            );
        }
        Launch::Receive(arrival) => {
            state.orders.install(None);
            return (*arrival).finish(state);
        }
        Launch::Tune(request) => return request.begin(state),
        Launch::Video(mut message, point) => {
            if let PlaybackMessage::CatchUp(catch_up) = message.as_mut()
                && let Some(previous) = previous
                && !catch_up.after_local_stop(state, previous)
            {
                state.orders.notice = Some(
                    "The episode or its bookmark changed. Open Story again from the episode.",
                );
                state.orders.reveal();
                return Task::none();
            }
            state.orders.install(None);
            state.orders.bypass = true;
            let task =
                update::start_from(state, *message, Starter::Person, point)
                    .task;
            state.orders.bypass = false;
            return task;
        }
        Launch::Catalog(message) => {
            state.orders.install(None);
            state.orders.bypass = true;
            let task = catalog::update(state, *message).task;
            state.orders.bypass = false;
            return task;
        }
        Launch::From(queue, occurrence) => {
            let Some(start) = queue.order.start(occurrence) else {
                return Task::none();
            };
            state.orders.install(Some(*queue));
            return launch(state, Launch::Start(start));
        }
        Launch::Replace(queue, play) => {
            let start = queue.order.resume();
            state.orders.install(Some(*queue));
            if play && let Some(start) = start {
                return launch(state, Launch::Start(start));
            }
            state.orders.reveal();
        }
        Launch::Start(start) => {
            let Some(q) = &mut state.orders.current else {
                return Task::none();
            };
            if q.order.state().id != start.order
                || q.order.state().cursor.map(|c| c.play) != start.previous
                || q.order.state().entries.iter().all(|e| {
                    e.occurrence != start.entry.occurrence
                        || e.target != start.entry.target
                })
            {
                return Task::none();
            }
            q.managed = true;
            let origin = q.order.state().source;
            let launch =
                q.order.state().cursor.is_none() && q.writer.revision == 0;
            let wait_library = start.entry.target.video_id().is_some()
                && !state.domains.library.state.repo_accessor.is_initialized();
            let away = state
                .orders
                .opening
                .take()
                .filter(|opening| opening.start == start)
                .and_then(|opening| opening.away);
            state.orders.opening = Some(Opening {
                start,
                requested: Instant::now(),
                background: state.orders.browsing,
                previous_attempt: state.domains.player.state.playback_attempt,
                waiting_for_policy: origin.is_some() && !wait_library,
                waiting_viewing: None,
                dispatched: None,
                away,
                again: None,
            });
            // A recovered queue can arrive before the first ordinary
            // library load. Hydration needs that repository. Wait for
            // Browse's load, then verify the source and the selected cut.
            if wait_library {
                return crate::domains::library::startup::reconcile(state);
            }
            let Some(source) = origin else {
                return open_entry(state, start, None);
            };
            // No play intent, receiver load or history operation escapes
            // before this account has rechecked the source's actual policy.
            let Some((connection, grant)) = connection(state) else {
                return verified(state, start, Err(Failure::Disconnected));
            };
            return Task::perform(
                switch::verify(connection, grant, source, launch),
                move |result| msg(Action::Verified(start, result)),
            );
        }
    }
    Task::none()
}

fn open_entry(
    state: &mut State,
    start: Start,
    origin: Option<OrderSource>,
) -> Task<DomainMessage> {
    if start.entry.target.kind == QueueMedia::Catalog {
        if let Some(task) = bridge::resolve(state, start, origin) {
            return task;
        }
    } else if let Some(message) = library::launch(state, start) {
        let before = state.domains.player.state.playback_attempt;
        let point = Point::Queue {
            library: start.entry.target.reference.library,
            file: start.entry.target.version,
            bookmark: matches!(start.entry.start,EntryStart::Resume(at) if start.cursor.position_ms==at),
        };
        let task =
            update::start_from(state, message, Starter::Person, point).task;
        let attempt = state.domains.player.state.playback_attempt;
        if let Some(o) = &mut state.orders.opening {
            if attempt != before {
                o.dispatched = Some(attempt);
            } else {
                fail(state);
            }
        }
        return task;
    }
    fail(state);
    Task::none()
}

pub(super) fn verified(
    state: &mut State,
    start: Start,
    result: Result<OrderSource, Failure>,
) -> Task<DomainMessage> {
    let Some(opening) = state
        .orders
        .opening
        .as_mut()
        .filter(|o| o.start == start && o.waiting_for_policy)
    else {
        return Task::none();
    };
    if !opening.current(state.domains.player.state.playback_attempt) {
        return withdraw(state, false);
    }
    opening.waiting_for_policy = false;
    if let Ok(policy) = result
        && state.orders.current.as_ref().is_some_and(|q| {
            let order = q.order.state();
            order.id == start.order
                && order.source == Some(policy)
                && order.cursor.map(|c| c.play) == start.previous
                && order.entries.iter().any(|entry| *entry == start.entry)
        })
        && state.domains.player.state.playback_attempt
            == opening.previous_attempt
    {
        return open_entry(state, start, Some(policy));
    }
    if matches!(result, Err(Failure::Unavailable | Failure::Changed)) {
        return withdraw(state, true);
    }
    if result.is_err() && hold(state) {
        return Task::none();
    }
    give_up(state);
    state.orders.notice = Some(match result {
        Err(Failure::Disconnected | Failure::Retry) => {
            "Couldn’t check this collection. Reconnect and retry."
        }
        _ => {
            "Collection access or history settings changed. Open the collection again before playing."
        }
    });
    Task::none()
}

/// The viewer no longer wants the item that waits for the server.
pub(super) fn cancel_hold(state: &mut State) {
    give_up(state);
    state.orders.notice = Some("Start cancelled. Your queue kept its place.");
}

pub(super) fn resolved(
    state: &mut State,
    start: Start,
    loaded: Option<Arc<bridge::Active>>,
) -> Task<DomainMessage> {
    if !state
        .orders
        .opening
        .as_ref()
        .is_some_and(|opening| opening.start == start)
    {
        return Task::none();
    }
    if state.orders.opening.as_ref().is_some_and(|o| {
        !o.current(state.domains.player.state.playback_attempt)
            || o.dispatched.is_some()
    }) {
        return Task::none();
    }
    if let Some(prepared) = loaded
        && let Some(task) = bridge::start(state, start, &prepared)
    {
        if let Some(queue) = state.orders.current.as_mut() {
            queue
                .titles
                .insert(start.entry.occurrence, prepared.title().to_owned());
        }
        if let Some(o) = &mut state.orders.opening {
            o.dispatched = Some(state.domains.player.state.playback_attempt);
        }
        return task;
    }
    fail(state);
    Task::none()
}

fn viewing(state: &State, opening: &Opening) -> Option<Uuid> {
    let attempt = opening.dispatched?;
    if attempt != state.domains.player.state.playback_attempt {
        return None;
    }
    state
        .ordinary_playback
        .queued_begin(attempt, opening.start.entry.target.video_id()?)
}

pub(super) fn waiting_viewing(state: &State) -> Option<Uuid> {
    let o = state.orders.opening.as_ref()?;
    o.waiting_viewing
        .filter(|&id| viewing(state, o) == Some(id))
}

pub(super) fn answer_viewing(
    state: &mut State,
    id: Uuid,
    retry: bool,
) -> Task<DomainMessage> {
    use super::super::ordinary;
    if waiting_viewing(state) != Some(id) {
        return Task::none();
    }
    if !retry {
        ordinary::cancel_pending(state);
        give_up(state);
        state.orders.notice =
            Some("Video start cancelled. Your queue kept its place.");
    } else if state.ordinary_playback.retry_available() {
        if let Some(o) = &mut state.orders.opening {
            o.waiting_viewing = None;
            o.requested = Instant::now();
        }
        state.orders.panel = Panel::Closed;
        return ordinary::update(state, ordinary::Message::Retry).task;
    }
    Task::none()
}

pub(super) fn accept(state: &mut State) -> Task<DomainMessage> {
    let now = Instant::now();
    let away = server_away(state);
    let Some(opening) = &mut state.orders.opening else {
        return Task::none();
    };
    let p = &state.domains.player.state;
    if !opening.current(p.playback_attempt) {
        return withdraw(state, false);
    }
    let waits = away && opening.waits(now);
    if let Some(again) = opening.again {
        if now < again {
            return Task::none();
        }
        if waits {
            opening.again = Some(now + PAUSE);
            return crate::connection::hurry(state);
        }
        opening.again = None;
        let start = opening.start;
        return launch(state, Launch::Start(start));
    }
    if waits {
        // The time for an answer begins once the server is back.
        opening.requested = now;
    }
    let Some(opening) = &state.orders.opening else {
        return Task::none();
    };
    let fresh_attempt = !opening.waiting_for_policy
        && opening.dispatched == Some(p.playback_attempt)
        && p.playback_attempt != opening.previous_attempt;
    let expired = opening.requested.elapsed().as_secs() >= 45;
    // Keep the original command while Begin or a preceding observation
    // is outstanding. A second Begin can consume a different bookmark.
    if let Some(id) = viewing(state, opening) {
        if (expired || state.ordinary_playback.retry_available())
            && opening.waiting_viewing != Some(id)
        {
            state.orders.opening.as_mut().unwrap().waiting_viewing = Some(id);
            state.orders.reveal();
        }
        return Task::none();
    }
    if opening.waiting_viewing.is_some() {
        // A retry from the general playback alert can also settle Begin, and
        // so can a server that is back. The question is answered then.
        let opening = state.orders.opening.as_mut().unwrap();
        opening.requested = Instant::now();
        opening.waiting_viewing = None;
        state.orders.panel = Panel::Closed;
        return Task::none();
    }
    if fresh_attempt
        && p.stream_url_resolution_failed
        && p.current_media_id.is_some()
        && opening.start.entry.target.video_id() == p.current_media_id
    {
        fail(state);
        return Task::none();
    }
    if expired
        || fresh_attempt
            && p.playback_snapshot()
                .is_some_and(|s| s.last_error.is_some())
    {
        fail(state);
        return Task::none();
    }
    if !opening.waiting_for_policy
        && opening.dispatched.is_none()
        && opening.start.entry.target.video_id().is_some()
    {
        if state.domains.library.state.repo_accessor.is_initialized() {
            let start = opening.start;
            return launch(state, Launch::Start(start));
        }
        if crate::domains::library::startup::error(state).is_some() {
            fail(state);
        }
        return Task::none();
    }
    if !fresh_attempt || !ready(state) {
        return Task::none();
    }
    let start = opening.start;
    let expected = start.entry.target;
    let actual = match expected.kind {
        QueueMedia::Catalog => {
            bridge::playing(state) == Some(expected.reference)
        }
        _ => expected
            .video_id()
            .is_some_and(|id| Some(id) == p.current_media_id),
    };
    if !actual {
        return Task::none();
    }
    let version = match expected.video_id() {
        Some(media) => super::super::start::file_id(state, media),
        None => bridge::selected_version(state),
    };
    let Some(version) = version else {
        fail(state);
        return Task::none();
    };
    let Some(queue) = state.orders.current.as_mut() else {
        return Task::none();
    };
    if !queue.order.acknowledge_selected(start, version) {
        fail(state);
        return Task::none();
    }
    queue.running = Some(Running {
        play: start.cursor.play,
        attempt: p.playback_attempt,
    });
    queue.advanced();
    let destination = queue.after_open.take();
    let reduce = opening.background && !background::browsing(state);
    state.orders.opening = None;
    let task = if reduce {
        background::back(state, false).unwrap_or_default()
    } else {
        Task::none()
    };
    if let Some(destination) = destination {
        if group::available(state) {
            return Task::batch([task, group::begin(state, destination)]);
        }
        state.orders.notice = Some(
            "Playback started on this device. Open the queue to try Play together again.",
        );
        state.orders.reveal();
    }
    Task::batch([task, persistence::save(state, true, false)])
}

pub(crate) fn transport(
    state: &mut State,
    message: &PlayerMessage,
) -> Option<DomainUpdateResult> {
    if !offered(state) {
        return None;
    }
    if matches!(message, PlayerMessage::ToggleQueue)
        && can_offer_switch(state)
        && running_here(state)
    {
        return Some(super::apply(
            state,
            if state.orders.panel == Panel::Current {
                Action::Close
            } else {
                Action::Open
            },
        ));
    }
    if !owns(state) {
        return None;
    }
    match message {
        PlayerMessage::NextEpisode => {
            Some(super::apply(state, Action::Step(true)))
        }
        PlayerMessage::PreviousEpisode => {
            Some(super::apply(state, Action::Step(false)))
        }
        PlayerMessage::QueueJump(..) | PlayerMessage::QueuePage(..) => {
            Some(DomainUpdateResult::task(Task::none()))
        }
        _ => None,
    }
}

pub(super) fn ready(state: &State) -> bool {
    let player = &state.domains.player.state;
    matches!(player.playback_context, PlaybackContext::Ordinary)
        && player.playback_snapshot().is_some_and(|s| {
            s.generation == player.playback_generation
                && s.first_playing_position.is_some()
                && matches!(
                    s.state,
                    PlaybackState::Playing | PlaybackState::Paused
                )
        })
}

fn adopt(state: &mut State) {
    if state.orders.station.active() {
        return;
    }
    let p = &state.domains.player.state;
    if !ready(state) {
        return;
    }
    if catalog::plays(state) {
        catalog_adapter::mirror(state);
        return;
    }
    if p.untitled.is_some() {
        return;
    }
    let Some(media) = p.current_media_id else {
        return;
    };
    let autoplay = state.domains.settings.playback.auto_play_next;
    let same =
        state.orders.current.as_ref().filter(|q| {
            q.running.is_some_and(|r| r.attempt == p.playback_attempt)
        });
    if let Some(queue) = same {
        use crate::domains::library::series;
        // A cold episode can start before its series bundle arrives. Finish
        // that provisional single item exactly once. Never replace a managed
        // or previously saved queue, or a listener's pending selection.
        let MediaID::Episode(episode) = media else {
            return;
        };
        if queue.managed
            || !autoplay
            || queue.writer.revision != 0
            || queue.pending()
            || state.orders.invitation.is_some()
            || state.orders.load.is_some()
            || state.orders.prompt.is_some()
            || state.orders.preview.is_some()
            || series::status_of_episode(state, episode)
                != series::SeriesStatus::Loaded
        {
            return;
        }
    }
    let Some(items) = library::selection(state, media, autoplay) else {
        return;
    };
    if same.is_some() && items.blocks.is_empty() {
        return;
    }
    let mut queue = Queue::default();
    if !queue.append(items, Place::Entire) {
        return;
    }
    let Some(start) = queue.order.resume() else {
        return;
    };
    if !queue.order.acknowledge(start) {
        return;
    }
    queue.running = Some(Running {
        attempt: p.playback_attempt,
        play: start.cursor.play,
    });
    // Keep the ordinary ending screen for a free-standing film.
    queue.managed = !queue.order.state().blocks.is_empty();
    state.orders.install(Some(queue));
}

pub(super) fn handoff(state: &mut State) -> Task<DomainMessage> {
    if state.orders.station.active()
        && !matches!(state.orders.pending, Some(Launch::Start(_)))
    {
        return programme::drive(state, true);
    }
    if !state.orders.stopping
        && let Some(Launch::Catalog(message)) = &state.orders.pending
        && bridge::launch_title(state, message).is_none()
    {
        state.orders.pending = None;
        state.orders.replacing_attempt = None;
        state.orders.notice = Some(
            "The page changed while saving. Select the item again to switch.",
        );
        state.orders.reveal();
        return Task::none();
    }
    if let Some(Launch::Station { station, visit }) = &state.orders.pending
        && catalog::playlist_station(state, *visit) != Some(*station)
    {
        return session::changed(state);
    }
    if !state.orders.stopping
        && let Some(Launch::Receive(arrival)) = &state.orders.pending
        && !arrival.current(state)
    {
        state.orders.pending = None;
        state.orders.replacing_attempt = None;
        state.orders.notice =
            Some("The selected playback changed. Choose it again in Devices.");
        state.orders.reveal();
        return Task::none();
    }
    if let Some(Launch::Tune(request)) = &state.orders.pending
        && !request.current(state)
    {
        return session::changed(state);
    }
    // Advancing the same queue keeps the output lease. The decoder should
    // never wait on an unrelated position checkpoint between tracks.
    if !matches!(state.orders.pending, Some(Launch::Start(_)))
        && let Some(q) = &state.orders.current
    {
        let failed = q.writer.failure.is_some();
        if failed {
            state.orders.panel = Panel::Current;
        }
        if failed || !q.order.state().entries.is_empty() && !q.clean(false) {
            return persistence::save(state, true, false);
        }
    }
    if !state.orders.stopping
        && state.domains.player.state.has_internal_session()
    {
        let attempt = state.domains.player.state.playback_attempt;
        if !state
            .orders
            .current
            .as_ref()
            .is_some_and(|q| q.running.is_some_and(|r| r.attempt == attempt))
            && state.orders.replacing_attempt != Some(attempt)
        {
            // Another output won admission while the save was in flight.
            state.orders.pending = None;
            state.orders.replacing_attempt = None;
            return Task::none();
        }
        state.orders.stopping = true;
        return super::super::ordinary::update_player(
            state,
            PlayerMessage::Stop,
        );
    }
    if !state.domains.player.state.idle()
        || !bridge::idle(state)
        || state.ordinary_playback.starting()
    {
        return Task::none();
    }
    if let Some(q) = &mut state.orders.current {
        q.running = None;
    }
    if let Some(next) = state.orders.pending.take() {
        return launch(state, next);
    }
    Task::none()
}

/// Reject a late response without touching a newer output. Removing the
/// controller also invalidates picker pages, confirmations and recovery reads.
pub(super) fn withdraw(
    state: &mut State,
    mention: bool,
) -> Task<DomainMessage> {
    let p = &state.domains.player.state;
    let attempt = p.playback_attempt;
    let launching = state
        .orders
        .opening
        .as_ref()
        .is_some_and(|o| o.dispatched == Some(attempt));
    let running = state.orders.current.as_ref().is_some_and(|q| {
        (q.managed || q.order.state().source.is_some())
            && q.running.is_some_and(|r| r.attempt == attempt)
    });
    let local = matches!(p.playback_context, PlaybackContext::Ordinary)
        && !crate::remote::party::active(state);
    let stop = local && (running || launching);
    state.orders = Controller::default();
    if mention {
        state.orders.panel = Panel::Current;
        state.orders.notice = Some(
            "Access or history settings changed. Reopen the collection to continue.",
        );
    }
    if !stop {
        return Task::none();
    }
    state.orders.retired = Some(attempt);
    if launching {
        super::super::ordinary::cancel_pending(state);
    }
    if catalog::plays(state) {
        return bridge::revoke_output(state);
    }
    // Close this exact decoder synchronously. An unscoped, deferred Stop
    // could arrive after a different movie or a group session had opened.
    super::super::ordinary::update_player(state, PlayerMessage::Stop)
}

pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let progress = advance(state);
    group::register(state);
    Task::batch([
        progress,
        wake(&mut state.orders),
        cards::synchronize(state),
        shuffle::synchronize(state),
        crate::domains::ui::collections::ordered::refresh_group(state),
    ])
}

/// Between two items nothing else makes sure that an update comes when it is
/// time to ask the server again.
fn wake(orders: &mut Controller) -> Task<DomainMessage> {
    let next = match &orders.opening {
        Some(opening) => opening.again,
        None => orders
            .station
            .asks_again()
            .or_else(|| orders.current.as_ref()?.saves_again()),
    };
    let Some(next) = next else {
        return Task::none();
    };
    let now = Instant::now();
    let next = next.max(now + Duration::from_secs(1));
    if orders.alarm.is_some_and(|set| now < set && set <= next) {
        return Task::none();
    }
    orders.alarm = Some(next);
    Task::perform(
        async move { tokio::time::sleep_until(next.into()).await },
        |()| DomainMessage::NoOp,
    )
}

fn advance(state: &mut State) -> Task<DomainMessage> {
    if group::holding(state) {
        return Task::none();
    }
    if !offered(state) {
        if let Some(task) = saved_switch::synchronize(state) {
            return task;
        }
        if state.orders.authority.is_some()
            || state.orders.current.is_some()
            || state.orders.panel != Panel::Closed
        {
            if (!state.is_authenticated || !bound(state))
                && state
                    .orders
                    .current
                    .as_ref()
                    .is_some_and(|q| q.order.state().source.is_some())
            {
                return withdraw(state, false);
            }
            // A group can also take over an idle output while this user is
            // assembling a queue. Save that draft under its original account.
            let draft = if state.is_authenticated
                && bound(state)
                && !state.endpoint.draining()
                && crate::remote::party::active(state)
                && state
                    .orders
                    .current
                    .as_ref()
                    .is_some_and(|q| q.running.is_none() && !q.clean(false))
            {
                persistence::retire(state)
            } else {
                Task::none()
            };
            state.orders = Controller::default();
            return draft;
        }
        return Task::none();
    }
    if let Some(retired) = state.orders.retired {
        if retired == state.domains.player.state.playback_attempt
            && !state.domains.player.state.idle()
        {
            return Task::none();
        }
        state.orders.retired = None;
    }
    if state.orders.authority.is_none() {
        state.orders.authority = ContentTaskAuthority::capture(state);
        if state.orders.authority.is_none() {
            return Task::none();
        }
    }
    if state.orders.prompt.as_ref().is_some_and(|p| {
        p.attempt != state.domains.player.state.playback_attempt
    }) {
        state.orders.prompt = None;
    }
    if state.orders.cut.is_some() {
        return cuts::accept(state);
    }
    if state.orders.pending.is_some() {
        return Task::batch([group::abandon(state), handoff(state)]);
    }
    if state.orders.opening.is_some() {
        return accept(state);
    }
    let p = &state.domains.player.state;
    let lost = state
        .orders
        .current
        .as_ref()
        .and_then(|q| q.running)
        .is_some_and(|r| p.playback_attempt != r.attempt || p.idle());
    if lost {
        state.orders.control_session = None;
        if let Some(q) = state.orders.current.as_mut() {
            q.running = None;
        }
        state.orders.stopping = false;
    }
    if !lost && !state.orders.stopping {
        adopt(state);
    }
    if let Some(task) = catalog_adapter::pause_due(state) {
        return task;
    }
    sample(state);
    let paused = state
        .domains
        .player
        .state
        .playback_snapshot()
        .is_some_and(|s| s.state == PlaybackState::Paused);
    // A pause may land during an Advance write. Keep requesting the
    // paused position until it has actually been stored. The writer
    // coalesces identical samples and still renews the output lease.
    let flush = lost || paused;
    if state.orders.invitation.is_some() && !lost {
        return group::advance(state);
    }
    Task::batch([
        group::abandon(state),
        persistence::save(state, flush, false),
    ])
}
