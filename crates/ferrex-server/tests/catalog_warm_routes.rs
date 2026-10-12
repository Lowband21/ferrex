//! Real migration/owner/partial-publication and lost-COMMIT-ACK boundaries.
use anyhow::{Context, Result};
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{
    api::{routes::v1, types::content_access::UpdateContentAccessRequest},
    database::{
        catalog_migrations::run_guarded,
        catalog_projection::{publish, publish_observed, stage_next},
    },
};
use ferrex_model::{LibraryId, MediaID, MovieID, SeriesID};
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::{
    PgPool, Row,
    migrate::Migrator,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use std::{
    net::SocketAddr,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UnixStream},
    sync::{Notify, Semaphore},
};
use uuid::Uuid;
#[path = "fixtures/catalog.rs"]
mod catalog_fixture;
#[path = "fixtures/catalog_gate_proxy.rs"]
mod catalog_gate_proxy;
mod common;
fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}
async fn prior_migrator(max: i64) -> Result<(Migrator, tempfile::TempDir)> {
    let dir = tempfile::tempdir()?;
    for entry in std::fs::read_dir(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../ferrex-core/migrations"),
    )? {
        let p = entry?.path();
        let name = p.file_name().unwrap().to_string_lossy();
        if name
            .split('_')
            .next()
            .and_then(|v| v.parse::<i64>().ok())
            .is_some_and(|v| v <= max)
        {
            std::fs::copy(&p, dir.path().join(p.file_name().unwrap()))?;
        }
    }
    Ok((Migrator::new(dir.path()).await?, dir))
}
#[sqlx::test(migrations = false)]
async fn migration_adoption_excludes_old_workers_and_rebuilds_retained_046_stage(
    pool: PgPool,
) -> Result<()> {
    let (old, _files) = prior_migrator(46).await?;
    let mut connection = pool.acquire().await?;
    connection.close_on_drop();
    // Establish the application search path before SQLx creates its ledger;
    // 002 changes session search_path, so a public ledger would split adoption.
    sqlx::raw_sql(
        "CREATE SCHEMA IF NOT EXISTS ferrex; SET search_path=ferrex,public",
    )
    .execute(&mut *connection)
    .await?;
    run_guarded(connection, &old).await?;
    let ledgers: Vec<String> = sqlx::query_scalar(
        "SELECT table_schema FROM information_schema.tables WHERE table_name='_sqlx_migrations' ORDER BY table_schema")
        .fetch_all(&pool).await?;
    assert_eq!(ledgers, vec!["ferrex"]);
    let (movies, series, hidden) =
        (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    catalog_fixture::seed(&pool, movies, series, hidden).await?;
    sqlx::query(
        "UPDATE movie_references SET theme_color='#445566' WHERE id=$1",
    )
    .bind(id(3))
    .execute(&pool)
    .await?;
    let old_token: i64 =
        sqlx::query_scalar("SELECT sequence FROM catalog_index_state")
            .fetch_one(&pool)
            .await?;
    sqlx::query("INSERT INTO catalog_index_entries SELECT s.*,$2::bigint FROM catalog_index_source s WHERE library_id=$1").bind(movies).bind(old_token).execute(&pool).await?;
    sqlx::query("INSERT INTO catalog_index_staging(library_id,generation,snapshot_sequence) VALUES($1,$2,$2)").bind(movies).bind(old_token).execute(&pool).await?;
    // Keep already-parsed PostgreSQL statements across the DDL as well as
    // checking a newly-started old process after adoption.
    let legacy_sql = [
        "DELETE FROM catalog_index_entries e WHERE NOT EXISTS(SELECT 1 FROM catalog_index_ready r WHERE r.library_id=e.library_id AND r.generation=e.generation) AND NOT EXISTS(SELECT 1 FROM catalog_index_staging s WHERE s.library_id=e.library_id AND s.generation=e.generation)",
        "UPDATE catalog_index_dirty SET last_attempted_at=clock_timestamp() RETURNING generation",
        "SELECT e.* FROM catalog_index_entries e JOIN catalog_index_ready r USING(library_id,generation)",
    ];
    let mut legacy_connection = pool.acquire().await?;
    legacy_connection.close_on_drop();
    for (n, legacy) in legacy_sql.iter().enumerate() {
        sqlx::query(&format!("PREPARE legacy_{n} AS {legacy}"))
            .execute(&mut *legacy_connection)
            .await?;
    }
    let mut owner = pool.acquire().await?;
    owner.close_on_drop();
    for key in [764835091234i64, 764835091235] {
        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(key)
            .execute(&mut *owner)
            .await?;
        assert!(
            run_guarded(pool.acquire().await?, &ferrex_core::MIGRATOR)
                .await
                .is_err()
        );
        let version: i64 =
            sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations")
                .fetch_one(&pool)
                .await?;
        assert_eq!(
            version, 46,
            "the exclusion must happen BEFORE047 touches retained work"
        );
        let retained: i64 = sqlx::query_scalar(
            "SELECT generation FROM catalog_index_staging WHERE library_id=$1",
        )
        .bind(movies)
        .fetch_one(&pool)
        .await?;
        assert_eq!(retained, old_token);
        sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(key)
            .execute(&mut *owner)
            .await?;
    }
    // A publication backend can outlive its worker lease during shutdown.
    // Simulate that drain and require adoption to wait and then succeed.
    sqlx::query("SELECT pg_advisory_lock(764835091235::bigint)")
        .execute(&mut *owner)
        .await?;
    let draining = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        sqlx::query("SELECT pg_advisory_unlock(764835091235::bigint)")
            .execute(&mut *owner)
            .await
    });
    let drain_started = tokio::time::Instant::now();
    run_guarded(pool.acquire().await?, &ferrex_core::MIGRATOR).await?;
    assert!(drain_started.elapsed() >= Duration::from_millis(100));
    assert!(drain_started.elapsed() < Duration::from_secs(3));
    draining.await??;
    let stages: i64 =
        sqlx::query_scalar("SELECT count(*) FROM catalog_index_staging")
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        stages, 0,
        "047 must discard the retained row shape before poster adoption"
    );
    catalog_fixture::refresh(&pool).await?;
    let theme:String=sqlx::query_scalar("SELECT e.theme_color FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.kind='movie' AND e.media_id=$1").bind(id(3)).fetch_one(&pool).await?;
    assert_eq!(theme, "#445566");
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM catalog_index_entries")
            .fetch_one(&pool)
            .await?;
    for (n, legacy) in legacy_sql.iter().enumerate() {
        for cached in [false, true] {
            let statement = if cached {
                format!("EXECUTE legacy_{n}")
            } else {
                (*legacy).into()
            };
            let err = sqlx::query(&statement)
                .execute(&mut *legacy_connection)
                .await
                .unwrap_err();
            assert!(
                matches!(
                    err.as_database_error().and_then(|e| e.code()).as_deref(),
                    Some("42703" | "0A000")
                ),
                "old parsed and newly prepared worker/read SQL must fail closed: {err}"
            );
        }
    }
    assert_eq!(
        count,
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM catalog_index_entries"
        )
        .fetch_one(&pool)
        .await?
    );
    assert!(
        matches!(run_guarded(pool.acquire().await?,&old).await,Err(sqlx::migrate::MigrateError::VersionMissing(v)) if v>=47)
    );
    println!(
        "CATALOG_ADOPTION_EVIDENCE {}",
        json!({"old_owner_and_publication_block_entire_pending_chain":true,"retained046_stage_discarded_by047":true,"poster_shape_rebuilt":true,"legacy_sql_rejected_before_mutation":true,"already_parsed_legacy_statements_rejected":true,"older_migrator_fails_closed":true,"bounded_publication_drain_retry":true})
    );
    Ok(())
}
/// Delay real lock-success packets, including a second gate after the first
/// session lock is already owned. Refusal must close the backend, not run SQL
/// unlocks or migrate after a late response becomes available.
#[sqlx::test(migrations = false)]
async fn migration_gate_delayed_success_cannot_overrun_deadline_or_reuse_socket(
    pool: PgPool,
) -> Result<()> {
    let (old, _files) = prior_migrator(46).await?;
    let mut initial = pool.acquire().await?;
    initial.close_on_drop();
    sqlx::raw_sql(
        "CREATE SCHEMA IF NOT EXISTS ferrex; SET search_path=ferrex,public",
    )
    .execute(&mut *initial)
    .await?;
    run_guarded(initial, &old).await?;
    let mut cases = Vec::new();
    for stall_gate in [1, 2] {
        let observation = catalog_gate_proxy::Observation::new();
        let (proxy, proxy_task) =
            catalog_gate_proxy::connect(&pool, stall_gate, observation.clone())
                .await?;
        let mut connection = proxy.acquire().await?;
        connection.close_on_drop();
        let backend: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *connection)
            .await?;
        let started = tokio::time::Instant::now();
        // Poll the same migration future locally: production does not require
        // SQLx Migrator's generic Acquire future to satisfy tokio::spawn's Send
        // bound. The real proxy/backend still run concurrently.
        let attempt = run_guarded(connection, &ferrex_core::MIGRATOR);
        tokio::pin!(attempt);
        tokio::select! {
            result = &mut attempt => {
                anyhow::bail!("migration finished before the real stalled lock response: {result:?}");
            },
            held = tokio::time::timeout(Duration::from_secs(2), observation.held.notified()) => { held?; },
        }
        let held: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_locks WHERE pid=$1 AND locktype='advisory' AND granted")
            .bind(backend).fetch_one(&pool).await?;
        assert_eq!(
            held, stall_gate as i64,
            "real backend must own the unacknowledged lock"
        );
        let result =
            tokio::time::timeout(Duration::from_secs(4), &mut attempt).await?;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert!(
            matches!(
                result,
                Err(sqlx::migrate::MigrateError::Execute(
                    sqlx::Error::PoolTimedOut
                ))
            ),
            "a delayed real success must time out, not enter migrations: {result:?}"
        );
        assert!(
            (2900.0..3200.0).contains(&elapsed_ms),
            "absolute shared3s window: {elapsed_ms}"
        );
        tokio::time::timeout(Duration::from_millis(500), async {
            loop {
                let alive:bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1)")
                    .bind(backend).fetch_one(&pool).await?;
                if !alive { break; }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Ok::<_,sqlx::Error>(())
        }).await??;
        assert!(
            !observation.response_released.load(Ordering::Acquire),
            "socket must close before the late success packet"
        );
        assert!(
            !observation.unlock_sql_after_stall.load(Ordering::Acquire),
            "no cleanup SQL on the uncertain stream"
        );
        let version: i64 =
            sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations")
                .fetch_one(&pool)
                .await?;
        assert_eq!(version, 46, "deadline refusal precedes047 schema mutation");
        let mut replacement = pool.acquire().await?;
        replacement.close_on_drop();
        for key in [764835091234i64, 764835091235] {
            assert!(
                sqlx::query_scalar::<_, bool>(
                    "SELECT pg_try_advisory_lock($1)"
                )
                .bind(key)
                .fetch_one(&mut *replacement)
                .await?
            );
        }
        drop(replacement);
        proxy.close().await;
        tokio::time::timeout(Duration::from_millis(500), proxy_task).await??;
        cases.push(json!({"stalled_gate":stall_gate,"backend_owned_locks_before_timeout":held,"elapsed_ms":elapsed_ms,"old_backend_gone":true,"cleanup_sql_sent":false,"late_success_accepted":false,"migration_version_after":version,"replacement_acquired_both_gates":true}));
    }
    println!(
        "CATALOG_MIGRATION_DEADLINE_EVIDENCE {}",
        json!({"cases":cases})
    );
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn warm_partial_storage_and_season_owner_moves_preserve_fences(
    pool: PgPool,
) -> Result<()> {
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
        common::create_test_account(&server, &state, "warm_owner").await?;
    let auth = format!("Bearer {token}");
    let (movies, a, hidden, b) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    catalog_fixture::seed(&pool, movies, a, hidden).await?;
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Season owner B','tvshows',ARRAY['local'],false,false)").bind(b).execute(&pool).await?;
    let second = id(90002);
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,90002,'Second series')").bind(second).bind(b).execute(&pool).await?;
    for (season, series, library, number, episode, file) in [
        (id(90003), id(1), a, 2, id(90004), id(90005)),
        (id(90006), second, b, 3, id(90007), id(90008)),
    ] {
        sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id) VALUES($1,$2,$3,$4,90002)").bind(season).bind(series).bind(library).bind(number as i16).execute(&pool).await?;
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,$4,1)").bind(file).bind(library).bind(episode).bind(format!("/warm/{episode}")).execute(&pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,$5,1,90002)").bind(episode).bind(series).bind(season).bind(file).bind(number as i16).execute(&pool).await?;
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
                    LibraryId(movies),
                    LibraryId(a),
                    LibraryId(b),
                ],
            },
        )
        .await?;
    let request = || json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":[MediaID::Series(SeriesID(id(1))),MediaID::Series(SeriesID(second))],"expected":null});
    catalog_fixture::refresh(&pool).await?;
    let before = server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&request())
        .await;
    before.assert_status_ok();
    assert_eq!(
        before.json::<Value>()["data"]["items"][0]["summary"]["available_seasons"],
        2
    );
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE season_references SET series_id=$1,library_id=$2,tmdb_series_id=90002 WHERE id=$3").bind(second).bind(b).bind(id(22797)).execute(&mut *tx).await?;
    sqlx::query("UPDATE episode_references SET series_id=$1,tmdb_series_id=90002 WHERE season_id=$2").bind(second).bind(id(22797)).execute(&mut *tx).await?;
    sqlx::query("UPDATE media_files SET library_id=$1 WHERE id=$2")
        .bind(b)
        .bind(id(12797))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    for (library, media) in [(a, id(1)), (b, second)] {
        assert!(sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM catalog_index_journal WHERE library_id=$1 AND kind='series' AND media_id=$2)").bind(library).bind(media).fetch_one(&pool).await?);
    }
    catalog_fixture::refresh(&pool).await?;
    let moved = server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&request())
        .await;
    moved.assert_status_ok();
    let moved = moved.json::<Value>();
    assert_eq!(moved["data"]["items"][0]["summary"]["available_seasons"], 1);
    assert_eq!(moved["data"]["items"][1]["summary"]["available_seasons"], 2);
    assert_eq!(moved["data"]["items"][1]["library_id"], json!(LibraryId(b)));
    sqlx::query("DELETE FROM season_references WHERE id=$1")
        .bind(id(22797))
        .execute(&pool)
        .await?;
    catalog_fixture::refresh(&pool).await?;
    let deleted = server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&request())
        .await;
    deleted.assert_status_ok();
    assert_eq!(
        deleted.json::<Value>()["data"]["items"][1]["summary"]["available_seasons"],
        1
    );
    let storage:i64=sqlx::query_scalar("SELECT storage_generation FROM catalog_index_ready WHERE library_id=$1").bind(movies).fetch_one(&pool).await?;
    let ids = (2..203).map(id).collect::<Vec<_>>();
    sqlx::query("UPDATE movie_references SET title='Private partial warm update' WHERE id=ANY($1)").bind(&ids).execute(&pool).await?;
    let mut connection = pool.acquire().await?;
    let work = stage_next(&mut connection).await?.unwrap();
    assert!(work.warm);
    assert_eq!(work.storage_generation, storage);
    assert!(
        !publish(&pool, work).await?,
        "more than32 residual points stay dirty"
    );
    let raw:i64=sqlx::query_scalar("SELECT count(*) FROM catalog_index_entries WHERE library_id=$1 AND title='Private partial warm update'").bind(movies).fetch_one(&pool).await?;
    assert_eq!(raw, 128);
    let card_request = json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":[MediaID::Movie(MovieID(id(2)))],"expected":null});
    server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&card_request)
        .await
        .assert_status(StatusCode::CONFLICT);
    server.post(v1::libraries::ALL_INDICES).add_header("authorization",&auth).json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"library_id":LibraryId(movies),"filters":{"genres":[]},"expected":null})).await.assert_status(StatusCode::CONFLICT);
    drop(connection);
    catalog_fixture::refresh(&pool).await?;
    let after:i64=sqlx::query_scalar("SELECT storage_generation FROM catalog_index_ready WHERE library_id=$1").bind(movies).fetch_one(&pool).await?;
    assert_eq!(after, storage);
    let card = server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&card_request)
        .await;
    card.assert_status_ok();
    assert_eq!(
        card.json::<Value>()["data"]["items"][0]["summary"]["title"],
        "Private partial warm update"
    );
    println!(
        "CATALOG_WARM_OWNER_EVIDENCE {}",
        json!({"season_move_retains_both_owners":true,"season_delete_updates_surviving_owner":true,"committed_partial_batch_private":true,"partial_batch_rows":raw,"warm_storage_generation_unchanged":true})
    );
    Ok(())
}

/// Only the owned Unix PostgreSQL fixture is upstream. Suppress a server
/// CommandComplete(COMMIT) packet AFTER durable commit, never fake a SQL result.
async fn ack_proxy(
    pool: &PgPool,
    armed: Arc<AtomicBool>,
    committed: Arc<Notify>,
    release: Arc<Semaphore>,
) -> Result<(PgPool, tokio::task::JoinHandle<()>)> {
    let base = pool.connect_options();
    let directory = base
        .get_socket()
        .map(|p| p.as_path())
        .unwrap_or_else(|| Path::new(base.get_host()));
    let socket = directory.join(format!(".s.PGSQL.{}", base.get_port()));
    assert!(
        std::fs::metadata(&socket)?.file_type().is_socket(),
        "test requires owned Unix PostgreSQL"
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let task = tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let socket = socket.clone();
            let armed = armed.clone();
            let committed = committed.clone();
            let release = release.clone();
            tokio::spawn(async move {
                // Match SQLx's TCP setup: do not inject Nagle/delayed-ACK
                // latency into the unchanged 500ms publication budget.
                let nodelay_before =
                    client.nodelay().expect("ACK proxy TCP option");
                client.set_nodelay(true).expect("ACK proxy TCP_NODELAY");
                let nodelay_after =
                    client.nodelay().expect("ACK proxy TCP option");
                assert!(nodelay_after);
                println!(
                    "CATALOG_ACK_PROXY_TRANSPORT {}",
                    json!({"tcp_nodelay_before":nodelay_before,"tcp_nodelay_after":nodelay_after,"whole_postgres_frame_write":true})
                );
                let Ok(upstream) = UnixStream::connect(socket).await else {
                    return;
                };
                let (mut cr, mut cw) = client.into_split();
                let (mut sr, mut sw) = upstream.into_split();
                let forward = tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut cr, &mut sw).await;
                });
                loop {
                    let Ok(tag) = sr.read_u8().await else { break };
                    let Ok(length) = sr.read_u32().await else {
                        break;
                    };
                    if !(4..=16 * 1024 * 1024).contains(&length) {
                        break;
                    }
                    let mut payload = vec![0; length as usize - 4];
                    if sr.read_exact(&mut payload).await.is_err() {
                        break;
                    }
                    if tag == b'C'
                        && payload == b"COMMIT\0"
                        && armed.swap(false, Ordering::AcqRel)
                    {
                        committed.notify_one();
                        let Ok(permit) = release.acquire().await else {
                            break;
                        };
                        permit.forget();
                        break;
                    }
                    let mut frame = Vec::with_capacity(1 + length as usize);
                    frame.push(tag);
                    frame.extend_from_slice(&length.to_be_bytes());
                    frame.extend_from_slice(&payload);
                    if cw.write_all(&frame).await.is_err() {
                        break;
                    }
                }
                forward.abort();
                let _ = forward.await;
                let _ = cw.shutdown().await;
            });
        }
    });
    let options = PgConnectOptions::new()
        .host("127.0.0.1")
        .port(port)
        .username(base.get_username())
        .database(base.get_database().unwrap())
        .ssl_mode(PgSslMode::Disable)
        .options([("search_path", "ferrex,public")]);
    let proxy = PgPoolOptions::new()
        .max_connections(3)
        .connect_with(options)
        .await?;
    Ok((proxy, task))
}
use std::os::unix::fs::FileTypeExt;
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn lost_commit_ack_observes_durable_completion_with_later_dirty_and_newer_work(
    pool: PgPool,
) -> Result<()> {
    let (movies, series, hidden) =
        (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    catalog_fixture::seed(&pool, movies, series, hidden)
        .await
        .context("lost ACK fixture stage=seed")?;
    catalog_fixture::refresh(&pool)
        .await
        .context("lost ACK fixture stage=initial_cold_refresh")?;
    let armed = Arc::new(AtomicBool::new(false));
    let committed = Arc::new(Notify::new());
    let release = Arc::new(Semaphore::new(0));
    let (proxy, proxy_task) =
        ack_proxy(&pool, armed.clone(), committed.clone(), release.clone())
            .await
            .context("lost ACK fixture stage=proxy_connect")?;
    let mut results = Vec::new();
    for newer_complete in [false, true] {
        sqlx::query("UPDATE movie_references SET title=$1 WHERE id=$2")
            .bind(format!("ACK target {newer_complete}"))
            .bind(id(2))
            .execute(&pool)
            .await?;
        let mut connection = pool.acquire().await?;
        let target = stage_next(&mut connection).await?.unwrap();
        assert!(target.warm);
        armed.store(true, Ordering::Release);
        let publish_pool = proxy.clone();
        let mut publication = tokio::spawn(async move {
            publish_observed(&publish_pool, target).await
        });
        // Distinguish production returning before COMMIT from a barrier that
        // never observes PostgreSQL's real CommandComplete(COMMIT) packet.
        tokio::select! {
            biased;
            observed = tokio::time::timeout(Duration::from_secs(2), committed.notified()) => {
                observed.with_context(||format!("lost ACK fixture stage=wait_durable_commit_packet newer_complete={newer_complete}"))?;
            },
            result = &mut publication => {
                anyhow::bail!("lost ACK fixture stage=before_durable_commit newer_complete={newer_complete} publication_result={result:?}");
            },
        }
        let durable:bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_index_completion WHERE library_id=$1 AND work_token=$2 AND applied_revision>=$3)")
            .bind(movies).bind(target.work_token).bind(target.observed_revision).fetch_one(&pool).await
            .context("lost ACK fixture stage=verify_durable_completion_before_later_write")?;
        assert!(
            durable,
            "suppressed real COMMIT packet must have durable completion before later work"
        );
        sqlx::query("UPDATE movie_references SET title=$1 WHERE id=$2")
            .bind(format!("Later work {newer_complete}"))
            .bind(id(3))
            .execute(&pool)
            .await?;
        if newer_complete {
            catalog_fixture::refresh(&pool).await?;
        }
        release.add_permits(1);
        let (published,timing) = tokio::time::timeout(Duration::from_secs(1), publication)
            .await.with_context(||format!("lost ACK fixture stage=wait_reconcile_after_ack_drop newer_complete={newer_complete}"))?
            .context("lost ACK fixture stage=publication_task_join")?
            .context("lost ACK fixture stage=publication_reconcile_result")?;
        assert!(
            published,
            "lost COMMIT ACK must resolve from durable completion: {timing:?}"
        );
        let row=sqlx::query("SELECT work_token,applied_revision FROM catalog_index_completion WHERE library_id=$1").bind(movies).fetch_one(&pool).await?;
        assert!(row.get::<i64, _>("work_token") >= target.work_token);
        assert!(
            row.get::<i64, _>("applied_revision") >= target.observed_revision
        );
        let dirty:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_index_dirty WHERE library_id=$1)").bind(movies).fetch_one(&pool).await?;
        assert_eq!(dirty, !newer_complete);
        if !newer_complete {
            assert!(sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM catalog_index_journal WHERE library_id=$1 AND media_id=$2)").bind(movies).bind(id(3)).fetch_one(&pool).await?);
            catalog_fixture::refresh(&pool).await?;
        }
        results.push(json!({"newer_work_completed":newer_complete,"durable_commit_ack_suppressed":true,"completion_verified_before_later_write":durable,"completion_recognized":published,"later_dirty_preserved":dirty,"publication_total_ms":timing.total_ms,"fence_upper_bound_ms":timing.fence_upper_bound_ms}));
    }
    proxy.close().await;
    proxy_task.abort();
    let _ = proxy_task.await;
    println!("CATALOG_LOST_ACK_EVIDENCE {}", json!({"cases":results}));
    Ok(())
}
