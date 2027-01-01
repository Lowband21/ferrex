use super::*;

fn occurrence(target: PlayTarget) -> PlayEntry {
    PlayEntry {
        occurrence: Uuid::new_v4(),
        target,
        start: EntryStart::Beginning,
        block: None,
        source_entry: None,
        priority: false,
    }
}

fn draft(target: PlayTarget) -> WorkingOrder {
    WorkingOrder {
        id: Uuid::new_v4(),
        entries: vec![occurrence(target), occurrence(target)],
        blocks: Vec::new(),
        original: Vec::new(),
        repeat: QueueRepeat::Off,
        cursor: None,
        source: None,
    }
}

fn store(output: Uuid, order: &WorkingOrder, active: bool) -> OrderAction {
    OrderAction::Store {
        change: Uuid::new_v4(),
        expected: 0,
        output,
        order: order.clone(),
        active,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_transition_pins_one_occurrence_on_the_second_page(pool: PgPool) {
    let library = library(&pool, LibraryFamily::Music).await;
    let song = item(&pool, library, ItemKind::Recording, "Audio").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let owner = account(&pool, "order_move").await;
    let output = Uuid::new_v4();
    let mut order = draft(PlayTarget::catalog(song));
    order
        .entries
        .extend((2..67).map(|_| occurrence(PlayTarget::catalog(song))));
    let first = PlayCursor {
        occurrence: order.entries[0].occurrence,
        play: Uuid::new_v4(),
        position_ms: 2040,
        finished: false,
    };
    order.cursor = Some(first);
    assert_eq!(
        repo.working_order(&owner, store(output, &order, true))
            .await
            .unwrap(),
        OrderReply::Stored { revision: 1 }
    );
    let actual = Uuid::new_v4();
    let second = PlayCursor {
        occurrence: order.entries[65].occurrence,
        play: Uuid::new_v4(),
        position_ms: 500,
        finished: false,
    };
    let step =
        |index, expected, cursor, version, output| OrderAction::Advance {
            id: order.id,
            change: Uuid::new_v4(),
            output,
            expected,
            index,
            cursor,
            version,
        };
    for invalid in [
        step(65, 1, second, actual, Uuid::new_v4()),
        step(
            65,
            1,
            PlayCursor {
                play: first.play,
                ..second
            },
            actual,
            output,
        ),
        step(65, 1, second, Uuid::nil(), output),
        step(66, 1, second, actual, output),
    ] {
        assert!(repo.working_order(&owner, invalid).await.is_err());
    }
    let next = step(65, 1, second, actual, output);
    for _ in 0..2 {
        assert_eq!(
            repo.working_order(&owner, next.clone()).await.unwrap(),
            OrderReply::Stored { revision: 2 }
        );
    }
    let replay = PlayCursor {
        play: Uuid::new_v4(),
        ..second
    };
    assert!(
        repo.working_order(&owner, step(65, 2, replay, Uuid::new_v4(), output))
            .await
            .is_err()
    );
    let OrderReply::Window(last) = repo
        .working_order(
            &owner,
            OrderAction::Read {
                id: order.id,
                revision: 2,
                offset: 64,
            },
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(last.entries[0], order.entries[64]);
    assert_eq!(last.entries[1].target.version, Some(actual));
    assert_eq!(last.entries[2], order.entries[66]);
    let OrderReply::Recent(recent) = repo
        .working_order(&owner, OrderAction::Recent)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(recent[0].index, 65);
    assert_eq!(recent[0].cursor, Some(second));
    assert_eq!(recent[0].target.version, Some(actual));
    assert_eq!(
        repo.working_order(&owner, step(65, 2, replay, actual, output))
            .await
            .unwrap(),
        OrderReply::Stored { revision: 3 }
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mixed_order_pages_and_clocks_preserve_ownership(pool: PgPool) {
    let albums = library(&pool, LibraryFamily::Music).await;
    let movies = library(&pool, LibraryFamily::Movies).await;
    let song = item(&pool, albums, ItemKind::Recording, "Audio").await;
    let film = item(&pool, movies, ItemKind::Movie, "Film").await;
    let clip = item(&pool, albums, ItemKind::Recording, "Video").await;
    let clip_take = edition(&pool, clip).await;
    rendition(
        &pool,
        clip,
        clip_take,
        Content::AudioVideo,
        &[PartId::generate()],
    )
    .await;
    let take = edition(&pool, song).await;
    rendition(&pool, song, take, Content::Audio, &[PartId::generate()]).await;
    sqlx::query("INSERT INTO catalog_media_notes(library_id,item_id,notes,search_text)
        VALUES($1,$2,$3,'audio')").bind(albums.0).bind(song.item.0)
        .bind(serde_json::json!({"music":{"artists":["A"],"album":"Recorded","duration_ms":128500}}))
        .execute(&pool).await.unwrap();
    let repo = PostgresCatalogRepository::new(pool.clone());
    let a = account(&pool, "order_a").await;
    let b = account(&pool, "order_b").await;
    let output = Uuid::new_v4();
    let mut order = draft(PlayTarget::catalog(song));
    order
        .entries
        .extend((2..65).map(|_| occurrence(PlayTarget::catalog(song))));
    order.entries[2].target = PlayTarget::catalog(clip);
    order.entries[1].target = PlayTarget {
        kind: QueueMedia::Movie,
        reference: film,
        version: None,
    };
    order.original = order.entries.iter().rev().map(|e| e.occurrence).collect();
    let list = repo
        .playlists(
            &a,
            albums,
            &PlaylistAction::Create {
                name: "Source".into(),
                items: vec![song.item],
                rule: None,
            },
        )
        .await
        .unwrap()
        .lists
        .remove(0);
    let source = OrderSource {
        collection: Some(list.key.id),
        revision: Some(list.key.revision),
        record_history: true,
        station: Some(list.access.unwrap().station),
    };
    order.source = Some(source);
    let check = |source| OrderAction::Verify {
        source,
        launch: true,
    };
    assert_eq!(
        repo.working_order(&a, check(source)).await.unwrap(),
        OrderReply::Verified { source }
    );
    assert!(repo.working_order(&b, check(source)).await.is_err());
    for invalid in [
        OrderSource {
            collection: Some(Uuid::new_v4()),
            ..source
        },
        OrderSource {
            station: Some(Uuid::new_v4()),
            ..source
        },
        OrderSource {
            record_history: false,
            ..source
        },
        OrderSource {
            revision: Some(list.key.revision + 1),
            ..source
        },
    ] {
        assert!(repo.working_order(&a, check(invalid)).await.is_err());
    }
    let mut cursor = PlayCursor {
        occurrence: order.entries[1].occurrence,
        play: Uuid::new_v4(),
        position_ms: 300,
        finished: false,
    };
    order.cursor = Some(cursor);
    let request = store(output, &order, true);
    for _ in 0..2 {
        assert_eq!(
            repo.working_order(&a, request.clone()).await.unwrap(),
            OrderReply::Stored { revision: 1 }
        );
    }
    let denied = PostgresCatalogRepository::new(pool.clone())
        .with_features(Default::default());
    assert_eq!(
        denied.working_order(&a, OrderAction::Recent).await.unwrap(),
        OrderReply::Recent(vec![])
    );
    assert_eq!(
        repo.working_order(&b, OrderAction::Recent).await.unwrap(),
        OrderReply::Recent(vec![])
    );
    let read = |revision, offset| OrderAction::Read {
        id: order.id,
        revision,
        offset,
    };
    assert!(repo.working_order(&b, read(1, 0)).await.is_err());
    assert!(denied.working_order(&a, read(1, 0)).await.is_err());
    let OrderReply::Window(first) =
        repo.working_order(&a, read(1, 0)).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(first.entries, order.entries[..64]);
    assert_eq!(first.original, order.original[..64]);
    assert_eq!(first.cursor, Some(cursor));
    assert_eq!(first.titles[1], "Film");
    assert_eq!(first.source, order.source);
    let OrderReply::Window(end) =
        repo.working_order(&a, read(1, 64)).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(end.entries, order.entries[64..]);
    assert_ne!(first.entries[0].occurrence, end.entries[0].occurrence);
    assert_eq!(first.entries[0].target, end.entries[0].target);
    let slots = OrderAction::SongSlots {
        id: order.id,
        revision: 1,
    };
    assert!(repo.working_order(&b, slots.clone()).await.is_err());
    assert!(denied.working_order(&a, slots.clone()).await.is_err());
    let OrderReply::SongSlots {
        slots: positions, ..
    } = repo.working_order(&a, slots.clone()).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(
        positions,
        (0u16..65)
            .filter(|i| !matches!(*i, 1 | 2))
            .collect::<Vec<_>>()
    );
    let cards = |slots| OrderAction::Cards {
        id: order.id,
        revision: 1,
        slots,
    };
    assert!(repo.working_order(&b, cards(vec![0, 1, 64])).await.is_err());
    assert!(
        denied
            .working_order(&a, cards(vec![0, 1, 64]))
            .await
            .is_err()
    );
    assert!(repo.working_order(&a, cards(vec![1, 1])).await.is_err());
    let OrderReply::Cards {
        entries,
        collection,
        ..
    } = repo.working_order(&a, cards(vec![0, 1, 64])).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[2].id, end.entries[0].occurrence);
    for bad in [vec![], vec![65], vec![2, 1], (0..65).collect()] {
        assert!(repo.working_order(&a, cards(bad)).await.is_err());
    }
    assert_eq!(collection.as_deref(), Some("Source"));
    assert_eq!(entries[0].id, first.entries[0].occurrence);
    let credit = entries[0].music.as_ref().unwrap();
    assert_eq!(credit.duration_ms, Some(128500));
    assert_eq!(credit.artist.as_deref(), Some("A"));
    assert_eq!(credit.album.as_deref(), Some("Recorded"));
    assert!(entries[1].music.is_none());
    assert_eq!(entries[1].title, "Film");
    let OrderReply::Cards { entries: last, .. } =
        repo.working_order(&a, cards(vec![64])).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(last.len(), 1);
    assert_ne!(last[0].id, entries[0].id);
    assert_eq!(last[0].id, end.entries[0].occurrence);
    assert_eq!(last[0].music.as_ref(), Some(credit));
    let save = |writer, at| OrderAction::Checkpoint {
        id: order.id,
        output: writer,
        expected: 1,
        change: Uuid::new_v4(),
        active: false,
        cursor: at,
    };
    cursor.position_ms = 7333;
    assert!(
        repo.working_order(&a, save(Uuid::new_v4(), cursor))
            .await
            .is_err()
    );
    assert!(
        repo.working_order(
            &a,
            save(
                output,
                PlayCursor {
                    occurrence: order.entries[0].occurrence,
                    ..cursor
                }
            )
        )
        .await
        .is_err()
    );
    assert!(
        repo.working_order(
            &a,
            OrderAction::Discard {
                id: order.id,
                expected: 1,
                output: Uuid::new_v4(),
            }
        )
        .await
        .is_err()
    );
    let update = save(output, cursor);
    for _ in 0..2 {
        assert_eq!(
            repo.working_order(&a, update.clone()).await.unwrap(),
            OrderReply::Stored { revision: 2 }
        );
    }
    assert!(repo.working_order(&a, read(1, 0)).await.is_err());
    assert!(repo.working_order(&a, cards(vec![64])).await.is_err());
    assert!(repo.working_order(&a, slots).await.is_err());
    assert!(repo.working_order(&a, request).await.is_err());
    let OrderReply::Recent(rows) =
        repo.working_order(&a, OrderAction::Recent).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].cursor, Some(cursor));
    assert_eq!(rows[0].index, 1);
    assert_eq!(rows[0].title, "Film");
    assert!(!rows[0].active);
    assert_eq!(
        repo.working_order(
            &a,
            OrderAction::Discard {
                id: order.id,
                expected: 2,
                output,
            }
        )
        .await
        .unwrap(),
        OrderReply::Discarded
    );
    assert_eq!(
        repo.working_order(&a, OrderAction::Recent).await.unwrap(),
        OrderReply::Recent(vec![])
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn bounded_recent_orders_preserve_live_outputs(pool: PgPool) {
    let music = library(&pool, LibraryFamily::Music).await;
    let target = PlayTarget::catalog(
        item(&pool, music, ItemKind::Recording, "Recording").await,
    );
    let a = account(&pool, "order_listener").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let output = Uuid::new_v4();
    let mut live = draft(target);
    live.cursor = Some(PlayCursor {
        occurrence: live.entries[0].occurrence,
        play: Uuid::new_v4(),
        position_ms: 71,
        finished: false,
    });
    repo.working_order(&a, store(output, &live, true))
        .await
        .unwrap();
    for _ in 0..RECENT_QUEUE_LIMIT + 3 {
        repo.working_order(&a, store(Uuid::new_v4(), &draft(target), false))
            .await
            .unwrap();
    }
    let OrderReply::Recent(rows) =
        repo.working_order(&a, OrderAction::Recent).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(rows.len(), RECENT_QUEUE_LIMIT);
    // A terminal position is hidden. Its checkpoint must not evict an
    // unfinished queue just because it is the most recent write.
    let mut ended = draft(target);
    let final_position = PlayCursor {
        occurrence: ended.entries[1].occurrence,
        play: Uuid::new_v4(),
        position_ms: 111,
        finished: false,
    };
    ended.cursor = Some(final_position);
    repo.working_order(&a, store(output, &ended, true))
        .await
        .unwrap();
    let finish = OrderAction::Checkpoint {
        id: ended.id,
        change: Uuid::new_v4(),
        output,
        expected: 1,
        cursor: PlayCursor {
            finished: true,
            ..final_position
        },
        active: false,
    };
    for _ in 0..2 {
        assert!(matches!(
            repo.working_order(&a, finish.clone()).await.unwrap(),
            OrderReply::Stored { revision: 2 }
        ));
    }
    let OrderReply::Recent(kept) =
        repo.working_order(&a, OrderAction::Recent).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(
        rows.iter().map(|x| x.id).collect::<Vec<_>>(),
        kept.iter().map(|x| x.id).collect::<Vec<_>>()
    );
    sqlx::query(
        "UPDATE ferrex.working_orders SET updated_at=now()-interval '15 days'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let OrderReply::Recent(rows) =
        repo.working_order(&a, OrderAction::Recent).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, live.id);
    assert!(rows[0].active);
    sqlx::query("DELETE FROM ferrex.libraries WHERE id=$1")
        .bind(music.0)
        .execute(&pool)
        .await
        .unwrap();
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM ferrex.working_orders")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn recovery_preserves_order_but_never_bypasses_an_independent_source(
    pool: PgPool,
) {
    let music = library(&pool, LibraryFamily::Music).await;
    let item = item(&pool, music, ItemKind::Recording, "First").await;
    let account = account(&pool, "source_owner").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let list = repo
        .playlists(
            &account,
            music,
            &PlaylistAction::Create {
                name: "A shared recording".into(),
                items: vec![item.item],
                rule: None,
            },
        )
        .await
        .unwrap()
        .lists
        .remove(0);
    let source = OrderSource {
        collection: Some(list.key.id),
        revision: Some(list.key.revision),
        station: Some(list.access.unwrap().station),
        record_history: true,
    };
    let mut order = draft(PlayTarget::catalog(item));
    order.source = Some(source);
    let output = Uuid::new_v4();
    let cursor = PlayCursor {
        occurrence: order.entries[0].occurrence,
        play: Uuid::new_v4(),
        position_ms: 25,
        finished: false,
    };
    order.cursor = Some(cursor);
    let read = OrderAction::Read {
        id: order.id,
        revision: 1,
        offset: 0,
    };
    repo.working_order(&account, store(output, &order, true))
        .await
        .unwrap();

    let OrderReply::Recent(rows) = repo
        .working_order(&account, OrderAction::Recent)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].collection, source.collection);
    sqlx::query("UPDATE ferrex.catalog_playlists SET revision=revision+1,name='Later' WHERE id=$1")
        .bind(list.key.id).execute(&pool).await.unwrap();
    assert!(
        repo.working_order(
            &account,
            OrderAction::Verify {
                source,
                launch: true
            }
        )
        .await
        .is_err()
    );
    assert!(
        repo.working_order(
            &account,
            OrderAction::Verify {
                source,
                launch: false
            }
        )
        .await
        .is_ok()
    );
    assert!(repo.working_order(&account, read.clone()).await.is_ok());

    sqlx::query("UPDATE ferrex.catalog_playlists SET revision=revision+1,record_listens=false WHERE id=$1")
        .bind(list.key.id).execute(&pool).await.unwrap();
    assert!(
        repo.working_order(
            &account,
            OrderAction::Verify {
                source,
                launch: false
            }
        )
        .await
        .is_err()
    );
    assert!(repo.working_order(&account, read).await.is_err());
    assert!(
        repo.working_order(
            &account,
            OrderAction::Cards {
                id: order.id,
                revision: 1,
                slots: vec![0]
            }
        )
        .await
        .is_err()
    );
    assert_eq!(
        repo.working_order(&account, OrderAction::Recent)
            .await
            .unwrap(),
        OrderReply::Recent(vec![])
    );
    let checkpoint = |active| OrderAction::Checkpoint {
        id: order.id,
        output,
        change: Uuid::new_v4(),
        expected: 1,
        active,
        cursor: PlayCursor {
            position_ms: 123,
            ..cursor
        },
    };
    assert!(
        repo.working_order(&account, checkpoint(true))
            .await
            .is_err()
    );
    assert_eq!(
        repo.working_order(&account, checkpoint(false))
            .await
            .unwrap(),
        OrderReply::Stored { revision: 2 }
    );
}
