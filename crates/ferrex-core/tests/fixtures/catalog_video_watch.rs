use super::*;

fn preview(
    viewer: &AuthorizedCorpus,
    target: ItemRef,
    watched: bool,
) -> VideoWatchRequest {
    VideoWatchRequest {
        expected: discovery(viewer, target.library).expected,
        target,
        watched,
        confirmation: None,
    }
}

async fn mark(
    repo: &PostgresCatalogRepository,
    viewer: &AuthorizedCorpus,
    target: ItemRef,
    watched: bool,
    counts: (u32, u32),
) {
    let mut request = preview(viewer, target, watched);
    let before = repo.video_watch(viewer, &request).await.unwrap();
    assert_eq!((before.resolved, before.changed), counts);
    assert_eq!((before.target, before.watched), (target, watched));
    assert!(before.confirmation.is_some());
    request.confirmation = before.confirmation;
    let applied = repo.video_watch(viewer, &request).await.unwrap();
    assert_eq!(
        applied,
        VideoWatchResult {
            confirmation: None,
            ..before
        }
    );
    if counts.1 != 0 {
        assert!(matches!(
            repo.video_watch(viewer, &request).await,
            Err(MediaError::Conflict(_))
        ));
    }
}

async fn playable(pool: &PgPool, target: ItemRef) {
    let version = edition(pool, target).await;
    rendition(
        pool,
        target,
        version,
        Content::AudioVideo,
        &[PartId::generate()],
    )
    .await;
}

async fn facts(
    repo: &PostgresCatalogRepository,
    viewer: &AuthorizedCorpus,
    target: ItemRef,
) -> ViewerFacts {
    repo.detail(viewer, target)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn anime_manual_marks_keep_playback_and_follow_reviewed_links(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::MixedVideo).await;
    let second = library(&pool, LibraryFamily::MixedVideo).await;
    let me = account(&pool, "first").await;
    let other = account(&pool, "second").await;
    let film = item(&pool, lib, ItemKind::Movie, "Film").await;
    let same_id = ItemRef {
        library: second,
        ..film
    };
    sqlx::query(
        "INSERT INTO catalog_items(library_id,id,kind,family,title)
        VALUES ($1,$2,'film.movie','mixed_video','Other')",
    )
    .bind(second.0)
    .bind(film.item.0)
    .execute(&pool)
    .await
    .unwrap();
    playable(&pool, film).await;
    playable(&pool, same_id).await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let request = preview(&me, film, true);
    assert!(repo.video_watch(&other, &request).await.is_err());
    assert!(
        repo.clone()
            .with_features(Default::default())
            .video_watch(&me, &request)
            .await
            .is_err()
    );
    let first = repo
        .open(&me, &open(film, Presentation::Video))
        .await
        .unwrap();
    let sample = save(
        &first,
        Locator::Time {
            part: first.manifest.parts[0].id,
            offset_ms: 1234,
        },
        0,
    );
    let evidence = PlaybackEvidence {
        lease: first.lease.unwrap().id,
        finished: false,
        played_ms: Some(1234),
    };
    repo.save_playback(&me, &sample, Some(&evidence))
        .await
        .unwrap();
    let history = || {
        sqlx::query_scalar::<_, serde_json::Value>(
        "SELECT to_jsonb(h) FROM catalog_history h WHERE account_id=$1 AND item_id=$2"
    ).bind(me.account_id()).bind(film.item.0)
    };
    let original = history().fetch_all(&pool).await.unwrap();
    assert_eq!(original.len(), 1);
    mark(&repo, &me, film, true, (1, 1)).await;
    mark(&repo, &me, film, true, (1, 0)).await;
    let marked = facts(&repo, &me, film).await;
    assert!(marked.finished);
    assert_eq!(marked.position_ms, Some(1234));
    assert!(!facts(&repo, &other, film).await.finished);
    assert!(!facts(&repo, &me, same_id).await.finished);
    // The provider side has its own completion, independent of this file.
    sqlx::query("INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,status_contribution)
                 VALUES ($1,gen_random_uuid(),'v1:tmdb:movie:42','{}','baseline',1,true)")
        .bind(me.account_id()).execute(&pool).await.unwrap();
    let merge = || {
        sqlx::query("INSERT INTO reviewed_watch_links
        (library_id,subject_id,item_id,source_key,target_key,label,destination)
        VALUES($1,$2,$2,'mixed:'||$2::uuid::text,'v1:tmdb:movie:42','Film','Provider')")
        .bind(lib.0).bind(film.item.0)
    };
    merge().execute(&pool).await.unwrap();
    sqlx::query(
        "SELECT ferrex.refresh_watch_groups(ARRAY['v1:tmdb:movie:42'],NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(facts(&repo, &me, film).await.plays, 2);
    mark(&repo, &me, film, false, (1, 1)).await;
    let global = || {
        sqlx::query_as::<_, (bool,i64)>("SELECT is_watched,completion_count
        FROM user_global_watch_state WHERE owner_id=$1 AND canonical_media_key='v1:tmdb:movie:42'")
        .bind(me.account_id())
    };
    assert_eq!(global().fetch_one(&pool).await.unwrap(), (false, 2));
    sqlx::query("DELETE FROM reviewed_watch_links WHERE library_id=$1")
        .bind(lib.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(global().fetch_one(&pool).await.unwrap(), (true, 1));
    let local = facts(&repo, &me, film).await;
    assert!(!local.finished);
    assert_eq!((local.plays, local.position_ms), (1, Some(1234)));
    assert_eq!(original, history().fetch_all(&pool).await.unwrap());
    let next = repo
        .open(&me, &open(film, Presentation::Video))
        .await
        .unwrap();
    assert_eq!(next.position.as_ref().unwrap().bookmark, sample.bookmark);
    let finish = save(
        &next,
        Locator::Time {
            part: next.manifest.parts[0].id,
            offset_ms: 0,
        },
        1,
    );
    let done = PlaybackEvidence {
        lease: next.lease.unwrap().id,
        finished: true,
        played_ms: Some(42000),
    };
    repo.save_playback(&me, &finish, Some(&done)).await.unwrap();
    let actual = facts(&repo, &me, film).await;
    assert!(actual.finished);
    assert_eq!(actual.plays, 2);
    mark(&repo, &me, film, false, (1, 1)).await;
    let replay = SavePosition {
        expected_revision: 2,
        operation_id: Uuid::now_v7(),
        ..finish
    };
    repo.save_playback(&me, &replay, Some(&done)).await.unwrap();
    assert!(!facts(&repo, &me, film).await.finished);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn anime_batch_marks_deduplicate_cuts_and_refresh_next_and_spoilers(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::MixedVideo).await;
    let me = account(&pool, "viewer").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let show = item(&pool, lib, ItemKind::Series, "Tide").await;
    let season = item(&pool, lib, ItemKind::Season, "First").await;
    let one = item(&pool, lib, ItemKind::Episode, "Arrival").await;
    let cut = item(&pool, lib, ItemKind::Episode, "Uncut").await;
    let two = item(&pool, lib, ItemKind::Episode, "Depart").await;
    let missing = item(&pool, lib, ItemKind::Episode, "Unavailable").await;
    let film = item(&pool, lib, ItemKind::Movie, "Side Story").await;
    for target in [one, cut, two, film] {
        playable(&pool, target).await;
    }
    for (parent, target, scheme, position) in [
        (show, season, "season", 1),
        (season, one, "episode", 1),
        (season, cut, "episode", 2),
        (season, missing, "episode", 3),
        (show, one, "story", 1),
        (show, cut, "story", 2),
        (show, two, "story", 3),
        (show, film, "story", 4),
        (show, two, "disc", 1),
    ] {
        sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position)
                 VALUES($1,$2,$3,$4,$5)")
            .bind(lib.0).bind(parent.item.0).bind(target.item.0).bind(scheme).bind(position)
            .execute(&pool).await.unwrap();
    }
    for ep in [one, cut] {
        sqlx::query(r#"INSERT INTO catalog_media_notes(library_id,item_id,notes,search_text)
            VALUES($1,$2,'{"anime":{"episode_key":"tide-1","episode":"1","season":1}}','Tide')"#)
            .bind(lib.0).bind(ep.item.0).execute(&pool).await.unwrap();
    }
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,hide_episode_titles,favorite)
          VALUES($1,$2,$3,true,true)")
        .bind(me.account_id()).bind(lib.0).bind(show.item.0).execute(&pool).await.unwrap();
    assert!(
        repo.video_watch(&me, &preview(&me, missing, true))
            .await
            .is_err()
    );
    let mut stale = preview(&me, show, true);
    let plan = repo.video_watch(&me, &stale).await.unwrap();
    assert_eq!((plan.resolved, plan.changed), (2, 2));
    stale.confirmation = plan.confirmation;
    let unplayed = PageRequest {
        library: lib,
        filter: Some(CatalogFilter {
            view: "unplayed".into(),
            query: String::new(),
        }),
        limit: 1,
        cursor: None,
    };
    let next_page = repo.page(&me, &unplayed).await.unwrap().next.unwrap();
    assert_eq!(
        repo.detail(&me, one).await.unwrap().summary.title,
        "Tide · S01 E1"
    );
    mark(&repo, &me, cut, true, (1, 1)).await;
    assert!(matches!(
        repo.video_watch(&me, &stale).await,
        Err(MediaError::Conflict(_))
    ));
    assert!(
        repo.page(
            &me,
            &PageRequest {
                cursor: Some(next_page),
                ..unplayed.clone()
            }
        )
        .await
        .is_err()
    );
    assert_eq!(
        repo.detail(&me, one).await.unwrap().summary.title,
        "Arrival"
    );
    assert!(facts(&repo, &me, one).await.finished);
    assert_eq!(facts(&repo, &me, cut).await.plays, 1);
    let home = discovery(&me, lib);
    let rows = repo.discover(&me, &home).await.unwrap();
    assert_eq!(
        rows.iter()
            .find(|e| e.section == "next")
            .unwrap()
            .entry
            .target,
        two
    );
    mark(&repo, &me, show, true, (2, 1)).await;
    assert!(!facts(&repo, &me, film).await.finished);
    assert_eq!(
        repo.page(&me, &unplayed).await.unwrap().entries[0].target,
        film
    );
    mark(&repo, &me, two, false, (1, 1)).await;
    let rows = repo.discover(&me, &home).await.unwrap();
    assert_eq!(
        rows.iter()
            .find(|e| e.section == "next")
            .unwrap()
            .entry
            .target,
        two
    );
    mark(&repo, &me, season, false, (1, 1)).await;
    assert!(!facts(&repo, &me, cut).await.finished);
    assert_eq!(
        repo.detail(&me, one).await.unwrap().summary.title,
        "Tide · S01 E1"
    );
    let prior = facts(&repo, &me, show).await;
    assert!(prior.hide_episode_titles && prior.favorite);
    assert_eq!(prior.revision, 0);
    assert!(
        repo.discover(&me, &home)
            .await
            .unwrap()
            .iter()
            .all(|e| e.section != "next")
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM catalog_history")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn manual_completions_retire_resume_suggestions_but_new_rewatches_return(
    pool: PgPool,
) {
    let repo = PostgresCatalogRepository::new(pool.clone());
    let lib = library(&pool, LibraryFamily::MixedVideo).await;
    let viewer = account(&pool, "reader").await;
    let film = item(&pool, lib, ItemKind::Movie, "Daybreak").await;
    playable(&pool, film).await;
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,position_ms,last_play)
            VALUES ($1,$2,$3,1234,now()-interval '1 minute')")
        .bind(viewer.account_id()).bind(lib.0).bind(film.item.0).execute(&pool).await.unwrap();
    let query = GridRequest {
        library: lib,
        query: CatalogGridQuery {
            view: "films".into(),
            sort: "title".into(),
            activity: Some("resume".into()),
            limit: PAGE_LIMIT,
            ..Default::default()
        },
    };
    let cursor = PageRequest {
        library: lib,
        filter: Some(CatalogFilter {
            view: "resume".into(),
            query: String::new(),
        }),
        limit: 1,
        cursor: None,
    };
    let mut old = None;
    for (step, should_resume) in
        [true, false, true, false, true].into_iter().enumerate()
    {
        if step == 4 {
            sqlx::query("UPDATE catalog_viewers SET last_play=clock_timestamp()+interval '1 second',position_ms=2000
                WHERE account_id=$1 AND library_id=$2 AND item_id=$3")
                .bind(viewer.account_id()).bind(lib.0).bind(film.item.0).execute(&pool).await.unwrap();
        } else if step > 0 {
            mark(&repo, &viewer, film, step % 2 == 1, (1, 1)).await;
        }
        let grid = repo.grid(&viewer, &query).await.unwrap();
        if step > 0 && step < 4 {
            assert_ne!(grid.grid.viewer_revision, old);
        }
        old = grid.grid.viewer_revision;
        assert_eq!(
            grid.grid.total,
            u32::from(should_resume),
            "grid step {step}"
        );
        let matches = repo.page(&viewer, &cursor).await.unwrap();
        assert_eq!(
            !matches.entries.is_empty(),
            should_resume,
            "cursor step {step}"
        );
        let home = repo
            .discover(&viewer, &discovery(&viewer, lib))
            .await
            .unwrap();
        assert_eq!(
            home.iter()
                .any(|r| r.entry.target == film && r.section == "watching"),
            should_resume,
            "Home step {step}"
        );
        let card = facts(&repo, &viewer, film).await;
        assert_eq!(card.position_ms, Some(if step == 4 { 2000 } else { 1234 }));
        assert_eq!(card.finished, matches!(step, 1 | 3 | 4));
    }
}
