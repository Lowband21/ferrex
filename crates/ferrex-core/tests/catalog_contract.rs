//! Contract tests on the real schema, including legacy projections and
//! account-scoped optimistic writes. No remote metadata service is involved.
use ferrex_core::{
    api::types::catalog::*,
    database::{
        repositories::{
            catalog::PostgresCatalogRepository,
            content_access::PostgresContentAccessRepository,
        },
        repository_ports::content_access::ContentAccessRepository,
    },
    domain::content_access::AuthorizedCorpus,
    error::MediaError,
};
use sqlx::PgPool;
use uuid::Uuid;

async fn account(pool: &PgPool, name: &str) -> AuthorizedCorpus {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)")
        .bind(id)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
    PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(id)
        .await
        .unwrap()
}

async fn library(pool: &PgPool, family: LibraryFamily) -> LibraryId {
    let id = LibraryId::new();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,$2,ARRAY[$3])")
        .bind(id.0).bind(family.code()).bind(format!("/{}",id.0)).execute(pool).await.unwrap();
    id
}

async fn item(
    pool: &PgPool,
    library: LibraryId,
    kind: ItemKind,
    title: &str,
) -> ItemRef {
    let target = ItemRef {
        library,
        item: ItemId::generate(),
    };
    sqlx::query("INSERT INTO catalog_items(library_id,id,kind,family,title) VALUES($1,$2,$3,$4,$5)")
        .bind(library.0).bind(target.item.0).bind(kind.code()).bind(kind.family().code())
        .bind(title).execute(pool).await.unwrap();
    target
}

async fn edition(pool: &PgPool, target: ItemRef) -> EditionId {
    let edition = EditionId::generate();
    sqlx::query(
        "INSERT INTO catalog_editions(library_id,item_id,id) VALUES($1,$2,$3)",
    )
    .bind(target.library.0)
    .bind(target.item.0)
    .bind(edition.0)
    .execute(pool)
    .await
    .unwrap();
    edition
}

async fn rendition(
    pool: &PgPool,
    target: ItemRef,
    edition: EditionId,
    content: Content,
    parts: &[PartId],
) -> RenditionId {
    let library = target.library.0;
    let rendition = RenditionId::generate();
    sqlx::query("INSERT INTO catalog_renditions(library_id,edition_id,id,content) VALUES($1,$2,$3,$4)")
        .bind(library).bind(edition.0).bind(rendition.0).bind(content.code()).execute(pool).await.unwrap();
    for (position, part) in parts.iter().enumerate() {
        let asset = AssetId::generate();
        sqlx::query("INSERT INTO catalog_assets(library_id,id,root_path,relative_path,byte_len,modified_ns,content,duration_ms)
            VALUES($1,$2,$3,$4,400,1000,$5,$6)")
            .bind(library).bind(asset.0).bind(format!("/{library}")).bind(format!("{}.file",asset.0))
            .bind(content.code()).bind(content.timed().then_some(42000_i64)).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO catalog_parts(library_id,rendition_id,id,position,asset_id) VALUES($1,$2,$3,$4,$5)")
            .bind(library).bind(rendition.0).bind(part.0).bind(position as i32).bind(asset.0)
            .execute(pool).await.unwrap();
    }
    rendition
}

fn open(target: ItemRef, presentation: Presentation) -> OpenRequest {
    OpenRequest {
        target,
        edition: None,
        rendition: None,
        presentation,
        outputs: Outputs {
            audio: true,
            video: true,
            visualization: true,
            pages: true,
            text: true,
            image: true,
        },
    }
}

fn save(
    plan: &OpenPlan,
    location: Locator,
    expected_revision: i64,
) -> SavePosition {
    let m = &plan.manifest;
    SavePosition {
        operation_id: Uuid::new_v4(),
        expected_revision,
        rendition: m.rendition,
        bookmark: Bookmark {
            target: m.target,
            edition: m.edition,
            manifest_revision: m.revision,
            location,
        },
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn one_recording_two_releases_and_separate_video_cut(pool: PgPool) {
    let library = library(&pool, LibraryFamily::Music).await;
    let corpus = account(&pool, "listener").await;
    let other = account(&pool, "second").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song = item(&pool, library, ItemKind::Recording, "Recording").await;
    let album = item(&pool, library, ItemKind::Release, "Album").await;
    let hits = item(&pool, library, ItemKind::Release, "Compilation").await;
    let studio = edition(&pool, song).await;
    let part = PartId::generate();
    let flac = rendition(&pool, song, studio, Content::Audio, &[part]).await;
    let video =
        rendition(&pool, song, studio, Content::AudioVideo, &[part]).await;
    let new_cut = edition(&pool, song).await;
    rendition(
        &pool,
        song,
        new_cut,
        Content::AudioVideo,
        &[PartId::generate()],
    )
    .await;
    for (parent, n) in [(album, 3_i32), (hits, 1)] {
        sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position,edition_id)
                    VALUES($1,$2,$3,'disc-1',$4,$5)")
            .bind(library.0).bind(parent.item.0).bind(song.item.0).bind(n).bind(studio.0)
            .execute(&pool).await.unwrap();
        let order = repo
            .children(
                &corpus,
                &ChildrenRequest {
                    parent,
                    scheme: "disc-1".into(),
                    cursor: None,
                    limit: 2,
                },
            )
            .await
            .unwrap();
        assert_eq!(order.entries[0].child, song);
        assert_eq!(order.entries[0].position, n as u32);
    }
    let reversed=sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position)
                    VALUES($1,$2,$3,'disc-1',0)")
            .bind(library.0).bind(song.item.0).bind(album.item.0).execute(&pool).await;
    assert!(reversed.is_err());
    let mut request = open(song, Presentation::Visualize);
    request.rendition = Some(flac);
    let plan = repo.open(&corpus, &request).await.unwrap();
    assert_eq!(plan.manifest.content, Content::Audio);
    assert_eq!(plan.presentation, Presentation::Visualize);
    request.outputs.visualization = false;
    assert!(repo.open(&corpus, &request).await.is_err());
    request.presentation = Presentation::Video;
    assert!(repo.open(&corpus, &request).await.is_err());

    let command = save(
        &plan,
        Locator::Time {
            part,
            offset_ms: 7000,
        },
        0,
    );
    let (a, b) = tokio::join!(
        repo.save_position(&corpus, &command),
        repo.save_position(&corpus, &command)
    );
    let receipt = a.unwrap();
    assert_eq!(b.unwrap(), receipt);
    let next = save(
        &plan,
        Locator::Time {
            part,
            offset_ms: 8000,
        },
        1,
    );
    assert_eq!(
        repo.save_position(&corpus, &next).await.unwrap().revision,
        2
    );
    assert_eq!(
        repo.save_position(&corpus, &command).await.unwrap(),
        receipt
    );
    let mut stale = next.clone();
    stale.operation_id = Uuid::new_v4();
    assert!(matches!(
        repo.save_position(&corpus, &stale).await,
        Err(MediaError::Conflict(_))
    ));
    stale.expected_revision = 2;
    stale.operation_id = command.operation_id;
    assert!(matches!(
        repo.save_position(&corpus, &stale).await,
        Err(MediaError::Conflict(_))
    ));
    let end = save(
        &plan,
        Locator::Time {
            part,
            offset_ms: 42000,
        },
        2,
    );
    assert!(repo.save_position(&corpus, &end).await.is_err());
    request.rendition = Some(video);
    let music_video = repo.open(&corpus, &request).await.unwrap();
    assert_eq!(
        music_video.position.as_ref().unwrap().bookmark,
        next.bookmark
    );
    assert!(music_video.manifest.resolve(&next.bookmark).is_some());
    assert!(
        repo.open(&other, &request)
            .await
            .unwrap()
            .position
            .is_none()
    );
    request.rendition = None;
    request.edition = Some(new_cut);
    let extended = repo.open(&corpus, &request).await.unwrap();
    assert!(
        extended.position.is_none()
            && extended.manifest.resolve(&next.bookmark).is_none()
    );

    // Replacing cue points invalidates every rendition on this timeline.
    let before = repo
        .page(
            &corpus,
            &PageRequest {
                library,
                limit: 5,
                cursor: None,
            },
        )
        .await
        .unwrap()
        .revision;
    sqlx::query("UPDATE catalog_parts SET start_ms=1000,end_ms=41000 WHERE rendition_id=$1")
        .bind(flac.0)
        .execute(&pool)
        .await
        .unwrap();
    let edits = repo
        .changes(
            &corpus,
            &ChangesRequest {
                library,
                after: before,
                limit: 5,
            },
        )
        .await
        .unwrap();
    assert_eq!(edits.entries.len(), 1);
    assert_eq!(edits.entries[0].target, song);
    let superseded = save(
        &plan,
        Locator::Time {
            part,
            offset_ms: 9000,
        },
        2,
    );
    assert!(matches!(
        repo.save_position(&corpus, &superseded).await,
        Err(MediaError::Conflict(_))
    ));
    request.edition = Some(studio);
    let changed = repo.open(&corpus, &request).await.unwrap();
    assert_eq!(changed.position.unwrap().bookmark, next.bookmark);
    assert!(changed.manifest.resolve(&next.bookmark).is_none());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn documents_validate_their_own_locator_and_scope(pool: PgPool) {
    let books = library(&pool, LibraryFamily::Books).await;
    let comics = library(&pool, LibraryFamily::Comics).await;
    let reader = account(&pool, "reader").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    for (library, kind, content) in [
        (books, ItemKind::Book, Content::Text),
        (comics, ItemKind::Comic, Content::Pages),
    ] {
        let volume = item(&pool, library, kind, "Volume").await;
        let edition = edition(&pool, volume).await;
        let part = PartId::generate();
        rendition(&pool, volume, edition, content, &[part]).await;
        let request = open(volume, Presentation::Read);
        let plan = repo.open(&reader, &request).await.unwrap();
        assert_eq!(plan.delivery, Delivery::CatalogResource);
        assert_eq!(plan.manifest.parts[0].duration_ms, None);
        let time = save(
            &plan,
            Locator::Time {
                part,
                offset_ms: 15,
            },
            0,
        );
        assert!(matches!(
            repo.save_position(&reader, &time).await,
            Err(MediaError::InvalidMedia(_))
        ));
        let locator = if content == Content::Text {
            Locator::Text {
                part,
                fragment: Some("ch-4".to_string()),
                progression_ppm: 310_000,
            }
        } else {
            Locator::Page {
                part,
                page: 16,
                within_page_ppm: 250_000,
            }
        };
        let command = save(&plan, locator, 0);
        repo.save_position(&reader, &command).await.unwrap();
        let after = repo.open(&reader, &request).await.unwrap();
        assert_eq!(after.position.unwrap().bookmark, command.bookmark);
        let mut wrong = request.clone();
        wrong.target.library = if library == comics { books } else { comics };
        assert!(matches!(
            repo.open(&reader, &wrong).await,
            Err(MediaError::NotFound(_))
        ));
    }
    let bad=sqlx::query("INSERT INTO catalog_items(library_id,kind,family,title) VALUES($1,'music.recording','books','wrong')")
        .bind(books.0).execute(&pool).await;
    assert!(bad.is_err());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn equal_sort_keys_stale_cursors_and_coalesced_removals(pool: PgPool) {
    let library = library(&pool, LibraryFamily::Music).await;
    let corpus = account(&pool, "browser").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let mut page = PageRequest {
        library,
        cursor: None,
        limit: 10,
    };
    assert!(repo.page(&corpus, &page).await.unwrap().entries.is_empty());
    sqlx::query("INSERT INTO catalog_items(library_id,kind,family,title)
                SELECT $1,'music.release','music','Untitled' FROM generate_series(1,103)")
        .bind(library.0).execute(&pool).await.unwrap();
    let initial = repo.page(&corpus, &page).await.unwrap();
    let mut seen = std::collections::HashSet::new();
    loop {
        let current = repo.page(&corpus, &page).await.unwrap();
        assert!(current.entries.len() <= 10);
        assert!(serde_json::to_vec(&current).unwrap().len() <= MAX_PAGE_BYTES);
        assert!(current.entries.iter().all(|e| seen.insert(e.target)));
        page.cursor = current.next;
        if page.cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 103);
    let changed = initial.entries[0].target;
    let removed = initial.entries[1].target;
    for title in ["changed", "edited"] {
        sqlx::query(
            "UPDATE catalog_items SET title=$1 WHERE library_id=$2 AND id=$3",
        )
        .bind(title)
        .bind(library.0)
        .bind(changed.item.0)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("DELETE FROM catalog_items WHERE library_id=$1 AND id=$2")
        .bind(library.0)
        .bind(removed.item.0)
        .execute(&pool)
        .await
        .unwrap();
    page.cursor = initial.next;
    assert!(matches!(
        repo.page(&corpus, &page).await,
        Err(MediaError::Conflict(_))
    ));
    let mut req = ChangesRequest {
        library,
        after: initial.revision,
        limit: 1,
    };
    let first = repo.changes(&corpus, &req).await.unwrap();
    assert_eq!(first.entries[0].target, changed);
    assert!(!first.entries[0].removed && first.head > first.through);
    req.after = first.through;
    let next = repo.changes(&corpus, &req).await.unwrap();
    assert_eq!(next.entries[0].target, removed);
    assert!(next.entries[0].removed);
    assert_eq!(next.head, next.through);
    req.after = next.through;
    assert!(
        repo.changes(&corpus, &req)
            .await
            .unwrap()
            .entries
            .is_empty()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn two_cuts_share_only_proven_equivalent_positions(pool: PgPool) {
    let library = library(&pool, LibraryFamily::Movies).await;
    let corpus = account(&pool, "viewer").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let film = item(&pool, library, ItemKind::Movie, "Two cuts").await;
    let theatrical = edition(&pool, film).await;
    let longer = edition(&pool, film).await;
    let part = PartId::generate();
    let first =
        rendition(&pool, film, theatrical, Content::AudioVideo, &[part]).await;
    let split = [PartId::generate(), PartId::generate()];
    let third =
        rendition(&pool, film, longer, Content::AudioVideo, &split).await;
    let mut request = open(film, Presentation::Video);
    request.rendition = Some(first);
    let plan = repo.open(&corpus, &request).await.unwrap();
    let command = save(
        &plan,
        Locator::Time {
            part,
            offset_ms: 800,
        },
        0,
    );
    repo.save_position(&corpus, &command).await.unwrap();
    // Adding the aligned alternative after the bookmark preserves progress.
    let second =
        rendition(&pool, film, theatrical, Content::AudioVideo, &[part]).await;
    request.rendition = Some(second);
    let alternate = repo.open(&corpus, &request).await.unwrap();
    assert_ne!(
        plan.manifest.parts[0].asset,
        alternate.manifest.parts[0].asset
    );
    assert_eq!(alternate.position.unwrap().bookmark, command.bookmark);
    request.rendition = Some(third);
    let extended = repo.open(&corpus, &request).await.unwrap();
    assert!(extended.position.is_none());
    assert_eq!(
        extended
            .manifest
            .parts
            .iter()
            .map(|p| p.id)
            .collect::<Vec<_>>(),
        split
    );
    let command = save(
        &extended,
        Locator::Time {
            part: split[1],
            offset_ms: 9,
        },
        0,
    );
    repo.save_position(&corpus, &command).await.unwrap();
    assert_eq!(
        repo.open(&corpus, &request)
            .await
            .unwrap()
            .position
            .unwrap()
            .bookmark,
        command.bookmark
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn live_projections_keep_existing_ids_and_do_not_split_a_shared_episode(
    pool: PgPool,
) {
    let movies = library(&pool, LibraryFamily::Movies).await;
    let series = library(&pool, LibraryFamily::Series).await;
    let viewer = account(&pool, "viewer").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let film = ItemRef {
        library: movies,
        item: ItemId::generate(),
    };
    let file = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
                VALUES($1,$2,$3,'movie','/legacy/A.mkv','A.mkv',10)")
        .bind(file).bind(movies.0).bind(film.item.0).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
                VALUES($1,$2,$3,5,'A',1)")
        .bind(film.item.0).bind(movies.0).bind(file).execute(&pool).await.unwrap();
    let first = repo
        .page(
            &viewer,
            &PageRequest {
                library: movies,
                limit: 10,
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(first.entries[0].target, film);
    let plan = repo
        .open(&viewer, &open(film, Presentation::Video))
        .await
        .unwrap();
    assert_eq!(plan.delivery, Delivery::FilmTicket);
    assert_eq!(plan.manifest.parts[0].asset.0, file);
    assert_eq!(plan.manifest.kind, ItemKind::Movie);
    let write = save(
        &plan,
        Locator::Time {
            part: plan.manifest.parts[0].id,
            offset_ms: 1,
        },
        0,
    );
    assert!(repo.save_position(&viewer, &write).await.is_err());
    // Legacy cards require both availability and the absence of a tombstone.
    sqlx::query("UPDATE media_files SET tombstoned_at=now() WHERE id=$1")
        .bind(file)
        .execute(&pool)
        .await
        .unwrap();
    let tombstoned = repo
        .page(
            &viewer,
            &PageRequest {
                library: movies,
                limit: 1,
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert!(!tombstoned.entries[0].available);
    assert!(
        repo.open(&viewer, &open(film, Presentation::Video))
            .await
            .is_err()
    );
    sqlx::query("UPDATE media_files SET is_available=false,tombstoned_at=NULL WHERE id=$1")
        .bind(file)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        repo.open(&viewer, &open(film, Presentation::Video))
            .await
            .is_err()
    );
    assert!(
        repo.changes(
            &viewer,
            &ChangesRequest {
                library: movies,
                after: first.revision,
                limit: 10
            }
        )
        .await
        .unwrap()
        .reset
    );

    let show = ItemId::generate();
    let season = ItemId::generate();
    let ep1 = ItemRef {
        library: series,
        item: ItemId::generate(),
    };
    let ep2 = ItemRef {
        library: series,
        item: ItemId::generate(),
    };
    let shared = Uuid::new_v4();
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,7,'Shared')")
        .bind(show.0).bind(series.0).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id)
                VALUES($1,$2,$3,1,7)")
        .bind(season.0).bind(show.0).bind(series.0).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
                VALUES($1,$2,$3,'episode','/legacy/E.mkv','E.mkv',50)")
        .bind(shared).bind(series.0).bind(ep1.item.0).execute(&pool).await.unwrap();
    for (n, ep) in [(0_i32, ep1), (1, ep2)] {
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
                    VALUES($1,$2,$3,$4,1,$5,7)")
            .bind(ep.item.0).bind(show.0).bind(season.0).bind(shared).bind((n+1) as i16)
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO episode_file_memberships(file_id,episode_id,position) VALUES($1,$2,$3)")
            .bind(shared).bind(ep.item.0).bind(n).execute(&pool).await.unwrap();
    }
    let mut children = ChildrenRequest {
        parent: ItemRef {
            library: series,
            item: season,
        },
        scheme: "episode".into(),
        cursor: None,
        limit: 1,
    };
    for (ordinal, ep) in [(0, ep1), (1, ep2)] {
        let page = repo.children(&viewer, &children).await.unwrap();
        assert_eq!(page.entries[0].child, ep);
        children.cursor = page.next;
        let plan = repo
            .open(&viewer, &open(ep, Presentation::Video))
            .await
            .unwrap();
        let part = &plan.manifest.parts[0];
        assert_eq!(plan.delivery, Delivery::FilmTicket);
        assert_eq!(part.asset.0, shared);
        assert_eq!(part.extent, Extent::Shared { ordinal });
        let bookmark = save(
            &plan,
            Locator::Time {
                part: part.id,
                offset_ms: 3,
            },
            0,
        )
        .bookmark;
        assert!(plan.manifest.resolve(&bookmark).is_none());
    }
    assert!(children.cursor.is_none());

    // E2 also has a separate encode. Only E1 goes offline with the shared
    // file. Both the browse summary and open must select the same evidence.
    let alternate = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
                VALUES($1,$2,$3,'episode','/legacy/E2.mkv','E2.mkv',40)")
        .bind(alternate).bind(series.0).bind(ep2.item.0).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO episode_file_memberships(file_id,episode_id,position) VALUES($1,$2,0)")
        .bind(alternate).bind(ep2.item.0).execute(&pool).await.unwrap();
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(shared)
        .execute(&pool)
        .await
        .unwrap();
    let page = repo
        .page(
            &viewer,
            &PageRequest {
                library: series,
                limit: 10,
                cursor: None,
            },
        )
        .await
        .unwrap();
    let available = |ep| {
        page.entries
            .iter()
            .find(|r| r.target == ep)
            .unwrap()
            .available
    };
    assert!(!available(ep1) && available(ep2));
    let alternative = repo
        .open(&viewer, &open(ep2, Presentation::Video))
        .await
        .unwrap();
    assert_eq!(alternative.manifest.parts[0].asset.0, alternate);
    assert_eq!(alternative.manifest.parts[0].extent, Extent::Whole);
    sqlx::query("UPDATE media_files SET tombstoned_at=now() WHERE id=$1")
        .bind(alternate)
        .execute(&pool)
        .await
        .unwrap();
    let updated = repo
        .page(
            &viewer,
            &PageRequest {
                library: series,
                limit: 10,
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert!(
        !updated
            .entries
            .iter()
            .find(|r| r.target == ep2)
            .unwrap()
            .available
    );
    assert!(
        repo.open(&viewer, &open(ep2, Presentation::Video))
            .await
            .is_err()
    );
}

/// Use a library larger than the historical 100,000-entry native index
/// limit. Seek directly beyond it and verify the next edge using a title tie.
/// Report elapsed times as observations, never as environmental thresholds.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn large_library_and_repeating_disc_use_bounded_windows(pool: PgPool) {
    use std::time::Instant;
    let library = library(&pool, LibraryFamily::Music).await;
    let corpus = account(&pool, "listener").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let release = item(&pool, library, ItemKind::Release, "Record").await;
    let start = Instant::now();
    let total = 100_007_i64;
    sqlx::query("INSERT INTO catalog_items(library_id,id,kind,family,title)
         SELECT $1,('00000000-0000-4000-8000-'||lpad(to_hex(n),12,'0'))::uuid,
                'music.recording','music','Track' FROM generate_series(1::bigint,$2) n")
        .bind(library.0).bind(total).execute(&pool).await.unwrap();
    let inserted = start.elapsed();
    let key = |n: u128| {
        ItemId(Uuid::from_u128(
            0x0000_0000_0000_4000_8000_0000_0000_0000 | n,
        ))
    };
    let clock = Instant::now();
    let mut req = PageRequest {
        library,
        limit: PAGE_LIMIT,
        cursor: None,
    };
    let first = repo.page(&corpus, &req).await.unwrap();
    let cold = clock.elapsed();
    assert_eq!(first.entries.len(), usize::from(PAGE_LIMIT));
    assert_eq!(first.entries[0].target, release);
    assert_eq!(first.revision, 1 + total);
    let bytes = serde_json::to_vec(&first).unwrap().len();
    assert!(bytes <= MAX_PAGE_BYTES);
    req.cursor = Some(Cursor {
        library,
        revision: first.revision,
        after: key(100_000),
    });
    let clock = Instant::now();
    let last = repo.page(&corpus, &req).await.unwrap();
    let deep = clock.elapsed();
    assert_eq!(last.entries.len(), 7);
    assert!(last.next.is_none());
    assert_eq!(last.entries[6].target.item, key(100_007));
    let before = first.revision;
    sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position)
        SELECT $1,$2,$3,'disc',n FROM generate_series(0,126) n")
        .bind(library.0).bind(release.item.0).bind(key(1).0).execute(&pool).await.unwrap();
    let clock = Instant::now();
    let changes = repo
        .changes(
            &corpus,
            &ChangesRequest {
                library,
                after: before,
                limit: 2,
            },
        )
        .await
        .unwrap();
    let delta = clock.elapsed();
    assert_eq!(changes.head, before + 1);
    assert_eq!(changes.entries.len(), 1);
    assert_eq!(changes.entries[0].target, release);
    let mut children = ChildrenRequest {
        parent: release,
        scheme: "disc".into(),
        cursor: None,
        limit: PAGE_LIMIT,
    };
    let mut placements = std::collections::HashSet::new();
    let mut stale = None;
    loop {
        let page = repo.children(&corpus, &children).await.unwrap();
        assert!(page.entries.len() <= usize::from(PAGE_LIMIT));
        assert!(
            page.entries
                .iter()
                .all(|e| e.child.item == key(1) && placements.insert(e.id))
        );
        let Some(next) = page.next else {
            break;
        };
        stale.get_or_insert(next.clone());
        children.cursor = Some(next);
    }
    assert_eq!(placements.len(), 127);
    sqlx::query(
        "DELETE FROM catalog_placements WHERE parent_id=$1 AND position=0",
    )
    .bind(release.item.0)
    .execute(&pool)
    .await
    .unwrap();
    children.cursor = stale;
    assert!(matches!(
        repo.children(&corpus, &children).await,
        Err(MediaError::Conflict(_))
    ));
    eprintln!(
        "catalog fixture {total} recordings, insert {inserted:?}, first {cold:?} ({bytes} bytes), deep seek {deep:?}, incremental {delta:?}"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn path_removal_or_mismatched_probe_evidence_closes_every_part(
    pool: PgPool,
) {
    let library = library(&pool, LibraryFamily::Music).await;
    let corpus = account(&pool, "audio").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song = item(&pool, library, ItemKind::Recording, "Song").await;
    let edition = edition(&pool, song).await;
    let part = PartId::generate();
    rendition(&pool, song, edition, Content::Audio, &[part]).await;
    let request = open(song, Presentation::Audio);
    let plan = repo.open(&corpus, &request).await.unwrap();
    let command = save(
        &plan,
        Locator::Time {
            part,
            offset_ms: 5000,
        },
        0,
    );
    sqlx::query(
        "UPDATE catalog_assets SET content='video' WHERE library_id=$1",
    )
    .bind(library.0)
    .execute(&pool)
    .await
    .unwrap();
    assert!(repo.open(&corpus, &request).await.is_err());
    assert!(repo.save_position(&corpus, &command).await.is_err());
    sqlx::query("UPDATE catalog_assets SET content='audio',root_path='/unregistered' WHERE library_id=$1")
        .bind(library.0).execute(&pool).await.unwrap();
    assert!(repo.open(&corpus, &request).await.is_err());
    assert!(repo.save_position(&corpus, &command).await.is_err());
    let page = repo
        .page(
            &corpus,
            &PageRequest {
                library,
                limit: 1,
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert!(!page.entries[0].available);
    let claims: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_position_receipts WHERE operation_id=$1",
    )
    .bind(command.operation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(claims, 0);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn database_admission_matches_the_family_registry(pool: PgPool) {
    let kinds: Vec<(String, String)> =
        sqlx::query_as("SELECT kind,family::text FROM catalog_kinds")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(kinds.len(), ItemKind::ALL.len());
    for &kind in ItemKind::ALL {
        assert!(
            kinds
                .iter()
                .any(|(k, f)| k == kind.code() && f == kind.family().code())
        );
        for &content in Content::ALL {
            let accepts: bool =
                sqlx::query_scalar("SELECT catalog_accepts($1,$2)")
                    .bind(kind.code())
                    .bind(content.code())
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(
                accepts,
                kind.accepts(content),
                "{kind:?} / {content:?}"
            );
        }
    }
    let library = library(&pool, LibraryFamily::Music).await;
    let target = item(&pool, library, ItemKind::Recording, "Album cover").await;
    let edition = edition(&pool, target).await;
    let silent=sqlx::query("INSERT INTO catalog_renditions(library_id,edition_id,content) VALUES($1,$2,'video')")
        .bind(library.0).bind(edition.0).execute(&pool).await.unwrap_err();
    assert_eq!(
        silent.as_database_error().unwrap().code().as_deref(),
        Some("23514")
    );
}
