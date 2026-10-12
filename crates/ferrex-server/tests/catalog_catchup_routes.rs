//! Availability under genuine writes, durable typed obligations and fence bounds.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{
    api::{routes::v1, types::content_access::UpdateContentAccessRequest},
    database::catalog_projection::{publish, stage_next},
};
use ferrex_model::{LibraryId, MediaID, MovieID};
use ferrex_server::infra::{
    catalog_projection::CatalogProjectionWorker, startup::NoopStartupHooks,
};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
#[path = "fixtures/catalog.rs"]
mod catalog_fixture;
#[path = "fixtures/catalog_sampling.rs"]
mod catalog_sampling;
mod common;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn publication_and_revocation_races_preserve_atomic_browse_save(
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
        common::create_test_account(&server, &state, "save_fence_owner")
            .await?;
    let auth = format!("Bearer {token}");
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Save race','movies',ARRAY['local'],false,false)").bind(library).execute(&pool).await?;
    for n in [1u128, 2] {
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,$4,1)").bind(Uuid::from_u128(10000+n)).bind(library).bind(Uuid::from_u128(n)).bind(format!("/save-race/{n}")).execute(&pool).await?;
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) VALUES($1,$2,$3,$4,$5)").bind(Uuid::from_u128(n)).bind(library).bind(Uuid::from_u128(10000+n)).bind(n as i64).bind(format!("Save {n}")).execute(&pool).await?;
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
                library_ids: vec![LibraryId(library)],
            },
        )
        .await?;
    refresh(&pool).await?;
    let before = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&all_request(library))
        .await;
    before.assert_status_ok();
    let before = before.json::<Value>()["data"].clone();
    let save_body = |data: &Value| json!({"schema_version":1,"operation_id":Uuid::now_v7(),"title":"Atomic race","input":{"kind":"expression","query":data["normalized_query"]},"expected_observation":data["observation"]});
    let collections_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM collection_definitions")
            .fetch_one(&pool)
            .await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(Uuid::from_u128(10001))
        .execute(&pool)
        .await?;
    let mut connection = pool.acquire().await?;
    let staged = stage_next(&mut connection).await?.unwrap();
    let mut blocker = pool.begin().await?;
    sqlx::query("SELECT sequence FROM catalog_index_state FOR UPDATE")
        .execute(&mut *blocker)
        .await?;
    let save = server
        .post(v1::collections::BROWSE_CREATE)
        .add_header("authorization", &auth)
        .json(&save_body(&before));
    let publication = publish(&pool, staged);
    let release = async {
        wait_query(
            &pool,
            "SELECT sequence FROM catalog_index_state FOR SHARE%",
        )
        .await?;
        blocker.commit().await?;
        Ok::<_, anyhow::Error>(())
    };
    let (save, publication, release) = tokio::join!(save, publication, release);
    release?;
    assert!(publication?);
    save.assert_status(StatusCode::CONFLICT);
    let collections_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM collection_definitions")
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        collections_before, collections_after,
        "stale Save must not create a partial collection"
    );
    let fresh = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&all_request(library))
        .await;
    fresh.assert_status_ok();
    let fresh = fresh.json::<Value>()["data"].clone();
    assert_eq!(fresh["items"].as_array().unwrap().len(), 1);
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE catalog_index_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let save = server
        .post(v1::collections::BROWSE_CREATE)
        .add_header("authorization", &auth)
        .json(&save_body(&fresh));
    let revoke = async {
        wait_query(&pool, "%FROM catalog_index_entries e%").await?;
        state
            .unit_of_work()
            .content_access
            .update_policy(
                owner,
                owner,
                UpdateContentAccessRequest {
                    expected_revision: 2,
                    all_libraries: false,
                    library_ids: vec![],
                },
            )
            .await?;
        Ok::<_, anyhow::Error>(())
    };
    let release = async {
        wait_query(&pool, "SELECT revision FROM account_content_policies%")
            .await?;
        blocker.commit().await?;
        Ok::<_, anyhow::Error>(())
    };
    let (save, revoke, release) = tokio::join!(save, revoke, release);
    revoke?;
    release?;
    save.assert_status_ok();
    let collections_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM collection_definitions")
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        collections_after,
        collections_before + 1,
        "Save linearized before revocation must commit its complete collection"
    );
    server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&all_request(library))
        .await
        .assert_status(StatusCode::NOT_FOUND);
    println!(
        "CATALOG_SAVE_RACE_EVIDENCE {}",
        json!({"publication_race_rejects_stale_save_without_partial_collection":true,"revocation_waits_for_atomic_save":true,"subsequent_scope_is_denied":true})
    );
    Ok(())
}

fn all_request(library: Uuid) -> Value {
    json!({"schema_version":1,"request_id":Uuid::now_v7(),"library_id":library,"filters":{"genres":[],"sort":"title","order":"ascending"},"expected":null})
}
fn card_request(id: Uuid) -> Value {
    json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":[MediaID::Movie(MovieID(id))],"expected":null})
}
async fn refresh(pool: &PgPool) -> Result<()> {
    let mut c = pool.acquire().await?;
    while let Some(staged) = stage_next(&mut c).await? {
        publish(&pool, staged).await?;
    }
    Ok(())
}

async fn wait_query(pool: &PgPool, pattern: &str) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(3),async {
        loop {
            let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE $1)").bind(pattern).fetch_one(pool).await?;
            if waiting {return Ok::<_,anyhow::Error>(())}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await?
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn neutral_updates_owner_history_captured_versions_and_deadline_recovery(
    pool: PgPool,
) -> Result<()> {
    let (a, series, hidden, b, c) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    catalog_fixture::seed(&pool, a, series, hidden).await?;
    for lib in [b, c] {
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$1::text,'movies',ARRAY['local'],false,false)").bind(lib).execute(&pool).await?;
    }
    for (iid, kind, media) in [
        (Uuid::from_u128(80001), "movie", Uuid::from_u128(3)),
        (Uuid::from_u128(80002), "series", Uuid::from_u128(1)),
    ] {
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt,is_primary) VALUES($1,'poster',$2,$3,$4::media_type,342,514,0,0,true)").bind(iid).bind(format!("/cu/{iid}.jpg")).bind(media).bind(kind).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id) VALUES($1,$2,1,3,'Movie', $3)").bind(Uuid::from_u128(3)).bind(a).bind(Uuid::from_u128(80001)).execute(&pool).await?;
    sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id) VALUES($1,2797,'Series',$2)").bind(Uuid::from_u128(1)).bind(Uuid::from_u128(80002)).execute(&pool).await?;
    refresh(&pool).await?;
    let before: i64 =
        sqlx::query_scalar("SELECT sequence FROM catalog_index_state")
            .fetch_one(&pool)
            .await?;
    sqlx::query("UPDATE libraries SET last_scan=now(),updated_at=now()")
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE movie_references SET title=title,theme_color=theme_color,updated_at=now()").execute(&pool).await?;
    sqlx::query("UPDATE series SET theme_color=theme_color,updated_at=now()")
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE media_files SET is_available=is_available,tombstoned_at=tombstoned_at,updated_at=now(),fingerprint_size=file_size").execute(&pool).await?;
    sqlx::query("UPDATE media_metadata_snapshots SET fetched_at=now() WHERE media_id=$1").bind(Uuid::from_u128(1)).execute(&pool).await?;
    let neutral_after: i64 =
        sqlx::query_scalar("SELECT sequence FROM catalog_index_state")
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        before, neutral_after,
        "maintenance and source no-ops stay neutral"
    );
    let neutral_dirty: i64 =
        sqlx::query_scalar("SELECT count(*) FROM catalog_index_dirty")
            .fetch_one(&pool)
            .await?;
    assert_eq!(neutral_dirty, 0);
    // Existing theme propagation fills missing colors, preserving selected ones.
    sqlx::query("UPDATE movie_references SET theme_color=NULL WHERE id=$1")
        .bind(Uuid::from_u128(3))
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE series SET theme_color=NULL WHERE id=$1")
        .bind(Uuid::from_u128(1))
        .execute(&pool)
        .await?;
    for iid in [Uuid::from_u128(80001), Uuid::from_u128(80002)] {
        sqlx::query("INSERT INTO cached_images(image_id,image_variant,width,height,size_variant,theme_color,cache_key,integrity,byte_len) VALUES($1,'poster',342,514,'tmdb','#112233',$2,'fixture-integrity',1)").bind(iid).bind(format!("fixture/{iid}")).execute(&pool).await?;
    }
    let inserted_colors: Vec<String> = sqlx::query_scalar(
        "SELECT theme_color FROM movie_references WHERE id=$1 UNION ALL SELECT theme_color FROM series WHERE id=$2",
    )
    .bind(Uuid::from_u128(3))
    .bind(Uuid::from_u128(1))
    .fetch_all(&pool)
    .await?;
    assert_eq!(inserted_colors, vec!["#112233", "#112233"]);
    sqlx::query("UPDATE movie_references SET theme_color=NULL WHERE id=$1")
        .bind(Uuid::from_u128(3))
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE series SET theme_color=NULL WHERE id=$1")
        .bind(Uuid::from_u128(1))
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE cached_images SET theme_color='#335577'")
        .execute(&pool)
        .await?;
    let after: i64 =
        sqlx::query_scalar("SELECT sequence FROM catalog_index_state")
            .fetch_one(&pool)
            .await?;
    assert!(
        after > before,
        "poster colors are projection inputs after047"
    );
    let dirty: i64 =
        sqlx::query_scalar("SELECT count(*) FROM catalog_index_dirty")
            .fetch_one(&pool)
            .await?;
    assert!(dirty > 0);
    let movie_theme: String = sqlx::query_scalar(
        "SELECT theme_color FROM movie_references WHERE id=$1",
    )
    .bind(Uuid::from_u128(3))
    .fetch_one(&pool)
    .await?;
    let series_theme: String =
        sqlx::query_scalar("SELECT theme_color FROM series WHERE id=$1")
            .bind(Uuid::from_u128(1))
            .fetch_one(&pool)
            .await?;
    assert_eq!(movie_theme, "#335577");
    assert_eq!(series_theme, "#335577");
    refresh(&pool).await?;
    // Commit both moves before maintenance. The journal retains A, B and C.
    for lib in [b, c] {
        let mut tx = pool.begin().await?;
        sqlx::query("UPDATE media_files SET library_id=$1 WHERE id=$2")
            .bind(lib)
            .bind(Uuid::from_u128(10001))
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE movie_references SET library_id=$1 WHERE id=$2")
            .bind(lib)
            .bind(Uuid::from_u128(1))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    let owners:Vec<Uuid>=sqlx::query_scalar("SELECT library_id FROM catalog_index_journal WHERE kind='movie' AND media_id=$1 ORDER BY library_id").bind(Uuid::from_u128(1)).fetch_all(&pool).await?;
    let mut expected = vec![a, b, c];
    expected.sort();
    assert_eq!(owners, expected);
    refresh(&pool).await?;
    let movie_owner:Uuid=sqlx::query_scalar("SELECT e.library_id FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.kind='movie' AND e.media_id=$1").bind(Uuid::from_u128(1)).fetch_one(&pool).await?;
    let series_owner:Uuid=sqlx::query_scalar("SELECT e.library_id FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.kind='series' AND e.media_id=$1").bind(Uuid::from_u128(1)).fetch_one(&pool).await?;
    assert_eq!(movie_owner, c);
    assert_eq!(series_owner, series);
    sqlx::query("DELETE FROM movie_references WHERE id=$1")
        .bind(Uuid::from_u128(1))
        .execute(&pool)
        .await?;
    refresh(&pool).await?;
    let movie_exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE kind='movie' AND media_id=$1)").bind(Uuid::from_u128(1)).fetch_one(&pool).await?;
    assert!(!movie_exists);
    let series_exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE kind='series' AND media_id=$1)").bind(Uuid::from_u128(1)).fetch_one(&pool).await?;
    assert!(series_exists);
    // A genuine write in an unpermitted library holds the global catalog row.
    // Both prepared reads must use fresh visibility after that writer commits,
    // rather than rejecting a pre-wait REPEATABLE READ snapshot with 40001.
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
        common::create_test_account(&server, &state, "fence_owner").await?;
    let auth = format!("Bearer {token}");
    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![LibraryId(a), LibraryId(series)],
            },
        )
        .await?;
    let mut writer = pool.begin().await?;
    sqlx::query("UPDATE movie_references SET title='Hidden writer during read wait' WHERE id=$1").bind(Uuid::from_u128(99998)).execute(&mut *writer).await?;
    let all = server
        .post(v1::libraries::ALL_INDICES)
        .add_header("authorization", &auth)
        .json(&all_request(a));
    let cards = server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&card_request(Uuid::from_u128(2)));
    let release = async {
        wait_query(&pool, "%catalog_index_prepare%").await?;
        writer.commit().await?;
        Ok::<_, anyhow::Error>(())
    };
    let (all, cards, release) = tokio::join!(all, cards, release);
    release?;
    all.assert_status_ok();
    cards.assert_status_ok();
    refresh(&pool).await?;
    // Library membership must acquire authority before catalog, including
    // cascaded deletion. A prepared read waiting for catalog already holds s;
    // these writers must wait for s without first taking c and forming a cycle.
    let added = Uuid::now_v7();
    for deleting in [false, true] {
        let mut blocker = pool.begin().await?;
        sqlx::query("SELECT sequence FROM catalog_index_state FOR UPDATE")
            .execute(&mut *blocker)
            .await?;
        let read = server
            .post(v1::libraries::ALL_INDICES)
            .add_header("authorization", &auth)
            .json(&all_request(a));
        let membership = async {
            wait_query(&pool, "%catalog_index_prepare%").await?;
            if deleting {
                sqlx::query("DELETE FROM libraries WHERE id=$1")
                    .bind(hidden)
                    .execute(&pool)
                    .await?;
            } else {
                sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Lock order','movies',ARRAY['local'],false,false)").bind(added).execute(&pool).await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let release = async {
            wait_query(
                &pool,
                if deleting {
                    "DELETE FROM libraries%"
                } else {
                    "INSERT INTO libraries%"
                },
            )
            .await?;
            blocker.commit().await?;
            Ok::<_, anyhow::Error>(())
        };
        let (read, membership, release) =
            tokio::time::timeout(Duration::from_secs(4), async {
                tokio::join!(read, membership, release)
            })
            .await?;
        membership?;
        release?;
        read.assert_status_ok();
    }
    refresh(&pool).await?;
    // Retain a stage before queuing >32 point updates.
    sqlx::query(
        "UPDATE movie_references SET title='Start retained stage' WHERE id=$1",
    )
    .bind(Uuid::from_u128(2))
    .execute(&pool)
    .await?;
    let mut connection = pool.acquire().await?;
    let staged = stage_next(&mut connection).await?.unwrap();
    let ids = (2..67).map(Uuid::from_u128).collect::<Vec<_>>();
    sqlx::query(
        "UPDATE movie_references SET title='Queued points' WHERE id=ANY($1)",
    )
    .bind(&ids)
    .execute(&pool)
    .await?;
    let started = Instant::now();
    assert!(!publish(&pool, staged).await?);
    let backlog_return_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(backlog_return_ms < 500.0);
    let retained: i64 = sqlx::query_scalar(
        "SELECT work_token FROM catalog_index_staging WHERE library_id=$1",
    )
    .bind(a)
    .fetch_one(&pool)
    .await?;
    assert_eq!(retained, staged.work_token);
    // Capture a journal version, pause its scalar update, then overwrite the
    // same journal key. Acknowledgement must preserve that newer obligation.
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE catalog_index_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let patch_pool = pool.clone();
    let patch = tokio::spawn(async move {
        let mut c = patch_pool.acquire().await?;
        stage_next(&mut c).await.map_err(anyhow::Error::from)
    });
    wait_query(&pool, "DELETE FROM catalog_index_entries e USING%").await?;
    sqlx::query("UPDATE movie_references SET title='Newer same-key journal version' WHERE id=$1").bind(Uuid::from_u128(2)).execute(&pool).await?;
    blocker.commit().await?;
    let resumed = patch.await??.unwrap();
    assert_eq!(resumed.work_token, staged.work_token);
    let newer:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_index_journal WHERE library_id=$1 AND kind='movie' AND media_id=$2)").bind(a).bind(Uuid::from_u128(2)).fetch_one(&pool).await?;
    assert!(newer);
    assert!(publish(&pool, resumed).await?);
    // Cancellation during startup cleanup must preserve a durable stage and
    // queued source revision. Restart resumes its generation, not full rich work.
    sqlx::query(
        "UPDATE movie_references SET title='Prepare restart stage' WHERE id=$1",
    )
    .bind(Uuid::from_u128(2))
    .execute(&pool)
    .await?;
    let restart_stage = stage_next(&mut connection).await?.unwrap();
    sqlx::query("UPDATE movie_references SET title='Newest after cancellation' WHERE id=$1").bind(Uuid::from_u128(2)).execute(&pool).await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE catalog_index_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let mut worker = CatalogProjectionWorker::spawn(pool.clone());
    wait_query(
        &pool,
        "DELETE FROM catalog_index_entries e WHERE NOT EXISTS%",
    )
    .await?;
    worker.shutdown().await;
    let retained: i64 = sqlx::query_scalar(
        "SELECT work_token FROM catalog_index_staging WHERE library_id=$1",
    )
    .bind(a)
    .fetch_one(&pool)
    .await?;
    assert_eq!(retained, restart_stage.work_token);
    blocker.rollback().await?;
    let mut worker = CatalogProjectionWorker::spawn(pool.clone());
    ready(&pool, a).await?;
    worker.shutdown().await;
    let ready_generation: i64 = sqlx::query_scalar(
        "SELECT storage_generation FROM catalog_index_ready WHERE library_id=$1",
    )
    .bind(a)
    .fetch_one(&pool)
    .await?;
    assert_eq!(ready_generation, restart_stage.storage_generation);
    // The absolute fence budget includes lock wait. Atomic timeout leaves the
    // stage and journal available for retry, rather than assuming publication.
    sqlx::query("UPDATE movie_references SET title='Prepare deadline stage' WHERE id=$1").bind(Uuid::from_u128(2)).execute(&pool).await?;
    let deadline_stage = stage_next(&mut connection).await?.unwrap();
    let mut blocker = pool.begin().await?;
    sqlx::query("SELECT sequence FROM catalog_index_state FOR UPDATE")
        .execute(&mut *blocker)
        .await?;
    let started = Instant::now();
    assert!(!publish(&pool, deadline_stage).await?);
    let lock_timeout_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(lock_timeout_ms >= 400.0 && lock_timeout_ms < 600.0);
    blocker.rollback().await?;
    sqlx::query(
        "UPDATE movie_references SET title='One slow final point' WHERE id=$1",
    )
    .bind(Uuid::from_u128(3))
    .execute(&pool)
    .await?;
    sqlx::raw_sql("CREATE FUNCTION fixture_slow_point() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.media_id='00000000-0000-0000-0000-000000000003'::uuid THEN PERFORM pg_sleep(1); END IF; RETURN NEW; END $$; CREATE TRIGGER fixture_slow_point BEFORE INSERT ON catalog_index_entries FOR EACH ROW EXECUTE FUNCTION fixture_slow_point();").execute(&pool).await?;
    let started = Instant::now();
    assert!(!publish(&pool, deadline_stage).await?);
    let sql_timeout_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(sql_timeout_ms >= 400.0 && sql_timeout_ms < 600.0);
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_index_journal WHERE library_id=$1",
    )
    .bind(a)
    .fetch_one(&pool)
    .await?;
    assert_eq!(pending, 1);
    let retained: i64 = sqlx::query_scalar(
        "SELECT work_token FROM catalog_index_staging WHERE library_id=$1",
    )
    .bind(a)
    .fetch_one(&pool)
    .await?;
    assert_eq!(retained, deadline_stage.work_token);
    sqlx::raw_sql("DROP TRIGGER fixture_slow_point ON catalog_index_entries; DROP FUNCTION fixture_slow_point();").execute(&pool).await?;
    assert!(publish(&pool, deadline_stage).await?);
    let mut cancellation_cases = Vec::new();
    for holding_fence in [false, true] {
        sqlx::query("UPDATE movie_references SET title=$1 WHERE id=$2")
            .bind(format!("Create cancellation stage {holding_fence}"))
            .bind(Uuid::from_u128(2))
            .execute(&pool)
            .await?;
        let canceled_stage = stage_next(&mut connection).await?.unwrap();
        sqlx::query("UPDATE movie_references SET title=$1 WHERE id=$2")
            .bind(format!("Pending canceled publication {holding_fence}"))
            .bind(Uuid::from_u128(3))
            .execute(&pool)
            .await?;
        let mut blocker = if holding_fence {
            sqlx::raw_sql("CREATE FUNCTION fixture_cancel_point() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.media_id='00000000-0000-0000-0000-000000000003'::uuid THEN PERFORM pg_sleep(5); END IF; RETURN NEW; END $$; CREATE TRIGGER fixture_cancel_point BEFORE INSERT ON catalog_index_entries FOR EACH ROW EXECUTE FUNCTION fixture_cancel_point();").execute(&pool).await?;
            None
        } else {
            let mut tx = pool.begin().await?;
            sqlx::query("SELECT sequence FROM catalog_index_state FOR UPDATE")
                .execute(&mut *tx)
                .await?;
            Some(tx)
        };
        let pub_pool = pool.clone();
        let publication =
            tokio::spawn(
                async move { publish(&pub_pool, canceled_stage).await },
            );
        let backend=tokio::time::timeout(Duration::from_secs(2),async {
            loop {
                let pid:Option<i32>=if holding_fence {
                    sqlx::query_scalar("SELECT pid FROM pg_stat_activity WHERE datname=current_database() AND wait_event='PgSleep' AND query LIKE '%INSERT INTO catalog_index_entries%' LIMIT 1").fetch_optional(&pool).await?
                } else {
                    sqlx::query_scalar("SELECT pid FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query='SELECT sequence FROM catalog_index_state FOR UPDATE' LIMIT 1").fetch_optional(&pool).await?
                };
                if let Some(pid)=pid {break Ok::<_,anyhow::Error>(pid)}
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }).await??;
        // Observe the actual transaction advisory fence, not just a running
        // Rust task. A replacement worker uses this identical startup gate.
        let mut other_owner = pool.acquire().await?;
        let can_overlap: bool = sqlx::query_scalar(
            "SELECT pg_try_advisory_lock(764835091235::bigint)",
        )
        .fetch_one(&mut *other_owner)
        .await?;
        assert!(
            !can_overlap,
            "an unfinished publication must gate the next owner"
        );
        drop(other_owner);
        let mut restart_barrier = pool.begin().await?;
        sqlx::query("SELECT source_revision FROM catalog_index_dirty WHERE library_id=$1 FOR UPDATE").bind(a).execute(&mut *restart_barrier).await?;
        let mut replacement = CatalogProjectionWorker::spawn(pool.clone());
        let canceled_at = Instant::now();
        publication.abort();
        assert!(publication.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_millis(500),async {
            loop {
                let gone:bool=sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1)").bind(backend).fetch_one(&pool).await?;
                if gone {break Ok::<_,anyhow::Error>(())}
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }).await??;
        let cleanup_ms = canceled_at.elapsed().as_secs_f64() * 1000.0;
        let old_locks: i64 =
            sqlx::query_scalar("SELECT count(*) FROM pg_locks WHERE pid=$1")
                .bind(backend)
                .fetch_one(&pool)
                .await?;
        assert_eq!(old_locks, 0);
        let retained: i64 = sqlx::query_scalar(
            "SELECT work_token FROM catalog_index_staging WHERE library_id=$1",
        )
        .bind(a)
        .fetch_one(&pool)
        .await?;
        assert_eq!(retained, canceled_stage.work_token);
        if let Some(tx) = blocker.take() {
            tx.rollback().await?;
        }
        if holding_fence {
            sqlx::raw_sql("DROP TRIGGER fixture_cancel_point ON catalog_index_entries; DROP FUNCTION fixture_cancel_point();").execute(&pool).await?;
        }
        restart_barrier.rollback().await?;
        ready(&pool, a).await?;
        replacement.shutdown().await;
        let published: i64 = sqlx::query_scalar(
            "SELECT storage_generation FROM catalog_index_ready WHERE library_id=$1",
        )
        .bind(a)
        .fetch_one(&pool)
        .await?;
        assert_eq!(published, canceled_stage.storage_generation);
        cancellation_cases.push(json!({"holding_catalog_fence":holding_fence,"actual_backend_cleanup_ms":cleanup_ms,"replacement_advisory_gate_blocked":true,"old_backend_locks_after_cleanup":old_locks,"retained_generation_published":true}));
    }
    let evidence = json!({"neutral_maintenance_kept_ready":true,"cached_theme_propagation_invalidates_after047":true,"all_three_move_owners_retained":true,"typed_uuid_collision_preserved":true,"delete_retired_only_movie":true,"read_after_catalog_writer_wait_succeeds":true,"library_insert_and_cascaded_delete_follow_authority_catalog_order":true,"newer_same_key_journal_version_retained":true,"cancel_restart_retained_generation":true,"publication_cancellation_cases":cancellation_cases,"over_32_backlog_return_ms":backlog_return_ms,"lock_wait_timeout_ms":lock_timeout_ms,"point_sql_timeout_ms":sql_timeout_ms,"timeout_kept_stage_and_journal":true});
    println!("CATALOG_JOURNAL_EVIDENCE {evidence}");
    if let Ok(path) = std::env::var("FERREX_CATALOG_JOURNAL_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&evidence)?)?;
    }
    Ok(())
}
async fn ready(pool: &PgPool, library: Uuid) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(45),async {
        loop {
            let yes:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog_index_ready WHERE library_id=$1) AND NOT EXISTS(SELECT 1 FROM catalog_index_dirty WHERE library_id=$1)").bind(library).fetch_one(pool).await?;
            if yes {return Ok::<_,anyhow::Error>(())}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await?
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn fifty_thousand_rich_rows_publish_and_admit_reads_while_imports_continue(
    pool: PgPool,
) -> Result<()> {
    let total_started = Instant::now();
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = Arc::new(
        TestServer::builder()
            .http_transport()
            .build(router.into_make_service_with_connect_info::<SocketAddr>())
            .map_err(|e| anyhow::anyhow!(e.to_string()))?,
    );
    let (owner, token) =
        common::create_test_account(&server, &state, "catchup_owner").await?;
    let auth = format!("Bearer {token}");
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Continuous writes','movies',ARRAY['local'],false,false)").bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata) SELECT lpad(to_hex(n+100000),32,'0')::uuid,$1,lpad(to_hex(n),32,'0')::uuid,'movie','/catchup/'||n,n||'.mp4',100000,jsonb_build_object('height',2160,'bitrate',20000) FROM generate_series(1,50000) n").bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) SELECT lpad(to_hex(n),32,'0')::uuid,$1,lpad(to_hex(n+100000),32,'0')::uuid,n,'Continuous '||n FROM generate_series(1,50000) n").bind(library).execute(&pool).await?;
    let cast=(0..128).map(|n|json!({"id":n+1,"name":format!("Actor {n} {}","a".repeat(120)),"character":format!("Role {n} {}","r".repeat(200)),"order":n})).collect::<Vec<_>>();
    let payload = json!({"overview":"Initial overview","release_date":"2001-01-01","vote_average":8,"genres":[{"id":28,"name":"Action"}],"cast":cast,"unused_fixture_metadata":"x".repeat(52000)});
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) SELECT 'movie',lpad(to_hex(n),32,'0')::uuid,n,$1,now() FROM generate_series(1,50000) n").bind(&payload).execute(&pool).await?;
    let logical:i64=sqlx::query_scalar("SELECT sum(octet_length(payload::text))::bigint FROM media_metadata_snapshots").fetch_one(&pool).await?;
    let physical: i64 =
        sqlx::query_scalar("SELECT pg_database_size(current_database())")
            .fetch_one(&pool)
            .await?;
    assert!(logical > 5_000_000_000 && physical < 2_000_000_000);
    state
        .unit_of_work()
        .content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![LibraryId(library)],
            },
        )
        .await?;
    sqlx::raw_sql("CREATE TABLE fixture_publications(generation bigint,catalog_sequence bigint,at timestamptz); CREATE FUNCTION fixture_record_publication() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO fixture_publications SELECT NEW.applied_revision,sequence,clock_timestamp() FROM catalog_index_state; RETURN NEW; END $$; CREATE TRIGGER fixture_record_publication AFTER INSERT OR UPDATE ON catalog_index_completion FOR EACH ROW EXECUTE FUNCTION fixture_record_publication();").execute(&pool).await?;
    // Transactional readiness events and actual transition-table tuple work.
    // These are fixture-only observations, never production freshness tokens.
    sqlx::raw_sql(r#"
        CREATE TABLE fixture_readiness(library_id uuid,dirty boolean,at timestamptz);
        INSERT INTO fixture_readiness SELECT library_id,true,clock_timestamp() FROM catalog_index_dirty;
        CREATE FUNCTION fixture_record_readiness() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            IF TG_OP='INSERT' THEN
                INSERT INTO fixture_readiness VALUES(NEW.library_id,true,clock_timestamp());
                RETURN NEW;
            ELSE
                INSERT INTO fixture_readiness VALUES(OLD.library_id,false,clock_timestamp());
                RETURN OLD;
            END IF;
        END$$;
        CREATE TRIGGER fixture_record_readiness AFTER INSERT OR DELETE ON catalog_index_dirty
            FOR EACH ROW EXECUTE FUNCTION fixture_record_readiness();
        CREATE TABLE fixture_entry_work(operation text,row_count bigint,at timestamptz);
        CREATE FUNCTION fixture_record_entry_insert() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN INSERT INTO fixture_entry_work SELECT 'insert',count(*),clock_timestamp() FROM inserted; RETURN NULL; END$$;
        CREATE FUNCTION fixture_record_entry_delete() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN INSERT INTO fixture_entry_work SELECT 'delete',count(*),clock_timestamp() FROM deleted; RETURN NULL; END$$;
        CREATE TRIGGER fixture_record_entry_insert AFTER INSERT ON catalog_index_entries
            REFERENCING NEW TABLE AS inserted FOR EACH STATEMENT EXECUTE FUNCTION fixture_record_entry_insert();
        CREATE TRIGGER fixture_record_entry_delete AFTER DELETE ON catalog_index_entries
            REFERENCING OLD TABLE AS deleted FOR EACH STATEMENT EXECUTE FUNCTION fixture_record_entry_delete();
    "#).execute(&pool).await?;
    let stop = CancellationToken::new();
    let _stop_guard = stop.clone().drop_guard();
    let committed = Arc::new(AtomicU64::new(0));
    let writer_pool = pool.clone();
    let writer_stop = stop.clone();
    let writer_committed = committed.clone();
    let writer = tokio::spawn(async move {
        let writer_started = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut latencies = Vec::new();
        for n in 1u64.. {
            tokio::select! {_ = writer_stop.cancelled()=>break,_ = tick.tick()=>{}}
            let started = Instant::now();
            let mut tx = writer_pool.begin().await?;
            sqlx::query("UPDATE movie_references SET title=$1 WHERE id=$2")
                .bind(format!("Committed {n}"))
                .bind(Uuid::from_u128(1))
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('overview',$1::text) WHERE media_kind='movie' AND media_id=$2").bind(format!("Overview {n}")).bind(Uuid::from_u128(1)).execute(&mut *tx).await?;
            let movie = Uuid::from_u128(200000 + n as u128);
            let file = Uuid::from_u128(300000 + n as u128);
            sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,$4,10)").bind(file).bind(library).bind(movie).bind(format!("/catchup/import/{n}")).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) VALUES($1,$2,$3,$4,$5)").bind(movie).bind(library).bind(file).bind(n as i64+200000).bind(format!("Import {n}")).execute(&mut *tx).await?;
            tx.commit().await?;
            latencies.push(started.elapsed().as_secs_f64() * 1000.0);
            writer_committed.store(n, Ordering::Release);
        }
        Ok::<_, anyhow::Error>((
            latencies,
            writer_started.elapsed().as_secs_f64(),
        ))
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while committed.load(Ordering::Acquire) == 0 {
            tokio::task::yield_now().await
        }
    })
    .await?;
    let maintenance_started = Instant::now();
    let mut worker = CatalogProjectionWorker::spawn(pool.clone());
    let mut timing_receiver = worker.subscribe_publications();
    let timing_stop = CancellationToken::new();
    let _timing_guard = timing_stop.clone().drop_guard();
    let timing_cancel = timing_stop.clone();
    let timing_task = tokio::spawn(async move {
        let mut samples = Vec::new();
        loop {
            tokio::select! {
                _ = timing_cancel.cancelled() => break,
                sample = timing_receiver.recv() => match sample {
                    Ok(sample) => {
                        anyhow::ensure!(samples.len() < 4096, "bounded timing collector overflow");
                        samples.push(sample);
                    },
                    Err(error) => return Err(anyhow::anyhow!(error)),
                }
            }
        }
        while let Ok(sample) = timing_receiver.try_recv() {
            anyhow::ensure!(
                samples.len() < 4096,
                "bounded timing collector overflow"
            );
            samples.push(sample);
        }
        Ok::<_, anyhow::Error>(samples)
    });
    let mut independent_phase = None;

    let mut all_epochs: Vec<Value> = Vec::new();
    let mut card_epochs: Vec<Value> = Vec::new();
    let mut all_successes = 0;
    let mut card_successes = 0;
    let mut latest_observed = 0;
    let mut all_ms = Vec::new();
    let mut cards_ms = Vec::new();
    let mut preparing = 0;
    let mut first_success_ms = None;
    let read_deadline = Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            !writer.is_finished(),
            "writer must stay active before first and repeated successful reads"
        );
        let before = committed.load(Ordering::Acquire);
        let started = Instant::now();
        let a = server
            .post(v1::libraries::ALL_INDICES)
            .add_header("authorization", &auth)
            .json(&all_request(library))
            .await;
        let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
        all_ms.push(latency_ms);
        if a.status_code() == StatusCode::OK {
            let body = a.json::<Value>();
            let sequence =
                body["data"]["stamp"]["catalog_sequence"].as_i64().unwrap();
            let generation:i64=sqlx::query_scalar("SELECT generation FROM fixture_publications WHERE catalog_sequence=$1 ORDER BY at DESC LIMIT 1").bind(sequence).fetch_one(&pool).await?;
            let after = committed.load(Ordering::Acquire);
            if all_epochs.last().is_none_or(|epoch| {
                epoch["generation"].as_i64() != Some(generation)
                    && before
                        > epoch["commits_after_response"].as_u64().unwrap()
            }) {
                all_epochs.push(json!({"generation":generation,"catalog_sequence":sequence,"commits_before_request":before,"commits_after_response":after,"latency_ms":latency_ms}));
            }
            all_successes += 1;
            if first_success_ms.is_none() {
                first_success_ms =
                    Some(maintenance_started.elapsed().as_secs_f64() * 1000.0);
                // Freeze independent sampling at cold first-ready. The original
                // paired baseline continues concurrently until its proof ends.
                let phase_pool = pool.clone();
                let phase_server = server.clone();
                let phase_auth = auth.clone();
                let phase_committed = committed.clone();
                let phase_start = tokio::time::Instant::now();
                independent_phase = Some(tokio::spawn(async move {
                    catalog_sampling::independent(
                        phase_pool,
                        phase_server,
                        phase_auth,
                        library,
                        phase_committed,
                        phase_start,
                    )
                    .await
                }));
            }
            assert!(
                a.json::<Value>()["data"]["items"].as_array().unwrap().len()
                    >= 50000 + before as usize
            );
        } else {
            a.assert_status(StatusCode::CONFLICT);
            preparing += 1;
        }
        let before = committed.load(Ordering::Acquire);
        let started = Instant::now();
        let c = server
            .post(v1::media::RESOLVE_CARDS)
            .add_header("authorization", &auth)
            .json(&card_request(Uuid::from_u128(1)))
            .await;
        let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
        cards_ms.push(latency_ms);
        if c.status_code() == StatusCode::OK {
            card_successes += 1;
            let body = c.json::<Value>();
            let summary = &body["data"]["items"][0]["summary"];
            let n = summary["title"]
                .as_str()
                .unwrap()
                .strip_prefix("Committed ")
                .unwrap()
                .parse::<u64>()?;
            assert!(
                n >= before,
                "ready cards must include writes committed before their fence"
            );
            assert_eq!(summary["synopsis"], format!("Overview {n}"));
            latest_observed = n;
            let sequence =
                body["data"]["stamp"]["catalog_sequence"].as_i64().unwrap();
            let generation:i64=sqlx::query_scalar("SELECT generation FROM fixture_publications WHERE catalog_sequence=$1 ORDER BY at DESC LIMIT 1").bind(sequence).fetch_one(&pool).await?;
            let after = committed.load(Ordering::Acquire);
            if card_epochs.last().is_none_or(|epoch| {
                epoch["generation"].as_i64() != Some(generation)
                    && before
                        > epoch["commits_after_response"].as_u64().unwrap()
            }) {
                card_epochs.push(json!({"generation":generation,"catalog_sequence":sequence,"commits_before_request":before,"commits_after_response":after,"observed_commit":n,"latency_ms":latency_ms}));
            }
        } else {
            c.assert_status(StatusCode::CONFLICT);
            preparing += 1;
        }
        let publications: i64 =
            sqlx::query_scalar("SELECT count(*) FROM fixture_publications")
                .fetch_one(&pool)
                .await?;
        if publications >= 3
            && all_epochs.len() >= 3
            && card_epochs.len() >= 3
            && committed.load(Ordering::Acquire) >= 120
        {
            break;
        }
        assert!(
            Instant::now() < read_deadline,
            "no bounded continuous-write progress: publications={publications} all={all_successes} cards={card_successes}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!writer.is_finished());
    let paired_commits = committed.load(Ordering::Acquire);
    let independent = tokio::time::timeout(
        Duration::from_secs(68),
        independent_phase
            .expect("cold first-ready must start the independent phase"),
    )
    .await???;
    assert!(
        !writer.is_finished(),
        "10Hz writer must continue through the complete independent phase"
    );
    let concurrent_commits = committed.load(Ordering::Acquire);
    stop.cancel();
    let (mut writer_ms, writer_seconds) = writer.await??;
    ready(&pool, library).await?;
    worker.shutdown().await;
    timing_stop.cancel();
    let timing_samples = timing_task.await??;
    let final_cards = server
        .post(v1::media::RESOLVE_CARDS)
        .add_header("authorization", &auth)
        .json(&card_request(Uuid::from_u128(1)))
        .await;
    final_cards.assert_status_ok();
    assert_eq!(
        final_cards.json::<Value>()["data"]["items"][0]["summary"]["title"],
        format!("Committed {}", committed.load(Ordering::Acquire))
    );
    // A single rich-row update must perform one delete and one insert, while
    // retaining storage, after the continuous-write phase has been measured.
    let previous_storage: i64 = sqlx::query_scalar(
        "SELECT storage_generation FROM catalog_index_ready WHERE library_id=$1")
        .bind(library).fetch_one(&pool).await?;
    sqlx::query("TRUNCATE fixture_entry_work")
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE movie_references SET title='Single measured update' WHERE id=$1")
        .bind(Uuid::from_u128(1)).execute(&pool).await?;
    let mut c = pool.acquire().await?;
    let measured = stage_next(&mut c).await?.expect("one dirty owner");
    assert!(measured.warm);
    assert_eq!(measured.storage_generation, previous_storage);
    assert!(publish(&pool, measured).await?);
    let tuple_work: Vec<(String, i64)> = sqlx::query_as(
        "SELECT operation,sum(row_count)::bigint FROM fixture_entry_work GROUP BY operation ORDER BY operation")
        .fetch_all(&pool).await?;
    assert_eq!(
        tuple_work,
        vec![("delete".into(), 1), ("insert".into(), 1)],
        "one warm point update must not copy or retire 50,000 tuples"
    );
    let stage = sqlx::query(
        "SELECT storage_generation FROM catalog_index_ready WHERE library_id=$1",
    )
    .bind(library)
    .fetch_one(&mut *c)
    .await?
    .get::<i64, _>(0);
    // EXPLAIN the exact production patch SELECT, on the 50k rich source.
    let patch = include_str!(
        "../../ferrex-core/src/database/catalog_projection_patch.sql"
    );
    let select = patch[patch.find("SELECT s.*").unwrap()..]
        .trim_end_matches(';')
        .trim();
    let plan: Value =
        sqlx::query(&format!("EXPLAIN (ANALYZE,BUFFERS,FORMAT JSON) {select}"))
            .bind(library)
            .bind(stage)
            .bind(vec!["movie"])
            .bind(vec![Uuid::from_u128(1)])
            .fetch_one(&mut *c)
            .await?
            .get(0);
    fn point_nodes(v: &Value, out: &mut Vec<Value>) {
        if v["Relation Name"] == "movie_references" {
            out.push(v.clone())
        }
        if let Some(nodes) = v["Plans"].as_array() {
            for n in nodes {
                point_nodes(n, out)
            }
        }
    }
    let mut points = Vec::new();
    point_nodes(&plan[0]["Plan"], &mut points);
    assert!(!points.is_empty());
    for node in &points {
        assert!(node["Node Type"].as_str().unwrap().contains("Index"));
        assert!(node["Index Cond"].as_str().unwrap().contains("id"));
        assert!(node["Actual Rows"].as_f64().unwrap() <= 1.0);
    }
    let publications: i64 =
        sqlx::query_scalar("SELECT count(*) FROM fixture_publications")
            .fetch_one(&pool)
            .await?;
    let physical_final: i64 =
        sqlx::query_scalar("SELECT pg_database_size(current_database())")
            .fetch_one(&pool)
            .await?;
    let mut warm_total = timing_samples
        .iter()
        .filter(|s| s.warm)
        .map(|s| s.total_ms)
        .collect::<Vec<_>>();
    let mut cold_total = timing_samples
        .iter()
        .filter(|s| !s.warm)
        .map(|s| s.total_ms)
        .collect::<Vec<_>>();
    let mut fence_times = timing_samples
        .iter()
        .filter_map(|s| s.fence_upper_bound_ms)
        .collect::<Vec<_>>();
    let timing_rows = timing_samples.iter().map(|s| json!({"library_id":s.library_id,"work_token":s.work_token,"warm":s.warm,"published":s.published,"total_ms":s.total_ms,"fence_upper_bound_ms":s.fence_upper_bound_ms})).collect::<Vec<_>>();
    let evidence = json!({"rich_rows":50000,"logical_metadata_bytes":logical,"physical_database_bytes_initial":physical,"physical_database_bytes_final":physical_final,"requested_write_transactions_per_second":10,"measured_write_transactions_per_second":writer_ms.len() as f64/writer_seconds,"paired_baseline_commits":paired_commits,"concurrent_commits_before_stopping_writer":concurrent_commits,"publications":publications,"all_successes_while_writing":all_successes,"all_publication_epochs":all_epochs,"card_publication_epochs":card_epochs,"card_successes_while_writing":card_successes,"latest_observed_while_writing":latest_observed,"first_success_ms":first_success_ms,"paired_preparing_responses":preparing,"paired_all_mixed_status_latency":catalog_sampling::latency(&mut all_ms),"paired_cards_mixed_status_latency":catalog_sampling::latency(&mut cards_ms),"writer_latency":catalog_sampling::latency(&mut writer_ms),"warm_publication_total_latency":catalog_sampling::latency(&mut warm_total),"cold_publication_total_latency":catalog_sampling::latency(&mut cold_total),"publication_fence_upper_bound_latency":catalog_sampling::latency(&mut fence_times),"publication_timing_samples":timing_rows,"independent_debug_gate":independent,"single_update_tuple_work":tuple_work,"single_update_storage_reused":measured.storage_generation==previous_storage,"point_patch_plan":plan,"elapsed_seconds":total_started.elapsed().as_secs_f64(),"overload_boundary":"A backlog above 32 returns to bounded background work; arbitrary write rates are not guaranteed.","acceptance_boundary":"The frozen independent phase is an internal debug gate; native/device/release acceptance remains separate."});
    println!("CATALOG_CATCHUP_EVIDENCE {evidence}");
    if let Ok(path) = std::env::var("FERREX_CATALOG_CATCHUP_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&evidence)?)?;
    }
    // Persist both passing and failing evidence before enforcing frozen gates.
    assert_eq!(
        evidence["independent_debug_gate"]["gate_passed"], true,
        "independent 60-second gate failed; preserve its complete evidence"
    );
    assert!(physical_final < 2_000_000_000);
    assert!(total_started.elapsed() < Duration::from_secs(220));
    Ok(())
}
