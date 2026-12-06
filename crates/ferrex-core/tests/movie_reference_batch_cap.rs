//! The movie batch size cap (migration 073): batches hold at most 250
//! movies, and the migration lowers a library stored above the cap without
//! moving movies out of batches already filled.

use sqlx::PgPool;
use uuid::Uuid;

/// The cap migration 073 stores in its CHECK constraints; the server refuses
/// larger sizes against ferrex-flatbuffers' `MOVIE_BATCH_MAX_MOVIES`.
const CAP: i32 = 250;

async fn insert_library(pool: &PgPool, batch_size: i32) -> sqlx::Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO libraries (id, name, library_type, paths, movie_ref_batch_size)
         VALUES ($1, $1::text, 'movies', ARRAY['/batch-cap/' || $1::text], $2)",
    )
    .bind(id)
    .bind(batch_size)
    .execute(pool)
    .await?;
    Ok(id)
}

/// Stores `count` movies (TMDB ids from `first`) through the trigger that
/// numbers each new movie into the library's current batch.
async fn store_movies(
    pool: &PgPool,
    library: Uuid,
    first: i64,
    count: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "WITH n AS MATERIALIZED (
             SELECT g, uuidv7() AS movie, uuidv7() AS file
             FROM generate_series($2::bigint, $2::bigint + $3::bigint - 1) g
         ), files AS (
             INSERT INTO media_files (id, library_id, media_id, media_type, file_path, filename, file_size)
             SELECT file, $1, movie, 'movie', '/batch-cap/' || $1::text || '/' || g, g || '.mkv', 1 FROM n
             RETURNING id
         )
         INSERT INTO movie_references (id, library_id, file_id, tmdb_id, title)
         SELECT n.movie, $1, n.file, n.g, 'Movie ' || n.g FROM n JOIN files f ON f.id = n.file
         ORDER BY n.g",
    )
    .bind(library)
    .bind(first)
    .bind(count)
    .execute(pool)
    .await?;
    Ok(())
}

async fn batch_sizes(
    pool: &PgPool,
    library: Uuid,
) -> sqlx::Result<Vec<(i64, i64)>> {
    sqlx::query_as(
        "SELECT batch_id, count(*) FROM movie_references WHERE library_id = $1
         GROUP BY batch_id ORDER BY batch_id",
    )
    .bind(library)
    .fetch_all(pool)
    .await
}

fn violated_constraint(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|error| error.constraint())
        .map(ToOwned::to_owned)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn batches_hold_at_most_the_cap_and_larger_sizes_are_refused(
    pool: PgPool,
) -> sqlx::Result<()> {
    let library = insert_library(&pool, CAP).await?;
    store_movies(&pool, library, 1, i64::from(CAP) + 1).await?;
    assert_eq!(batch_sizes(&pool, library).await?, vec![(1, 250), (2, 1)]);

    let refused = insert_library(&pool, CAP + 1)
        .await
        .expect_err("a library above the cap is refused");
    assert_eq!(
        violated_constraint(&refused).as_deref(),
        Some("libraries_movie_ref_batch_size_max")
    );
    let refused = sqlx::query(
        "UPDATE movie_reference_batch_cursor SET batch_size = $2 WHERE library_id = $1",
    )
    .bind(library)
    .bind(CAP + 1)
    .execute(&pool)
    .await
    .expect_err("a cursor above the cap is refused");
    assert_eq!(
        violated_constraint(&refused).as_deref(),
        Some("movie_reference_batch_cursor_batch_size_max")
    );
    Ok(())
}

/// Migration 073 run against the state it was written for: a library stored
/// above the cap whose current batch already holds more than 250 movies.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_migration_lowers_a_library_above_the_cap_and_keeps_its_filled_batch(
    pool: PgPool,
) -> sqlx::Result<()> {
    sqlx::raw_sql(
        "ALTER TABLE ferrex.libraries DROP CONSTRAINT libraries_movie_ref_batch_size_max;
         ALTER TABLE ferrex.movie_reference_batch_cursor DROP CONSTRAINT movie_reference_batch_cursor_batch_size_max;",
    )
    .execute(&pool)
    .await?;
    let large = insert_library(&pool, 1000).await?;
    let small = insert_library(&pool, 100).await?;
    store_movies(&pool, large, 1, 300).await?;
    store_movies(&pool, small, 1, 3).await?;

    sqlx::raw_sql(include_str!(
        "../migrations/073_movie_ref_batch_size_cap.sql"
    ))
    .execute(&pool)
    .await?;

    for (library, expected) in [(large, 250), (small, 100)] {
        let (stored, cursor): (i32, i32) = sqlx::query_as(
            "SELECT l.movie_ref_batch_size, c.batch_size FROM libraries l
             JOIN movie_reference_batch_cursor c ON c.library_id = l.id WHERE l.id = $1",
        )
        .bind(library)
        .fetch_one(&pool)
        .await?;
        assert_eq!((stored, cursor), (expected, expected));
    }

    // The batch filled before the cap keeps its 300 movies; the next movie
    // closes it and opens a new batch.
    store_movies(&pool, large, 301, 1).await?;
    assert_eq!(batch_sizes(&pool, large).await?, vec![(1, 300), (2, 1)]);
    let finalized: bool = sqlx::query_scalar(
        "SELECT finalized_at IS NOT NULL FROM movie_reference_batches
         WHERE library_id = $1 AND batch_id = 1",
    )
    .bind(large)
    .fetch_one(&pool)
    .await?;
    assert!(finalized);

    // The guard trigger is enabled again, and the cap holds again.
    let frozen = sqlx::query(
        "UPDATE libraries SET movie_ref_batch_size = 200 WHERE id = $1",
    )
    .bind(large)
    .execute(&pool)
    .await
    .expect_err("a library with movies keeps its batch size");
    assert!(
        frozen.to_string().contains(
            "Cannot change libraries.movie_ref_batch_size after first movie reference"
        ),
        "{frozen}"
    );
    let refused = insert_library(&pool, CAP + 1)
        .await
        .expect_err("a library above the cap is refused");
    assert_eq!(
        violated_constraint(&refused).as_deref(),
        Some("libraries_movie_ref_batch_size_max")
    );
    Ok(())
}
