//! Real mounted HTTP routes, authenticated accounts, and disposable PostgreSQL.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::api::routes::v1;
use ferrex_server::infra::startup::NoopStartupHooks;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use uuid::Uuid;
mod common;
fn record(id: Uuid) -> Value {
    json!({"schema_version":1,"id":id,"recorded_at":"2026-10-10T12:00:00Z","kind":"search","search":{"query":"private history","fields":["title"],"filters":{"media_type":null,"watch_status":null,"genres":[],"year_range":null,"rating_range":null,"resolution_range":null,"library_ids":[]},"fuzzy":false,"library":null,"series":false},"discovery":null})
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mounted_history_lifecycle_is_private_bounded_and_does_not_run_discovery(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _tempdir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "history-owner").await?;
    let (_, other) =
        common::create_test_account(&server, &state, "history-other").await?;
    let auth = format!("Bearer {token}");
    let other = format!("Bearer {other}");
    server
        .get(v1::native::HISTORY)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let caps = server
        .get(v1::native::CAPABILITIES)
        .add_header("authorization", auth.as_str())
        .await;
    caps.assert_status_ok();
    let caps: Value = caps.json();
    assert_eq!(caps["data"]["history"]["version"], 1);
    assert_eq!(caps["data"]["home"]["version"], 1);
    assert!(caps["data"]["discovery_progress"].is_null());
    let id = Uuid::now_v7();
    let path = format!("/api/v1/history/{id}");
    let request = json!({"schema_version":1,"mutation_id":Uuid::now_v7(),"epoch":1,"expected_revision":null,"record":record(id)});
    let saved = server
        .put(&path)
        .add_header("authorization", auth.as_str())
        .json(&request)
        .await;
    saved.assert_status_ok();
    let reopen = server
        .get(&path)
        .add_header("authorization", auth.as_str())
        .await;
    reopen.assert_status_ok();
    let typed = reopen.json::<ferrex_core::api::ApiResponse<
        ferrex_core::api::types::history::HistoryReopen,
    >>();
    let typed = typed.data.expect("typed history reopen payload");
    assert_eq!(typed.entry.record.id, id);
    assert_eq!(typed.entry.record.search.query, "private history");
    assert_eq!(
        typed.discovery_availability,
        ferrex_core::api::types::history::HistoryAvailability::Ready
    );

    assert_eq!(
        reopen.json::<Value>()["data"]["entry"]["id"],
        id.to_string()
    );
    server
        .get(&path)
        .add_header("authorization", other.as_str())
        .await
        .assert_status(StatusCode::NOT_FOUND);
    assert!(
        server
            .get(v1::native::HISTORY)
            .add_header("authorization", other.as_str())
            .await
            .json::<Value>()["data"]["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let mut invalid = request.clone();
    invalid["schema_version"] = json!(2);
    server
        .put(&path)
        .add_header("authorization", auth.as_str())
        .json(&invalid)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    invalid = request.clone();
    invalid["record"]["journal"] = json!({"secret":"must not import"});
    server
        .put(&path)
        .add_header("authorization", auth.as_str())
        .json(&invalid)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    invalid = request.clone();
    invalid["mutation_id"] = json!(Uuid::now_v7());
    invalid["record"]["search"]["query"] = json!("x".repeat(4097));
    server
        .put(&path)
        .add_header("authorization", auth.as_str())
        .json(&invalid)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    invalid = request.clone();
    invalid["mutation_id"] = json!(Uuid::now_v7());
    invalid["record"]["search"]["library"] = json!(Uuid::now_v7());
    server
        .put(&path)
        .add_header("authorization", auth.as_str())
        .json(&invalid)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .get("/api/v1/history?limit=101")
        .add_header("authorization", auth.as_str())
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let imported_id = Uuid::now_v7();
    let local_id = Uuid::now_v7();
    let import_request = json!({"schema_version":1,"mutation_id":Uuid::now_v7(),"epoch":1,"source_id":Uuid::now_v7(),"entries":[{"source_entry_id":imported_id,"record":record(imported_id)},{"source_entry_id":local_id,"record":null}]});
    let imported = server
        .post(v1::native::HISTORY_IMPORT)
        .add_header("authorization", auth.as_str())
        .json(&import_request)
        .await;
    imported.assert_status_ok();
    assert_eq!(
        imported.json::<Value>()["data"]["receipt"]["imports"][1]["outcome"],
        "local_only"
    );
    server
        .get(&format!("/api/v1/history/{imported_id}"))
        .add_header("authorization", auth.as_str())
        .await
        .assert_status_ok();
    invalid = request.clone();
    invalid["record"]["search"]["filters"]["journal"] = json!({});
    server
        .put(&path)
        .add_header("authorization", auth.as_str())
        .json(&invalid)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    server.post(v1::native::HISTORY_CLEAR).add_header("authorization",auth.as_str()).json(&json!({"schema_version":1,"mutation_id":Uuid::now_v7(),"expected_epoch":1,"expected_revision":0,"confirmed":false})).await.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let runs_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM intelligence_runs")
            .fetch_one(&pool)
            .await?;
    let mut discovered = request.clone();
    discovered["mutation_id"] = json!(Uuid::now_v7());
    discovered["record"]["kind"] = json!("discovery");
    discovered["record"]["discovery"] = json!({"request_id":Uuid::now_v7(),"proposal_id":Uuid::now_v7(),"run_id":Uuid::now_v7(),"proposal_revision":null});
    server
        .put(&path)
        .add_header("authorization", auth.as_str())
        .json(&discovered)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .delete(&path)
        .add_header("authorization", auth.as_str())
        .json(
            &json!({"schema_version":1,"mutation_id":Uuid::now_v7(),"epoch":1}),
        )
        .await
        .assert_status_ok();
    let replay = server
        .put(&path)
        .add_header("authorization", auth.as_str())
        .json(&request)
        .await;
    replay.assert_status_ok();
    let replay: Value = replay.json();
    assert!(replay["data"]["entry"].is_null());
    assert_eq!(replay["data"]["receipt"]["outcome"], "superseded");
    let page: Value = server
        .get(v1::native::HISTORY)
        .add_header("authorization", auth.as_str())
        .await
        .json();
    server.post(v1::native::HISTORY_CLEAR).add_header("authorization",auth.as_str()).json(&json!({"schema_version":1,"mutation_id":Uuid::now_v7(),"expected_epoch":1,"expected_revision":page["data"]["revision"],"confirmed":true})).await.assert_status_ok();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM intelligence_runs")
            .fetch_one(&pool)
            .await?,
        runs_before
    );
    let receipts:Value=sqlx::query_scalar("SELECT jsonb_agg(receipt) FROM native_history_mutations WHERE account_id=$1").bind(owner).fetch_one(&pool).await?;
    assert!(!receipts.to_string().contains("private history"));
    Ok(())
}
