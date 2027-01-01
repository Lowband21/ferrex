//! Concurrent native players on one account. History belongs to a play,
//! while the library presents a single bookmark for an edition.
use super::*;

fn sample(plan: &OpenPlan, heard: u64, finished: bool) -> PlaybackEvidence {
    PlaybackEvidence {
        lease: plan.lease.as_ref().unwrap().id,
        played_ms: Some(heard),
        finished,
    }
}

async fn progress(
    repo: &PostgresCatalogRepository,
    listener: &AuthorizedCorpus,
    song: ItemRef,
) -> (Option<u64>, bool, u64) {
    let facts = repo
        .detail(listener, song)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    (facts.position_ms, facts.finished, facts.plays)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn concurrent_plays_keep_both_histories_and_one_current_resume(
    pool: PgPool,
) {
    let library = library(&pool, LibraryFamily::Music).await;
    let listener = account(&pool, "native").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song =
        item(&pool, library, ItemKind::Recording, "Independent sessions").await;
    let cut = edition(&pool, song).await;
    let part = PartId::generate();
    rendition(&pool, song, cut, Content::Audio, &[part]).await;
    let request = open(song, Presentation::Audio);
    let a = repo.open(&listener, &request).await.unwrap();
    let b = repo.open(&listener, &request).await.unwrap();
    let point = |plan: &OpenPlan, revision, offset_ms| {
        save(plan, Locator::Time { part, offset_ms }, revision)
    };
    // Both clients received revision zero. An open without playback
    // is a preview, not an instruction to transfer the bookmark.
    assert!(a.position.is_none() && b.position.is_none());
    let first = point(&a, 0, 2000);
    let on_a = sample(&a, 2000, false);
    let receipt = repo
        .save_playback(&listener, &first, Some(&on_a))
        .await
        .unwrap();
    assert_eq!(receipt.revision, 1);
    assert_eq!(
        progress(&repo, &listener, song).await,
        (Some(2000), false, 0)
    );
    let second = point(&b, 0, 8000);
    let on_b = sample(&b, 800, false);
    assert_eq!(
        repo.save_playback(&listener, &second, Some(&on_b))
            .await
            .unwrap()
            .revision,
        1
    );
    assert_eq!(
        progress(&repo, &listener, song).await,
        (Some(8000), false, 0)
    );
    let later = point(&b, 1, 28000);
    let end = point(&a, 1, 0);
    let more = sample(&b, 22000, false);
    let finished = sample(&a, 42000, true);
    let (left, right) = tokio::join!(
        repo.save_playback(&listener, &end, Some(&finished)),
        repo.save_playback(&listener, &later, Some(&more))
    );
    assert_eq!(left.unwrap().revision, 2);
    assert_eq!(right.unwrap().revision, 2);
    assert_eq!(
        progress(&repo, &listener, song).await,
        (Some(28000), false, 2)
    );
    assert_eq!(
        repo.save_playback(&listener, &first, Some(&on_a))
            .await
            .unwrap(),
        receipt
    );
    assert!(
        repo.save_playback(&listener, &point(&a, 1, 1000), Some(&on_a))
            .await
            .is_err()
    );
    assert!(
        repo.save_playback(&listener, &first, Some(&on_b))
            .await
            .is_err()
    );
    let view = repo.open(&listener, &request).await.unwrap();
    let saved = view.position.as_ref().unwrap();
    assert_eq!(saved.bookmark, later.bookmark);
    assert!(saved.revision >= 2);
    // Distinct operations from an older player do not rewind the other
    // screen, and a valid replay of a receipt never counts a third play.
    assert_eq!(
        repo.save_playback(&listener, &end, Some(&finished))
            .await
            .unwrap()
            .revision,
        2
    );
    assert_eq!(
        progress(&repo, &listener, song).await,
        (Some(28000), false, 2)
    );
    let changed = point(&view, saved.revision, 19000);
    repo.save_position(&listener, &changed).await.unwrap();
    assert!(
        repo.save_position(&listener, &point(&view, saved.revision, 1000))
            .await
            .is_err()
    );
    let last = point(&b, 2, 29000);
    assert_eq!(
        repo.save_playback(&listener, &last, Some(&more))
            .await
            .unwrap()
            .revision,
        3
    );
    let read = repo.open(&listener, &request).await.unwrap();
    assert_eq!(read.position.unwrap().bookmark, changed.bookmark);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn another_cut_retains_its_bookmark_without_replacing_the_active_episode(
    pool: PgPool,
) {
    let library = library(&pool, LibraryFamily::MixedVideo).await;
    let viewer = account(&pool, "editions").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let ep = item(&pool, library, ItemKind::Episode, "Alternates").await;
    let mut request = open(ep, Presentation::Video);
    let a = edition(&pool, ep).await;
    let b = edition(&pool, ep).await;
    let one = PartId::generate();
    let two = PartId::generate();
    rendition(&pool, ep, a, Content::AudioVideo, &[one]).await;
    rendition(&pool, ep, b, Content::AudioVideo, &[two]).await;
    request.edition = Some(a);
    let early = repo.open(&viewer, &request).await.unwrap();
    request.edition = Some(b);
    let late = repo.open(&viewer, &request).await.unwrap();
    let main = save(
        &late,
        Locator::Time {
            part: two,
            offset_ms: 18000,
        },
        0,
    );
    let other = save(
        &early,
        Locator::Time {
            part: one,
            offset_ms: 3400,
        },
        0,
    );
    repo.save_playback(&viewer, &main, Some(&sample(&late, 2000, false)))
        .await
        .unwrap();
    repo.save_playback(&viewer, &other, Some(&sample(&early, 3400, false)))
        .await
        .unwrap();
    let facts = progress(&repo, &viewer, ep).await;
    assert_eq!((facts.0, facts.1), (Some(18000), false));
    for (cut, saved) in [(a, other), (b, main)] {
        request.edition = Some(cut);
        let value = repo
            .open(&viewer, &request)
            .await
            .unwrap()
            .position
            .unwrap();
        assert_eq!(value.bookmark, saved.bookmark);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn moving_an_earlier_listen_preserves_its_clock_and_the_later_resume(
    pool: PgPool,
) {
    let library = library(&pool, LibraryFamily::Music).await;
    let listener = account(&pool, "moving").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song =
        item(&pool, library, ItemKind::Recording, "Parallel outputs").await;
    let cut = edition(&pool, song).await;
    let part = PartId::generate();
    rendition(&pool, song, cut, Content::Audio, &[part]).await;
    let request = open(song, Presentation::Audio);
    let source = repo.open(&listener, &request).await.unwrap();
    let id = Uuid::new_v4();
    let content = Uuid::new_v4();
    let publish = QueueAction::Remember {
        id,
        sequence: 1,
        lease: source.lease.as_ref().unwrap().id,
        content,
        at: 0,
        repeat: QueueRepeat::Off,
        order: Some(QueueOrder {
            items: vec![song.item],
            original: vec![],
        }),
    };
    repo.play_queue(&listener, library, &publish).await.unwrap();
    let checkpoint = |plan: &OpenPlan, revision, offset_ms| {
        save(plan, Locator::Time { part, offset_ms }, revision)
    };
    let first = checkpoint(&source, 0, 11000);
    repo.save_playback(&listener, &first, Some(&sample(&source, 11000, false)))
        .await
        .unwrap();
    let other = repo.open(&listener, &request).await.unwrap();
    let stale = repo.open(&listener, &request).await.unwrap();
    let latest = checkpoint(&other, 1, 21000);
    repo.save_playback(&listener, &latest, Some(&sample(&other, 21000, false)))
        .await
        .unwrap();
    let dest = repo.open(&listener, &request).await.unwrap();
    let successor = Uuid::new_v4();
    let transfer = |plan: &OpenPlan| QueueAction::Move {
        id,
        sequence: 1,
        lease: plan.lease.as_ref().unwrap().id,
        successor,
        content,
        revision: 2,
    };
    // Matching today's revision by itself cannot authorize a different open.
    assert!(
        repo.play_queue(&listener, library, &transfer(&stale))
            .await
            .is_err()
    );
    let moved = repo
        .play_queue(&listener, library, &transfer(&dest))
        .await
        .unwrap();
    assert!(matches!(
        moved,
        QueueResponse::Moved {
            position_ms: 11000,
            ..
        }
    ));
    let advanced = checkpoint(&dest, 2, 26000);
    repo.save_playback(
        &listener,
        &advanced,
        Some(&sample(&dest, 15000, false)),
    )
    .await
    .unwrap();
    let QueueResponse::Window(queue) = repo
        .play_queue(&listener, library, &QueueAction::Latest)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(queue.position_ms, Some(26000));
    assert_eq!(
        progress(&repo, &listener, song).await,
        (Some(21000), false, 2)
    );
    let current = repo
        .open(&listener, &request)
        .await
        .unwrap()
        .position
        .unwrap();
    assert_eq!(current.bookmark, latest.bookmark);
}
