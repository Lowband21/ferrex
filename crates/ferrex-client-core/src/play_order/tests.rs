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
