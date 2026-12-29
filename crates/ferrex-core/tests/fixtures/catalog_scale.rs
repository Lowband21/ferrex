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
