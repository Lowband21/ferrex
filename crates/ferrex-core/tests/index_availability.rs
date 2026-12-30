//! Availability behavior for precomputed movie index lookups.

use anyhow::Result;
use ferrex_core::{
    api::types::{FilterIndicesRequest, ScalarRange},
    database::{
        repositories::indices::PostgresIndicesRepository,
        repository_ports::indices::IndicesRepository,
    },
    query::types::{SortBy, SortOrder},
    types::LibraryId,
};
use sqlx::PgPool;
use uuid::Uuid;

fn fixture_library_id() -> LibraryId {
    LibraryId(Uuid::parse_str("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb").unwrap())
}

async fn seed_movie(
    pool: &PgPool,
    library_id: LibraryId,
    file_id: Uuid,
    movie_id: Uuid,
    tmdb_id: i64,
    title: &str,
    file_size: i64,
) -> Result<()> {
    let filename = format!("{}.mkv", title.to_lowercase());
    let file_path = format!("/fixture/library/b/{filename}");

    sqlx::query!(
        r#"
        INSERT INTO media_files (
            id,
            library_id,
            media_id,
            media_type,
            file_path,
            filename,
            file_size,
            technical_metadata,
            parsed_info,
            is_available
        )
        VALUES ($1, $2, $3, 'movie', $4, $5, $6, NULL, NULL, TRUE)
        "#,
        file_id,
        library_id.to_uuid(),
        movie_id,
        file_path,
        filename,
        file_size
    )
    .execute(pool)
    .await?;

    sqlx::query!(
        r#"
        INSERT INTO movie_references (
            id,
            library_id,
            file_id,
            tmdb_id,
            title,
            batch_id,
            theme_color
        )
        VALUES ($1, $2, $3, $4, $5, 1, '#000000')
        "#,
        movie_id,
        library_id.to_uuid(),
        file_id,
        tmdb_id,
        title
    )
    .execute(pool)
    .await?;

    Ok(())
}

fn filter_by_file_size_desc() -> FilterIndicesRequest {
    FilterIndicesRequest {
        media_type: None,
        content_ratings: Vec::new(),
        genres: Vec::new(),
        year_range: None,
        rating_range: None,
        resolution_range: None,
        watch_status: None,
        search: None,
        sort: Some(SortBy::FileSize),
        order: Some(SortOrder::Descending),
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn sorted_and_filtered_indices_compact_around_tombstoned_media(
    pool: PgPool,
) -> Result<()> {
    let library_id = fixture_library_id();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Films','movies',ARRAY['/fixture'])")
        .bind(library_id.0).execute(&pool).await?;
    let repo = PostgresIndicesRepository::new(pool.clone());

    let alpha_file = Uuid::parse_str("10000000-0000-0000-0000-000000000001")?;
    let beta_file = Uuid::parse_str("10000000-0000-0000-0000-000000000002")?;
    let gamma_file = Uuid::parse_str("10000000-0000-0000-0000-000000000003")?;
    let alpha_movie = Uuid::parse_str("20000000-0000-0000-0000-000000000001")?;
    let beta_movie = Uuid::parse_str("20000000-0000-0000-0000-000000000002")?;
    let gamma_movie = Uuid::parse_str("20000000-0000-0000-0000-000000000003")?;

    seed_movie(
        &pool,
        library_id,
        alpha_file,
        alpha_movie,
        10_001,
        "Alpha",
        100,
    )
    .await?;
    seed_movie(
        &pool, library_id, beta_file, beta_movie, 10_002, "Beta", 200,
    )
    .await?;
    seed_movie(
        &pool,
        library_id,
        gamma_file,
        gamma_movie,
        10_003,
        "Gamma",
        300,
    )
    .await?;

    repo.rebuild_movie_sort_positions(library_id).await?;

    sqlx::query!(
        r#"
        UPDATE media_files
           SET is_available = FALSE,
               tombstoned_at = NOW(),
               tombstone_reason = 'test tombstone'
         WHERE id = $1
        "#,
        beta_file
    )
    .execute(&pool)
    .await?;

    let stale_position_count = sqlx::query_scalar!(
        r#"SELECT COUNT(*)::bigint AS "count!" FROM movie_sort_positions WHERE library_id = $1"#,
        library_id.to_uuid()
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(stale_position_count, 3, "test should exercise stale ranks");

    let available_position_count = sqlx::query_scalar!(
        r#"
        SELECT COUNT(*)::bigint AS "count!"
          FROM movie_sort_positions msp
          JOIN movie_references mr
            ON mr.id = msp.movie_id
           AND mr.library_id = msp.library_id
          JOIN media_files mf
            ON mf.id = mr.file_id
           AND mf.library_id = mr.library_id
         WHERE msp.library_id = $1
           AND mf.is_available = TRUE
        "#,
        library_id.to_uuid()
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(available_position_count, 2);

    let sorted = repo
        .fetch_sorted_movie_indices(
            library_id,
            SortBy::FileSize,
            SortOrder::Descending,
            None,
            None,
        )
        .await?;
    assert_eq!(sorted, vec![1, 0]);

    let filtered = repo
        .fetch_filtered_movie_indices(
            library_id,
            &filter_by_file_size_desc(),
            None,
        )
        .await?;
    assert_eq!(filtered, vec![1, 0]);

    // The ranks predate both inspections. A tombstoned movie still has
    // ranks too. Neither case should require another position rebuild.
    for (file, height, rate) in [
        (alpha_file, 2160, 4_000_000),
        (beta_file, 4320, 30_000_000),
        (gamma_file, 720, 8_000_000),
    ] {
        sqlx::query("INSERT INTO media_inspections(media_file_id,source_size,source_modified_ms,facts_version,complete,facts)
                     SELECT id,file_size,5000,$2,true,$3 FROM media_files WHERE id=$1")
            .bind(file).bind(ferrex_transcode::inspect::FACTS_VERSION)
            .bind(serde_json::json!({"container":"matroska","bit_rate":rate,"video":[{
                "index":0,"codec":"hevc","width":height*16/9,"height":height,"bit_depth":10,
                "chroma":"4:2:0","pixel_format":"yuv420p10le","transfer":"pq"
            }]})).execute(&pool).await?;
    }
    for (sort, positions) in [
        (SortBy::Bitrate, vec![1, 0]),
        (SortBy::Resolution, vec![0, 1]),
    ] {
        let by_video = repo
            .fetch_sorted_movie_indices(
                library_id,
                sort,
                SortOrder::Descending,
                None,
                None,
            )
            .await?;
        assert_eq!(by_video, positions);
        let spec = FilterIndicesRequest {
            sort: Some(sort),
            ..filter_by_file_size_desc()
        };
        assert_eq!(
            repo.fetch_filtered_movie_indices(library_id, &spec, None)
                .await?,
            positions
        );
    }
    let above_hd = FilterIndicesRequest {
        resolution_range: Some(ScalarRange::new(2160, 4320)),
        ..filter_by_file_size_desc()
    };
    assert_eq!(
        repo.fetch_filtered_movie_indices(library_id, &above_hd, None)
            .await?,
        [0]
    );

    repo.rebuild_movie_sort_positions(library_id).await?;

    let rows = sqlx::query!(
        r#"
        SELECT movie_id, title_pos
          FROM movie_sort_positions
         WHERE library_id = $1
         ORDER BY title_pos
        "#,
        library_id.to_uuid()
    )
    .fetch_all(&pool)
    .await?;

    let rebuilt_positions: Vec<(Uuid, i32)> = rows
        .into_iter()
        .map(|row| (row.movie_id, row.title_pos))
        .collect();

    assert_eq!(rebuilt_positions, vec![(alpha_movie, 1), (gamma_movie, 2)]);
    assert!(!rebuilt_positions.iter().any(|(id, _)| *id == beta_movie));

    let sorted_after_rebuild = repo
        .fetch_sorted_movie_indices(
            library_id,
            SortBy::FileSize,
            SortOrder::Descending,
            None,
            None,
        )
        .await?;
    assert_eq!(sorted_after_rebuild, vec![1, 0]);

    Ok(())
}
