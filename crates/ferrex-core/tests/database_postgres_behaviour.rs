//! Database behavioral tests for Postgres-backed repositories.

use std::collections::HashSet;

use anyhow::Result;
use chrono::{Duration, Utc};
use ferrex_core::database::postgres::PostgresDatabase;
use ferrex_core::database::repositories::folder_inventory::PostgresFolderInventoryRepository;
use ferrex_core::database::repositories::media::PostgresMediaRepository;
use ferrex_core::database::repositories::query::PostgresQueryRepository;
use ferrex_core::database::repository_ports::folder_inventory::FolderInventoryRepository;
use ferrex_core::database::repository_ports::media_files::{
    MediaFileFilter, MediaFileSort, MediaFileSortField, MediaFilesReadPort,
    Page,
};
use ferrex_core::database::repository_ports::processing_status::ProcessingStatusRepository;
use ferrex_core::database::repository_ports::query::QueryRepository;
use ferrex_core::database::traits::{
    FolderProcessingStatus, FolderScanFilters, MediaProcessingStatus,
};
use ferrex_core::domain::scan::orchestration::{
    FolderDeltaRepository, PostgresCursorRepository, ScanCursor, ScanCursorId,
    ScanCursorRepository,
};
use ferrex_core::domain::watch::WatchStatusFilter;
use ferrex_core::player_prelude::{MediaID, MovieID};
use ferrex_core::query::{
    MediaQueryBuilder,
    types::{SortBy, SortOrder},
};
use ferrex_core::types::{EpisodeID, LibraryId};
use sqlx::PgPool;
use std::path::PathBuf;
use uuid::Uuid;

fn fixture_library_id() -> LibraryId {
    LibraryId(Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap())
}

fn fixture_media_file(id: &str) -> Uuid {
    Uuid::parse_str(id).unwrap()
}

async fn seed_query_movie(
    pool: &PgPool,
    library_id: LibraryId,
    movie_id: Uuid,
    file_id: Uuid,
    tmdb_id: i64,
    title: &str,
    genre_id: i64,
    genre: &str,
) -> Result<()> {
    let filename = format!("{}.mkv", title.to_ascii_lowercase());
    let file_path = format!("/fixture/query/{filename}");

    sqlx::query(
        r#"
        INSERT INTO media_files (
            id,
            library_id,
            media_id,
            media_type,
            file_path,
            filename,
            file_size,
            is_available
        )
        VALUES ($1, $2, $3, 'movie', $4, $5, 100, TRUE)
        "#,
    )
    .bind(file_id)
    .bind(library_id.as_uuid())
    .bind(movie_id)
    .bind(file_path)
    .bind(filename)
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO movie_references (
            id,
            library_id,
            file_id,
            tmdb_id,
            title,
            batch_id
        )
        VALUES ($1, $2, $3, $4, $5, 1)
        "#,
    )
    .bind(movie_id)
    .bind(library_id.as_uuid())
    .bind(file_id)
    .bind(tmdb_id)
    .bind(title)
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO movie_genres (movie_id, library_id, batch_id, genre_id, name)
        VALUES ($1, $2, 1, $3, $4)
        "#,
    )
    .bind(movie_id)
    .bind(library_id.as_uuid())
    .bind(genre_id)
    .bind(genre)
    .execute(pool)
    .await?;

    Ok(())
}

async fn seed_folder_inventory_path(
    pool: &PgPool,
    library_id: LibraryId,
    folder_id: Uuid,
    path: &str,
) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO folder_inventory (id, library_id, folder_path, folder_type)
        VALUES ($1, $2, $3, 'movie')
        "#,
    )
    .bind(folder_id)
    .bind(library_id.as_uuid())
    .bind(path)
    .execute(pool)
    .await?;

    Ok(())
}

fn scan_cursor_for_path(library_id: LibraryId, path: &str) -> ScanCursor {
    let paths = vec![PathBuf::from(path)];
    ScanCursor {
        id: ScanCursorId::new(library_id, &paths),
        folder_path_norm: path.to_owned(),
        listing_hash: format!("hash:{path}"),
        entry_count: 1,
        last_scan_at: Utc::now(),
        last_modified_at: None,
        device_id: None,
    }
}

/// Removed folder roots for the prefix tests. Two contain LIKE wildcards
/// (`_` and `%`), so a `root || '/%'` LIKE pattern would also match the
/// lookalike siblings' children in [`PREFIX_KEPT_PATHS`].
const PREFIX_REMOVED_ROOTS: [&str; 3] = [
    "/fixture/library/a/removed",
    "/fixture/library/a/Season_1",
    "/fixture/library/a/50%",
];

const PREFIX_REMOVED_PATHS: [&str; 6] = [
    "/fixture/library/a/removed",
    "/fixture/library/a/removed/child",
    "/fixture/library/a/Season_1",
    "/fixture/library/a/Season_1/child",
    "/fixture/library/a/50%",
    "/fixture/library/a/50%/child",
];

const PREFIX_KEPT_PATHS: [&str; 4] = [
    "/fixture/library/a/removed-sibling",
    "/fixture/library/a/Season 1",
    "/fixture/library/a/Season 1/child",
    "/fixture/library/a/50 First Dates/child",
];

fn removed_prefixes() -> Vec<String> {
    PREFIX_REMOVED_ROOTS
        .iter()
        .map(|root| (*root).to_owned())
        .collect()
}

fn kept_paths() -> HashSet<String> {
    PREFIX_KEPT_PATHS
        .iter()
        .map(|path| (*path).to_owned())
        .collect()
}

async fn media_file_paths(
    pool: &PgPool,
    library_id: LibraryId,
    available_only: bool,
) -> Result<HashSet<String>> {
    let paths: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT file_path
        FROM media_files
        WHERE library_id = $1 AND (is_available OR NOT $2)
        "#,
    )
    .bind(library_id.as_uuid())
    .bind(available_only)
    .fetch_all(pool)
    .await?;

    Ok(paths.into_iter().collect())
}

fn seed_status(
    media_file_id: Uuid,
    overrides: impl FnOnce(&mut MediaProcessingStatus),
) -> MediaProcessingStatus {
    let now = Utc::now();
    let mut status = MediaProcessingStatus {
        media_file_id,
        metadata_extracted: false,
        metadata_extracted_at: None,
        tmdb_matched: false,
        tmdb_matched_at: None,
        images_cached: false,
        images_cached_at: None,
        file_analyzed: false,
        file_analyzed_at: None,
        last_error: None,
        error_details: None,
        retry_count: 0,
        next_retry_at: None,
        created_at: now,
        updated_at: now,
    };

    overrides(&mut status);
    status
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(
        path = "../fixtures",
        scripts("test_libraries", "media_processing_base")
    )
)]
async fn processing_status_repository_roundtrip(pool: PgPool) -> Result<()> {
    let db = PostgresDatabase::from_pool(pool.clone());
    let repo = ProcessingStatusRepository::new(&db);
    let media_file_id =
        fixture_media_file("11111111-1111-1111-1111-111111111111");

    let inserted = seed_status(media_file_id, |status| {
        status.metadata_extracted = true;
        status.metadata_extracted_at = Some(Utc::now());
        status.last_error = Some("initial error".into());
        status.retry_count = 2;
    });

    repo.create_or_update(&inserted).await?;

    let stored = repo.get(media_file_id).await?.expect("status inserted");
    assert!(stored.metadata_extracted);
    assert_eq!(stored.retry_count, 2);
    assert_eq!(stored.last_error.as_deref(), Some("initial error"));

    let updated = seed_status(media_file_id, |status| {
        status.metadata_extracted = false;
        status.metadata_extracted_at = None;
        status.tmdb_matched = true;
        status.tmdb_matched_at = Some(Utc::now());
        status.retry_count = 0;
        status.last_error = None;
    });

    repo.create_or_update(&updated).await?;

    let refreshed =
        repo.get(media_file_id).await?.expect("status after update");
    assert!(!refreshed.metadata_extracted);
    assert!(refreshed.tmdb_matched);
    assert_eq!(refreshed.retry_count, 0);
    assert!(refreshed.last_error.is_none());

    repo.reset(media_file_id).await?;
    assert!(repo.get(media_file_id).await?.is_none());

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(
        path = "../fixtures",
        scripts("test_libraries", "media_processing_base")
    )
)]
async fn processing_status_helpers_filter_correctly(
    pool: PgPool,
) -> Result<()> {
    let db = PostgresDatabase::from_pool(pool.clone());
    let repo = ProcessingStatusRepository::new(&db);
    let library_id = fixture_library_id();

    // Initially all fixtures are unprocessed.
    let unprocessed =
        repo.fetch_unprocessed(library_id, "metadata", 10).await?;
    assert_eq!(unprocessed.len(), 3);

    // Mark the first file as fully processed and the second as awaiting TMDB.
    repo.create_or_update(&seed_status(
        fixture_media_file("11111111-1111-1111-1111-111111111111"),
        |status| {
            status.metadata_extracted = true;
            status.metadata_extracted_at = Some(Utc::now());
            status.tmdb_matched = true;
            status.tmdb_matched_at = Some(Utc::now());
            status.images_cached = true;
            status.images_cached_at = Some(Utc::now());
            status.file_analyzed = true;
            status.file_analyzed_at = Some(Utc::now());
        },
    ))
    .await?;

    repo.create_or_update(&seed_status(
        fixture_media_file("22222222-2222-2222-2222-222222222222"),
        |status| {
            status.metadata_extracted = true;
            status.metadata_extracted_at = Some(Utc::now());
            status.tmdb_matched = false;
            status.retry_count = 3;
            status.last_error = Some("needs tmdb".into());
            status.next_retry_at = Some(Utc::now() - Duration::minutes(5));
        },
    ))
    .await?;

    repo.create_or_update(&seed_status(
        fixture_media_file("33333333-3333-3333-3333-333333333333"),
        |status| {
            status.retry_count = 4;
            status.last_error = Some("exceeded retries".into());
            status.next_retry_at = Some(Utc::now() - Duration::minutes(1));
        },
    ))
    .await?;

    let status_111 = repo
        .get(fixture_media_file("11111111-1111-1111-1111-111111111111"))
        .await?
        .expect("status for 111");
    assert!(status_111.metadata_extracted, "{:?}", status_111);

    let status_222 = repo
        .get(fixture_media_file("22222222-2222-2222-2222-222222222222"))
        .await?
        .expect("status for 222");
    assert!(status_222.metadata_extracted, "{:?}", status_222);

    let status_333 = repo
        .get(fixture_media_file("33333333-3333-3333-3333-333333333333"))
        .await?
        .expect("status for 333");
    assert!(!status_333.metadata_extracted, "{:?}", status_333);

    let remaining_metadata =
        repo.fetch_unprocessed(library_id, "metadata", 10).await?;
    let metadata_ids: HashSet<_> =
        remaining_metadata.iter().map(|f| f.id).collect();
    let expected_metadata: HashSet<_> = HashSet::from([fixture_media_file(
        "33333333-3333-3333-3333-333333333333",
    )]);
    assert_eq!(metadata_ids, expected_metadata);

    let remaining_tmdb = repo.fetch_unprocessed(library_id, "tmdb", 10).await?;
    let tmdb_ids: HashSet<_> = remaining_tmdb.iter().map(|f| f.id).collect();
    assert_eq!(
        tmdb_ids,
        HashSet::from([fixture_media_file(
            "22222222-2222-2222-2222-222222222222"
        )])
    );

    let failed = repo.fetch_failed(library_id, 3).await?;
    assert_eq!(failed.len(), 1);
    assert_eq!(
        failed[0].id,
        fixture_media_file("22222222-2222-2222-2222-222222222222")
    );

    let failed_strict = repo.fetch_failed(library_id, 2).await?;
    assert!(
        failed_strict.is_empty(),
        "retry_count threshold should filter rows"
    );

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(
        path = "../fixtures",
        scripts(
            "test_libraries",
            "media_processing_base",
            "folder_inventory_base"
        )
    )
)]
async fn folder_inventory_filters_are_bound(pool: PgPool) -> Result<()> {
    let folder_repo = PostgresFolderInventoryRepository::new(pool.clone());
    let library_id = fixture_library_id();

    let mut filters = FolderScanFilters {
        library_id: Some(library_id),
        ..Default::default()
    };

    let all_candidates = FolderInventoryRepository::get_folders_needing_scan(
        &folder_repo,
        &filters,
    )
    .await?;
    assert_eq!(
        all_candidates.len(),
        3,
        "future retry should be filtered out"
    );
    assert_eq!(
        all_candidates[0].processing_status,
        FolderProcessingStatus::Pending
    );

    filters.processing_status = Some(FolderProcessingStatus::Pending);
    let pending_only = FolderInventoryRepository::get_folders_needing_scan(
        &folder_repo,
        &filters,
    )
    .await?;
    assert_eq!(pending_only.len(), 1);
    assert_eq!(
        pending_only[0].processing_status,
        FolderProcessingStatus::Pending
    );

    filters.processing_status = Some(FolderProcessingStatus::Failed);
    filters.max_attempts = Some(2);
    let retryable = FolderInventoryRepository::get_folders_needing_scan(
        &folder_repo,
        &filters,
    )
    .await?;
    assert_eq!(retryable.len(), 1);
    assert_eq!(retryable[0].processing_attempts, 1);

    filters.processing_status = None;
    filters.max_attempts = None;
    filters.stale_after_hours = Some(24);
    let stale = FolderInventoryRepository::get_folders_needing_scan(
        &folder_repo,
        &filters,
    )
    .await?;
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].folder_path, "/fixture/library/a/pending");

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn query_repository_movie_filters_sorting_and_pagination_are_bound(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresQueryRepository::new(pool.clone());
    let library_a = fixture_library_id();
    let library_b =
        LibraryId(Uuid::parse_str("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb")?);
    let alpha_movie = Uuid::parse_str("40000000-0000-0000-0000-000000000001")?;
    let beta_movie = Uuid::parse_str("40000000-0000-0000-0000-000000000002")?;
    let gamma_movie = Uuid::parse_str("40000000-0000-0000-0000-000000000003")?;
    let other_library_movie =
        Uuid::parse_str("40000000-0000-0000-0000-000000000004")?;

    seed_query_movie(
        &pool,
        library_a,
        alpha_movie,
        Uuid::parse_str("50000000-0000-0000-0000-000000000001")?,
        20_001,
        "Alpha Action",
        1,
        "Action",
    )
    .await?;
    seed_query_movie(
        &pool,
        library_a,
        beta_movie,
        Uuid::parse_str("50000000-0000-0000-0000-000000000002")?,
        20_002,
        "Beta Action",
        1,
        "Action",
    )
    .await?;
    seed_query_movie(
        &pool,
        library_a,
        gamma_movie,
        Uuid::parse_str("50000000-0000-0000-0000-000000000003")?,
        20_003,
        "Gamma Drama",
        2,
        "Drama",
    )
    .await?;
    seed_query_movie(
        &pool,
        library_b,
        other_library_movie,
        Uuid::parse_str("50000000-0000-0000-0000-000000000004")?,
        20_004,
        "Zeta Action",
        1,
        "Action",
    )
    .await?;

    let sorted_action = repo
        .query_media(
            &MediaQueryBuilder::new()
                .movies_only()
                .in_library(library_a)
                .genre("Action")
                .sort_by(SortBy::Title, SortOrder::Descending)
                .limit(10)
                .build(),
        )
        .await?;
    let sorted_ids: Vec<_> = sorted_action.iter().map(|row| row.id).collect();
    assert_eq!(
        sorted_ids,
        vec![
            MediaID::Movie(MovieID(beta_movie)),
            MediaID::Movie(MovieID(alpha_movie))
        ]
    );

    let paged = repo
        .query_media(
            &MediaQueryBuilder::new()
                .movies_only()
                .in_library(library_a)
                .genre("Action")
                .sort_by(SortBy::Title, SortOrder::Descending)
                .limit(1)
                .offset(1)
                .build(),
        )
        .await?;
    assert_eq!(paged.len(), 1);
    assert_eq!(paged[0].id, MediaID::Movie(MovieID(alpha_movie)));

    Ok(())
}

async fn watch_filter_ids(
    repo: &PostgresQueryRepository,
    user_id: Uuid,
    filter: WatchStatusFilter,
    library_ids: Vec<Uuid>,
    limit: usize,
    offset: usize,
) -> Result<Vec<MediaID>> {
    let rows = repo
        .query_media(
            &MediaQueryBuilder::new()
                .for_user(user_id)
                .watch_status(filter)
                .in_libraries(library_ids)
                .limit(limit)
                .offset(offset)
                .build(),
        )
        .await?;
    Ok(rows.into_iter().map(|row| row.id).collect())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn query_repository_watch_status_filters_are_library_scoped_and_stably_paged(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresQueryRepository::new(pool.clone());
    let library_a = fixture_library_id();
    let library_b =
        LibraryId(Uuid::parse_str("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb")?);
    let library_c = Uuid::parse_str("cccccccc-cccc-cccc-cccc-cccccccccccc")?;
    let alpha_movie = Uuid::parse_str("41000000-0000-0000-0000-000000000001")?;
    let beta_movie = Uuid::parse_str("41000000-0000-0000-0000-000000000002")?;
    let other_library_movie =
        Uuid::parse_str("41000000-0000-0000-0000-000000000003")?;
    let series = Uuid::parse_str("42000000-0000-0000-0000-000000000001")?;
    let season = Uuid::parse_str("42000000-0000-0000-0000-000000000002")?;
    let episode = Uuid::parse_str("42000000-0000-0000-0000-000000000003")?;
    let episode_file = Uuid::parse_str("52000000-0000-0000-0000-000000000003")?;
    let user_id = Uuid::new_v4();

    for (library, movie, file, tmdb_id, title) in [
        (
            library_a,
            alpha_movie,
            "51000000-0000-0000-0000-000000000001",
            21_001,
            "Alpha Watch",
        ),
        (
            library_a,
            beta_movie,
            "51000000-0000-0000-0000-000000000002",
            21_002,
            "Beta Watch",
        ),
        (
            library_b,
            other_library_movie,
            "51000000-0000-0000-0000-000000000003",
            21_003,
            "Other Watch",
        ),
    ] {
        seed_query_movie(
            &pool,
            library,
            movie,
            Uuid::parse_str(file)?,
            tmdb_id,
            title,
            1,
            "Drama",
        )
        .await?;
    }
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,31001,'Watch Series')")
        .bind(series).bind(library_c).execute(&pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,31001,$3)")
        .bind(season).bind(series).bind(library_c).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'episode','/fixture/library/c/s01e01.mkv','s01e01.mkv',100,TRUE)")
        .bind(episode_file).bind(library_c).bind(episode).execute(&pool).await?;
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,31001)")
        .bind(episode).bind(series).bind(season).bind(episode_file).execute(&pool).await?;
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Watch scope fixture')")
        .bind(user_id).bind(format!("watch-scope-{user_id}")).execute(&pool).await?;

    // Every row shares one timestamp, so only the tiebreaker orders them.
    for (media, media_type) in [
        (episode, 3_i16),
        (other_library_movie, 0),
        (beta_movie, 0),
        (alpha_movie, 0),
    ] {
        sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,$3,100,1000,1000,1000)")
            .bind(user_id).bind(media).bind(media_type).execute(&pool).await?;
        sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,$3,1000)")
            .bind(user_id).bind(media).bind(media_type).execute(&pool).await?;
    }

    let requested = vec![library_a.to_uuid(), library_c];
    let scoped = vec![
        MediaID::Movie(MovieID(alpha_movie)),
        MediaID::Movie(MovieID(beta_movie)),
        MediaID::Episode(EpisodeID(episode)),
    ];
    for filter in [WatchStatusFilter::InProgress, WatchStatusFilter::Completed]
    {
        let all = watch_filter_ids(
            &repo,
            user_id,
            filter.clone(),
            requested.clone(),
            10,
            0,
        )
        .await?;
        assert_eq!(all, scoped, "{filter:?}");

        let mut paged = Vec::new();
        for offset in 0..scoped.len() {
            paged.extend(
                watch_filter_ids(
                    &repo,
                    user_id,
                    filter.clone(),
                    requested.clone(),
                    1,
                    offset,
                )
                .await?,
            );
        }
        assert_eq!(paged, scoped, "{filter:?} pages");

        let other = watch_filter_ids(
            &repo,
            user_id,
            filter.clone(),
            vec![library_b.to_uuid()],
            10,
            0,
        )
        .await?;
        assert_eq!(
            other,
            vec![MediaID::Movie(MovieID(other_library_movie))],
            "{filter:?}"
        );
    }

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(
        path = "../fixtures",
        scripts("test_libraries", "media_processing_base")
    )
)]
async fn media_repository_filters_sorting_pagination_and_stats_are_bound(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresMediaRepository::new(pool.clone());
    let library_id = fixture_library_id();

    let filter = MediaFileFilter {
        library_id: Some(library_id),
        path_prefix: Some("/fixture/library/a/movie_t".to_owned()),
        extension_in: vec![".mkv".to_owned()],
        min_size: Some(2),
        max_size: Some(3),
        ..Default::default()
    };

    let rows = repo
        .list(
            filter.clone(),
            MediaFileSort::descending(MediaFileSortField::FileSize),
            Page {
                limit: 1,
                offset: 0,
            },
        )
        .await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].filename, "movie_three.mkv");

    let paged = repo
        .list(
            MediaFileFilter {
                library_id: Some(library_id),
                extension_in: vec!["mkv".to_owned()],
                ..Default::default()
            },
            MediaFileSort::descending(MediaFileSortField::FileSize),
            Page {
                limit: 2,
                offset: 1,
            },
        )
        .await?;
    let paged_names: Vec<_> =
        paged.iter().map(|file| file.filename.as_str()).collect();
    assert_eq!(paged_names, vec!["movie_two.mkv", "movie_one.mkv"]);

    let stats = repo.stats(filter).await?;
    assert_eq!(stats.total_files, 2);
    assert_eq!(stats.total_size, 5);

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn folder_inventory_prefix_deletion_deletes_roots_and_children_only(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresFolderInventoryRepository::new(pool.clone());
    let library_id = fixture_library_id();

    for (idx, path) in PREFIX_REMOVED_PATHS
        .iter()
        .chain(PREFIX_KEPT_PATHS.iter())
        .enumerate()
    {
        seed_folder_inventory_path(
            &pool,
            library_id,
            Uuid::from_u128(0x60000000000000000000000000000001 + idx as u128),
            path,
        )
        .await?;
    }

    let deleted = repo
        .delete_by_path_prefixes(library_id, removed_prefixes())
        .await?;
    assert_eq!(deleted, PREFIX_REMOVED_PATHS.len() as u64);

    let remaining = repo.get_folder_inventory(library_id).await?;
    let remaining_paths: HashSet<_> = remaining
        .into_iter()
        .map(|folder| folder.folder_path)
        .collect();
    assert_eq!(remaining_paths, kept_paths());

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn scan_cursor_prefix_deletion_deletes_roots_and_children_only(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresCursorRepository::new(pool.clone());
    let library_id = fixture_library_id();

    for path in PREFIX_REMOVED_PATHS.iter().chain(PREFIX_KEPT_PATHS.iter()) {
        repo.upsert(scan_cursor_for_path(library_id, path)).await?;
    }

    let deleted = repo
        .delete_by_path_prefixes(library_id, removed_prefixes())
        .await?;
    assert_eq!(deleted, PREFIX_REMOVED_PATHS.len());

    let remaining = repo.list_by_library(library_id).await?;
    let remaining_paths: HashSet<_> = remaining
        .into_iter()
        .map(|cursor| cursor.folder_path_norm)
        .collect();
    assert_eq!(remaining_paths, kept_paths());

    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn media_prefix_operations_match_roots_and_children_only(
    pool: PgPool,
) -> Result<()> {
    let repo = PostgresMediaRepository::new(pool.clone());
    let library_id = fixture_library_id();

    let mut removed_media = HashSet::new();
    for (idx, path) in PREFIX_REMOVED_PATHS
        .iter()
        .chain(PREFIX_KEPT_PATHS.iter())
        .enumerate()
    {
        let media_id =
            Uuid::from_u128(0x70000000000000000000000000000001 + idx as u128);
        if idx < PREFIX_REMOVED_PATHS.len() {
            removed_media.insert(MediaID::Movie(MovieID(media_id)));
        }
        sqlx::query(
            r#"
            INSERT INTO media_files (
                library_id, media_id, media_type, file_path, filename, file_size
            )
            VALUES ($1, $2, 'movie', $3, 'file.mkv', 1)
            "#,
        )
        .bind(library_id.as_uuid())
        .bind(media_id)
        .bind(*path)
        .execute(&pool)
        .await?;
    }

    let listed: HashSet<_> = repo
        .list_media_by_prefixes(library_id, removed_prefixes())
        .await?
        .into_iter()
        .collect();
    assert_eq!(listed, removed_media);

    let tombstoned = repo
        .mark_unavailable_by_prefixes(
            library_id,
            removed_prefixes(),
            "folder_removed",
        )
        .await?;
    assert_eq!(tombstoned, PREFIX_REMOVED_PATHS.len() as u64);
    assert_eq!(
        media_file_paths(&pool, library_id, true).await?,
        kept_paths()
    );

    let deleted = repo
        .delete_media_by_path_prefixes(library_id, removed_prefixes())
        .await?;
    assert_eq!(deleted, PREFIX_REMOVED_PATHS.len() as u64);
    assert_eq!(
        media_file_paths(&pool, library_id, false).await?,
        kept_paths()
    );

    Ok(())
}
