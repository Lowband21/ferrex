//! Real HTTP admission progress and original-authority/stamp boundaries.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{
    api::{
        routes::v1,
        types::{
            catalog_indices::*, content_access::UpdateContentAccessRequest,
            media_cards::ResolveMediaCardsRequest,
        },
    },
    database::catalog_projection::{publish, stage_next},
};
use ferrex_model::{LibraryId, MediaID, MovieID};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use uuid::Uuid;
mod common;

#[derive(Clone, Copy, Debug)]
enum Endpoint {
    All,
    Cards,
}
impl Endpoint {
    fn path(self) -> &'static str {
        match self {
            Self::All => v1::libraries::ALL_INDICES,
            Self::Cards => v1::media::RESOLVE_CARDS,
        }
    }
    fn request(self, library: Uuid) -> Value {
        match self {
            Self::All => {
                json!({"schema_version":1,"request_id":Uuid::now_v7(),"library_id":library,"filters":{"genres":[],"sort":"title","order":"ascending"},"expected":null})
            }
            Self::Cards => {
                json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":[MediaID::Movie(MovieID(library))],"expected":null})
            }
        }
    }
    fn changed(self) -> &'static str {
        match self {
            Self::All => "index_changed",
            Self::Cards => "media_card_index_changed",
        }
    }
}
const ENDPOINTS: [Endpoint; 2] = [Endpoint::All, Endpoint::Cards];
struct Fixture {
    server: TestServer,
    state: AppState,
    _temp: TempDir,
    owner: Uuid,
    auth: String,
    library: Uuid,
}
async fn refresh(pool: &PgPool) -> Result<()> {
    let mut connection = pool.acquire().await?;
    while let Some(staged) = stage_next(&mut connection).await? {
        assert!(publish(pool, staged).await?);
    }
    Ok(())
}
async fn fixture(pool: &PgPool, name: &str) -> Result<Fixture> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, name).await?;
    let library = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$1::text,'movies',ARRAY[$1::text],false,false)").bind(library).execute(pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$2,'movie',$2::text,'admission.mkv',1000)").bind(file).bind(library).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) VALUES($1,$1,$2,1,'Original title')").bind(library).bind(file).execute(pool).await?;
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,1,jsonb_build_object('overview','Original overview'),now())").bind(library).execute(pool).await?;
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
    refresh(pool).await?;
    Ok(Fixture {
        server,
        state,
        _temp: temp,
        owner,
        auth: format!("Bearer {token}"),
        library,
    })
}
async fn dirty(pool: &PgPool, library: Uuid) -> Result<()> {
    sqlx::query("UPDATE movie_references SET title='Latest committed title' WHERE id=$1").bind(library).execute(pool).await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=jsonb_build_object('overview','Latest committed overview') WHERE media_id=$1").bind(library).execute(pool).await?;
    Ok(())
}

// Observe the actual Preparing branch without changing its error, checks or
// locks. nextval survives its transaction's abort. All DDL is test-DB local.
async fn install_preparing_observer(pool: &PgPool) -> Result<()> {
    sqlx::query("CREATE SEQUENCE admission_preparing_attempts")
        .execute(pool)
        .await?;
    let original: String = sqlx::query_scalar("SELECT pg_get_functiondef('catalog_index_prepare(uuid[])'::regprocedure)").fetch_one(pool).await?;
    let needle = "RAISE EXCEPTION 'catalog_index_preparing'";
    assert_eq!(original.matches(needle).count(), 1);
    let observed = original.replace(needle, "PERFORM nextval('admission_preparing_attempts'); RAISE EXCEPTION 'catalog_index_preparing'");
    sqlx::query(&observed).execute(pool).await?;
    Ok(())
}
async fn rearm(pool: &PgPool) -> Result<()> {
    sqlx::query("ALTER SEQUENCE admission_preparing_attempts RESTART WITH 1")
        .execute(pool)
        .await?;
    Ok(())
}
async fn wait_preparing(pool: &PgPool) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if sqlx::query_scalar::<_, bool>(
                "SELECT is_called FROM admission_preparing_attempts",
            )
            .fetch_one(pool)
            .await?
            {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await??;
    Ok(())
}
fn conflict(response: &axum_test::TestResponse, code: &str) {
    response.assert_status(StatusCode::CONFLICT);
    let body: Value = response.json();
    assert_eq!(body["error"]["code"], code);
    assert!(body.get("data").is_none());
}

fn generic_conflict(
    response: &axum_test::TestResponse,
    expected_message: &str,
) {
    let body: Value = response.json();
    assert_eq!(
        response.status_code(),
        StatusCode::CONFLICT,
        "response: {body}"
    );
    assert!(body.get("data").is_none(), "response: {body}");
    assert_eq!(body["error"]["status"], 409, "response: {body}");
    assert_eq!(
        body["error"]["message"], expected_message,
        "response: {body}"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn same_http_request_progresses_after_publication_during_admission(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool, "admission_progress").await?;
    install_preparing_observer(&pool).await?;
    for endpoint in ENDPOINTS {
        // Change back before each attempt so both endpoints encounter real dirt.
        sqlx::query(
            "UPDATE movie_references SET title='Original title' WHERE id=$1",
        )
        .bind(f.library)
        .execute(&pool)
        .await?;
        refresh(&pool).await?;
        let storage: i64 = sqlx::query_scalar("SELECT storage_generation FROM catalog_index_ready WHERE library_id=$1").bind(f.library).fetch_one(&pool).await?;
        dirty(&pool, f.library).await?;
        rearm(&pool).await?;
        let mut body = endpoint.request(f.library);
        if matches!(endpoint, Endpoint::All) {
            body["filters"]["search"] = json!("Latest committed title");
        }
        let request = f
            .server
            .post(endpoint.path())
            .add_header("authorization", &f.auth)
            .json(&body);
        let publish_after_preparing = async {
            wait_preparing(&pool).await?;
            // This needs the catalog exclusive fence; retained read SHARE locks
            // would prevent this publication and the pending HTTP success.
            refresh(&pool).await
        };
        let (response, publication) =
            tokio::join!(request, publish_after_preparing);
        publication?;
        response.assert_status_ok();
        let received: Value = response.json();
        assert_eq!(received["data"]["request_id"], body["request_id"]);
        assert_eq!(received["data"]["items"].as_array().unwrap().len(), 1);
        if matches!(endpoint, Endpoint::Cards) {
            assert_eq!(
                received["data"]["items"][0]["summary"]["title"],
                "Latest committed title"
            );
            assert_eq!(
                received["data"]["items"][0]["summary"]["synopsis"],
                "Latest committed overview"
            );
        }
        let current: i64 =
            sqlx::query_scalar("SELECT sequence FROM catalog_index_state")
                .fetch_one(&pool)
                .await?;
        assert_eq!(received["data"]["stamp"]["catalog_sequence"], current);
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT storage_generation FROM catalog_index_ready WHERE library_id=$1").bind(f.library).fetch_one(&pool).await?, storage);
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn waiting_http_request_preserves_original_expected_stamp_message(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool, "admission_stamp").await?;
    install_preparing_observer(&pool).await?;
    for endpoint in ENDPOINTS {
        sqlx::query(
            "UPDATE movie_references SET title='Original title' WHERE id=$1",
        )
        .bind(f.library)
        .execute(&pool)
        .await?;
        refresh(&pool).await?;
        let mut body = endpoint.request(f.library);
        let before = f
            .server
            .post(endpoint.path())
            .add_header("authorization", &f.auth)
            .json(&body)
            .await;
        before.assert_status_ok();
        body["expected"] = before.json::<Value>()["data"]["stamp"].clone();
        dirty(&pool, f.library).await?;
        rearm(&pool).await?;
        let request = f
            .server
            .post(endpoint.path())
            .add_header("authorization", &f.auth)
            .json(&body);
        let publication = async {
            wait_preparing(&pool).await?;
            refresh(&pool).await
        };
        let (response, publication) = tokio::join!(request, publication);
        publication?;
        generic_conflict(&response, endpoint.changed());
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn waiting_http_request_revalidates_original_authority_message(
    pool: PgPool,
) -> Result<()> {
    install_preparing_observer(&pool).await?;
    for (index, endpoint) in ENDPOINTS.into_iter().enumerate() {
        let f = fixture(&pool, &format!("admission_revoke_{index}")).await?;
        dirty(&pool, f.library).await?;
        rearm(&pool).await?;
        let body = endpoint.request(f.library);
        let request = f
            .server
            .post(endpoint.path())
            .add_header("authorization", &f.auth)
            .json(&body);
        let revoke = async {
            wait_preparing(&pool).await?;
            f.state
                .unit_of_work()
                .content_access
                .update_policy(
                    f.owner,
                    f.owner,
                    UpdateContentAccessRequest {
                        expected_revision: 2,
                        all_libraries: false,
                        library_ids: vec![],
                    },
                )
                .await?;
            Ok::<_, anyhow::Error>(())
        };
        let (response, revoke) = tokio::join!(request, revoke);
        revoke?;
        generic_conflict(&response, "catalog_authority_changed");
        // No publisher is running: authority change must terminate retries.
        assert!(sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM catalog_index_dirty WHERE library_id=$1)").bind(f.library).fetch_one(&pool).await?);
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn persistent_dirty_http_admission_is_bounded_and_does_not_publish(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool, "admission_bounded").await?;
    install_preparing_observer(&pool).await?;
    dirty(&pool, f.library).await?;
    let before: (i64,i64) = sqlx::query_as("SELECT (SELECT sequence FROM catalog_index_state),(SELECT count(*) FROM catalog_index_journal)").fetch_one(&pool).await?;
    for endpoint in ENDPOINTS {
        rearm(&pool).await?;
        let started = Instant::now();
        let response = f
            .server
            .post(endpoint.path())
            .add_header("authorization", &f.auth)
            .json(&endpoint.request(f.library))
            .await;
        let elapsed = started.elapsed();
        conflict(&response, CATALOG_INDEX_PREPARING);
        assert_eq!(response.header("retry-after"), "1");
        assert!(
            elapsed >= Duration::from_millis(450)
                && elapsed < Duration::from_secs(1),
            "{endpoint:?}: {elapsed:?}"
        );
        let attempts: i64 = sqlx::query_scalar(
            "SELECT last_value FROM admission_preparing_attempts",
        )
        .fetch_one(&pool)
        .await?;
        println!(
            "ADMISSION_PREPARING_EVIDENCE {}",
            json!({"endpoint":format!("{endpoint:?}"),"attempts":attempts,"elapsed_ms":elapsed.as_secs_f64() * 1000.0})
        );
        assert!(attempts >= 2, "admission did not actually retry");
        // The pre-backoff 5 ms cadence could not exceed ~100 attempts in the
        // 500 ms window; backoff only ever lowers that.
        assert!(attempts <= 100, "admission retried too eagerly: {attempts}");
        let after: (i64,i64) = sqlx::query_as("SELECT (SELECT sequence FROM catalog_index_state),(SELECT count(*) FROM catalog_index_journal)").fetch_one(&pool).await?;
        assert_eq!(before, after);
        assert!(sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM catalog_index_dirty WHERE library_id=$1) AND NOT EXISTS(SELECT 1 FROM catalog_index_staging WHERE library_id=$1)").bind(f.library).fetch_one(&pool).await?);
    }
    Ok(())
}

async fn wait_admission_backend(pool: &PgPool) -> Result<i32> {
    Ok(tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(pid) = sqlx::query_scalar::<_,i32>("SELECT pid FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE 'SELECT catalog_index_prepare(%' LIMIT 1").fetch_optional(pool).await? { return Ok::<_,anyhow::Error>(pid) }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }).await??)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn cancellation_discards_active_admission_socket_and_releases_authority(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool, "admission_cancel").await?;
    let corpus = f
        .state
        .unit_of_work()
        .content_access
        .resolve_corpus(f.owner)
        .await?;
    for endpoint in ENDPOINTS {
        let mut blocker = pool.begin().await?;
        sqlx::query("SELECT sequence FROM catalog_index_state FOR UPDATE")
            .execute(&mut *blocker)
            .await?;
        let indices = f.state.unit_of_work().indices.clone();
        let original = corpus.clone();
        let body = endpoint.request(f.library);
        // Abort the repository future itself. Dropping an HTTP client alone
        // does not guarantee that Axum cancels the handler future.
        let task = tokio::spawn(async move {
            match endpoint {
                Endpoint::All => {
                    indices
                        .prepare_all_indices_authorized(
                            &original,
                            serde_json::from_value(body)?,
                        )
                        .await
                }
                Endpoint::Cards => {
                    indices
                        .prepare_media_cards_authorized(
                            &original,
                            serde_json::from_value::<ResolveMediaCardsRequest>(
                                body,
                            )?,
                        )
                        .await
                }
            }
        });
        let pid = wait_admission_backend(&pool).await?;
        // Prove authority was held before cancellation, while catalog waits.
        let held: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_locks WHERE pid=$1 AND mode='RowShareLock' AND relation='account_content_policies'::regclass)").bind(pid).fetch_one(&pool).await?;
        assert!(held);
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        // PostgreSQL may notice the disconnected socket when the bounded
        // admission statement times out; do not require client-drop detection.
        tokio::time::timeout(Duration::from_millis(750), async {
            loop {
                let active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1)").bind(pid).fetch_one(&pool).await?;
                if !active { return Ok::<_,anyhow::Error>(()) }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }).await??;
        // Keep the catalog blocker held: disappearance cannot be explained by
        // an unblocked query eventually finishing and returning to the pool.
        let mut authority = pool.begin().await?;
        sqlx::query("SELECT revision FROM account_content_policies WHERE account_id=$1 FOR UPDATE NOWAIT").bind(f.owner).execute(&mut *authority).await?;
        authority.rollback().await?;
        blocker.rollback().await?;
        f.server
            .post(endpoint.path())
            .add_header("authorization", &f.auth)
            .json(&endpoint.request(f.library))
            .await
            .assert_status_ok();
    }
    Ok(())
}
