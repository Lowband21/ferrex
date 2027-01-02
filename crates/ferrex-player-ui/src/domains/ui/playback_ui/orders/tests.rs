use super::*;
use crate::connection::testing;
use ferrex_core::api::types::catalog::ItemId;
use ferrex_core::player_prelude::MovieID;
use ferrex_presentation::connection_lifecycle::ConnectionFailure;

fn library(n: u128) -> LibraryId {
    LibraryId(Uuid::from_u128(n))
}

fn song(no: u128) -> Selection {
    Selection::single(
        PlayTarget::catalog(ItemRef {
            library: library(2),
            item: ItemId(Uuid::from_u128(no)),
        }),
        format!("Recording {no}"),
    )
}

fn movie() -> Selection {
    let target =
        PlayTarget::video(library(4), MediaID::Movie(MovieID(Uuid::new_v4())))
            .unwrap();
    Selection::single(target, "A film".into())
}

fn opening(start: Start, previous_attempt: u64) -> Opening {
    Opening {
        start,
        previous_attempt,
        waiting_for_policy: false,
        waiting_viewing: None,
        dispatched: None,
        requested: Instant::now(),
        background: true,
        away: None,
        again: None,
    }
}

#[test]
fn moving_to_a_new_order_forgets_the_old_season_offer_and_pending_add() {
    let mut controller = Controller::default();
    controller.install(Some(Queue::default()));
    controller.season = Some(song(1).entries[0].target.reference);
    let read = Uuid::new_v4();
    controller.load = Some(read);
    controller.page = 8;
    controller.expanded.insert(Uuid::new_v4());
    let old = controller.install(Some(Queue::default())).unwrap();
    assert_ne!(Some(old.order.state().id), controller.queue_id());
    assert!(controller.expanded.is_empty());
    assert!(controller.season.is_none() && controller.load.is_none());
    assert_eq!(controller.page, 0);
}

#[test]
fn a_mixed_order_retains_the_first_local_session_until_stop_or_replacement() {
    let mut controller = Controller::default();
    let mut q = Queue::default();
    for value in [song(4), movie(), song(8)] {
        assert!(q.append(value, Place::Append));
    }
    let first = q.order.resume().unwrap();
    assert!(q.order.acknowledge(first));
    q.running = Some(Running {
        attempt: 40,
        play: first.cursor.play,
    });
    controller.install(Some(q));
    let session = SessionId(Uuid::new_v4());
    controller.bind_session(40, session);
    assert_ne!(controller.queue_id(), Some(session.0));
    assert_eq!(controller.control_session(40), Some(session));
    controller.bind_session(39, SessionId(Uuid::new_v4()));
    assert!(controller.control_session(39).is_none());

    for attempt in 41..=42 {
        let q = controller.current.as_mut().unwrap();
        let next = update::next(q, &Action::Step(true)).unwrap();
        q.running = None;
        controller.opening = Some(Opening {
            dispatched: Some(attempt),
            ..opening(next, attempt - 1)
        });
        assert!(controller.control_session(attempt - 1).is_none());
        assert_eq!(controller.control_session(attempt), Some(session));
        controller.opening = None;
        let q = controller.current.as_mut().unwrap();
        assert!(q.order.acknowledge(next));
        q.running = Some(Running {
            attempt,
            play: next.cursor.play,
        });
        assert_eq!(controller.control_session(attempt), Some(session));
    }
    let old = controller.install(None).unwrap();
    controller.install(Some(old));
    assert!(controller.control_session(42).is_none());
}

#[test]
fn manual_transport_follows_the_working_queue_across_media_and_wraps_only_on_repeat_all()
 {
    let mut queue = Queue::default();
    for value in [song(4), movie(), song(8)] {
        assert!(queue.append(value, Place::Append));
    }
    let first = queue.order.resume().unwrap();
    assert!(queue.order.acknowledge(first));
    assert_eq!(update::directions(&queue), (false, true));
    assert!(update::next(&queue, &Action::Step(false)).is_none());
    queue.order.set_repeat(QueueRepeat::One);
    let forward = update::next(&queue, &Action::Step(true)).unwrap();
    assert!(forward.entry.target.video_id().is_some());
    queue.order.set_repeat(QueueRepeat::All);
    assert_eq!(update::directions(&queue), (true, true));
    let last = update::next(&queue, &Action::Step(false)).unwrap();
    assert_eq!(
        last.entry.occurrence,
        queue.order.state().entries[2].occurrence
    );
    assert!(queue.order.acknowledge(last));
    assert_eq!(
        update::next(&queue, &Action::Step(true))
            .unwrap()
            .entry
            .occurrence,
        first.entry.occurrence
    );
    queue.order.set_repeat(QueueRepeat::Off);
    assert_eq!(update::directions(&queue), (true, false));
}

#[test]
fn trimming_discarded_captions_preserves_the_only_available_undo() {
    let mut queue = Queue::default();
    assert!(queue.append(song(1), Place::Append));
    for n in 2..=258 {
        let track = song(n);
        let key = track.entries[0].occurrence;
        assert!(queue.append(track, Place::Append));
        assert!(queue.order.remove(key));
        queue.edited();
    }
    assert_eq!(queue.titles.len(), 2);
    assert!(queue.order.undo());
    assert_eq!(
        queue.label(queue.order.state().entries[1].occurrence),
        "Recording 258"
    );
}

#[tokio::test]
async fn a_delayed_film_preserves_its_viewing_until_retry_or_cancellation() {
    for retry in [false, true] {
        let (mut state, id, command) =
            super::super::ordinary::uncertain_viewing().await;
        let attempt = state.domains.player.state.playback_attempt;
        let mut q = Queue::default();
        assert!(q.append(song(11), Place::Append));
        assert!(q.append(
            Selection::single(
                PlayTarget::video(library(4), id).unwrap(),
                "Ferry".into()
            ),
            Place::Append
        ));
        let first = q.order.resume().unwrap();
        assert!(q.order.acknowledge(first));
        let start = q.order.successor(false).unwrap();
        state.orders.install(Some(q));
        state.orders.opening = Some(Opening {
            dispatched: Some(attempt),
            requested: Instant::now() - std::time::Duration::from_secs(60),
            ..opening(start, attempt.wrapping_sub(1))
        });
        drop(player::accept(&mut state));
        assert_eq!(player::waiting_viewing(&state), Some(command));
        assert!(state.orders.failed.is_none());
        drop(player::answer_viewing(&mut state, Uuid::new_v4(), false));
        assert_eq!(player::waiting_viewing(&state), Some(command));
        drop(player::answer_viewing(&mut state, command, retry));
        assert_eq!(
            state.orders.current.as_ref().unwrap().order.state().cursor,
            Some(first.cursor)
        );
        assert_eq!(
            state.ordinary_playback.queued_begin(attempt, id),
            retry.then_some(command)
        );
        assert_eq!(state.orders.opening.is_some(), retry);
        assert_eq!(state.orders.failed.is_some(), !retry);
        assert!(state.ordinary_playback.error.is_none());
    }
}

/// The first item of a queue has just ended, and the server is away.
fn away(next: Selection) -> (State, Start) {
    let mut state = State::new("http://127.0.0.1:9".into());
    testing::sign_in(&mut state);
    let lost = Err(ConnectionFailure::Network);
    drop(testing::reverify(&mut state, lost));
    assert!(state.connection.away());
    let mut queue = Queue::default();
    for value in [song(4), next] {
        assert!(queue.append(value, Place::Append));
    }
    let first = queue.order.resume().unwrap();
    assert!(queue.order.acknowledge(first));
    let next = queue.order.successor(false).unwrap();
    state.orders.install(Some(queue));
    (state, next)
}

#[tokio::test]
async fn the_next_item_waits_for_a_server_that_is_away() {
    let (mut state, next) = away(song(8));
    state.orders.pending = Some(Launch::Start(next));
    drop(player::synchronize(&mut state));
    for _ in 0..3 {
        assert!(state.orders.held() && state.orders.waits());
        assert!(state.orders.failed.is_none());
        assert_eq!(state.orders.panel, Panel::Closed);
        let again = state.orders.opening.as_ref().unwrap().again;
        drop(player::synchronize(&mut state));
        let opening = state.orders.opening.as_mut().unwrap();
        assert_eq!(opening.again, again, "the pause is not over yet");
        opening.again = Some(Instant::now());
        drop(player::synchronize(&mut state));
    }
    // It looks for the server itself.
    assert!(testing::requested(&state).is_some());

    // That takes too long.
    let opening = state.orders.opening.as_mut().unwrap();
    opening.away = Instant::now().checked_sub(PATIENCE);
    opening.again = Some(Instant::now());
    drop(player::synchronize(&mut state));
    assert!(!state.orders.waits());
    assert_eq!(state.orders.failed, Some(next));
    assert_eq!(state.orders.panel, Panel::Current);
}

#[tokio::test]
async fn a_viewer_can_cancel_what_waits_for_the_server() {
    let (mut state, next) = away(song(8));
    let cursor = state.orders.current.as_ref().unwrap().order.state().cursor;
    state.orders.pending = Some(Launch::Start(next));
    drop(player::synchronize(&mut state));
    assert!(state.orders.held());
    drop(update::apply(&mut state, Action::CancelSwitch));
    assert!(!state.orders.waits());
    drop(player::synchronize(&mut state));
    assert!(!state.orders.waits());
    // It can still be chosen from the queue.
    assert_eq!(state.orders.failed, Some(next));
    let queue = state.orders.current.as_ref().unwrap();
    assert_eq!(queue.order.state().cursor, cursor);
}

#[tokio::test]
async fn only_an_answer_of_the_server_ends_the_wait_for_a_film() {
    let (mut state, next) = away(movie());
    let film = next.entry.target.video_id().unwrap();
    let player = &mut state.domains.player.state;
    let attempt = player.begin_playback_attempt().unwrap();
    state.orders.opening = Some(Opening {
        dispatched: Some(attempt),
        ..opening(next, attempt - 1)
    });
    let other = MediaID::Movie(MovieID(Uuid::new_v4()));
    assert!(!player::failed_video(&mut state, attempt, other));
    assert!(!state.orders.held());
    assert!(player::failed_video(&mut state, attempt, film));
    assert!(state.orders.held());
    player::refused_video(&mut state, attempt, other);
    assert!(state.orders.held());
    player::refused_video(&mut state, attempt, film);
    assert!(!state.orders.held());
    assert_eq!(state.orders.failed, Some(next));
}

#[test]
fn failed_opens_are_retryable_without_consuming_the_last_acknowledged_entry() {
    let mut queue = Queue::default();
    for value in [song(5), movie(), song(7)] {
        assert!(queue.append(value, Place::Append));
    }
    let old = queue.order.resume().unwrap();
    assert!(queue.order.acknowledge(old));
    let failed = queue.order.successor(false).unwrap();
    let retry = update::retry_order(&queue, failed, false).unwrap();
    assert!(retry == failed);
    assert_eq!(queue.order.state().cursor, Some(old.cursor));
    let skip = update::retry_order(&queue, failed, true).unwrap();
    assert_eq!(
        skip.entry.occurrence,
        queue.order.state().entries[2].occurrence
    );
    assert!(queue.order.acknowledge(skip));
    assert!(update::retry_order(&queue, failed, false).is_none());
    assert!(update::retry_order(&queue, failed, true).is_none());
}

#[test]
fn a_film_interrupts_one_album_and_its_last_song_survives_recovery() {
    let mut queue = Queue::default();
    let mut album = song(11);
    let reprise = song(11);
    let back = reprise.entries[0].occurrence;
    album.entries.extend(reprise.entries);
    album.titles.extend(reprise.titles);
    let block = PlayBlock {
        id: Uuid::new_v4(),
        parent: ItemRef {
            library: library(2),
            item: ItemId(Uuid::new_v4()),
        },
        kind: PlayBlockKind::Album,
        following: None,
        stop: None,
    };
    for entry in &mut album.entries {
        entry.block = Some(block.id);
    }
    album.blocks.push(block);
    assert!(queue.append(album, Place::Entire));
    let first = queue.order.resume().unwrap();
    assert!(queue.order.acknowledge(first));
    let mut video = movie();
    video.entries[0].start = EntryStart::Resume(9000);
    assert!(queue.append(video, Place::Next));
    let next = queue
        .order
        .ended(first.cursor.play, true)
        .unwrap()
        .start
        .unwrap();
    assert_eq!(next.entry.target.kind, QueueMedia::Movie);
    assert_eq!(next.cursor.position_ms, 9000);
    assert!(queue.order.acknowledge(next));
    assert!(queue.order.checkpoint(next.cursor.play, 12000));
    let mut restored = PlayOrder::restore(queue.order.state().clone()).unwrap();
    let step = restored.resume().unwrap();
    assert_eq!(step.cursor.position_ms, 12000);
    assert_eq!(step.cursor.play, next.cursor.play);
    assert!(restored.acknowledge(step));
    assert!(restored.ended(first.cursor.play, true).is_none());
    let last = restored
        .ended(next.cursor.play, true)
        .unwrap()
        .start
        .unwrap();
    assert_eq!(last.entry.occurrence, back);
    assert_eq!(last.entry.target, first.entry.target);
    assert_ne!(last.entry.occurrence, first.entry.occurrence);
}

#[test]
fn independently_playing_and_copying_keep_additions_out_of_library_history() {
    let mut first = song(9);
    first.source = Some(OrderSource {
        collection: Some(Uuid::new_v4()),
        revision: Some(1),
        station: Some(Uuid::new_v4()),
        record_history: false,
    });
    let mut queue = Queue::default();
    assert!(queue.append(first, Place::Entire));
    let video = movie();
    let id = video.entries[0].target.video_id().unwrap();
    assert!(queue.append(video, Place::Append));
    let old = queue.order.state().id;
    queue.copy();
    assert_ne!(old, queue.order.state().id);
    let start = queue
        .order
        .start(queue.order.state().entries[1].occurrence)
        .unwrap();
    let mut controller = Controller {
        current: Some(queue),
        ..Default::default()
    };
    assert!(controller.independent());
    assert!(!controller.independent_video(id));
    controller.opening = Some(opening(start, 3));
    assert!(controller.independent_video(id));
}

#[test]
fn saving_a_queue_keeps_every_occurrence_and_never_changes_the_original() {
    let mut queue = Queue::default();
    for value in [song(1), movie(), song(1)] {
        assert!(queue.append(value, Place::Append));
    }
    let current = queue.order.resume().unwrap();
    assert!(queue.order.acknowledge(current));
    let initial = queue.order.state().clone();
    let duplicate = initial.entries[2].occurrence;
    assert!(
        queue
            .order
            .move_before(duplicate, Some(initial.entries[1].occurrence))
    );
    assert!(queue.order.remove(duplicate));
    assert_eq!(queue.order.state().current(), Some(&initial.entries[0]));
    assert!(queue.order.undo());
    assert_eq!(queue.order.state().entries[1].occurrence, duplicate);
    assert_eq!(queue.label(duplicate), "Recording 1");
}
#[test]
fn deferred_permission_and_decoder_replies_only_follow_their_own_attempt() {
    let mut queue = Queue::default();
    let mut selection = movie();
    let version = Uuid::new_v4();
    selection.entries[0].target.version = Some(version);
    assert!(queue.append(selection, Place::Entire));
    let start = queue.order.resume().unwrap();
    let id = start.entry.target.video_id().unwrap();
    let mut pending = Opening {
        waiting_for_policy: true,
        ..opening(start, 7)
    };
    assert!(pending.current(7));
    assert!(!pending.current(8));
    pending.waiting_for_policy = false;
    pending.dispatched = Some(8);
    pending.installed(7, id, version, 9);
    pending.installed(8, id, Uuid::new_v4(), 9);
    assert!(!pending.current(9));
    pending.installed(8, id, version, 9);
    assert!(pending.current(9));
    assert!(!pending.current(8));
}
#[test]
fn an_explicit_priority_insertion_is_independent_of_episode_autoplay() {
    for kind in [
        PlayBlockKind::Season,
        PlayBlockKind::Story,
        PlayBlockKind::Album,
    ] {
        let mut queue = Queue::default();
        let block = PlayBlock {
            id: Uuid::new_v4(),
            parent: ItemRef {
                library: library(2),
                item: ItemId(Uuid::new_v4()),
            },
            kind,
            following: None,
            stop: None,
        };
        let entries = [6, 8]
            .into_iter()
            .map(|n| {
                let mut entry = song(n).entries[0];
                entry.block = Some(block.id);
                entry
            })
            .collect();
        assert!(queue.append(
            Selection {
                entries,
                titles: vec!["First".into(), "Second".into()],
                blocks: vec![block],
                source: None,
            },
            Place::Entire
        ));
        let first = queue.order.resume().unwrap();
        assert!(queue.order.acknowledge(first));
        assert!(!player::wait_for_episode(&queue, true));
        assert_eq!(
            player::wait_for_episode(&queue, false),
            kind != PlayBlockKind::Album
        );
        assert!(queue.append(movie(), Place::Next));
        assert!(!player::wait_for_episode(&queue, false));
    }
}

#[test]
fn queue_moves_keep_repeats_distinct_and_cannot_reuse_a_destination_after_playback_advances()
 {
    let mut q = Queue::default();
    for _ in 0..(cards::WINDOW * 3 + 1) {
        assert!(q.append(song(4), Place::Append));
    }
    let source = q.order.state().clone();
    let keys = source
        .entries
        .iter()
        .map(|e| e.occurrence)
        .collect::<Vec<_>>();
    let mut controller = Controller::default();
    let shape = q.shape;
    controller.install(Some(q));
    controller.reveal();
    controller.arrange(source.id, shape, 2, keys[2], keys[2]);
    let ticket = controller.moving().unwrap().ticket;
    // A hidden slot from another page cannot act as the pressed row.
    controller.before(ticket, Some(keys[56]));
    assert!(controller.moving().is_some());
    controller.moving.as_mut().unwrap().jump = "57".into();
    controller.seek_row(ticket);
    assert_eq!(controller.page, 56);
    controller.before(ticket, Some(keys[56]));
    assert!(controller.moving().is_none());
    let q = controller.current.as_mut().unwrap();
    assert_eq!(q.order.state().entries[55].occurrence, keys[2]);
    assert_eq!(q.order.state().entries[56].occurrence, keys[56]);
    assert!(q.order.undo());
    q.edited();
    assert_eq!(q.order.state(), &source);
    let shape = q.shape;
    controller.page = 0;
    controller.arrange(source.id, shape, 2, keys[2], keys[2]);
    let second = controller.moving().unwrap().ticket;
    assert_ne!(second, ticket);
    controller.before(ticket, None);
    assert_eq!(controller.moving().unwrap().ticket, second);
    let q = controller.current.as_mut().unwrap();
    let first = q.order.resume().unwrap();
    assert!(q.order.acknowledge(first));
    controller.before(second, None);
    assert!(controller.moving().is_none());
    assert_eq!(
        controller.current.as_ref().unwrap().order.state().entries,
        source.entries
    );
}

#[test]
fn queue_moves_a_folded_run_as_one_and_requires_expansion_to_interrupt_it() {
    let mut q = Queue::default();
    let mut series = song(6);
    let next = song(8);
    series.entries.extend(next.entries);
    series.titles.extend(next.titles);
    let b = PlayBlock {
        id: Uuid::new_v4(),
        kind: PlayBlockKind::Story,
        parent: ItemRef {
            library: library(2),
            item: ItemId(Uuid::new_v4()),
        },
        following: None,
        stop: None,
    };
    for e in &mut series.entries {
        e.block = Some(b.id);
    }
    series.blocks.push(b);
    assert!(q.append(series, Place::Append));
    assert!(q.append(movie(), Place::Append));
    let source = q.order.state().clone();
    let [one, two, film] = [0, 1, 2].map(|i| source.entries[i].occurrence);
    let shape = q.shape;
    let mut controller = Controller::default();
    controller.install(Some(q));
    controller.reveal();
    controller.arrange(source.id, shape, 0, one, two);
    controller.before(controller.moving().unwrap().ticket, None);
    let q = controller.current.as_ref().unwrap();
    let ordered = |q: &Queue| {
        q.order
            .state()
            .entries
            .iter()
            .map(|e| e.occurrence)
            .collect::<Vec<_>>()
    };
    assert_eq!(ordered(q), [film, one, two]);
    let shape = q.shape;
    controller.page = 0;
    controller.arrange(source.id, shape, 0, film, film);
    let ticket = controller.moving().unwrap().ticket;
    controller.before(ticket, Some(two));
    assert_eq!(
        ordered(controller.current.as_ref().unwrap()),
        [film, one, two]
    );
    controller.expanded.insert(b.id);
    controller.before(ticket, Some(two));
    assert_eq!(
        ordered(controller.current.as_ref().unwrap()),
        [one, film, two]
    );
}
