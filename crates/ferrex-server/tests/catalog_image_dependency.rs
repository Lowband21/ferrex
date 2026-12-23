//! Actual image-upsert work, archive dependencies and concurrent prepared reads.
use anyhow::Result;
use ferrex_core::database::{
    catalog_projection::{publish, stage_next},
    repositories::images::PostgresImageRepository,
    repository_ports::images::{ImageRepository, VarInput},
};
use ferrex_model::{ImageMediaType, ImageSize, ProfileSize};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use uuid::Uuid;

type Owner = (Uuid, String, String);
const MIGRATION: &str = include_str!(
    "../../ferrex-core/migrations/062_archive_image_dependency_indexes.sql"
);
const LOOKUPS: [(&str, &str); 8] = [
    (
        "movie_metadata",
        "SELECT movie_id FROM movie_metadata WHERE primary_poster_image_id=$1 OR primary_backdrop_image_id=$1",
    ),
    (
        "series_metadata",
        "SELECT series_id FROM series_metadata WHERE primary_poster_image_id=$1 OR primary_backdrop_image_id=$1",
    ),
    (
        "season_metadata",
        "SELECT season_id FROM season_metadata WHERE primary_poster_image_id=$1",
    ),
    (
        "episode_metadata",
        "SELECT episode_id FROM episode_metadata WHERE primary_thumbnail_image_id=$1",
    ),
    (
        "movie_cast",
        "SELECT movie_id FROM movie_cast WHERE profile_image_id=$1",
    ),
    (
        "series_cast",
        "SELECT series_id FROM series_cast WHERE profile_image_id=$1",
    ),
    (
        "episode_cast",
        "SELECT episode_id FROM episode_cast WHERE profile_image_id=$1",
    ),
    (
        "episode_guest_stars",
        "SELECT episode_id FROM episode_guest_stars WHERE profile_image_id=$1",
    ),
];

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

fn inputs(paths: &[String], width: i16) -> Vec<VarInput<'_>> {
    paths
        .iter()
        .map(|path| VarInput {
            media_id: id(20),
            media_type: ImageMediaType::Person,
            tmdb_path: path,
            imz: ImageSize::Profile(ProfileSize::W185),
            width,
            height: 600,
            lang: "",
            v_avg: 0.0,
            v_cnt: 0,
            is_primary: true,
        })
        .collect()
}

fn blocks(plan: &Value) -> u64 {
    plan[0]["Plan"]["Shared Hit Blocks"].as_u64().unwrap_or(0)
        + plan[0]["Plan"]["Shared Read Blocks"].as_u64().unwrap_or(0)
}

async fn plans(pool: &PgPool) -> Result<(BTreeMap<String, Value>, [i64; 2])> {
    let mut result = BTreeMap::new();
    // A backend's first PL/pgSQL call can touch thousands of system catalog
    // blocks compiling the nested queries. Record that call too and check
    // actual table work for both executions within this one transaction.
    let mut tx = pool.begin().await?;
    let mut sequential = [0; 2];
    let mut previous = 0;
    for (key, count) in
        ["first_archive_row_owners", "complete_archive_row_owners"]
            .into_iter()
            .zip(&mut sequential)
    {
        let plan: Value = sqlx::query_scalar(
            "EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON, TIMING FALSE)
             SELECT * FROM archive_row_owners('tmdb_image_variants',
                 (SELECT to_jsonb(v) FROM tmdb_image_variants v WHERE id=$1))",
        )
        .bind(id(100))
        .fetch_one(&mut *tx)
        .await?;
        assert_eq!(plan[0]["Plan"]["Actual Rows"], 10);
        result.insert(key.into(), plan);
        let tuples: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(seq_tup_read), 0)::bigint
             FROM pg_catalog.pg_stat_xact_user_tables
             WHERE schemaname='ferrex' AND relname::text=ANY($1)",
        )
        .bind(LOOKUPS.map(|(name, _)| name).as_slice())
        .fetch_one(&mut *tx)
        .await?;
        *count = tuples - previous;
        previous = tuples;
    }
    tx.commit().await?;
    for (name, query) in LOOKUPS {
        let sql = format!(
            "EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON, TIMING FALSE) {query}"
        );
        let plan: Value = sqlx::query_scalar(&sql)
            .bind(id(100))
            .fetch_one(pool)
            .await?;
        result.insert(name.into(), plan);
    }
    Ok((result, sequential))
}

async fn owners(pool: &PgPool) -> Result<Vec<Owner>> {
    Ok(sqlx::query_as("SELECT * FROM archive_row_owners('tmdb_image_variants',(SELECT to_jsonb(v) FROM tmdb_image_variants v WHERE id=$1)) ORDER BY library_id,kind,archive_key")
        .bind(id(100)).fetch_all(pool).await?)
}

async fn revisions(pool: &PgPool) -> Result<BTreeMap<Owner, i64>> {
    let rows: Vec<(Uuid, String, String, i64)> = sqlx::query_as("SELECT library_id,kind,archive_key,source_revision FROM archive_publications WHERE library_id=ANY($1)")
        .bind(vec![id(10), id(11)]).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|(library, kind, key, revision)| ((library, kind, key), revision))
        .collect())
}

async fn prepare(pool: &PgPool) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT catalog_index_prepare($1)")
        .bind(vec![id(10), id(11)])
        .fetch_one(pool)
        .await?)
}

async fn wait_blocked(pool: &PgPool, waiter: i32, owner: i32) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if sqlx::query_scalar::<_, bool>(
                "SELECT $1=ANY(pg_blocking_pids($2))",
            )
            .bind(owner)
            .bind(waiter)
            .fetch_one(pool)
            .await?
            {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await??;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn image_archive_backlinks_bound_real_upserts_and_preserve_epoch_reads(
    pool: PgPool,
) -> Result<()> {
    sqlx::raw_sql(include_str!("fixtures/image_dependencies.sql"))
        .execute(&pool)
        .await?;
    let mut connection = pool.acquire().await?;
    while let Some(staged) = stage_next(&mut connection).await? {
        assert!(publish(&pool, staged).await?);
    }
    drop(connection);
    assert!(prepare(&pool).await? > 0);

    let mut expected: Vec<Owner> = (1..=3)
        .map(|n| (id(10), "movie".into(), n.to_string()))
        .collect();
    expected.extend(
        (0..7).map(|n| (id(11), "series".into(), id(2000 + n).to_string())),
    );
    expected.sort();
    assert_eq!(
        owners(&pool).await?,
        expected,
        "every primary/profile backlink must resolve its distinct archive"
    );
    let before = revisions(&pool).await?;
    let control = (id(10), "movie".into(), "4".into());
    assert_eq!(before.len(), 11);

    // Recreate061 solely inside this test database, then apply the exact062.
    // Keeping the same rows and real repository path makes before/after costs
    // comparable without changing the upsert or invalidation implementation.
    let index_names: Vec<&str> = MIGRATION
        .lines()
        .filter(|line| line.starts_with("CREATE INDEX "))
        .map(|line| line.split_whitespace().nth(2).unwrap())
        .collect();
    assert_eq!(index_names.len(), 10);
    for name in &index_names {
        sqlx::query(&format!("DROP INDEX {name}"))
            .execute(&pool)
            .await?;
    }
    let (baseline_plans, baseline_tuples) = plans(&pool).await?;
    assert!(
        baseline_tuples.iter().all(|&n| n >= 400_000),
        "both baseline executions must scan the unrelated credits: {baseline_tuples:?}"
    );
    for (name, _) in LOOKUPS {
        assert!(
            baseline_plans[name].to_string().contains("Seq Scan"),
            "baseline {name} must demonstrate unrelated-table work"
        );
    }
    let paths: Vec<String> = (0..32)
        .map(|n| format!("/synthetic/image-epoch-{n}.jpg"))
        .collect();
    let repository = PostgresImageRepository::new(pool.clone());
    let start = Instant::now();
    let baseline = repository.upsert_variants(&inputs(&paths, 401)).await?;
    let baseline_ms = start.elapsed().as_secs_f64() * 1000.0;
    let baseline_revisions = revisions(&pool).await?;
    for owner in &expected {
        assert!(baseline_revisions[owner] > before[owner]);
    }
    assert_eq!(baseline_revisions[&control], before[&control]);

    sqlx::raw_sql(MIGRATION).execute(&pool).await?;
    let (indexed_plans, indexed_tuples) = plans(&pool).await?;
    assert_eq!(
        indexed_tuples,
        [0, 0],
        "both indexed executions must avoid sequential backlink scans"
    );
    let indexed_text = serde_json::to_string(&indexed_plans)?;
    for name in index_names {
        assert!(
            indexed_text.contains(name),
            "actual backlink plan must use {name}"
        );
    }
    let baseline_blocks =
        blocks(&baseline_plans["complete_archive_row_owners"]);
    let indexed_blocks = blocks(&indexed_plans["complete_archive_row_owners"]);
    assert!(
        baseline_blocks > indexed_blocks * 10,
        "complete owner lookup must avoid full-corpus work: {baseline_blocks}->{indexed_blocks}"
    );
    let start = Instant::now();
    let indexed = repository.upsert_variants(&inputs(&paths, 402)).await?;
    let indexed_ms = start.elapsed().as_secs_f64() * 1000.0;
    let indexed_revisions = revisions(&pool).await?;
    for owner in &expected {
        assert!(indexed_revisions[owner] > baseline_revisions[owner]);
    }
    assert_eq!(indexed_revisions[&control], before[&control]);
    let identity = |rows: &[ferrex_core::database::traits::OriginalImage]| {
        rows.iter().map(|row| row.iid).collect::<Vec<_>>()
    };
    let ids: Vec<Uuid> = (100..132).map(id).collect();
    assert_eq!(identity(&baseline), ids);
    assert_eq!(identity(&indexed), ids);
    let unchanged = repository.upsert_variants(&inputs(&paths, 402)).await?;
    assert_eq!(identity(&unchanged), ids);
    assert_eq!(
        revisions(&pool).await?,
        indexed_revisions,
        "factual image no-ops must not invalidate unrelated or dependent archives"
    );
    assert_eq!(owners(&pool).await?, expected);

    // Hold one concrete archive row, making the actual image repository pause
    // after entering060's epoch fence. The prepared read must time out rather
    // than seeing uncommitted image/archive facts. No test-only source hook.
    let writer_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let writer_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&writer_pool)
        .await?;
    let mut gate = pool.begin().await?;
    let gate_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    sqlx::query("SELECT source_revision FROM archive_publications WHERE library_id=$1 AND kind='movie' AND archive_key='1' FOR UPDATE")
        .bind(id(10)).fetch_one(&mut *gate).await?;
    let writer_paths = paths.clone();
    let writer = PostgresImageRepository::new(writer_pool.clone());
    let write = tokio::spawn(async move {
        writer.upsert_variants(&inputs(&writer_paths, 403)).await
    });
    wait_blocked(&pool, writer_pid, gate_pid).await?;
    let mut reader = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout='500ms'")
        .execute(&mut *reader)
        .await?;
    let start = Instant::now();
    let blocked = tokio::time::timeout(
        Duration::from_secs(1),
        sqlx::query_scalar::<_, i64>("SELECT catalog_index_prepare($1)")
            .bind(vec![id(10), id(11)])
            .fetch_one(&mut *reader),
    )
    .await?
    .unwrap_err();
    let blocked_read_ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(
        blocked
            .as_database_error()
            .and_then(|e| e.code())
            .as_deref(),
        Some("57014")
    );
    reader.rollback().await?;
    gate.commit().await?;
    let committed =
        tokio::time::timeout(Duration::from_secs(2), write).await???;
    assert_eq!(identity(&committed), ids);
    assert!(prepare(&pool).await? > 0);

    // Competing real32-row writes and prepared reads: each read owns the shared
    // epoch while checking the entire batch, so no half-committed batch can pass.
    let writer_paths = paths.clone();
    let writer = PostgresImageRepository::new(writer_pool.clone());
    let writes = tokio::spawn(async move {
        let mut ms = Vec::new();
        for width in 404..420 {
            let start = Instant::now();
            writer
                .upsert_variants(&inputs(&writer_paths, width))
                .await?;
            ms.push(start.elapsed().as_secs_f64() * 1000.0);
            tokio::task::yield_now().await;
        }
        Ok::<_, anyhow::Error>(ms)
    });
    let mut read_ms = Vec::new();
    for _ in 0..16 {
        let start = Instant::now();
        let mut reader = pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout='500ms'")
            .execute(&mut *reader)
            .await?;
        let sequence: i64 =
            sqlx::query_scalar("SELECT catalog_index_prepare($1)")
                .bind(vec![id(10), id(11)])
                .fetch_one(&mut *reader)
                .await?;
        assert!(sequence > 0);
        let (count, widths, min): (i64,i64,i16) = sqlx::query_as("SELECT count(*),count(DISTINCT width),min(width) FROM tmdb_image_variants WHERE id=ANY($1)")
            .bind(&ids).fetch_one(&mut *reader).await?;
        assert_eq!((count, widths), (32, 1));
        assert!((403..420).contains(&min));
        reader.commit().await?;
        read_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        tokio::task::yield_now().await;
    }
    let write_ms =
        tokio::time::timeout(Duration::from_secs(10), writes).await???;
    let final_revisions = revisions(&pool).await?;
    for owner in &expected {
        assert!(final_revisions[owner] > indexed_revisions[owner]);
    }
    assert_eq!(final_revisions[&control], before[&control]);
    writer_pool.close().await;

    let evidence = json!({
        "synthetic_catalog":{"metadata_rows_per_relation":10000,"cast_rows_per_relation":100000,"profile_batch_size":32,"distinct_affected_archives":10,"unaffected_archive_controls":1},
        "baseline_plans":baseline_plans,"indexed_plans":indexed_plans,
        "first_owner_lookup_shared_blocks":{
            "before":blocks(&baseline_plans["first_archive_row_owners"]),
            "after":blocks(&indexed_plans["first_archive_row_owners"])
        },
        "owner_sequential_tuples":{"before":baseline_tuples,"after":indexed_tuples},
        "complete_owner_lookup_shared_blocks":{"before":baseline_blocks,"after":indexed_blocks},
        "actual_repository_upsert_ms":{"before":baseline_ms,"after":indexed_ms},
        "blocked_prepared_read_ms":blocked_read_ms,"blocked_read_sqlstate":"57014",
        "concurrent_prepared_read_ms":read_ms,"concurrent_actual_upsert_ms":write_ms,
        "all_owner_invalidations":true,"unaffected_archive_preserved":true,"returned_identity_order_preserved":true,"factual_noop_preserved":true,
        "live_database_or_media_used":false
    });
    eprintln!(
        "image owner shared blocks {baseline_blocks}->{indexed_blocks}; actual32-image upsert {baseline_ms:.3}->{indexed_ms:.3}ms; 10 dependent archives and 1 unaffected control preserved; 16 concurrent prepared reads succeeded"
    );
    if let Some(path) = std::env::var_os("FERREX_IMAGE_DEPENDENCY_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&evidence)?)?;
    }
    Ok(())
}
