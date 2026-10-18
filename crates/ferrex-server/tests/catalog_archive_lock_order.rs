//! Reproduce the live catalog/archive wait cycle with two synthetic writers.
use anyhow::Result;
use ferrex_model::image::MediaImages;
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

async fn blocked_by(pool: &PgPool, waiter: i32, owner: i32) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let waiting: bool =
                sqlx::query_scalar("SELECT $1=ANY(pg_blocking_pids($2))")
                    .bind(owner)
                    .bind(waiter)
                    .fetch_one(pool)
                    .await?;
            if waiting {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await??;
    Ok(())
}

async fn fixture(pool: &PgPool) -> Result<[(Uuid, Uuid); 2]> {
    let mut identities = [(Uuid::nil(), Uuid::nil()); 2];
    for identity in &mut identities {
        let library = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$1::text,'movies',ARRAY['/synthetic/not-scanned'],false,false)").bind(library).execute(pool).await?;
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$2,'movie',$1::text,'fixture.mkv',1)").bind(file).bind(library).execute(pool).await?;
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) VALUES($1,$1,$2,1,'Synthetic lock fixture')").bind(library).bind(file).execute(pool).await?;
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,1,'{}',now())").bind(library).execute(pool).await?;
        *identity = (library, file);
    }
    Ok(identities)
}

fn state(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .map(|s| s.into_owned())
}

async fn competing_writers(
    pool: &PgPool,
    ids: [(Uuid, Uuid); 2],
    fixed: bool,
) -> Result<()> {
    let mut a = pool.begin().await?;
    sqlx::query("SET LOCAL deadlock_timeout='100ms'")
        .execute(&mut *a)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='3s'")
        .execute(&mut *a)
        .await?;
    let a_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *a)
        .await?;
    sqlx::query("UPDATE media_files SET file_size=file_size+1 WHERE id=$1")
        .bind(ids[0].1)
        .execute(&mut *a)
        .await?;

    let (pid_tx, pid_rx) = tokio::sync::oneshot::channel();
    let worker_pool = pool.clone();
    let b = tokio::spawn(async move {
        let mut b = worker_pool.begin().await?;
        sqlx::query("SET LOCAL deadlock_timeout='100ms'")
            .execute(&mut *b)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='3s'")
            .execute(&mut *b)
            .await?;
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *b)
            .await?;
        let _ = pid_tx.send(pid);
        let update = sqlx::query(
            "UPDATE media_files SET file_size=file_size+1 WHERE id=$1",
        )
        .bind(ids[1].1)
        .execute(&mut *b)
        .await;
        match update {
            Ok(_) => {
                b.commit().await?;
                Ok::<_, sqlx::Error>(None)
            }
            Err(error) => {
                let code = state(&error);
                b.rollback().await?;
                Ok(code)
            }
        }
    });
    let b_pid = pid_rx.await?;
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let waiting: bool =
                sqlx::query_scalar("SELECT $1=ANY(pg_blocking_pids($2))")
                    .bind(a_pid)
                    .bind(b_pid)
                    .fetch_one(pool)
                    .await?;
            if waiting {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await??;
    // Baseline B already owns archive B and waits for A's epoch. A's next
    // metadata write needs archive B: the same archive/epoch cycle as the logs.
    // With the BEFORE STATEMENT fence, B waits before owning source/archive B.
    let updated = sqlx::query("UPDATE media_metadata_snapshots SET payload=jsonb_build_object('overview',$2::text) WHERE media_id=$1")
        .bind(ids[1].0).bind(if fixed { "fixed writer" } else { "baseline writer" }).execute(&mut *a).await;
    let a_error = updated.as_ref().err().and_then(state);
    if updated.is_ok() {
        if fixed {
            // Prepared readers must still wait for the uncommitted writer's
            // exact epoch; the repair cannot make stale publication readable.
            let mut read = pool.begin().await?;
            sqlx::query("SET LOCAL statement_timeout='50ms'")
                .execute(&mut *read)
                .await?;
            let blocked = sqlx::query_scalar::<_, i64>(
                "SELECT catalog_index_prepare($1)",
            )
            .bind(vec![ids[0].0])
            .fetch_one(&mut *read)
            .await
            .unwrap_err();
            assert_eq!(state(&blocked).as_deref(), Some("57014"));
            read.rollback().await?;
        }
        a.commit().await?;
    } else {
        a.rollback().await?;
    }
    let b_error = tokio::time::timeout(Duration::from_secs(3), b).await???;
    if fixed {
        assert!(
            a_error.is_none() && b_error.is_none(),
            "fixed writer errors: {a_error:?} {b_error:?}"
        );
    } else {
        assert!(
            a_error.as_deref() == Some("40P01")
                || b_error.as_deref() == Some("40P01"),
            "baseline must reproduce the observed deadlock: {a_error:?} {b_error:?}"
        );
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn source_writers_take_epoch_before_archive_and_preserve_reader_fence(
    pool: PgPool,
) -> Result<()> {
    let ids = fixture(&pool).await?;
    // Disable only the additive repair inside this disposable test DB to prove
    // the original lock cycle, then install the exact migration bytes again.
    sqlx::raw_sql("DO $$DECLARE source regclass; BEGIN FOR source IN SELECT tgrelid::regclass FROM pg_trigger WHERE tgname='zz_catalog_archive_writer_fence' LOOP EXECUTE format('DROP TRIGGER zz_catalog_archive_writer_fence ON %s',source); END LOOP; END $$").execute(&pool).await?;
    competing_writers(&pool, ids, false).await?;
    sqlx::query("DROP FUNCTION catalog_archive_writer_fence()")
        .execute(&pool)
        .await?;
    sqlx::raw_sql(include_str!(
        "../../ferrex-core/migrations/060_catalog_archive_writer_lock_order.sql"
    ))
    .execute(&pool)
    .await?;
    competing_writers(&pool, ids, true).await?;
    eprintln!(
        "baseline40P01 reproduced; exact migration lets both source writers commit while prepared reads still block on uncommitted epoch"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn real_metadata_refresh_enters_epoch_before_canonical_and_snapshot_locks(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::database::repository_ports::tmdb_metadata::refresh_metadata_snapshot;
    use sqlx::postgres::PgPoolOptions;
    let library = Uuid::now_v7();
    let series = Uuid::now_v7();
    let poster = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$1::text,'tvshows',ARRAY['/synthetic/not-scanned'],false,false)").bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title,created_at) VALUES($1,$2,42,'Refresh fixture',now())").bind(series).bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt,is_primary) VALUES($1,'poster','/synthetic-poster.jpg',$2,'series',400,600,0,0,true)").bind(poster).bind(series).execute(&pool).await?;
    let original = serde_json::json!({"id":42,"name":"Refresh fixture","primary_poster_iid":poster,"images":MediaImages::default(),"cast":[],"crew":[],"external_ids":{},"metadata_coverage":[]});
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('series',$1,42,$2,now())").bind(series).bind(&original).execute(&pool).await?;

    // Recreate the reviewed old entry order with migration060 active: canonical
    // first, then another writer obtains the epoch and waits on canonical.
    let mut old_refresh = pool.begin().await?;
    sqlx::query("SET LOCAL deadlock_timeout='100ms'")
        .execute(&mut *old_refresh)
        .await?;
    sqlx::query("SET LOCAL statement_timeout='3s'")
        .execute(&mut *old_refresh)
        .await?;
    let owner: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *old_refresh)
        .await?;
    sqlx::query("SELECT tmdb_id FROM series WHERE id=$1 FOR UPDATE")
        .bind(series)
        .execute(&mut *old_refresh)
        .await?;
    let (pid_tx, pid_rx) = tokio::sync::oneshot::channel();
    let other = pool.clone();
    let writer = tokio::spawn(async move {
        let mut tx = other.begin().await?;
        sqlx::query("SET LOCAL deadlock_timeout='100ms'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout='3s'")
            .execute(&mut *tx)
            .await?;
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await?;
        let _ = pid_tx.send(pid);
        let update = sqlx::query(
            "UPDATE series SET title='Concurrent canonical writer' WHERE id=$1",
        )
        .bind(series)
        .execute(&mut *tx)
        .await;
        match update {
            Ok(_) => {
                tx.commit().await?;
                Ok::<_, sqlx::Error>(None)
            }
            Err(e) => {
                let code = state(&e);
                tx.rollback().await?;
                Ok(code)
            }
        }
    });
    blocked_by(&pool, pid_rx.await?, owner).await?;
    let update=sqlx::query("UPDATE media_metadata_snapshots SET fetched_at=clock_timestamp() WHERE media_kind='series' AND media_id=$1").bind(series).execute(&mut *old_refresh).await;
    let refresh_error = update.as_ref().err().and_then(state);
    if update.is_ok() {
        old_refresh.commit().await?;
    } else {
        old_refresh.rollback().await?;
    }
    let writer_error =
        tokio::time::timeout(Duration::from_secs(3), writer).await???;
    assert!(
        refresh_error.as_deref() == Some("40P01")
            || writer_error.as_deref() == Some("40P01"),
        "pre-DML baseline must reproduce the R1 cycle"
    );

    // Keep snapshot busy without the epoch as a synthetic gate. The actual
    // production refresh must own epoch+canonical before it reaches this gate.
    let mut gate = pool.begin().await?;
    let gate_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    sqlx::query("SELECT payload FROM media_metadata_snapshots WHERE media_kind='series' AND media_id=$1 FOR UPDATE").bind(series).execute(&mut *gate).await?;
    let refresh_pool = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|c, _| {
            Box::pin(async move {
                sqlx::query("SET search_path=ferrex,public")
                    .execute(&mut *c)
                    .await?;
                sqlx::query("SET statement_timeout='3s'").execute(c).await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let refresh_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&refresh_pool)
        .await?;
    let mut refreshed = original.clone();
    refreshed["overview"] =
        serde_json::json!("Refreshed under epoch-first entry");
    let actual_pool = refresh_pool.clone();
    let refresh = tokio::spawn(async move {
        refresh_metadata_snapshot(&actual_pool, "series", series, 42, refreshed)
            .await
    });
    blocked_by(&pool, refresh_pid, gate_pid).await?;
    // Before any competing DML exists, this actual refresh is already waiting
    // for snapshot while holding the epoch. The old pre-DML entry left it free.
    let mut epoch_probe = pool.begin().await?;
    let epoch_error = sqlx::query(
        "SELECT sequence FROM catalog_index_state FOR SHARE NOWAIT",
    )
    .execute(&mut *epoch_probe)
    .await
    .unwrap_err();
    assert_eq!(state(&epoch_error).as_deref(), Some("55P03"));
    epoch_probe.rollback().await?;
    let (pid_tx, pid_rx) = tokio::sync::oneshot::channel();
    let other = pool.clone();
    let writer = tokio::spawn(async move {
        let mut tx = other.begin().await?;
        sqlx::query("SET LOCAL statement_timeout='3s'")
            .execute(&mut *tx)
            .await?;
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await?;
        let _ = pid_tx.send(pid);
        sqlx::query("UPDATE series SET title='Concurrent canonical writer after refresh' WHERE id=$1").bind(series).execute(&mut *tx).await?;
        tx.commit().await
    });
    let writer_pid = pid_rx.await?;
    blocked_by(&pool, writer_pid, refresh_pid).await?;
    gate.commit().await?;
    tokio::time::timeout(Duration::from_secs(3), refresh).await???;
    tokio::time::timeout(Duration::from_secs(3), writer).await???;
    let saved:serde_json::Value=sqlx::query_scalar("SELECT payload FROM media_metadata_snapshots WHERE media_kind='series' AND media_id=$1").bind(series).fetch_one(&pool).await?;
    assert_eq!(saved["overview"], "Refreshed under epoch-first entry");
    assert_eq!(saved["primary_poster_iid"], original["primary_poster_iid"]);
    let mut wrong_identity = original;
    wrong_identity["id"] = serde_json::json!(99);
    let invalid = refresh_metadata_snapshot(
        &refresh_pool,
        "series",
        series,
        99,
        wrong_identity,
    )
    .await;
    assert!(
        invalid
            .unwrap_err()
            .to_string()
            .contains("Canonical TMDB identity changed"),
        "canonical identity rejection must remain intact"
    );
    refresh_pool.close().await;
    eprintln!(
        "R1 pre-DML40P01 reproduced; actual refresh enters epoch first, both writers commit, artwork identity retained"
    );
    Ok(())
}
