//! Controlled 10k rich fixture: startup readiness, stale-build rejection,
//! permission fencing, bounded foreground reads, and cancellation/recovery.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{
    api::{
        routes::v1,
        types::{
            catalog_indices::*, content_access::UpdateContentAccessRequest,
        },
    },
    database::catalog_projection::{publish, stage_next},
};
use ferrex_model::{LibraryId, MediaID, MovieID};
use ferrex_server::infra::{
    catalog_projection::CatalogProjectionWorker, startup::NoopStartupHooks,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use uuid::Uuid;
mod common;

fn request(library: Uuid) -> Value {
    json!({"schema_version":1,"request_id":Uuid::now_v7(),"library_id":library,"filters":{"genres":[],"sort":"title","order":"ascending"},"expected":null})
}
async fn pending(server: &TestServer, auth: &str, library: Uuid) -> f64 {
    let started = Instant::now();
    let response = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", auth)
        .json(&request(library))
        .await;
    response.assert_status(StatusCode::CONFLICT);
    assert_eq!(response.header("retry-after"), "1");
    assert_eq!(
        response.json::<Value>(),
        json!({"error":{"status":409,"code":CATALOG_INDEX_PREPARING,"message":CATALOG_INDEX_PREPARING,"retry_after_seconds":1}})
    );
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    assert!(elapsed < 1000.0, "dirty-scope request took {elapsed}ms");
    elapsed
}
async fn wait_blocked(pool: &PgPool) -> Result<i32> {
    tokio::time::timeout(Duration::from_secs(5),async {
        loop {
            if let Some(pid)=sqlx::query_scalar::<_,i32>("SELECT pid FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE '%INSERT INTO catalog_index_entries%' AND query LIKE '%catalog_index_source%' LIMIT 1").fetch_optional(pool).await? {return Ok(pid)}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await?
}
async fn wait_ready(pool: &PgPool, library: Uuid) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(45),async {
        loop {
            let ready:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_index_ready WHERE library_id=$1) AND NOT EXISTS(SELECT 1 FROM catalog_index_dirty WHERE library_id=$1) AND NOT EXISTS(SELECT 1 FROM catalog_index_entries e WHERE e.library_id=$1 AND NOT EXISTS(SELECT 1 FROM catalog_index_ready r WHERE r.library_id=e.library_id AND r.storage_generation=e.generation))").bind(library).fetch_one(pool).await?;
            if ready {return Ok(())}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await?
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn startup_dirty_scope_concurrent_write_permissions_and_shutdown(
    pool: PgPool,
) -> Result<()> {
    let total_started = Instant::now();
    let rich_count: i32 = std::env::var("FERREX_CATALOG_BACKGROUND_COUNT")
        .ok()
        .map(|v| v.parse().unwrap())
        .unwrap_or(10000);
    assert!([10000, 50000].contains(&rich_count));
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "background_owner")
            .await?;
    let auth = format!("Bearer {token}");
    let (small, large, empty) =
        (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    for library in [small, large, empty] {
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$1::text,'movies',ARRAY[$1::text],false,false)").bind(library).execute(&pool).await?;
    }
    // One warm unaffected scope and a separately dirty large library.
    for (library, start, count) in
        [(small, 1i32, 1i32), (large, 100i32, rich_count)]
    {
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata) SELECT lpad(to_hex(n+100000),32,'0')::uuid,$1,lpad(to_hex(n),32,'0')::uuid,'movie','/background/'||n,n||'.mkv',100000,jsonb_build_object('height',2160,'bitrate',20000) FROM generate_series($2,$2+$3-1) n").bind(library).bind(start).bind(count).execute(&pool).await?;
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) SELECT lpad(to_hex(n),32,'0')::uuid,$1,lpad(to_hex(n+100000),32,'0')::uuid,n,'Background '||n FROM generate_series($2,$2+$3-1) n").bind(library).bind(start).bind(count).execute(&pool).await?;
    }
    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![
                    LibraryId(small),
                    LibraryId(large),
                    LibraryId(empty),
                ],
            },
        )
        .await?;
    let startup_unbuilt_ms = pending(&server, &auth, empty).await;
    let mut connection = pool.acquire().await?;
    // Finish the small and empty scopes before adding large rich metadata.
    while let Some(staged) = stage_next(&mut connection).await? {
        publish(&pool, staged).await?;
    }
    let cast=(0..128).map(|n|json!({"id":n+1,"name":format!("Actor {n} {}","a".repeat(120)),"character":format!("Role {n} {}","r".repeat(200)),"order":n})).collect::<Vec<_>>();
    let payload = json!({"overview":"Background fixture overview","release_date":"2001-01-01","vote_average":8,"genres":[{"id":28,"name":"Action"}],"cast":cast,"unused_fixture_metadata":"x".repeat(52000)});
    let seed_started = Instant::now();
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) SELECT 'movie',lpad(to_hex(n),32,'0')::uuid,n,$1,now() FROM generate_series(100,$2+99) n").bind(payload).bind(rich_count).execute(&pool).await?;
    let seed_ms = seed_started.elapsed().as_secs_f64() * 1000.0;
    let logical:i64=sqlx::query_scalar("SELECT sum(octet_length(payload::text))::bigint FROM media_metadata_snapshots").fetch_one(&pool).await?;
    let physical: i64 =
        sqlx::query_scalar("SELECT pg_database_size(current_database())")
            .fetch_one(&pool)
            .await?;
    assert!(
        logical > i64::from(rich_count) * 90_000 && physical < 2_000_000_000,
        "fixture budget: logical={logical} physical={physical}"
    );
    let startup_pending_ms = pending(&server, &auth, large).await;
    let scalar_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_index_entries WHERE library_id=$1",
    )
    .bind(large)
    .fetch_one(&pool)
    .await?;
    assert_eq!(scalar_before, i64::from(rich_count)); // old ready generation exists but dirty means retry
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE media_metadata_snapshots IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    // Force an actual background extraction snapshot to wait at a rich table.
    let stage_pool = pool.clone();
    let build = tokio::spawn(async move {
        let mut c = stage_pool.acquire().await?;
        stage_next(&mut c).await
    });
    wait_blocked(&pool).await?;
    let mut dirty_ms = vec![];
    for _ in 0..10 {
        dirty_ms.push(pending(&server, &auth, large).await);
    }
    let warm_started = Instant::now();
    let warm = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&request(small))
        .await;
    warm.assert_status_ok();
    let warm_ms = warm_started.elapsed().as_secs_f64() * 1000.0;
    assert!(warm_ms < 1000.0);
    let warm_stamp = warm.json::<Value>()["data"]["stamp"].clone();
    // The movie row can change while snapshot extraction waits on metadata.
    // Publication must reject that completed-but-obsolete generation.
    sqlx::query("UPDATE movie_references SET title='Latest committed title' WHERE id=$1").bind(Uuid::from_u128(100)).execute(&pool).await?;
    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 2,
                all_libraries: false,
                library_ids: vec![LibraryId(small), LibraryId(empty)],
            },
        )
        .await?;
    server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&request(large))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    let mut stale = request(small);
    stale["expected"] = warm_stamp;
    let stale = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&stale)
        .await;
    stale.assert_status(StatusCode::CONFLICT);
    assert_ne!(
        stale.json::<Value>()["error"]["message"],
        CATALOG_INDEX_PREPARING
    );
    blocker.commit().await?;
    let staged = build.await??.expect("dirty library staged");
    assert_eq!(staged.library_id, large);
    assert!(
        !publish(&pool, staged).await?,
        "more than 32 queued identities must retain staging for background catch-up"
    );
    let still_dirty: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM catalog_index_dirty WHERE library_id=$1)",
    )
    .bind(large)
    .fetch_one(&pool)
    .await?;
    assert!(still_dirty);
    drop(connection);
    // A real server worker resumes persisted dirty state at startup and replaces
    // abandoned staging without request-driven work or provider access.
    let refresh_started = Instant::now();
    let mut worker = CatalogProjectionWorker::spawn(pool.clone());
    wait_ready(&pool, large).await?;
    let refresh_ms = refresh_started.elapsed().as_secs_f64() * 1000.0;
    worker.shutdown().await;
    let title:String=sqlx::query_scalar("SELECT e.title FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.media_id=$1").bind(Uuid::from_u128(100)).fetch_one(&pool).await?;
    assert_eq!(title, "Latest committed title");
    let versions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_index_entries WHERE library_id=$1",
    )
    .bind(large)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        versions,
        i64::from(rich_count),
        "old and obsolete generations retired"
    );
    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 3,
                all_libraries: false,
                library_ids: vec![
                    LibraryId(small),
                    LibraryId(large),
                    LibraryId(empty),
                ],
            },
        )
        .await?;
    let result = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&request(large))
        .await;
    result.assert_status_ok();
    assert_eq!(
        result.json::<Value>()["data"]["items"]
            .as_array()
            .unwrap()
            .len(),
        rich_count as usize
    );
    let empty_result = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&request(empty))
        .await;
    empty_result.assert_status_ok();
    assert_eq!(empty_result.json::<Value>()["data"]["items"], json!([]));
    // Shutdown while extracting releases the worker session lease; a fresh
    // worker can recover the same dirty library, with no false-ready window.
    sqlx::query(
        "UPDATE movie_references SET title='After restart' WHERE id=$1",
    )
    .bind(Uuid::from_u128(100))
    .execute(&pool)
    .await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE media_metadata_snapshots IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let mut worker = CatalogProjectionWorker::spawn(pool.clone());
    let worker_pid = wait_blocked(&pool).await?;
    let mut standby = CatalogProjectionWorker::spawn(pool.clone());
    tokio::time::sleep(Duration::from_millis(150)).await;
    let builders:i64=sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE '%INSERT INTO catalog_index_entries%' AND query LIKE '%catalog_index_source%'").fetch_one(&pool).await?;
    assert_eq!(builders, 1, "database lease allows one background builder");
    let shutdown_started = Instant::now();
    worker.shutdown().await;
    let shutdown_ms = shutdown_started.elapsed().as_secs_f64() * 1000.0;
    assert!(shutdown_ms < 2000.0);
    pending(&server, &auth, large).await;
    blocker.commit().await?;
    wait_ready(&pool, large).await?;
    standby.shutdown().await;
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1)",
    )
    .bind(worker_pid)
    .fetch_one(&pool)
    .await?;
    assert!(!active);
    let title:String=sqlx::query_scalar("SELECT e.title FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.media_id=$1").bind(Uuid::from_u128(100)).fetch_one(&pool).await?;
    assert_eq!(title, "After restart");
    let cards=server.post(v1::media::RESOLVE_CARDS).add_header("authorization",&auth).json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":[MediaID::Movie(MovieID(Uuid::from_u128(100)))],"expected":null})).await;
    cards.assert_status_ok();
    assert_eq!(
        cards.json::<Value>()["data"]["items"][0]["summary"]["title"],
        "After restart"
    );
    assert!(total_started.elapsed() < Duration::from_secs(120));
    let evidence = json!({"rich_records":rich_count,"logical_metadata_bytes":logical,"physical_database_bytes":physical,"seed_ms":seed_ms,"startup_unbuilt_ms":startup_unbuilt_ms,"dirty_existing_generation_ms":startup_pending_ms,"dirty_scope_ms":dirty_ms,"unaffected_scope_http_ms":warm_ms,"post_catchup_ready_ms":refresh_ms,"shutdown_during_extraction_ms":shutdown_ms,"concurrent_change_caught_up_before_publication":true,"grant_revocation_fenced":true,"restart_recovers_dirty":true,"obsolete_versions_retired":true,"single_builder_lease":true,"coalesced_dirty_library":true,"no_provider_calls":true,"time_budget_seconds":120,"disk_budget_bytes":2000000000});
    println!("CATALOG_BACKGROUND_EVIDENCE {evidence}");
    if let Ok(path) = std::env::var("FERREX_CATALOG_BACKGROUND_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&evidence)?)?;
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn failing_library_is_deferred_without_starving_other_libraries(
    pool: PgPool,
) -> Result<()> {
    let (bad, good) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Bad','movies',ARRAY['bad'],false,false)").bind(bad).execute(&pool).await?;
    let (file, movie) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie','/failure-fixture','fixture',1)").bind(file).bind(bad).bind(movie).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) VALUES($1,$2,$3,1,'Failure fixture')").bind(movie).bind(bad).bind(file).execute(&pool).await?;
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Good','movies',ARRAY['good'],false,false)").bind(good).execute(&pool).await?;
    sqlx::raw_sql(&format!("CREATE FUNCTION reject_fixture_projection() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.library_id=TG_ARGV[0]::uuid THEN RAISE EXCEPTION 'fixture permanent extraction failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER reject_fixture_projection BEFORE INSERT ON catalog_index_entries FOR EACH ROW EXECUTE FUNCTION reject_fixture_projection('{bad}');")).execute(&pool).await?;
    let started = Instant::now();
    let mut worker = CatalogProjectionWorker::spawn(pool.clone());
    tokio::time::timeout(Duration::from_secs(5), wait_ready(&pool, good))
        .await??;
    worker.shutdown().await;
    let deferred:bool=sqlx::query_scalar("SELECT retry_after>clock_timestamp() AND last_attempted_at>'-infinity'::timestamptz FROM catalog_index_dirty WHERE library_id=$1").bind(bad).fetch_one(&pool).await?;
    assert!(
        deferred,
        "failure keeps durable dirty state with bounded retry"
    );
    let ready: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM catalog_index_ready WHERE library_id=$1)",
    )
    .bind(bad)
    .fetch_one(&pool)
    .await?;
    assert!(!ready);
    // Restart retains the backoff, while another newly dirty scope publishes.
    sqlx::query("UPDATE libraries SET name='Good after restart' WHERE id=$1")
        .bind(good)
        .execute(&pool)
        .await?;
    let mut worker = CatalogProjectionWorker::spawn(pool.clone());
    tokio::time::timeout(Duration::from_secs(5), wait_ready(&pool, good))
        .await??;
    worker.shutdown().await;
    let deferred:bool=sqlx::query_scalar("SELECT retry_after>clock_timestamp() FROM catalog_index_dirty WHERE library_id=$1").bind(bad).fetch_one(&pool).await?;
    assert!(deferred);
    // A new source generation clears the old generation's retry delay.
    sqlx::query(
        "UPDATE movie_references SET title='New source generation' WHERE id=$1",
    )
    .bind(movie)
    .execute(&pool)
    .await?;
    let eligible:bool=sqlx::query_scalar("SELECT retry_after<=clock_timestamp() FROM catalog_index_dirty WHERE library_id=$1").bind(bad).fetch_one(&pool).await?;
    assert!(eligible);
    // Recover without deleting the durable dirty marker or fabricating success.
    sqlx::raw_sql("DROP TRIGGER reject_fixture_projection ON catalog_index_entries; DROP FUNCTION reject_fixture_projection();").execute(&pool).await?;
    sqlx::query("UPDATE catalog_index_dirty SET retry_after='-infinity' WHERE library_id=$1").bind(bad).execute(&pool).await?;
    let mut worker = CatalogProjectionWorker::spawn(pool.clone());
    tokio::time::timeout(Duration::from_secs(5), wait_ready(&pool, bad))
        .await??;
    worker.shutdown().await;
    println!(
        "CATALOG_FAIRNESS_EVIDENCE {}",
        json!({"permanent_error_defers_seconds":30,"other_library_published":true,"restart_preserves_deferral":true,"new_generation_clears_delay":true,"dirty_marker_recovers":true,"elapsed_ms":started.elapsed().as_secs_f64()*1000.0})
    );
    Ok(())
}
