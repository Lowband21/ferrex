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

#[path = "catalog_contract/independent_playback.rs"]
mod independent_playback;

#[path = "catalog_contract/recent_albums.rs"]
mod recent_albums;

#[path = "catalog_contract/desktop.rs"]
mod desktop;
#[path = "catalog_contract/collection_listening.rs"]
mod collection_listening;
#[path = "catalog_contract/ordered_collections.rs"]
mod ordered_collections;
#[path = "catalog_contract/working_order.rs"]
mod working_order;
#[path = "catalog_contract/programme.rs"]
mod programme;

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
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$4,$2,ARRAY[$3])")
        .bind(id.0).bind(family.code()).bind(format!("/{}",id.0)).bind(format!("{} {}",family.code(),id.0)).execute(pool).await.unwrap();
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
    sqlx::query(
        "INSERT INTO catalog_items(library_id,id,kind,family,title)
        SELECT id,$2,$3,library_type,$4 FROM libraries WHERE id=$1",
    )
    .bind(library.0)
    .bind(target.item.0)
    .bind(kind.code())
    .bind(title)
    .execute(pool)
    .await
    .unwrap();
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
                filter: None,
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
        filter: None,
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
                filter: None,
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
                filter: None,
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
                filter: None,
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
                filter: None,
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
        filter: None,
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
        viewer_revision: None,
        filter: None,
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
                filter: None,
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
    let mut admitted = 0;
    for &family in LibraryFamily::ALL {
        for &kind in ItemKind::ALL {
            let accepts = family.accepts_kind(kind);
            assert_eq!(
                kinds
                    .iter()
                    .any(|(k, f)| k == kind.code() && f == family.code()),
                accepts,
                "{family:?} / {kind:?}"
            );
            admitted += usize::from(accepts);
        }
    }
    assert_eq!(kinds.len(), admitted);
    for &kind in ItemKind::ALL {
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

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn favorites_and_completed_plays_are_account_bound_and_retries_count_once(
    pool: PgPool,
) {
    let library = library(&pool, LibraryFamily::Music).await;
    let listener = account(&pool, "listener").await;
    let other = account(&pool, "other").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song = item(&pool, library, ItemKind::Recording, "Sample").await;
    let cut = edition(&pool, song).await;
    let part = PartId::generate();
    rendition(&pool, song, cut, Content::Audio, &[part]).await;
    let mut edit = ViewerEdit {
        target: song,
        revision: 0,
        favorite: true,
        rating: 4,
        lyric_offset_ms: -250,
        watch_order: None,
        hide_episode_titles: None,
        dialogue: None,
    };
    let saved = repo.edit_viewer(&listener, &edit).await.unwrap();
    assert_eq!(saved.media.unwrap().viewer.unwrap().revision, 1);
    assert!(repo.edit_viewer(&listener, &edit).await.is_ok());
    edit.rating = 2;
    assert!(repo.edit_viewer(&listener, &edit).await.is_err());
    let page = |view: &str| PageRequest {
        library,
        limit: 10,
        cursor: None,
        filter: Some(CatalogFilter {
            view: view.into(),
            query: String::new(),
        }),
    };
    assert_eq!(
        repo.page(&listener, &page("favorites"))
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    assert!(
        repo.page(&other, &page("favorites"))
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    let plan = repo
        .open(&listener, &open(song, Presentation::Audio))
        .await
        .unwrap();
    let mut evidence = PlaybackEvidence {
        lease: plan.lease.as_ref().unwrap().id,
        finished: false,
        played_ms: Some(5000),
    };
    let paused = save(
        &plan,
        Locator::Time {
            part,
            offset_ms: 5000,
        },
        0,
    );
    repo.save_playback(&listener, &paused, Some(&evidence))
        .await
        .unwrap();
    assert_eq!(
        repo.page(&listener, &page("resume")).await.unwrap().entries[0].target,
        song
    );
    let home = discovery(&listener, library);
    let rows = repo.discover(&listener, &home).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].section, "listening");
    assert_eq!(rows[0].entry.target, song);
    assert!(repo.discover(&other, &home).await.is_err());
    assert!(
        repo.discover(&other, &discovery(&other, library))
            .await
            .unwrap()
            .is_empty()
    );
    let mut search = home.clone();
    search.query = Some("sAmPLe".into());
    assert_eq!(
        repo.discover(&listener, &search).await.unwrap()[0].section,
        "music_matches"
    );
    let start = save(&plan, Locator::Time { part, offset_ms: 0 }, 1);
    repo.save_playback(&listener, &start, Some(&evidence))
        .await
        .unwrap();
    assert!(
        repo.page(&listener, &page("top"))
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    // Seeking to the end cannot count as a listen. Replay on another
    // lease qualifies at half time before EOF, even after seeking backward.
    let skipped = save(&plan, Locator::Time { part, offset_ms: 0 }, 2);
    evidence.finished = true;
    repo.save_playback(&listener, &skipped, Some(&evidence))
        .await
        .unwrap();
    assert!(
        repo.page(&listener, &page("top"))
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    let plan = repo
        .open(&listener, &open(song, Presentation::Audio))
        .await
        .unwrap();
    evidence.lease = plan.lease.as_ref().unwrap().id;
    evidence.finished = false;
    evidence.played_ms = Some(21_000);
    let half = save(
        &plan,
        Locator::Time {
            part,
            offset_ms: 10_000,
        },
        3,
    );
    for _ in 0..2 {
        repo.save_playback(&listener, &half, Some(&evidence))
            .await
            .unwrap();
    }
    assert_eq!(
        repo.page(&listener, &page("top"))
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    let finished = save(&plan, Locator::Time { part, offset_ms: 0 }, 4);
    evidence.finished = true;
    evidence.played_ms = Some(41_000);
    // A valid grant to the same item cannot authorize another user's lease.
    let foreign = save(&plan, Locator::Time { part, offset_ms: 0 }, 0);
    assert!(
        repo.save_playback(&other, &foreign, Some(&evidence))
            .await
            .is_err()
    );
    for _ in 0..2 {
        repo.save_playback(&listener, &finished, Some(&evidence))
            .await
            .unwrap();
    }
    let v = repo
        .detail(&listener, song)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    assert_eq!(
        (v.plays, v.rating, v.favorite, v.finished),
        (1, 4, true, true)
    );
    assert_eq!(v.lyric_offset_ms, -250);
    assert!(
        repo.page(&listener, &page("resume"))
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    assert_eq!(
        repo.page(&listener, &page("top")).await.unwrap().entries[0].target,
        song
    );
    assert!(
        repo.page(&other, &page("recent"))
            .await
            .unwrap()
            .entries
            .is_empty()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playlists_keep_occurrences_account_scope_and_live_rules(pool: PgPool) {
    use PlaylistAction as A;
    let lib = library(&pool, LibraryFamily::Music).await;
    let listener = account(&pool, "listener").await;
    let guest = account(&pool, "guest").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let a = item(&pool, lib, ItemKind::Recording, "Spring").await;
    let b = item(&pool, lib, ItemKind::Recording, "Winter").await;
    let album = item(&pool, lib, ItemKind::Release, "Seasons").await;
    let run = async |action: A| repo.playlists(&listener, lib, &action).await;
    let make = |items| A::Create {
        name: "One".into(),
        items,
        rule: None,
    };
    assert!(run(make(vec![a.item, album.item])).await.is_err());
    assert!(
        run(A::Index { after: None })
            .await
            .unwrap()
            .lists
            .is_empty()
    );
    let saved = run(make(vec![a.item, b.item, a.item])).await.unwrap();
    let list = saved.lists[0].key.clone();
    let read = |list| A::Read { list, cursor: None };
    assert!(
        repo.playlists(&guest, lib, &read(list.clone()))
            .await
            .is_err()
    );
    let original = run(read(list.clone())).await.unwrap().entries;
    assert_eq!(original.len(), 3);
    let first = original[0].id;
    let last = original[2].id;
    assert_ne!(first, last);
    let moved = run(A::Move {
        list: list.clone(),
        entry: last,
        before: Some(first),
    })
    .await
    .unwrap();
    assert!(run(A::Remove { list, entry: first }).await.is_err());
    let list = moved.lists[0].key.clone();
    let changed = run(read(list.clone())).await.unwrap().entries;
    assert_eq!((changed[0].id, changed[1].id), (last, first));
    let removed = run(A::Remove { list, entry: first }).await.unwrap();
    let list = removed.lists[0].key.clone();
    let added = run(A::Append {
        list,
        items: vec![b.item; usize::from(PAGE_LIMIT)],
    })
    .await
    .unwrap();
    let list = added.lists[0].key.clone();
    let page = run(read(list.clone())).await.unwrap();
    assert_eq!(page.entries.len(), usize::from(PAGE_LIMIT));
    assert_eq!(page.entries[0].id, last);
    let next = run(A::Read {
        list: list.clone(),
        cursor: page.next,
    })
    .await
    .unwrap();
    assert_eq!(next.entries.len(), 2);
    assert!(next.next.is_none());
    run(A::Delete { list }).await.unwrap();
    let smart = run(A::Create {
        name: "High ratings".into(),
        items: vec![],
        rule: Some(PlaylistRule {
            filter: CatalogFilter {
                view: "songs".into(),
                query: "spr".into(),
            },
            minimum_rating: 4,
            favorites_only: true,
            unplayed_only: false,
        }),
    })
    .await
    .unwrap();
    let list = smart.lists[0].key.clone();
    assert!(run(read(list.clone())).await.unwrap().entries.is_empty());
    for target in [a, b] {
        repo.edit_viewer(
            &listener,
            &ViewerEdit {
                target,
                revision: 0,
                favorite: true,
                rating: 5,
                lyric_offset_ms: 0,
                watch_order: None,
                hide_episode_titles: None,
                dialogue: None,
            },
        )
        .await
        .unwrap();
    }
    let found = run(read(list.clone())).await.unwrap();
    assert_eq!(found.entries.len(), 1);
    assert_eq!(found.entries[0].title.target, a);
    assert!(
        run(A::Append {
            list,
            items: vec![b.item]
        })
        .await
        .is_err()
    );
}

fn discovery(
    corpus: &AuthorizedCorpus,
    library: LibraryId,
) -> CatalogDiscoveryRequest {
    CatalogDiscoveryRequest {
        recording_shelves: false,
        expected: Scope {
            server_id: corpus.server_id(),
            account_id: corpus.account_id(),
            policy_revision: corpus.policy_revision(),
            corpus_revision: corpus.corpus_revision(),
        },
        libraries: vec![library],
        query: None,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn anime_home_follows_story_into_a_film_and_keeps_each_viewer_separate(
    pool: PgPool,
) {
    use ferrex_core::database::repositories::catalog::CatalogFeatures;
    let lib = library(&pool, LibraryFamily::MixedVideo).await;
    let user = account(&pool, "watching").await;
    let other = account(&pool, "other").await;
    let series = item(&pool, lib, ItemKind::Series, "Spring").await;
    let ep = item(&pool, lib, ItemKind::Episode, "Part One").await;
    let film = item(&pool, lib, ItemKind::Movie, "Overture").await;
    for (position, target) in [ep, film].into_iter().enumerate() {
        let version = edition(&pool, target).await;
        rendition(
            &pool,
            target,
            version,
            Content::AudioVideo,
            &[PartId::generate()],
        )
        .await;
        sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position)
            VALUES($1,$2,$3,'story',$4)")
            .bind(lib.0).bind(series.item.0).bind(target.item.0).bind(position as i32)
            .execute(&pool).await.unwrap();
    }
    let home = discovery(&user, lib);
    let repo = PostgresCatalogRepository::new(pool.clone());
    assert!(
        repo.clone()
            .with_features(Default::default())
            .discover(&user, &home)
            .await
            .is_err()
    );
    let repo = repo.with_features(CatalogFeatures {
        anime: true,
        ..Default::default()
    });
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,finished,last_play)
        VALUES($1,$2,$3,true,now()-interval '1 hour')")
        .bind(user.account_id()).bind(lib.0).bind(ep.item.0).execute(&pool).await.unwrap();
    let rows = repo.discover(&user, &home).await.unwrap();
    assert_eq!(
        rows.iter()
            .find(|r| r.section == "next")
            .unwrap()
            .entry
            .target,
        film
    );
    // This viewer prefers a cut with the film first. A finished episode
    // therefore ends that order while the default Story order stays intact.
    for (position, target) in [film, ep].into_iter().enumerate() {
        sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position)
            VALUES($1,$2,$3,'disc',$4)")
            .bind(lib.0).bind(series.item.0).bind(target.item.0).bind(position as i32)
            .execute(&pool).await.unwrap();
    }
    let ordered = ViewerEdit {
        target: series,
        revision: 0,
        favorite: false,
        rating: 0,
        lyric_offset_ms: 0,
        dialogue: None,
        watch_order: Some("disc".into()),
        hide_episode_titles: None,
    };
    repo.edit_viewer(&user, &ordered).await.unwrap();
    assert!(
        repo.discover(&user, &home)
            .await
            .unwrap()
            .iter()
            .all(|r| r.section != "next")
    );
    assert!(
        repo.discover(&other, &discovery(&other, lib))
            .await
            .unwrap()
            .iter()
            .all(|r| r.section == "anime")
    );
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,finished,last_play,position_ms)
        VALUES($1,$2,$3,false,now(),5000)")
        .bind(user.account_id()).bind(lib.0).bind(film.item.0).execute(&pool).await.unwrap();
    let rows = repo.discover(&user, &home).await.unwrap();
    assert!(rows.iter().all(|r| r.section != "next"));
    assert_eq!(
        rows.iter()
            .find(|r| r.section == "watching")
            .unwrap()
            .entry
            .target,
        film
    );

    let preference = |target, code: &str| ViewerEdit {
        target,
        revision: 0,
        favorite: false,
        rating: 0,
        lyric_offset_ms: 0,
        watch_order: None,
        hide_episode_titles: None,
        dialogue: Some(code.into()),
    };
    let facts = |detail: Detail| detail.media.unwrap().viewer.unwrap();
    assert!(
        repo.edit_viewer(&user, &preference(series, "japanese/english"))
            .await
            .is_err()
    );
    let mut series_pref = preference(series, "ja/en");
    series_pref.revision = 1;
    let saved = facts(repo.edit_viewer(&user, &series_pref).await.unwrap());
    assert_eq!(saved.watch_order.as_deref(), Some("disc"));
    let first = facts(repo.detail(&user, ep).await.unwrap());
    assert_eq!(first.inherited_dialogue.as_deref(), Some("ja/en"));
    assert!(first.dialogue.is_none() && first.finished);
    assert!(
        facts(repo.detail(&other, ep).await.unwrap())
            .inherited_dialogue
            .is_none()
    );
    let local = facts(
        repo.edit_viewer(&user, &preference(ep, "en/en"))
            .await
            .unwrap(),
    );
    assert_eq!(local.dialogue.as_deref(), Some("en/en"));
    let inherited = facts(repo.detail(&user, film).await.unwrap());
    assert_eq!(inherited.inherited_dialogue.as_deref(), Some("ja/en"));
    assert_eq!(inherited.position_ms, Some(5_000));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn offline_listens_are_scoped_expiring_and_do_not_replace_a_newer_resume(
    pool: PgPool,
) {
    let library = library(&pool, LibraryFamily::Music).await;
    let listener = account(&pool, "portable").await;
    let other = account(&pool, "stranger").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song = item(&pool, library, ItemKind::Recording, "Offline").await;
    let cut = edition(&pool, song).await;
    let part = PartId::generate();
    rendition(&pool, song, cut, Content::Audio, &[part]).await;
    let plan = repo
        .open(&listener, &open(song, Presentation::Audio))
        .await
        .unwrap();
    let resource = ResourceRequest {
        lease_id: plan.lease.unwrap().id,
        target: song,
        edition: cut,
        rendition: plan.manifest.rendition,
        part,
        manifest_revision: plan.manifest.revision,
        asset_revision: plan.manifest.parts[0].asset_revision,
    };
    let request = OfflineRequest {
        expected: Scope {
            server_id: listener.server_id(),
            account_id: listener.account_id(),
            policy_revision: listener.policy_revision(),
            corpus_revision: listener.corpus_revision(),
        },
        installation: Uuid::new_v4(),
        resource,
        audio_kbps: None,
    };
    for days in [0, 31] {
        assert!(
            repo.offline_permit(&listener, &request, days, 400, "audio/mpeg")
                .await
                .is_err()
        );
    }
    assert!(
        repo.offline_permit(&other, &request, 7, 400, "audio/mpeg")
            .await
            .is_err()
    );
    let p = repo
        .offline_permit(&listener, &request, 7, 400, "audio/mpeg")
        .await
        .unwrap();
    assert_ne!(p.id, request.resource.lease_id);
    assert_eq!(p.expires_ms - p.issued_ms, 7 * 86_400_000);
    // Simulate a listen ten minutes ago and an expired playback lease.
    sqlx::query("UPDATE ferrex.catalog_offline_permits SET issued_at=issued_at-interval '10 minutes' WHERE id=$1")
        .bind(p.id).execute(&pool).await.unwrap();
    sqlx::query("DELETE FROM ferrex.catalog_leases WHERE id=$1")
        .bind(request.resource.lease_id)
        .execute(&pool)
        .await
        .unwrap();
    let mut e = OfflineEvent {
        operation_id: Uuid::new_v4(),
        installation: p.installation,
        permit: p.id,
        target: song,
        observed_ms: p.issued_ms - 30_000,
        played_ms: 21_000,
        source_ms: 21_000,
        expected_revision: 0,
        write_position: true,
        finished: false,
    };
    assert!(repo.offline_event(&other, &e).await.is_err());
    let mut wrong = e.clone();
    wrong.installation = Uuid::new_v4();
    assert!(repo.offline_event(&listener, &wrong).await.is_err());
    wrong = e.clone();
    wrong.observed_ms = p.expires_ms;
    assert!(repo.offline_event(&listener, &wrong).await.is_err());
    for _ in 0..2 {
        let receipt = repo.offline_event(&listener, &e).await.unwrap();
        assert_eq!(receipt.revision, Some(1));
    }
    e.source_ms = 9_000;
    assert!(repo.offline_event(&listener, &e).await.is_err());
    let online = repo
        .open(&listener, &open(song, Presentation::Audio))
        .await
        .unwrap();
    let pause = save(
        &online,
        Locator::Time {
            part,
            offset_ms: 27_000,
        },
        1,
    );
    let evidence = PlaybackEvidence {
        lease: online.lease.as_ref().unwrap().id,
        finished: false,
        played_ms: Some(2_000),
    };
    repo.save_playback(&listener, &pause, Some(&evidence))
        .await
        .unwrap();
    e.operation_id = Uuid::new_v4();
    e.expected_revision = 1;
    e.source_ms = 0;
    e.finished = true;
    let receipt = repo.offline_event(&listener, &e).await.unwrap();
    assert_eq!(receipt.revision, None);
    assert_eq!(repo.offline_event(&listener, &e).await.unwrap(), receipt);
    let facts = repo
        .detail(&listener, song)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    assert_eq!(
        (facts.plays, facts.position_ms, facts.finished),
        (2, Some(27_000), false)
    );
    let denied =
        PostgresCatalogRepository::new(pool).with_features(Default::default());
    assert!(denied.offline_event(&listener, &e).await.is_err());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn music_queue_restores_duplicates_and_clock_only_for_its_authorized_occurrence(
    pool: PgPool,
) {
    let library = library(&pool, LibraryFamily::Music).await;
    let a = account(&pool, "queue_a").await;
    let b = account(&pool, "queue_b").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song = item(&pool, library, ItemKind::Recording, "Queue sample").await;
    let cut = edition(&pool, song).await;
    let part = PartId::generate();
    rendition(&pool, song, cut, Content::Audio, &[part]).await;
    let plan = repo
        .open(&a, &open(song, Presentation::Audio))
        .await
        .unwrap();
    let id = Uuid::new_v4();
    let lease = plan.lease.as_ref().unwrap().id;
    let content = Uuid::new_v4();
    let mut order = QueueOrder {
        items: vec![song.item; 65],
        original: (0..65).rev().collect(),
    };
    let publish = |sequence, lease, at, order| QueueAction::Remember {
        id,
        sequence,
        lease,
        content,
        at,
        repeat: QueueRepeat::All,
        order,
    };
    assert!(
        repo.play_queue(
            &b,
            library,
            &publish(1, lease, 2, Some(order.clone()))
        )
        .await
        .is_err()
    );
    let first = publish(1, lease, 2, Some(order.clone()));
    assert_eq!(
        repo.play_queue(&a, library, &first).await.unwrap(),
        QueueResponse::Stored { id, sequence: 1 }
    );
    assert_eq!(
        repo.play_queue(&b, library, &QueueAction::Latest)
            .await
            .unwrap(),
        QueueResponse::Empty
    );
    order.original[0] = 0;
    assert!(
        repo.play_queue(
            &a,
            library,
            &publish(2, lease, 2, Some(order.clone()))
        )
        .await
        .is_err()
    );
    order.original.clear();
    order.items[5] = ItemId(Uuid::new_v4());
    assert!(
        repo.play_queue(&a, library, &publish(2, lease, 2, Some(order)))
            .await
            .is_err()
    );
    let command = save(
        &plan,
        Locator::Time {
            part,
            offset_ms: 5000,
        },
        0,
    );
    repo.save_playback(
        &a,
        &command,
        Some(&PlaybackEvidence {
            lease,
            played_ms: Some(1000),
            finished: false,
        }),
    )
    .await
    .unwrap();
    let QueueResponse::Window(head) = repo
        .play_queue(&a, library, &QueueAction::Latest)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!((head.total, head.at, head.position_ms), (65, 2, Some(5000)));
    assert_eq!(head.original[0], 64);
    assert_eq!(head.titles.len(), 64);
    let more = QueueAction::More {
        id,
        sequence: 1,
        start: 64,
        revision: head.revision,
    };
    let QueueResponse::Window(tail) =
        repo.play_queue(&a, library, &more).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(tail.original, [0]);
    assert_eq!(tail.titles, head.titles[..1]);
    let next = repo
        .open(&a, &open(song, Presentation::Audio))
        .await
        .unwrap()
        .lease
        .unwrap()
        .id;
    repo.play_queue(&a, library, &publish(2, next, 3, None))
        .await
        .unwrap();
    assert!(repo.play_queue(&a, library, &more).await.is_err());
    assert!(repo.play_queue(&a, library, &first).await.is_err());
    let QueueResponse::Window(head) = repo
        .play_queue(&a, library, &QueueAction::Latest)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!((head.at, head.position_ms), (3, None));
    let before = save(
        &plan,
        Locator::Time {
            part,
            offset_ms: 12000,
        },
        1,
    );
    repo.save_playback(
        &a,
        &before,
        Some(&PlaybackEvidence {
            lease: next,
            played_ms: Some(12000),
            finished: false,
        }),
    )
    .await
    .unwrap();
    let dest = repo
        .open(&a, &open(song, Presentation::Audio))
        .await
        .unwrap();
    let receiving = dest.lease.as_ref().unwrap().id;
    let successor = Uuid::new_v4();
    let handoff = |sequence, revision| QueueAction::Move {
        id,
        sequence,
        lease: receiving,
        successor,
        content,
        revision,
    };
    for action in [handoff(1, 2), handoff(2, 1)] {
        assert!(repo.play_queue(&a, library, &action).await.is_err());
    }
    let claim = handoff(2, 2);
    assert!(repo.play_queue(&b, library, &claim).await.is_err());
    let moved = repo.play_queue(&a, library, &claim).await.unwrap();
    assert_eq!(
        moved,
        QueueResponse::Moved {
            id,
            sequence: 2,
            successor,
            lease: receiving,
            position_ms: 12000
        }
    );
    assert_eq!(repo.play_queue(&a, library, &claim).await.unwrap(), moved);
    assert!(
        repo.play_queue(
            &a,
            library,
            &publish(
                3,
                lease,
                2,
                Some(QueueOrder {
                    items: vec![song.item; 65],
                    original: vec![]
                })
            )
        )
        .await
        .is_err()
    );
    let QueueResponse::Window(dest_page) = repo
        .play_queue(&a, library, &QueueAction::Latest)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (dest_page.id, dest_page.at, dest_page.repeat),
        (successor, 3, QueueRepeat::All)
    );
    assert_eq!(dest_page.original[0], 64);
    let after = save(
        &dest,
        Locator::Time {
            part,
            offset_ms: 22000,
        },
        2,
    );
    assert!(
        repo.save_playback(
            &a,
            &after,
            Some(&PlaybackEvidence {
                lease: next,
                played_ms: Some(22000),
                finished: false
            })
        )
        .await
        .is_err()
    );
    let finish = PlaybackEvidence {
        lease: receiving,
        played_ms: Some(10000),
        finished: false,
    };
    repo.save_playback(&a, &after, Some(&finish)).await.unwrap();
    let end = save(&dest, Locator::Time { part, offset_ms: 0 }, 3);
    repo.save_playback(
        &a,
        &end,
        Some(&PlaybackEvidence {
            lease: receiving,
            played_ms: Some(30000),
            finished: true,
        }),
    )
    .await
    .unwrap();
    let counted:(i64,Option<i64>)=sqlx::query_as(
        "SELECT count(*),max(played_ms) FROM ferrex.catalog_history WHERE account_id=$1 AND item_id=$2 AND counted_at IS NOT NULL")
        .bind(a.account_id()).bind(song.item.0).fetch_one(&pool).await.unwrap();
    assert_eq!(counted, (1, Some(42000)));
}

#[test]
fn catalog_types_remain_independent_of_rehearsal() {
    use ferrex_core::database::repositories::catalog::CatalogFeatures;
    for music in [false, true] {
        for anime in [false, true] {
            for rehearsal in [false, true] {
                let gates = CatalogFeatures {
                    music,
                    anime,
                    rehearsal,
                };
                assert_eq!(gates.permits(LibraryFamily::Music), music);
                assert_eq!(gates.permits(LibraryFamily::MixedVideo), anime);
                assert_eq!(
                    gates.permits(LibraryFamily::PersonalVideos),
                    rehearsal
                );
                assert!(gates.permits(LibraryFamily::Movies));
                assert!(gates.permits(LibraryFamily::Series));
            }
        }
    }
}

/// Start with a populated schema from before Music and Anime were presets.
/// Private membership, per-edition progress and the old recording's identity
/// must survive a restart with all the new settings absent.
#[sqlx::test(migrations = false)]
async fn catalog_upgrade_from_personal_and_rehearsal_music(pool: PgPool) {
    use ferrex_core::{
        MIGRATOR, database::repositories::catalog::CatalogFeatures,
    };
    use sqlx::migrate::Migrator;
    use std::borrow::Cow;

    let old = Migrator {
        migrations: Cow::Owned(
            MIGRATOR
                .iter()
                .filter(|m| m.version <= 101)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    let mut one = pool.acquire().await.unwrap();
    sqlx::raw_sql("CREATE SCHEMA ferrex; SET search_path = ferrex, public")
        .execute(&mut *one)
        .await
        .unwrap();
    old.run(&mut *one).await.unwrap();
    let options = pool.connect_options().as_ref().clone();
    let pool = PgPool::connect_with(
        options.options([("search_path", "ferrex,public")]),
    )
    .await
    .unwrap();
    let owner = account(&pool, "owner").await.account_id();
    let guest = account(&pool, "guest").await.account_id();
    let other = account(&pool, "elsewhere").await.account_id();
    let recordings = library(&pool, LibraryFamily::Music).await;
    let personal = LibraryId::new();
    sqlx::query(
        "INSERT INTO libraries(id,name,library_type,paths,private_owner_id)
        VALUES ($1,'Clips','personal_videos',ARRAY[$2],$3)",
    )
    .bind(personal.0)
    .bind(format!("/{}", personal.0))
    .bind(owner)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO private_library_members(library_id,owner_id,account_id) VALUES($1,$2,$3)")
        .bind(personal.0).bind(owner).bind(guest).execute(&pool).await.unwrap();

    let clip = item(&pool, personal, ItemKind::PersonalVideo, "Clips").await;
    let track = item(&pool, recordings, ItemKind::Recording, "Audio").await;
    for (target, user, content) in [
        (clip, guest, Content::AudioVideo),
        (track, owner, Content::Audio),
    ] {
        let cut = edition(&pool, target).await;
        let part = PartId::generate();
        rendition(&pool, target, cut, content, &[part]).await;
        let loc = Locator::Time {
            part,
            offset_ms: 7300,
        };
        sqlx::query("INSERT INTO catalog_positions
             (account_id,library_id,item_id,edition_id,revision,manifest_revision,location)
             SELECT $1,library_id,item_id,id,8,revision,$2 FROM catalog_editions WHERE id=$3")
            .bind(user).bind(serde_json::to_value(loc).unwrap()).bind(cut.0)
            .execute(&pool).await.unwrap();
    }
    MIGRATOR.run(&mut *one).await.unwrap();
    MIGRATOR.run(&mut *one).await.unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let owner = access.resolve_corpus(owner).await.unwrap();
    let guest = access.resolve_corpus(guest).await.unwrap();
    let other = access.resolve_corpus(other).await.unwrap();
    let repo = PostgresCatalogRepository::new(pool);
    let closed = repo.clone().with_features(CatalogFeatures::default());
    let recording = open(track, Presentation::Audio);
    let video = open(clip, Presentation::Video);
    assert!(closed.open(&owner, &recording).await.is_err());
    assert!(closed.open(&guest, &video).await.is_err());
    let personal_only = repo.clone().with_features(CatalogFeatures {
        rehearsal: true,
        ..Default::default()
    });
    assert!(personal_only.open(&owner, &recording).await.is_err());
    assert!(personal_only.open(&other, &video).await.is_err());
    let shared = personal_only.open(&guest, &video).await.unwrap();
    let regular = repo.with_features(CatalogFeatures {
        music: true,
        anime: true,
        rehearsal: false,
    });
    assert!(regular.open(&guest, &video).await.is_err());
    let music = regular.open(&owner, &recording).await.unwrap();
    for (plan, target) in [(shared, clip), (music, track)] {
        let saved = plan.position.unwrap();
        assert_eq!(saved.revision, 8);
        assert_eq!(saved.bookmark.target, target);
        assert!(matches!(
            saved.bookmark.location,
            Locator::Time {
                offset_ms: 7300,
                ..
            }
        ));
        assert!(plan.manifest.resolve(&saved.bookmark).is_some());
    }
}

#[path = "fixtures/catalog_membership.rs"]
mod catalog_membership;
#[path = "fixtures/catalog_scale.rs"]
mod catalog_scale;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_scrobbles_need_future_counted_audio_and_destination_consent(
    pool: PgPool,
) {
    use ferrex_core::database::repositories::catalog::listens::{
        Delivery, Link,
    };
    let music = library(&pool, LibraryFamily::Music).await;
    let viewer = account(&pool, "member").await;
    let other = account(&pool, "household").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song = item(&pool, music, ItemKind::Recording, "Example").await;
    let cut = edition(&pool, song).await;
    let part = PartId::generate();
    rendition(&pool, song, cut, Content::Audio, &[part]).await;
    sqlx::query!("UPDATE ferrex.catalog_assets SET media_type='audio/flac' WHERE library_id=$1", music.0)
        .execute(&pool).await.unwrap();
    let first = repo
        .open(&viewer, &open(song, Presentation::Audio))
        .await
        .unwrap();
    let mut heard = PlaybackEvidence {
        lease: first.lease.as_ref().unwrap().id,
        played_ms: Some(24_000),
        finished: false,
    };
    let before = save(
        &first,
        Locator::Time {
            part,
            offset_ms: 24_000,
        },
        0,
    );
    repo.save_playback(&viewer, &before, Some(&heard))
        .await
        .unwrap();
    let key = &[3_u8; 32];
    assert!(
        !repo
            .queue_listen(&viewer, song, key, heard.lease, false)
            .await
            .unwrap()
    );
    let link = repo
        .listening_link(&viewer, music, Some(key), Link::Connect)
        .await
        .unwrap();
    assert!(link.linked && link.enabled);
    assert!(
        !repo
            .queue_listen(&viewer, song, key, heard.lease, false)
            .await
            .unwrap()
    );
    let next = repo
        .open(&viewer, &open(song, Presentation::Audio))
        .await
        .unwrap();
    heard.lease = next.lease.as_ref().unwrap().id;
    heard.played_ms = Some(3000);
    let short = save(
        &next,
        Locator::Time {
            part,
            offset_ms: 3000,
        },
        1,
    );
    repo.save_playback(&viewer, &short, Some(&heard))
        .await
        .unwrap();
    assert!(
        !repo
            .queue_listen(&viewer, song, key, heard.lease, false)
            .await
            .unwrap()
    );
    heard.played_ms = Some(24_000);
    let longer = save(
        &next,
        Locator::Time {
            part,
            offset_ms: 24_000,
        },
        2,
    );
    repo.save_playback(&viewer, &longer, Some(&heard))
        .await
        .unwrap();
    assert!(
        !repo
            .queue_listen(&other, song, key, heard.lease, false)
            .await
            .unwrap()
    );
    for expected in [true, false] {
        assert_eq!(
            repo.queue_listen(&viewer, song, key, heard.lease, false)
                .await
                .unwrap(),
            expected
        );
    }
    assert!(
        repo.next_listen(&viewer, music, &[5; 32])
            .await
            .unwrap()
            .is_none()
    );
    let event = repo
        .next_listen(&viewer, music, key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.title, "Example");
    assert_eq!(event.id, heard.lease);
    assert!(
        repo.next_listen(&viewer, music, key)
            .await
            .unwrap()
            .is_none()
    );
    repo.listen_result(&viewer, music, key, event.id, Delivery::Unknown)
        .await
        .unwrap();
    let status = repo
        .listening_link(&viewer, music, Some(key), Link::Inspect)
        .await
        .unwrap();
    assert_eq!((status.waiting, status.sent, status.uncertain), (0, 0, 1));
    assert!(
        !repo
            .queue_listen(&viewer, song, key, heard.lease, false)
            .await
            .unwrap()
    );
    let detached = repo
        .listening_link(&viewer, music, None, Link::Remove)
        .await
        .unwrap();
    assert!(!detached.linked && !detached.enabled);
    assert!(
        repo.next_listen(&viewer, music, key)
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn anime_spoiler_choice_follows_unwatched_episodes_across_orders(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::MixedVideo).await;
    let viewer = account(&pool, "careful").await;
    let other = account(&pool, "impatient").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let series = item(&pool, lib, ItemKind::Series, "Harbor").await;
    let alternate = item(&pool, lib, ItemKind::Episode, "Alternate").await;
    let episode = item(&pool, lib, ItemKind::Episode, "The culprit").await;
    for (n, target) in [episode, alternate].into_iter().enumerate() {
        let version = edition(&pool, target).await;
        rendition(
            &pool,
            target,
            version,
            Content::AudioVideo,
            &[PartId::generate()],
        )
        .await;
        sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position)
            VALUES($1,$2,$3,'story',$4)")
            .bind(lib.0).bind(series.item.0).bind(target.item.0).bind(n as i32)
            .execute(&pool).await.unwrap();
        sqlx::query(r#"INSERT INTO catalog_media_notes(library_id,item_id,notes,search_text)
            VALUES($1,$2,'{"anime":{"season":2,"episode":"01","absolute":"013","episode_key":"harbor-013"}}','Harbor')"#)
            .bind(lib.0).bind(target.item.0).execute(&pool).await.unwrap();
    }
    let edit = ViewerEdit {
        target: series,
        revision: 0,
        favorite: true,
        rating: 0,
        dialogue: None,
        lyric_offset_ms: 0,
        watch_order: Some("story".into()),
        hide_episode_titles: Some(true),
    };
    let me = repo
        .edit_viewer(&viewer, &edit)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    assert!(me.hide_episode_titles && me.favorite);
    assert!(
        repo.edit_viewer(
            &viewer,
            &ViewerEdit {
                target: episode,
                watch_order: None,
                ..edit.clone()
            }
        )
        .await
        .is_err()
    );
    let children = ChildrenRequest {
        parent: series,
        scheme: "story".into(),
        limit: 8,
        cursor: None,
    };
    let page = repo.children(&viewer, &children).await.unwrap();
    assert_eq!(page.titles.len(), 2);
    assert_eq!(page.cards.len(), 2);
    assert!(
        page.cards.iter().all(|card| card.synopsis.is_none()
            && card.episode.as_deref() == Some("01"))
    );
    for title in page.titles {
        assert_eq!(title.title, "Harbor · S02 E01");
    }
    let summary = repo.detail(&viewer, episode).await.unwrap().summary;
    assert_eq!(summary.title, "Harbor · S02 E01");
    assert!(summary.cover_revision.is_none());
    let search = CatalogDiscoveryRequest {
        query: Some("culprit".into()),
        ..discovery(&viewer, lib)
    };
    assert_eq!(
        repo.discover(&viewer, &search).await.unwrap()[0].entry,
        summary
    );
    let display = repo.children(&other, &children).await.unwrap();
    assert_eq!(display.titles[0].title, "The culprit");
    let change = ViewerEdit {
        revision: 1,
        hide_episode_titles: None,
        watch_order: None,
        favorite: false,
        ..edit
    };
    let me = repo
        .edit_viewer(&viewer, &change)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    assert!(me.hide_episode_titles && !me.favorite);
    assert_eq!(me.watch_order.as_deref(), Some("story"));
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,finished,last_play)
        VALUES($1,$2,$3,true,now())")
        .bind(viewer.account_id()).bind(lib.0).bind(alternate.item.0).execute(&pool).await.unwrap();
    assert_eq!(
        repo.detail(&viewer, episode).await.unwrap().summary.title,
        "The culprit"
    );
}

#[path = "fixtures/profile_order.rs"]
mod profile_order;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_aligned_video_keeps_one_listen_and_one_occurrence(
    pool: PgPool,
) {
    let library = library(&pool, LibraryFamily::Music).await;
    let a = account(&pool, "aligned_a").await;
    let b = account(&pool, "aligned_b").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song = item(&pool, library, ItemKind::Recording, "Studio").await;
    let video = item(&pool, library, ItemKind::Recording, "With picture").await;
    for (target, content, picture) in [
        (song, Content::Audio, false),
        (video, Content::AudioVideo, true),
    ] {
        let cut = edition(&pool, target).await;
        rendition(&pool, target, cut, content, &[PartId::generate()]).await;
        sqlx::query("INSERT INTO ferrex.catalog_media_notes(library_id,item_id,notes,search_text,link_key,verified_timeline)
                     VALUES($1,$2,$3,'','example',true)")
            .bind(library.0).bind(target.item.0)
            .bind(serde_json::json!({"music":{"video":picture,"duration_ms":42000}}))
            .execute(&pool).await.unwrap();
    }
    let audio = repo
        .open(&a, &open(song, Presentation::Audio))
        .await
        .unwrap();
    let film = repo
        .open(&a, &open(video, Presentation::Video))
        .await
        .unwrap();
    let other = repo
        .open(&b, &open(video, Presentation::Video))
        .await
        .unwrap();
    let source = audio.lease.as_ref().unwrap().id;
    let dest = film.lease.as_ref().unwrap().id;
    assert!(audio.lease.as_ref().unwrap().linked_listening);
    let id = Uuid::new_v4();
    let publish = QueueAction::Remember {
        id,
        sequence: 1,
        lease: source,
        content: Uuid::new_v4(),
        at: 1,
        repeat: QueueRepeat::Off,
        order: Some(QueueOrder {
            items: vec![song.item; 3],
            original: vec![2, 0, 1],
        }),
    };
    repo.play_queue(&a, library, &publish).await.unwrap();
    let checkpoint = |plan: &OpenPlan, revision, offset_ms| {
        save(
            plan,
            Locator::Time {
                part: plan.manifest.parts[0].id,
                offset_ms,
            },
            revision,
        )
    };
    let progress = |lease, played| PlaybackEvidence {
        lease,
        finished: false,
        played_ms: Some(played),
    };
    repo.save_playback(
        &a,
        &checkpoint(&audio, 0, 10000),
        Some(&progress(source, 10000)),
    )
    .await
    .unwrap();
    let switch = |lease, revision| QueueAction::Switch {
        id,
        sequence: 2,
        from: source,
        lease,
        revision,
        position_ms: 31000,
    };
    let claim = switch(dest, 0);
    assert!(repo.play_queue(&b, library, &claim).await.is_err());
    assert!(
        repo.play_queue(&a, library, &switch(other.lease.unwrap().id, 0))
            .await
            .is_err()
    );
    assert!(
        repo.play_queue(&a, library, &switch(dest, 1))
            .await
            .is_err()
    );
    // The server re-checks current evidence even for a formerly valid link.
    for (verified, duration) in
        [(false, 42000_i64), (true, 42251), (true, 42000)]
    {
        sqlx::query("UPDATE ferrex.catalog_media_notes SET verified_timeline=$1,
                     notes=jsonb_set(notes,'{music,duration_ms}',to_jsonb($2::bigint))
                     WHERE library_id=$3 AND item_id=$4")
            .bind(verified).bind(duration).bind(library.0).bind(video.item.0).execute(&pool).await.unwrap();
        if !verified || duration > 42250 {
            assert!(repo.play_queue(&a, library, &claim).await.is_err());
        }
    }
    // The user sought to 31s after listening to 10s. Seeking earns nothing.
    let answer = QueueResponse::Switched {
        from: source,
        lease: dest,
        position_ms: 31000,
    };
    assert_eq!(repo.play_queue(&a, library, &claim).await.unwrap(), answer);
    assert_eq!(repo.play_queue(&a, library, &claim).await.unwrap(), answer);
    assert!(
        repo.save_playback(
            &a,
            &checkpoint(&audio, 1, 11000),
            Some(&progress(source, 11000))
        )
        .await
        .is_err()
    );
    repo.save_playback(
        &a,
        &checkpoint(&film, 0, 32000),
        Some(&progress(dest, 1000)),
    )
    .await
    .unwrap();
    let facts = repo
        .detail(&a, song)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    assert_eq!(facts.plays, 0);
    let QueueResponse::Window(page) = repo
        .play_queue(&a, library, &QueueAction::Latest)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (page.at, page.position_ms, page.sequence),
        (1, Some(32000), 2)
    );
    assert_eq!(page.original, [2, 0, 1]);
    assert_eq!(
        page.titles.iter().map(|v| v.target).collect::<Vec<_>>(),
        [song, video, song]
    );
    repo.save_playback(
        &a,
        &checkpoint(&film, 1, 41000),
        Some(&progress(dest, 11000)),
    )
    .await
    .unwrap();
    let first = repo
        .detail(&a, song)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    let second = repo
        .detail(&a, video)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    assert_eq!((first.plays, second.plays), (1, 0));
    let back = repo
        .open(&a, &open(song, Presentation::Audio))
        .await
        .unwrap();
    let last = back.lease.as_ref().unwrap().id;
    let back_claim = QueueAction::Switch {
        id,
        sequence: 3,
        from: dest,
        lease: last,
        revision: back.position.as_ref().unwrap().revision,
        position_ms: 41000,
    };
    repo.play_queue(&a, library, &back_claim).await.unwrap();
    assert!(repo.play_queue(&a, library, &claim).await.is_err());
    repo.save_playback(
        &a,
        &checkpoint(&back, 1, 0),
        Some(&PlaybackEvidence {
            lease: last,
            played_ms: Some(1000),
            finished: true,
        }),
    )
    .await
    .unwrap();
    let history = sqlx::query_as::<_, (Uuid,Uuid,i64,bool)>(
        "SELECT session_id,item_id,played_ms,finished FROM ferrex.catalog_history WHERE library_id=$1")
        .bind(library.0).fetch_all(&pool).await.unwrap();
    assert_eq!(history, [(source, song.item.0, 22000, true)]);
    let first = repo
        .detail(&a, song)
        .await
        .unwrap()
        .media
        .unwrap()
        .viewer
        .unwrap();
    assert_eq!((first.plays, first.finished), (1, true));
}

#[path = "fixtures/playlist_visibility.rs"]
mod playlist_visibility;

#[path = "fixtures/playlist_groups.rs"]
mod playlist_groups;

#[path = "fixtures/catalog_grid.rs"]
mod catalog_grid;

#[path = "fixtures/catalog_video_watch.rs"]
mod catalog_video_watch;
