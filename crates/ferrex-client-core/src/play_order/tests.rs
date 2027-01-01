use super::*;

fn library() -> LibraryId {
    LibraryId(Uuid::new_v4())
}

fn item(library: LibraryId) -> ItemRef {
    ItemRef {
        library,
        item: ItemId(Uuid::new_v4()),
    }
}

fn track(library: LibraryId) -> PlayEntry {
    entry(PlayTarget::catalog(item(library)), EntryStart::Beginning)
}

fn movie() -> PlayEntry {
    let target = PlayTarget::video(
        library(),
        collection_video_id("movie", Uuid::new_v4()).unwrap(),
    )
    .unwrap();
    entry(target, EntryStart::Resume(75_000))
}

fn group(library: LibraryId, kind: PlayBlockKind) -> PlayBlock {
    PlayBlock {
        id: Uuid::new_v4(),
        kind,
        parent: item(library),
        following: (kind == PlayBlockKind::Season).then(|| item(library)),
        stop: None,
    }
}

fn start(order: &mut PlayOrder, entry: PlayEntry) -> Uuid {
    let open = order.start(entry.occurrence).unwrap();
    assert!(order.acknowledge(open));
    open.cursor.play
}

#[test]
fn a_bookmarked_film_interrupts_an_album_once() {
    let music = library();
    let album = group(music, PlayBlockKind::Album);
    let mut songs =
        vec![track(music), track(music), track(music), track(music)];
    for song in &mut songs {
        song.block = Some(album.id);
    }
    let mut order = PlayOrder::default();
    assert!(order.insert(songs.clone(), vec![album], Placement::Append));
    assert_eq!(order.state().cursor, None);
    let play = start(&mut order, songs[2]);
    let film = movie();
    assert!(order.insert(vec![film], vec![], Placement::Next));
    let next = order.ended(play, true).unwrap().start.unwrap();
    assert_eq!(next.entry.target, film.target);
    assert_eq!(next.cursor.position_ms, 75_000);
    assert!(order.ended(play, true).is_none());
    assert!(order.acknowledge(next));
    assert!(!order.acknowledge(next));
    assert!(!order.checkpoint(play, 992));
    let back = order.ended(next.cursor.play, true).unwrap().start.unwrap();
    assert_eq!(back.entry, songs[3]);
    assert!(order.acknowledge(back));
    assert!(order.ended(back.cursor.play, true).unwrap().start.is_none());
}

#[test]
fn a_season_is_finite_and_offers_its_successor_after_the_last_episode() {
    let tv = library();
    let season = group(tv, PlayBlockKind::Season);
    let episodes: Vec<_> = (0..3)
        .map(|_| {
            let id = collection_video_id("episode", Uuid::new_v4()).unwrap();
            let target = PlayTarget::video(tv, id).unwrap();
            assert_eq!(target.video_id(), Some(id));
            PlayEntry {
                block: Some(season.id),
                ..entry(target, EntryStart::Beginning)
            }
        })
        .collect();
    let mut order = PlayOrder::default();
    assert!(order.insert(episodes.clone(), vec![season], Placement::Append));
    let play = start(&mut order, episodes[0]);
    let film = movie();
    assert!(order.insert(vec![film], vec![], Placement::Append));
    assert_eq!(order.state().entries.last(), Some(&film));
    let insert = movie();
    assert!(order.insert(
        vec![insert],
        vec![],
        Placement::Before(episodes[2].occurrence)
    ));
    assert!(!order.move_before(film.occurrence, Some(episodes[0].occurrence)));
    let boundary = order.ended(play, true).unwrap();
    assert_eq!(boundary.season, None);
    assert_eq!(boundary.start.unwrap().entry, episodes[1]);
    start(&mut order, episodes[1]);
    assert_eq!(order.successor(false).unwrap().entry, insert);
    start(&mut order, insert);
    assert_eq!(order.successor(false).unwrap().entry, episodes[2]);
    let final_play = start(&mut order, episodes[2]);
    let end = order.ended(final_play, true).unwrap();
    assert_eq!(end.season, season.following);
    assert_eq!(end.start.unwrap().entry, film);
    assert_eq!(order.state().entries.len(), 5);
}

#[test]
fn undo_reorder_shuffle_and_independent_recovery_preserve_the_exact_copy() {
    let song = track(library());
    let copy = PlayEntry {
        occurrence: Uuid::new_v4(),
        ..song
    };
    let source = OrderSource {
        collection: Some(Uuid::new_v4()),
        revision: Some(7),
        record_history: false,
        station: Some(Uuid::new_v4()),
    };
    let mut order = PlayOrder::from_source(source);
    let (a, b, c) = (movie(), movie(), movie());
    assert!(order.insert(vec![song, copy, a, b, c], vec![], Placement::Append));
    let play = start(&mut order, copy);
    let old = order.state().clone();
    assert!(!order.remove(copy.occurrence));
    assert!(!order.insert(vec![copy], vec![], Placement::Next));
    assert_eq!(order.state(), &old);
    assert!(order.move_before(c.occurrence, Some(a.occurrence)));
    assert!(order.checkpoint(play, 2001));
    assert!(order.undo());
    assert_eq!(order.state().entries, old.entries);
    assert_eq!(order.state().current(), Some(&copy));
    let priority = movie();
    assert!(order.insert(vec![priority], vec![], Placement::Next));
    let before = order.state().entries.clone();
    assert!(order.shuffle(1));
    assert_eq!(order.successor(true).unwrap().entry.target, priority.target);
    let mut restored = PlayOrder::restore(order.state().clone()).unwrap();
    assert!(restored.shuffle(2));
    assert_eq!(restored.state().entries, before);
    let independent = restored.independent_copy();
    let resume = independent.resume().unwrap();
    assert_eq!(resume.entry, copy);
    assert_eq!(resume.cursor.position_ms, 2001);
    assert_ne!(resume.cursor.play, play);
    assert_ne!(resume.order, old.id);
    assert_eq!(independent.state().source, Some(source));
    assert!(restored.clear_upcoming());
    assert_eq!(restored.state().entries.len(), 2);
    assert_eq!(restored.state().cursor.unwrap().play, play);
    assert!(restored.undo());
    assert_eq!(restored.state().entries, before);
}

#[test]
fn promote_preserves_occurrence_bookmark_undo_and_progress() {
    let mut order = PlayOrder::default();
    let first = track(library());
    let later = track(library());
    let film = movie();
    let copy = PlayEntry {
        occurrence: Uuid::new_v4(),
        ..film
    };
    let original = vec![first, later, film, copy];
    assert!(order.insert(original.clone(), vec![], Placement::Append));
    let play = start(&mut order, first);
    assert!(!order.play_next(first.occurrence));
    assert!(order.play_next(copy.occurrence));
    let promoted = order.successor(true).unwrap();
    assert!(promoted.entry.priority);
    assert_eq!(promoted.entry.occurrence, copy.occurrence);
    assert_eq!(promoted.cursor.position_ms, 75_000);
    assert!(!order.play_next(copy.occurrence));
    assert_eq!(order.state().entries.last(), Some(&film));
    assert!(order.checkpoint(play, 1400));
    assert!(order.undo());
    assert_eq!(order.state().entries, original);
    assert_eq!(order.state().cursor.unwrap().position_ms, 1400);
}

#[test]
fn the_actual_version_stays_with_one_occurrence_and_survives_undo() {
    let entry = track(library());
    let repeat = PlayEntry {
        occurrence: Uuid::new_v4(),
        ..entry
    };
    let mut order = PlayOrder::default();
    assert!(order.insert(vec![entry, repeat], vec![], Placement::Append));
    let start = order.resume().unwrap();
    let selected = Uuid::new_v4();
    assert!(!order.acknowledge_selected(start, Uuid::nil()));
    assert!(order.state().cursor.is_none());
    assert!(order.acknowledge_selected(start, selected));
    assert_eq!(order.state().entries[1], repeat);
    assert!(order.insert(vec![movie()], vec![], Placement::Next));
    let resume = order.resume().unwrap();
    assert_eq!(resume.entry.target.version, Some(selected));
    assert!(!order.acknowledge_selected(resume, Uuid::new_v4()));
    assert_eq!(order.state().cursor, Some(start.cursor));
    assert!(order.acknowledge_selected(resume, selected));
    assert!(order.undo());
    assert_eq!(
        order.state().current().unwrap().target.version,
        Some(selected)
    );
    assert_eq!(order.state().entries[1], repeat);
}

#[test]
fn presentation_changes_only_the_selected_copy_even_after_undo() {
    let song = track(library());
    let again = PlayEntry {
        occurrence: Uuid::new_v4(),
        ..song
    };
    let mut order = PlayOrder::default();
    assert!(order.insert(vec![song, again], vec![], Placement::Append));
    let play = start(&mut order, song);
    assert!(order.checkpoint(play, 5100));
    assert!(order.insert(vec![movie()], vec![], Placement::Next));
    let from = song.target.reference;
    let video = item(from.library);
    let edition = Uuid::new_v4();
    assert!(!order.follow_presentation(play, from, item(library()), edition));
    assert!(!order.follow_presentation(Uuid::new_v4(), from, video, edition));
    assert!(order.follow_presentation(play, from, video, edition));
    assert!(order.undo());
    assert_eq!(order.state().entries.len(), 2);
    assert_eq!(order.state().current().unwrap().target.reference, video);
    assert_eq!(order.state().entries[1], again);
    assert_eq!(order.state().cursor.unwrap().position_ms, 5100);
    assert_eq!(
        order.state().current().unwrap().target.version,
        Some(edition)
    );
    let recording = Uuid::new_v4();
    assert!(order.follow_presentation(play, video, from, recording));
    assert_eq!(
        order.state().current().unwrap().target,
        PlayTarget {
            version: Some(recording),
            ..song.target
        }
    );
}

#[test]
fn shuffle_songs_keeps_videos_priority_and_current_slots_through_restore() {
    let lib = library();
    let album = group(lib, PlayBlockKind::Album);
    let song = || PlayEntry {
        block: Some(album.id),
        ..track(lib)
    };
    let (now, a, b, c) = (song(), song(), song(), song());
    let d = PlayEntry {
        occurrence: Uuid::new_v4(),
        ..b
    };
    let (film, video) = (movie(), track(lib));
    let mut order = PlayOrder::default();
    assert!(order.insert(
        vec![now, a, film, b, video, c, d],
        vec![album],
        Placement::Append
    ));
    let play = start(&mut order, now);
    let next = track(lib);
    assert!(order.insert(vec![next], vec![], Placement::Next));
    let before = order.state().entries.clone();
    assert!(!order.shuffle_songs(&[2, 2, 4], 1));
    assert!(!order.shuffle_songs(&[2, 200], 1));
    let slots = [0, 1, 2, 4, 6, 7];
    assert!(order.shuffle_songs(&slots, 1));
    for index in [0, 1, 3, 5] {
        assert_eq!(order.state().entries[index], before[index]);
    }
    assert_ne!(order.state().entries, before);
    assert_eq!(order.state().cursor.unwrap().play, play);
    let mut restored = PlayOrder::restore(order.state().clone()).unwrap();
    let heard = restored.state().entries[2];
    start(&mut restored, heard);
    assert!(restored.shuffle_songs(&slots, 2));
    for index in [0, 1, 3, 5] {
        assert_eq!(restored.state().entries[index], before[index]);
    }
    assert_eq!(restored.state().current(), Some(&heard));
    let remaining = |entries: &[PlayEntry]| {
        entries
            .iter()
            .copied()
            .filter(|e| [a, b, c, d].contains(e) && *e != heard)
            .collect::<Vec<_>>()
    };
    assert_eq!(remaining(&restored.state().entries), remaining(&before));
    assert!(order.undo());
    assert_eq!(order.state().entries, before);
}

#[test]
fn edit_a_folded_run_as_one_change_without_crossing_an_insertion() {
    let tv = library();
    let story = group(tv, PlayBlockKind::Story);
    let episode = || PlayEntry {
        block: Some(story.id),
        ..track(tv)
    };
    let intro = movie();
    let insert = movie();
    let credits = movie();
    let original = vec![
        intro,
        episode(),
        episode(),
        insert,
        episode(),
        episode(),
        episode(),
        credits,
    ];
    let keys = |a, b| {
        original[a..b]
            .iter()
            .map(|e| e.occurrence)
            .collect::<Vec<_>>()
    };
    let mut q = PlayOrder::default();
    assert!(q.insert(original.clone(), vec![story], Placement::Append));
    let play = start(&mut q, intro);
    assert!(!q.edit_run(&[], None));
    assert!(!q.edit_run(&keys(0, 1), None));
    assert!(!q.edit_run(&keys(4, 6), None));
    assert!(!q.edit_run(&keys(2, 4), None));
    assert!(
        !q.edit_run(&keys(4, 7), Some(Placement::Before(intro.occurrence)))
    );
    assert!(q.edit_run(&keys(4, 7), Some(Placement::Next)));
    assert_eq!(
        q.state().entries[1..4]
            .iter()
            .map(|e| e.occurrence)
            .collect::<Vec<_>>(),
        keys(4, 7)
    );
    assert!(q.state().entries[1..4].iter().all(|e| e.priority));
    assert_eq!(q.state().entries[6], insert);
    // Two runs met. A delayed press must not remove the newly joined run.
    assert!(!q.edit_run(&keys(4, 7), None));
    assert!(q.checkpoint(play, 500));
    assert!(q.undo());
    assert_eq!(q.state().entries, original);
    assert_eq!(q.state().cursor.unwrap().position_ms, 500);
    assert!(q.edit_run(&keys(4, 7), None));
    assert_eq!(
        q.state().entries,
        vec![intro, original[1], original[2], insert, credits]
    );
    assert_eq!(q.state().blocks, vec![story]);
    assert!(
        q.retained_occurrences()
            .any(|id| id == original[4].occurrence)
    );
    assert!(q.undo());
    assert!(q.edit_run(&keys(1, 3), Some(Placement::Append)));
    assert_eq!(q.state().entries[1], insert);
    assert_eq!(q.state().entries[6..], original[1..3]);
    assert!(q.state().valid());
}

#[test]
fn a_numbering_gap_precludes_an_automatic_offer_of_the_next_season() {
    let tv = library();
    let mut block = group(tv, PlayBlockKind::Season);
    block.stop = Some(EpisodeBoundary::NumberingGap);
    let item = PlayEntry {
        block: Some(block.id),
        ..track(tv)
    };
    let mut q = PlayOrder::default();
    assert!(!q.insert(vec![item], vec![block], Placement::Append));
    block.following = None;
    assert!(q.insert(vec![item], vec![block], Placement::Append));
    let play = start(&mut q, item);
    let boundary = q.ended(play, true).unwrap();
    assert!(boundary.start.is_none() && boundary.season.is_none());
    assert_eq!(
        q.state().blocks[0].stop,
        Some(EpisodeBoundary::NumberingGap)
    );
}

#[test]
fn reject_invalid_groups_and_stale_openings_without_disturbing_playback() {
    let mut queue = PlayOrder::default();
    let song = track(library());
    let album = group(library(), PlayBlockKind::Album);
    let alien = PlayEntry {
        block: Some(album.id),
        ..song
    };
    assert!(!queue.insert(vec![alien], vec![album], Placement::Append));
    let film = movie();
    assert!(queue.insert(vec![song, film], vec![], Placement::Next));
    let play = start(&mut queue, song);
    let pending = queue.successor(false).unwrap();
    assert!(queue.remove(film.occurrence));
    assert!(!queue.acknowledge(pending));
    assert!(queue.checkpoint(play, 337));
    let mut bad = queue.state().clone();
    bad.original = vec![film.occurrence];
    assert!(PlayOrder::restore(bad).is_none());
    queue.set_repeat(QueueRepeat::One);
    assert_eq!(queue.successor(true).unwrap().entry.target, song.target);
    assert!(queue.successor(false).is_none());
    assert!(queue.ended(play, false).unwrap().start.is_none());
    assert!(!queue.checkpoint(play, 5000));
}
