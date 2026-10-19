//! Exercise the captured person-upsert path against a synthetic credit corpus.
use anyhow::Result;
use ferrex_core::database::{
    catalog_projection::{publish, stage_next},
    repository_ports::tmdb_metadata::refresh_metadata_snapshot,
};
use ferrex_model::image::MediaImages;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::time::{Duration, Instant};
use uuid::Uuid;

fn state(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .map(|s| s.into_owned())
}

async fn lookup_plan(pool: &PgPool, person: Uuid) -> Result<Value> {
    // Exact canonical UUID lookup used by050 archive_row_owners(persons,...).
    Ok(sqlx::query_scalar("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON, TIMING FALSE) SELECT media_kind,media_id FROM media_credit_entries WHERE person_id=$1")
        .bind(person).fetch_one(pool).await?)
}

fn shared_blocks(plan: &Value) -> u64 {
    plan[0]["Plan"]["Shared Hit Blocks"].as_u64().unwrap_or(0)
        + plan[0]["Plan"]["Shared Read Blocks"].as_u64().unwrap_or(0)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn person_archive_backlinks_avoid_full_corpus_work_and_recover_publication(
    pool: PgPool,
) -> Result<()> {
    let library = Uuid::now_v7();
    let series = Uuid::now_v7();
    let poster = Uuid::now_v7();
    let padding_series = Uuid::now_v7();
    let padding_person = Uuid::now_v7();
    let absent_person = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$1::text,'tvshows',ARRAY['/synthetic/not-scanned'],false,false)").bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title,created_at) VALUES($1,$2,42,'Person epoch fixture',now())").bind(series).bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt,is_primary) VALUES($1,'poster','/synthetic-person-epoch-poster.jpg',$2,'series',400,600,0,0,true)").bind(poster).bind(series).execute(&pool).await?;
    sqlx::query("INSERT INTO persons(id,tmdb_id,name) VALUES($1,9999999,'Unrelated synthetic person')").bind(padding_person).execute(&pool).await?;
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('series',$1,9999999,'{}',now())").bind(padding_series).execute(&pool).await?;
    // Seed only this disposable database without invoking100000 per-row archive
    // callbacks. Restore the original callback before exercising production code.
    sqlx::query("ALTER TABLE media_credit_entries DISABLE TRIGGER archive_source_changed").execute(&pool).await?;
    sqlx::query("INSERT INTO media_credit_entries(media_kind,media_id,credit_kind,entry_index,person_tmdb_id,person_id) SELECT 'series',$1,'cast',g,9999999,$2 FROM generate_series(1,100000) g").bind(padding_series).bind(padding_person).execute(&pool).await?;
    sqlx::query("ALTER TABLE media_credit_entries ENABLE TRIGGER archive_source_changed").execute(&pool).await?;
    sqlx::query("ANALYZE media_credit_entries")
        .execute(&pool)
        .await?;
    // Prove the installed060 behavior first, then install the exact061 bytes.
    sqlx::query("DROP INDEX media_credit_entries_person_id_idx")
        .execute(&pool)
        .await?;
    let baseline_plan = lookup_plan(&pool, absent_person).await?;
    assert!(baseline_plan.to_string().contains("Seq Scan"));
    let baseline_blocks = shared_blocks(&baseline_plan);
    let original = json!({"id":42,"name":"Person epoch fixture","primary_poster_iid":poster,"images":MediaImages::default(),"cast":[],"crew":[],"external_ids":{},"metadata_coverage":[]});
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('series',$1,42,$2,now())").bind(series).bind(&original).execute(&pool).await?;
    let mut refreshed = original;
    refreshed["cast"] = Value::Array((0..128).map(|i| json!({"id":10000+i,"name":format!("Synthetic person {i}"),"character":format!("Role {i}"),"credit_id":format!("credit-{i}"),"order":i,"episode_count":7,"total_episode_count":47,"image_slot":u32::MAX})).collect());
    refreshed["metadata_coverage"] = json!([{"field":"cast","scope":"series_aggregate","fetched_at":1700000000}]);
    let start = Instant::now();
    refresh_metadata_snapshot(&pool, "series", series, 42, refreshed.clone())
        .await?;
    let baseline_refresh = start.elapsed();
    sqlx::raw_sql(include_str!(
        "../../ferrex-core/migrations/061_archive_person_dependency_index.sql"
    ))
    .execute(&pool)
    .await?;
    let indexed_plan = lookup_plan(&pool, absent_person).await?;
    assert!(
        indexed_plan
            .to_string()
            .contains("media_credit_entries_person_id_idx")
    );
    let indexed_blocks = shared_blocks(&indexed_plan);
    assert!(
        baseline_blocks > indexed_blocks.saturating_mul(10),
        "full-corpus lookup work must disappear: {baseline_blocks} -> {indexed_blocks}"
    );
    // Repeat the real person-upsert path with factual changes, not timestamp-only
    // no-ops. Identity/credit cardinality and the enclosing atomic fence remain.
    for person in refreshed["cast"].as_array_mut().unwrap() {
        person["name"] = json!(format!("Updated {}", person["id"]));
    }
    refreshed["metadata_coverage"][0]["fetched_at"] = json!(1700000001);
    let start = Instant::now();
    refresh_metadata_snapshot(&pool, "series", series, 42, refreshed).await?;
    let indexed_refresh = start.elapsed();
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM media_credit_entries WHERE media_kind='series' AND media_id=$1").bind(series).fetch_one(&pool).await?;
    assert_eq!(count, 128);
    // The index may reduce work; it must never make uncommitted source facts
    // readable or weaken the original060 epoch/reader correctness contract.
    let mut writer = pool.begin().await?;
    sqlx::query("UPDATE persons SET name='Final synthetic person fact' WHERE tmdb_id=10000").execute(&mut *writer).await?;
    let mut reader = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout='50ms'")
        .execute(&mut *reader)
        .await?;
    let error =
        sqlx::query("SELECT sequence FROM catalog_index_state FOR SHARE")
            .execute(&mut *reader)
            .await
            .unwrap_err();
    assert_eq!(state(&error).as_deref(), Some("57014"));
    reader.rollback().await?;
    writer.commit().await?;
    let mut connection = pool.acquire().await?;
    let staged = stage_next(&mut connection)
        .await?
        .expect("source changes stay dirty until publication");
    assert!(publish(&pool, staged).await?);
    let prepared: i64 = tokio::time::timeout(
        Duration::from_millis(500),
        sqlx::query_scalar("SELECT catalog_index_prepare($1)")
            .bind(vec![library])
            .fetch_one(&pool),
    )
    .await??;
    assert!(
        prepared > 0,
        "committed source must recover through normal publication"
    );
    eprintln!(
        "person dependency lookup shared blocks {baseline_blocks}->{indexed_blocks}; actual128-credit refresh {baseline_refresh:?}->{indexed_refresh:?}; exact source epoch blocks before commit then publication/read recover"
    );
    Ok(())
}
