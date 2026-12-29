//! Reproducible repository latency and cursor probe on real migrations.
//! This measures catalog metadata only, excluding the filesystem, transport,
//! account setup and import. Ordinary tests do not populate this dataset.
use super::*;
use std::time::Instant;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "large synthetic Music dataset; set FERREX_CATALOG_STRESS=1 for 500,000 rows"]
async fn catalog_music_scale(pool: PgPool) {
    let size = if std::env::var("FERREX_CATALOG_STRESS").as_deref() == Ok("1") {
        500_000_i32
    } else {
        100_000
    };
    let shelf = library(&pool, LibraryFamily::Music).await;
    let other = library(&pool, LibraryFamily::Music).await;
    let isolated =
        item(&pool, other, ItemKind::Recording, "Needle 100%_").await;
    let corpus = account(&pool, "scale").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let began = Instant::now();
    // Limit the transaction's trigger queue and sort space. This is a
    // shared runner. Report fixture loading independently from browse time.
    for first in (1..=size).step_by(10_000) {
        let last = (first + 9999).min(size);
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL statement_timeout='45s'")
            .execute(&mut *tx)
            .await
            .unwrap();
        let inserted=sqlx::query("WITH batch AS (
              INSERT INTO catalog_items(library_id,kind,family,title)
              SELECT $1,'music.recording','music',
                    CASE WHEN n=$2 THEN 'Needle 100%_' ELSE 'Study '||lpad(n::text,6,'0') END
                FROM generate_series($3::integer,$4::integer) n
              RETURNING library_id,id,title
            )
            INSERT INTO catalog_media_notes(library_id,item_id,notes,search_text)
            SELECT library_id,id,jsonb_build_object('music',jsonb_build_object(
                    'artists',jsonb_build_array('Artist '||right(title,3)), 'album','Volume ' ||right(title,4))),
                    CASE WHEN title='Needle 100%_' THEN 'Rare alias' ELSE 'Artist '||right(title,3)||' Volume '||right(title,4) END
              FROM batch")
            .bind(shelf.0).bind(size).bind(first).bind(last).execute(&mut *tx).await.unwrap();
        assert_eq!(inserted.rows_affected(), (last + 1 - first) as u64);
        tx.commit().await.unwrap();
        if first == 1 || last % 50_000 == 0 {
            eprintln!(
                "music scale rows {last}/{size} at {} ms",
                began.elapsed().as_millis()
            );
        }
    }
    for stmt in ["ANALYZE catalog_items", "ANALYZE catalog_media_notes"] {
        sqlx::query(stmt).execute(&pool).await.unwrap();
    }
    eprintln!(
        "music scale {size} metadata fixture {} ms",
        began.elapsed().as_millis()
    );
    for (view, query, expected) in [
        ("songs", "", 40_usize),
        ("all", "Rare alias", 1),
        ("library", "100%_", 1),
        ("songs", "Study 051", 40),
        ("all", "No such artist", 0),
        ("albums", "", 0),
    ] {
        let request = PageRequest {
            library: shelf,
            filter: Some(CatalogFilter {
                view: view.into(),
                query: query.into(),
            }),
            limit: 40,
            cursor: None,
        };
        let mut times = vec![];
        let mut first = None;
        let mut next = None;
        for round in 0..=20 {
            let start = Instant::now();
            let page = repo.page(&corpus, &request).await.unwrap();
            let ms = start.elapsed().as_millis();
            assert_eq!(page.entries.len(), expected, "{view} {query}");
            assert!(
                page.entries
                    .iter()
                    .all(|e| e.target.library == shelf && e.target != isolated)
            );
            let ids = page.entries.iter().map(|e| e.target).collect::<Vec<_>>();
            if round == 0 {
                first = Some(ids);
                next = page.next;
                eprintln!("music scale {size} first {view} {query:?} {ms} ms");
            } else {
                assert_eq!(first.as_ref(), Some(&ids));
                times.push(ms);
                // Enough evidence of a slow plan. Avoid spending minutes
                // repeatedly measuring an outlier on a shared host.
                if ms > 750 && times.len() >= 3 {
                    break;
                }
            }
        }
        times.sort_unstable();
        let p95 = times[(times.len() * 95).div_ceil(100) - 1];
        eprintln!(
            "music scale {size} warm {view} {query:?} p95 {p95} ms n={}",
            times.len()
        );
        if expected == 40 {
            let later = repo
                .page(
                    &corpus,
                    &PageRequest {
                        cursor: Some(next.unwrap()),
                        ..request
                    },
                )
                .await
                .unwrap();
            assert_eq!(later.entries.len(), 40);
            assert!(
                later
                    .entries
                    .iter()
                    .all(|e| !first.as_ref().unwrap().contains(&e.target))
            );
        } else {
            assert!(next.is_none());
        }
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "large playlist and long-running show with independent stable cursors"]
async fn catalog_large_orders(pool: PgPool) {
    let audio = library(&pool, LibraryFamily::Music).await;
    let video = library(&pool, LibraryFamily::MixedVideo).await;
    let corpus = account(&pool, "orders").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let one = item(&pool, audio, ItemKind::Recording, "One").await;
    let two = item(&pool, audio, ItemKind::Recording, "Two").await;
    let batch = || [one.item, two.item].repeat(1_000);
    let mut saved = repo
        .playlists(
            &corpus,
            audio,
            &PlaylistAction::Create {
                name: "Repetitions".into(),
                items: batch(),
                rule: None,
            },
        )
        .await
        .unwrap();
    for _ in 1..5 {
        saved = repo
            .playlists(
                &corpus,
                audio,
                &PlaylistAction::Append {
                    list: saved.lists[0].key.clone(),
                    items: batch(),
                },
            )
            .await
            .unwrap();
    }
    let mut cursor = None;
    let mut seen = std::collections::HashSet::new();
    let mut times = Vec::new();
    loop {
        let start = Instant::now();
        let page = repo
            .playlists(
                &corpus,
                audio,
                &PlaylistAction::Read {
                    list: saved.lists[0].key.clone(),
                    cursor,
                },
            )
            .await
            .unwrap();
        times.push(start.elapsed().as_micros());
        assert!(
            !page.entries.is_empty()
                && page.entries.len() <= usize::from(PAGE_LIMIT)
        );
        for occurrence in page.entries {
            assert_eq!(
                occurrence.title.target,
                if seen.len() % 2 == 0 { one } else { two }
            );
            assert!(seen.insert(occurrence.id));
            assert!(seen.len() <= 10_000);
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 10_000);
    times.sort_unstable();
    eprintln!(
        "playlist scale 10000 windows {} p95 {} us",
        times.len(),
        times[(times.len() * 95).div_ceil(100) - 1]
    );
    let series = item(&pool, video, ItemKind::Series, "Long run").await;
    sqlx::query(
        "INSERT INTO catalog_items(library_id,kind,family,title)
        SELECT $1,'tv.episode','mixed_video','Part '||lpad(n::text,4,'0')
          FROM generate_series(1,1201) n",
    )
    .bind(video.0)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position,local_sort)
        SELECT $1,$2,id,'story',(row_number() OVER (ORDER BY title)-1)::integer,title
          FROM catalog_items WHERE library_id=$1 AND kind='tv.episode'")
        .bind(video.0).bind(series.item.0).execute(&pool).await.unwrap();
    let mut cursor = None;
    let mut count = 0;
    times.clear();
    loop {
        let start = Instant::now();
        let page = repo
            .children(
                &corpus,
                &ChildrenRequest {
                    parent: series,
                    scheme: "story".into(),
                    cursor,
                    limit: PAGE_LIMIT,
                },
            )
            .await
            .unwrap();
        times.push(start.elapsed().as_micros());
        assert_eq!(page.titles.len(), page.entries.len());
        assert!(
            !page.entries.is_empty()
                && page.entries.len() <= usize::from(PAGE_LIMIT)
        );
        for title in page.titles {
            count += 1;
            assert_eq!(title.title, format!("Part {count:04}"));
            assert!(count <= 1201);
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(count, 1201);
    times.sort_unstable();
    eprintln!(
        "anime scale 1201 windows {} p95 {} us",
        times.len(),
        times[(times.len() * 95).div_ceil(100) - 1]
    );
}

/// Compare a long-running show in the original Series repository with
/// the same rows viewed in reverse chronology. Each page has to seek
/// using the supplied order, including when a prepared plan is reused.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "long Series profile and watch-order probe"]
async fn catalog_profile_scale(pool: PgPool) {
    use ferrex_core::database::{
        repositories::watch_status::PostgresWatchStatusRepository,
        repository_ports::watch_status::WatchStatusRepository,
    };
    let shelf = library(&pool, LibraryFamily::Series).await;
    sqlx::raw_sql(
        "UPDATE libraries SET anime_profile=true WHERE library_type='tvshows';
         INSERT INTO series(library_id,tmdb_id,title)
          SELECT id,1000+n,'Series '||n FROM libraries,generate_series(1,5) n
           WHERE library_type='tvshows';
         INSERT INTO season_references(series_id,library_id,season_number,tmdb_series_id)
          SELECT id,library_id,1,tmdb_id FROM series;
         CREATE TEMP TABLE rows_for_test AS
          SELECT uuidv7() AS file,uuidv7() AS ep,series_id,id AS season,tmdb_series_id,
                 library_id,n,'S'||tmdb_series_id||'E'||n||'.mkv' AS name
            FROM season_references,generate_series(1,1201) n;
         INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
          SELECT file,library_id,ep,'episode','/series/'||name,name,42 FROM rows_for_test;
         INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
          SELECT ep,series_id,season,file,1,n,tmdb_series_id FROM rows_for_test;
         INSERT INTO episode_file_memberships(file_id,episode_id,position,source)
          SELECT file,ep,0,jsonb_build_object('sidecar',jsonb_build_object('anime',
              jsonb_build_object('chronological',1202-n,'aliases',jsonb_build_array('Show '||tmdb_series_id))))
            FROM rows_for_test;
         DROP TABLE rows_for_test;
         ANALYZE series;
         ANALYZE episode_references;
         ANALYZE media_files;
         ANALYZE episode_file_memberships;",
    )
    .execute(&pool)
    .await
    .unwrap();
    let id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM series WHERE tmdb_id=1001",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let expected = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM episode_references WHERE series_id=$1 ORDER BY episode_number DESC",
    )
    .bind(id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(expected.len(), 1201);
    let corpus = account(&pool, "series-scale").await;
    let options = pool
        .connect_options()
        .as_ref()
        .clone()
        .options([("ferrex.catalog_anime", "on")]);
    let active = PgPool::connect_with(options).await.unwrap();
    sqlx::query(
        "INSERT INTO profile_series_orders(account_id,series_id,scheme)
         VALUES ($1,$2,'chronological')",
    )
    .bind(corpus.account_id())
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let repo = PostgresCatalogRepository::new(active.clone());
    let file = sqlx::query_scalar::<_, Uuid>(
        "SELECT file_id FROM episode_references WHERE id=$1",
    )
    .bind(expected[0])
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut ticket_times = Vec::new();
    for n in 0..21 {
        let start = Instant::now();
        let ticket = repo
            .playback_sequence(&corpus, file)
            .await
            .unwrap()
            .unwrap();
        if n > 0 {
            ticket_times.push(start.elapsed().as_micros());
        }
        assert_eq!(ticket.episodes, expected);
        assert!(ticket.stop_after.is_empty());
        assert!(serde_json::to_vec(&ticket).unwrap().len() < 50_000);
    }
    ticket_times.sort_unstable();
    eprintln!(
        "profile 1201/6005 playback sequence p95 {} us",
        ticket_times[18]
    );
    let mut request = ChildrenRequest {
        parent: ItemRef {
            library: shelf,
            item: ItemId(id),
        },
        scheme: "chronological".into(),
        cursor: None,
        limit: 48,
    };
    let mut times = Vec::new();
    let mut seen = Vec::new();
    loop {
        let start = Instant::now();
        let page = repo.children(&corpus, &request).await.unwrap();
        times.push(start.elapsed().as_micros());
        assert!(!page.entries.is_empty() && page.entries.len() <= 48);
        seen.extend(page.entries.iter().map(|row| row.child.item.0));
        assert!(seen.len() <= expected.len());
        request.cursor = page.next;
        if request.cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen, expected);
    times.sort_unstable();
    eprintln!(
        "profile 1201/6005 episodes, {} windows p95 {} us",
        times.len(),
        times[(times.len() * 95).div_ceil(100) - 1]
    );
    for (db, enabled, next) in
        [(&pool, false, expected[1200]), (&active, true, expected[0])]
    {
        let watch = PostgresWatchStatusRepository::new(db.clone());
        times.clear();
        for n in 0..21 {
            let start = Instant::now();
            let status = watch
                .get_series_watch_status_authorized(&corpus, 1001)
                .await
                .unwrap();
            if n > 0 {
                times.push(start.elapsed().as_micros());
            }
            assert_eq!(status.total_episodes, 1201);
            assert_eq!(
                status.next_episode.unwrap().playable_media_id,
                Some(next)
            );
        }
        times.sort_unstable();
        eprintln!(
            "profile enabled={enabled}, watch status 1201/6005 p95 {} us",
            times[18]
        );
    }
    active.close().await;
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "large Music transfer across the file-size boundary"]
async fn catalog_transfer_large_library(pool: PgPool) {
    let shelf = library(&pool, LibraryFamily::Music).await;
    let viewer = account(&pool, "exporter").await;
    let other = account(&pool, "someone-else").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let size = ARCHIVE_TRACKS as i32 + 2;
    let began = Instant::now();
    // All five tables are real, including the playable-asset projection.
    // Reuse the sequence number in each table to avoid a staging table.
    for first in (1..=size).step_by(1_000) {
        let last = (first + 999).min(size);
        let mut tx = pool.begin().await.unwrap();
        for insert in [
            "INSERT INTO catalog_items(library_id,id,kind,family,title)
             SELECT $1,key,'music.recording','music','Test '||n",
            "INSERT INTO catalog_assets(library_id,id,root_path,relative_path,
                     byte_len,modified_ns,media_type,content,duration_ms)
             SELECT $1,key,'/'||$1::text,n||'.flac',512,1,'audio/flac','audio',12000",
            "INSERT INTO catalog_editions(library_id,id,item_id)
             SELECT $1,key,key",
            "INSERT INTO catalog_renditions(library_id,id,edition_id,content)
             SELECT $1,key,key,'audio'",
            "INSERT INTO catalog_parts(library_id,id,rendition_id,position,asset_id)
             SELECT $1,key,key,0,key",
        ] {
            let statement = format!(
                "{insert} FROM (
                    SELECT n,lpad(to_hex(n),32,'0')::uuid AS key
                      FROM generate_series($2::int,$3::int) n
                 ) batch"
            );
            sqlx::query(&statement)
                .bind(shelf.0)
                .bind(first)
                .bind(last)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
    }
    sqlx::raw_sql(
        "ANALYZE catalog_items; ANALYZE catalog_assets; ANALYZE catalog_parts;
         ANALYZE catalog_editions; ANALYZE catalog_renditions;",
    )
    .execute(&pool)
    .await
    .unwrap();
    eprintln!("transfer fixture {size} in {:?}", began.elapsed());
    let end = Uuid::from_u128(size as u128);
    sqlx::query(
        "INSERT INTO catalog_viewers(account_id,library_id,item_id,plays,rating)
         VALUES ($1,$2,$3,5,4),($4,$2,$3,35,3),($4,$2,$5,11,1)",
    )
    .bind(viewer.account_id())
    .bind(shelf.0)
    .bind(end)
    .bind(other.account_id())
    .bind(Uuid::from_u128(2))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "WITH list AS (
            INSERT INTO catalog_playlists(library_id,owner_id,name)
             VALUES ($1,$2,'Loops') RETURNING id
         )
         INSERT INTO catalog_playlist_entries(library_id,playlist_id,item_id,position)
          SELECT $1,id,$3,n FROM list,generate_series(0,1) n",
    )
    .bind(shelf.0)
    .bind(viewer.account_id())
    .bind(Uuid::from_u128(1))
    .execute(&pool)
    .await
    .unwrap();
    let start = Instant::now();
    let ListeningResult::Export {
        mut archive,
        omitted_lists,
    } = repo
        .listening_transfer(&viewer, shelf, ListeningAction::Export)
        .await
        .unwrap()
    else {
        panic!("expected export")
    };
    eprintln!("transfer {size} export in {:?}", start.elapsed());
    assert_eq!(archive.recordings.len(), 2);
    assert_eq!(archive.recordings[0].title, "Test 1");
    assert_eq!(archive.recordings[1].title, format!("Test {size}"));
    assert_eq!(archive.recordings[1].plays, 5);
    assert_eq!(archive.recordings[1].rating, 4);
    assert!(archive.recordings.iter().all(|r| r.path.is_none()));
    assert_eq!(omitted_lists, 0);
    assert_eq!(archive.lists[0].entries, [0, 0]);
    archive.recordings[0].path = Some("1.flac".into());
    archive.recordings[1].path = Some(format!("{size}.flac"));
    archive.recordings[1].plays += 1;
    let start = Instant::now();
    let ListeningResult::Preview { summary } = repo
        .listening_transfer(
            &viewer,
            shelf,
            ListeningAction::Preview { archive },
        )
        .await
        .unwrap()
    else {
        panic!("expected preview")
    };
    eprintln!("transfer {size} preview in {:?}", start.elapsed());
    assert_eq!(summary.matched, 2);
    assert_eq!(summary.added_plays, 1);
    assert_eq!(summary.created_lists, 1);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_transfer_revocation_while_reading_rolls_back_import(
    pool: PgPool,
) {
    use std::time::Duration;
    let shelf = library(&pool, LibraryFamily::Music).await;
    let viewer = account(&pool, "transfer").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song = item(&pool, shelf, ItemKind::Recording, "Meter").await;
    let cut = edition(&pool, song).await;
    rendition(&pool, song, cut, Content::Audio, &[PartId::generate()]).await;
    let path = sqlx::query_scalar::<_, String>(
        "UPDATE catalog_assets SET media_type='audio/flac' WHERE library_id=$1 RETURNING relative_path",
    )
    .bind(shelf.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    let archive = ListeningArchive {
        format: 1,
        source: "Local".into(),
        snapshot: Uuid::new_v4(),
        recordings: vec![ListeningRecord {
            path: Some(path),
            plays: 23,
            ..Default::default()
        }],
        lists: vec![ListeningList {
            name: "Keep".into(),
            entries: vec![0, 0],
        }],
    };
    let ListeningResult::Preview { summary } = repo
        .listening_transfer(
            &viewer,
            shelf,
            ListeningAction::Preview {
                archive: archive.clone(),
            },
        )
        .await
        .unwrap()
    else {
        panic!("expected preview")
    };
    assert_eq!(summary.added_plays, 23);
    // Pause the inventory read after the authority snapshot, then change
    // the grant. Wait for the database lock, not an assumed task duration.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE catalog_media_notes IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await
        .unwrap();
    let transfer = repo.listening_transfer(
        &viewer,
        shelf,
        ListeningAction::Import {
            archive,
            check: summary.check,
        },
    );
    let revoke = async {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS (SELECT FROM pg_locks WHERE NOT granted
                     AND relation='catalog_media_notes'::regclass
                     AND database=(SELECT oid FROM pg_database WHERE datname=current_database()))",
                )
                .fetch_one(&mut *tx)
                .await
                .unwrap()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("transfer reached the inventory");
        sqlx::query(
            "UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1",
        )
        .bind(viewer.account_id())
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    };
    let (result, ()) = tokio::join!(transfer, revoke);
    assert!(result.is_err());
    let remaining = sqlx::query_scalar::<_, i64>(
        "SELECT (SELECT count(*) FROM catalog_viewers) +
                (SELECT count(*) FROM catalog_playlists) +
                (SELECT count(*) FROM catalog_listening_transfers)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, 0);
}
