//! Mounted authorization and durable recovery with an intentionally cold runtime
//! cache. No library actor is registered: accidental replay dispatch must fail.
use anyhow::Result;
use axum::{Router, http::StatusCode};
use axum_test::TestServer;
use ferrex_core::{
    api::routes::v1,
    api::types::{ScanLifecycleStatus, ScanRunMode},
    domain::scan::orchestration::{
        NewScanStartCommand, ScanRunOutcome, ScanRunRepository,
    },
    types::LibraryId,
};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use tempfile::TempDir;
use uuid::Uuid;

mod common;

async fn server(pool: &PgPool) -> Result<(TestServer, AppState, TempDir)> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, dir) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    Ok((server, state, dir))
}

async fn grant_admin(state: &AppState, actor: Uuid) -> Result<()> {
    let role = state
        .unit_of_work()
        .rbac
        .get_all_roles()
        .await?
        .into_iter()
        .find(|r| r.name == "admin")
        .unwrap();
    state
        .unit_of_work()
        .rbac
        .assign_user_role(actor, role.id, actor)
        .await?;
    Ok(())
}

async fn library(pool: &PgPool) -> Result<LibraryId> {
    let id = LibraryId(Uuid::now_v7());
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/synthetic/no-actor'])")
        .bind(id.to_uuid()).bind(format!("recovery-{id}")).execute(pool).await?;
    Ok(id)
}

fn base(lib: LibraryId) -> String {
    format!("/api/v1/libraries/{lib}")
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn durable_lookup_and_receipt_replay_work_without_any_runtime_history_or_dispatch(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _dir) = server(&pool).await?;
    let (actor, token) =
        common::create_test_account(&server, &state, "scan_recovery_owner")
            .await?;
    grant_admin(&state, actor).await?;
    let auth = format!("Bearer {token}");
    let (lib, other) = (library(&pool).await?, library(&pool).await?);
    let command_id = Uuid::now_v7();
    let admitted = state
        .unit_of_work()
        .scan_runs
        .admit_start_command(NewScanStartCommand {
            caller_id: actor,
            command_id,
            library_id: lib,
            mode: ScanRunMode::Manual,
        })
        .await?;
    let original = admitted.record.admission();
    let scan_id = original.scan_id;
    assert!(state.scan_control().active_scans().await.is_empty());
    let jobs_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM orchestrator_jobs")
            .fetch_one(&pool)
            .await?;
    let active = server
        .get(&format!("{}/scans:active", base(lib)))
        .add_header("authorization", auth.as_str())
        .await;
    active.assert_status_ok();
    assert_eq!(
        active.json::<Value>()["data"]["runs"][0]["scan_id"],
        json!(scan_id)
    );
    // This active receipt has never been registered in the current runtime.
    // A replay must not try to seed its nonexistent library actor.
    let response = server
        .post(&format!("{}/scans:start", base(lib)))
        .add_header("authorization", auth.as_str())
        .json(&json!({"correlation_id":command_id,"mode":"manual"}))
        .await;
    response.assert_status(StatusCode::ACCEPTED);
    assert_eq!(
        response.json::<Value>()["data"],
        serde_json::to_value(&original)?
    );
    assert!(state.scan_control().active_scans().await.is_empty());
    state
        .unit_of_work()
        .scan_runs
        .mark_terminal(ScanRunOutcome::new(
            scan_id,
            ScanLifecycleStatus::Completed,
            chrono::Utc::now(),
        ))
        .await?
        .unwrap();
    let history = server
        .get(v1::scan::HISTORY)
        .add_header("authorization", auth.as_str())
        .await;
    history.assert_status_ok();
    let history = history.json::<Value>();
    assert_eq!(history["data"]["count"], 1);
    assert_eq!(history["data"]["history"][0]["scan_id"], json!(scan_id));
    let point = server
        .get(&format!("{}/scans/{scan_id}", base(lib)))
        .add_header("authorization", auth.as_str())
        .await;
    point.assert_status_ok();
    assert_eq!(point.json::<Value>()["data"]["run"]["status"], "completed");
    let lookup = server
        .get(&format!("{}/scan-commands/{command_id}", base(lib)))
        .add_header("authorization", auth.as_str())
        .await;
    lookup.assert_status_ok();
    assert_eq!(
        lookup.json::<Value>()["data"]["command"]["admission"],
        serde_json::to_value(&original)?
    );
    assert_eq!(
        lookup.json::<Value>()["data"]["command"]["run"]["status"],
        "completed"
    );
    let replay = server
        .post(&format!("{}/scans:start", base(lib)))
        .add_header("authorization", auth.as_str())
        .json(&json!({"correlation_id":command_id}))
        .await;
    replay.assert_status(StatusCode::ACCEPTED);
    assert_eq!(
        replay.json::<Value>()["data"],
        serde_json::to_value(&original)?
    );
    // The wrong-library lookup must scope SQL before metadata decoding. Even a
    // malformed hidden row must not turn an authorized-library miss into 500.
    sqlx::query("UPDATE library_scan_runs SET metadata=$2 WHERE scan_id=$1")
        .bind(scan_id)
        .bind(json!({"tracked_job_ids":"unreadable-outside-path-library"}))
        .execute(&pool)
        .await?;
    let wrong_library = server
        .get(&format!("{}/scans/{scan_id}", base(other)))
        .add_header("authorization", auth.as_str())
        .await;
    wrong_library.assert_status_ok();
    assert!(wrong_library.json::<Value>()["data"]["run"].is_null());
    let missing = server
        .get(&format!("{}/scan-commands/{}", base(lib), Uuid::now_v7()))
        .add_header("authorization", auth.as_str())
        .await;
    missing.assert_status_ok();
    assert!(missing.json::<Value>()["data"]["command"].is_null());
    server
        .post(&format!("{}/scans:start", base(lib)))
        .add_header("authorization", auth.as_str())
        .json(&json!({"correlation_id":command_id,"mode":"resume"}))
        .await
        .assert_status(StatusCode::CONFLICT);
    server
        .post(&format!("{}/scans:start", base(lib)))
        .add_header("authorization", auth.as_str())
        .json(&json!({"correlation_id":Uuid::nil()}))
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let active = server
        .get(&format!("{}/scans:active", base(lib)))
        .add_header("authorization", auth.as_str())
        .await;
    active.assert_status_ok();
    assert_eq!(active.json::<Value>()["data"]["runs"], json!([]));
    let jobs_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM orchestrator_jobs")
            .fetch_one(&pool)
            .await?;
    assert_eq!(jobs_before, jobs_after);
    assert!(state.scan_control().active_scans().await.is_empty());
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM library_scan_runs")
            .fetch_one(&pool)
            .await?;
    assert_eq!(count, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn limited_library_scan_admin_can_recover_without_caller_leakage(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _dir) = server(&pool).await?;
    let (owner, owner_token) =
        common::create_test_account(&server, &state, "scan_scope_owner")
            .await?;
    let (scoped, scoped_token) =
        common::create_test_account(&server, &state, "scan_scope_limited")
            .await?;
    let (viewer, viewer_token) =
        common::create_test_account(&server, &state, "scan_scope_viewer")
            .await?;
    grant_admin(&state, owner).await?;
    grant_admin(&state, scoped).await?;
    assert!(
        !state
            .unit_of_work()
            .rbac
            .get_user_permissions(viewer)
            .await?
            .has_permission("libraries:scan")
    );
    let (allowed, hidden) = (library(&pool).await?, library(&pool).await?);
    let owner_auth = format!("Bearer {owner_token}");
    let scoped_auth = format!("Bearer {scoped_token}");
    let viewer_auth = format!("Bearer {viewer_token}");
    server.put(&format!("/api/v1/admin/users/{scoped}/content-access"))
        .add_header("authorization", owner_auth.as_str())
        .json(&json!({"expected_revision":1,"all_libraries":false,"library_ids":[allowed]}))
        .await.assert_status_ok();
    let owner_command = Uuid::now_v7();
    let scoped_command = Uuid::now_v7();
    let a = state
        .unit_of_work()
        .scan_runs
        .admit_start_command(NewScanStartCommand {
            caller_id: owner,
            command_id: owner_command,
            library_id: allowed,
            mode: ScanRunMode::Manual,
        })
        .await?;
    state
        .unit_of_work()
        .scan_runs
        .admit_start_command(NewScanStartCommand {
            caller_id: owner,
            command_id: Uuid::now_v7(),
            library_id: hidden,
            mode: ScanRunMode::Manual,
        })
        .await?;
    state
        .unit_of_work()
        .scan_runs
        .admit_start_command(NewScanStartCommand {
            caller_id: scoped,
            command_id: scoped_command,
            library_id: allowed,
            mode: ScanRunMode::Manual,
        })
        .await?;
    // The list of all scans is open to them. In this process none runs.
    let all = server
        .get(v1::scan::ACTIVE)
        .add_header("authorization", scoped_auth.as_str())
        .await;
    all.assert_status_ok();
    assert_eq!(all.json::<Value>()["data"]["count"], 0);
    let active = server
        .get(&format!("{}/scans:active", base(allowed)))
        .add_header("authorization", scoped_auth.as_str())
        .await;
    active.assert_status_ok();
    let data = active.json::<Value>();
    assert_eq!(data["data"]["runs"].as_array().unwrap().len(), 1);
    assert_eq!(data["data"]["runs"][0]["library_id"], json!(allowed));
    let scan_id = a.record.run.scan_id;
    for suffix in [
        "scans:capabilities".into(),
        "scans:active".into(),
        format!("scans/{scan_id}"),
        format!("scan-commands/{owner_command}"),
    ] {
        let path = format!("{}/{suffix}", base(allowed));
        server
            .get(&path)
            .add_header("authorization", scoped_auth.as_str())
            .await
            .assert_status_ok();
        server
            .get(&path)
            .add_header("authorization", viewer_auth.as_str())
            .await
            .assert_status(StatusCode::FORBIDDEN);
        server
            .get(&format!("{}/{suffix}", base(hidden)))
            .add_header("authorization", scoped_auth.as_str())
            .await
            .assert_status(StatusCode::NOT_FOUND);
        server
            .get(&path)
            .await
            .assert_status(StatusCode::UNAUTHORIZED);
    }
    let private = server
        .get(&format!("{}/scan-commands/{owner_command}", base(allowed)))
        .add_header("authorization", scoped_auth.as_str())
        .await;
    assert!(private.json::<Value>()["data"]["command"].is_null());
    let own = server
        .get(&format!("{}/scan-commands/{scoped_command}", base(allowed)))
        .add_header("authorization", scoped_auth.as_str())
        .await;
    assert_eq!(
        own.json::<Value>()["data"]["command"]["admission"]["scan_id"],
        json!(scan_id)
    );
    let cap = server
        .get(&format!("{}/scans:capabilities", base(allowed)))
        .add_header("authorization", scoped_auth.as_str())
        .await;
    assert_eq!(
        cap.json::<Value>()["data"],
        json!({"version":1,"durable_run_status":true,"durable_start_commands":true,"start_command_replay":true,"library_active_runs":true})
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn transcript_operator_routes_require_scan_permission(
    pool: PgPool,
) -> Result<()> {
    let (server, state, _dir) = server(&pool).await?;
    let (owner, owner_token) =
        common::create_test_account(&server, &state, "transcript_owner")
            .await?;
    let (_viewer, viewer_token) =
        common::create_test_account(&server, &state, "transcript_viewer")
            .await?;
    grant_admin(&state, owner).await?;
    let lib = library(&pool).await?;
    let owner_auth = format!("Bearer {owner_token}");
    let viewer_auth = format!("Bearer {viewer_token}");
    let media_id = Uuid::now_v7();
    let refresh = format!("/api/v1/media/movie/{media_id}/refresh-transcripts");
    for action in ["purge", "rebuild"] {
        server
            .post(&format!(
                "{}/media/movie/{media_id}/transcripts:{action}",
                base(lib)
            ))
            .add_header("authorization", viewer_auth.as_str())
            .json(&json!({"reason":"t"}))
            .await
            .assert_status(StatusCode::FORBIDDEN);
    }
    server
        .post(&refresh)
        .add_header("authorization", viewer_auth.as_str())
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let purge = server
        .post(&format!(
            "{}/media/movie/{media_id}/transcripts:purge",
            base(lib)
        ))
        .add_header("authorization", owner_auth.as_str())
        .json(&json!({"reason":"t"}))
        .await;
    purge.assert_status_ok();
    assert_eq!(purge.json::<Value>()["data"]["purged_sources"], 0);
    server
        .post(&refresh)
        .add_header("authorization", owner_auth.as_str())
        .await
        .assert_status_ok();
    Ok(())
}
