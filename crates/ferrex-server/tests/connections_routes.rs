//! Walk the same typed requests a player gets, over the authenticated router.
use anyhow::Result;
use axum::http::StatusCode;
use axum_test::TestServer;
use ferrex_core::api::{
    routes::v1::discovery::{CONNECTIONS, INTERESTS},
    types::connections::*,
};
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;

mod common;
#[allow(dead_code)]
#[path = "fixtures/console.rs"]
mod console;
#[allow(dead_code)]
#[path = "fixtures/home_rows.rs"]
mod fixture;
#[path = "connections_routes/scan.rs"]
mod scan;
#[path = "fixtures/scanned.rs"]
mod scanned;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

async fn read(
    server: &TestServer,
    auth: &str,
    request: Value,
) -> Result<ConnectionResponse> {
    let response = server
        .post(CONNECTIONS)
        .add_header("authorization", auth)
        .json(&request)
        .await;
    response.assert_status_ok();
    let body: Value = response.json();
    assert_eq!(body["status"], "success");
    assert!(!body.to_string().contains("PRIVATE HOME TITLE"));
    assert!(!body.to_string().contains("/home-fixture/"));
    Ok(serde_json::from_value(body["data"].clone())?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn title_to_other_collaborations_and_explicit_interest_round_trip(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _dir) = app.into_parts();
    let server = TestServer::builder()
        .http_transport()
        .build(
            router
                .with_state(state.clone())
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (viewer, token) =
        common::create_test_account(&server, &state, "connections").await?;
    let bearer = format!("Bearer {token}");
    let libs = fixture::Libraries::new();
    fixture::seed(&pool, libs, 4, 1, false).await?;
    // The shared home fixture reuses one payload for every reference.
    // A connections snapshot must identify the actual provider work.
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('id',tmdb_id)").execute(&pool).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(viewer).execute(&pool).await?;
    for library in [libs.movies, libs.series] {
        sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(viewer).bind(library).execute(&pool).await?;
    }
    let credits = json!({"cast":[{"id":11,"name":"The Performer","order":1}],"crew":[{"id":12,"name":"The Filmmaker","job":"Director"}]});
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||$1::jsonb WHERE media_kind='movie' AND tmdb_id IN (1,3)")
        .bind(credits).execute(&pool).await?;
    let work = json!({"work":{"Movie":fixture::id(1)}});
    server
        .post(CONNECTIONS)
        .json(&json!({"source":work}))
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    // A real launch may arrive before any Connections request. The lease
    // must return while the index read is blocked, even on a second device.
    let mut block = pool.begin().await?;
    sqlx::query("LOCK TABLE media_credit_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *block)
        .await?;
    let lease = || async {
        server
            .get("/api/v1/users/me/content-access")
            .add_header("authorization", bearer.as_str())
            .add_header("x-ferrex-content-lease", "2")
            .add_header(
                "x-ferrex-verification-nonce",
                uuid::Uuid::new_v4().simple().to_string(),
            )
            .await
            .assert_status_ok();
    };
    tokio::time::timeout(std::time::Duration::from_secs(4), lease()).await?;
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            if sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM pg_locks WHERE relation='media_credit_entries'::regclass
                    AND database=(SELECT oid FROM pg_database WHERE datname=current_database())
                    AND mode='AccessShareLock' AND NOT granted)"
            ).fetch_one(&mut *block).await? {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }).await??;
    tokio::time::timeout(std::time::Duration::from_secs(4), lease()).await?;
    block.commit().await?;
    // PostgreSQL queues this fence behind the waiting reader. Once we
    // acquire it, that read has finished. A second source query would hang.
    let mut block = pool.begin().await?;
    sqlx::query("LOCK TABLE media_credit_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *block)
        .await?;
    let root = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        read(&server, &bearer, json!({"source":work})),
    )
    .await??;
    block.commit().await?;
    assert_eq!(root.coverage.movies, 4);
    assert_eq!(root.coverage.series, 1);
    assert_eq!(root.coverage.episodes, 3);
    let tap = |action: &ConnectionAction| {
        serde_json::to_value(&action.request).unwrap()
    };
    let people = read(
        &server,
        &bearer,
        tap(root
            .actions
            .iter()
            .find(|a| a.request.view == ConnectionView::Credits)
            .unwrap()),
    )
    .await?;
    let actor = people.groups[0]
        .items
        .iter()
        .find(|c| c.subtitle == "Cast")
        .unwrap();
    let choose = read(&server, &bearer, tap(&actor.actions[0])).await?;
    let both =
        read(&server, &bearer, tap(&choose.groups[0].items[0].actions[0]))
            .await?;
    assert_eq!(both.groups[0].items.len(), 1);
    let matching = &both.groups[0].items[0];
    assert!(matching.reasons.iter().any(|r| r.contains("Director")));
    assert!(matching.reasons.iter().any(|r| r.contains("Cast")));
    let facts = &matching.evidence[0].facts;
    assert!(
        facts
            .iter()
            .any(|f| f.label == "Director" && f.value == "The Filmmaker")
    );
    assert!(
        facts
            .iter()
            .any(|f| f.label == "Cast" && f.value == "The Performer")
    );
    assert!(root.groups.iter().flat_map(|g| &g.shared).any(|b| {
        b.facts
            .iter()
            .any(|f| f.label == "Director" && f.value == "The Filmmaker")
    }));
    assert_eq!(
        serde_json::to_value(matching.open.as_ref().unwrap().media_id)?,
        json!({"Movie":fixture::id(3)})
    );
    let path = read(
        &server,
        &bearer,
        tap(both
            .actions
            .iter()
            .find(|a| a.request.view == ConnectionView::Trace)
            .unwrap()),
    )
    .await?;
    assert_eq!(path.groups[0].items.len(), 3);
    let skip = path.groups[0].items[1]
        .actions
        .iter()
        .find(|a| a.request.omit.len() == 2)
        .unwrap();
    assert!(read(&server, &bearer, tap(skip)).await?.groups.is_empty());
    let following = tap(root
        .actions
        .iter()
        .find(|a| a.request.view == ConnectionView::Following)
        .unwrap());
    assert!(
        read(&server, &bearer, following.clone())
            .await?
            .groups
            .is_empty()
    );
    let mut update =
        root.groups.iter().find_map(|g| g.interest.clone()).unwrap();
    server
        .post(INTERESTS)
        .add_header("authorization", bearer.as_str())
        .json(&update)
        .await
        .assert_status_ok();
    let saved = read(&server, &bearer, following).await?;
    update.follow = false;
    assert_eq!(saved.groups[0].interest.as_ref(), Some(&update));
    server
        .post(INTERESTS)
        .add_header("authorization", bearer.as_str())
        .json(&update)
        .await
        .assert_status_ok();
    let guessed = json!({"source":{"work":{"Movie":fixture::id(900000)}}});
    server
        .post(CONNECTIONS)
        .add_header("authorization", bearer.as_str())
        .json(&guessed)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    Ok(())
}
