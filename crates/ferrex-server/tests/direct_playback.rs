//! Real Ferrex authentication, playback tickets and media authorization over QUIC.
use anyhow::Result;
use axum_test::TestServer;
use ferrex_connect::Bridge;
use ferrex_core::api::routes::{utils::replace_param, v1};
use ferrex_server::infra::{
    direct_connect::DirectListener, startup::NoopStartupHooks,
};
use serde_json::{Value, json};
use sqlx::{ConnectOptions, PgPool};
use uuid::Uuid;

mod common;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ticketed_ranges_and_account_permissions_cross_the_direct_ingress(
    pool: PgPool,
) -> Result<()> {
    let (_, state, temporary) = common::build_test_app_with_transport_security(
        pool.clone(),
        &NoopStartupHooks,
    )
    .await?
    .into_parts();
    assert!(
        ferrex_server::infra::direct_connect::start(&state)
            .await?
            .is_none()
    );
    let router =
        ferrex_server::infra::http_app::create_app(state.clone(), true);
    let plaintext = TestServer::new(
        ferrex_server::infra::http_app::create_app(state.clone(), false),
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    plaintext
        .get("/ping")
        .add_header("x-forwarded-proto", "https")
        .await
        .assert_status(axum::http::StatusCode::MOVED_PERMANENTLY);
    let setup = TestServer::new(router.clone())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, _) =
        common::create_test_account(&setup, &state, "direct_owner").await?;
    let (viewer, viewer_token) =
        common::create_test_account(&setup, &state, "direct_viewer").await?;
    let admin = state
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
        .assign_user_role(owner, admin.id, owner)
        .await?;
    let library = Uuid::new_v4();
    let media = Uuid::new_v4();
    let file = Uuid::new_v4();
    let path = temporary.path().join("direct-fixture.mkv");
    tokio::fs::write(&path, b"0123456789abcdef").await?;
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Direct fixture','movies',ARRAY['/tmp'])").bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'movie',$4,'direct-fixture.mkv',16,true)")
        .bind(file).bind(library).bind(media).bind(path.to_string_lossy().as_ref()).execute(&pool).await?;
    let server_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT server_id FROM content_access_server WHERE singleton=true",
    )
    .fetch_one(&pool)
    .await?;
    let key_path = temporary.path().join("direct/identity.json");
    let key = ferrex_server::infra::direct_identity::load_or_create(
        &key_path,
        temporary.path(),
        server_id,
    )?;
    let public_key = key.public().to_string();
    let listener = DirectListener::bind(
        key,
        "127.0.0.1:0".parse()?,
        false,
        None,
        router,
        server_id,
    )
    .await?;
    let bridge = Bridge::start(listener.descriptor()).await?;
    let client = reqwest::Client::new();
    let identity: Value = client
        .get(format!("{}/.well-known/ferrex-connect", bridge.base_url()))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(identity["server_id"], server_id.to_string());
    assert_eq!(identity["endpoint_key"], listener.descriptor().endpoint_key);
    let login: Value = client
        .post(format!("{}{}", bridge.base_url(), v1::auth::LOGIN))
        .json(&json!({"username":"direct_owner","password":"Password#123"}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(
        client
            .get(format!("{}/ping", bridge.base_url()))
            .send()
            .await?
            .headers()["strict-transport-security"],
        "max-age=31536000"
    );
    let token = login["data"]["access_token"].as_str().unwrap();
    let ticket_path =
        replace_param(v1::stream::PLAYBACK_TICKET, "{id}", file.to_string());
    let ticket: Value = client
        .get(format!("{}{ticket_path}", bridge.base_url()))
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let playback_token = ticket["data"]["access_token"].as_str().unwrap();
    let stream_path = replace_param(v1::stream::PLAY, "{id}", file.to_string());
    let stream_url = format!("{}{stream_path}", bridge.base_url());
    let response = client
        .get(&stream_url)
        .query(&[("access_token", playback_token)])
        .header("range", "bytes=4-7")
        .send()
        .await?;
    assert_eq!(response.status(), 206);
    assert_eq!(response.headers()["content-range"], "bytes 4-7/16");
    assert_eq!(response.bytes().await?.as_ref(), b"4567");
    assert_eq!(
        client
            .get(&stream_url)
            .bearer_auth("invalid-token")
            .send()
            .await?
            .status(),
        401
    );
    let exported =
        std::process::Command::new(env!("CARGO_BIN_EXE_ferrex-server"))
            .args(["direct", "descriptor"])
            .env("FERREX_ENV_FILE", temporary.path().join("test.env"))
            .env(
                "DATABASE_URL",
                pool.connect_options().to_url_lossy().as_str(),
            )
            .env("FERREX_DIRECT_KEY_FILE", &key_path)
            .env("FERREX_DIRECT_ADDRESSES", "media.example.org:33111")
            .output()?;
    assert!(exported.status.success(), "descriptor export failed");
    let exported = ferrex_connect::ConnectionDescriptor::from_link(
        std::str::from_utf8(&exported.stdout)?,
    )?;
    assert_eq!(exported.server_id, server_id);
    assert_eq!(exported.endpoint_key, public_key);
    assert_eq!(exported.addresses, ["media.example.org:33111"]);
    // Exercise the shipped operator entry points against the same initialized server.
    let cli = |arguments: Vec<String>| {
        let database = pool.connect_options().to_url_lossy().to_string();
        let key = key_path.clone();
        let env = temporary.path().join("test.env");
        tokio::task::spawn_blocking(move || {
            std::process::Command::new(env!("CARGO_BIN_EXE_ferrex-server"))
                .args(arguments)
                .env("FERREX_ENV_FILE", env)
                .env("DATABASE_URL", database)
                .env("FERREX_DIRECT_KEY_FILE", key)
                .env("FERREX_DIRECT_ADDRESSES", "media.example.org:33111")
                .output()
        })
    };
    let shared = cli(vec!["direct".into(), "share".into()]).await??;
    assert!(shared.status.success());
    assert_eq!(
        ferrex_connect::ConnectionDescriptor::from_link(std::str::from_utf8(
            &shared.stdout
        )?)?,
        exported
    );
    let svg = cli(vec![
        "direct".into(),
        "share".into(),
        "--format".into(),
        "svg".into(),
    ])
    .await??;
    assert!(svg.status.success());
    let svg = std::str::from_utf8(&svg.stdout)?;
    assert!(svg.contains("<svg"));
    assert!(!svg.contains(token) && !svg.contains("__ferrex_connect"));
    if let Ok(path) = std::env::var("FERREX_DIRECT_CAPTURE_DIR") {
        std::fs::create_dir_all(&path)?;
        std::fs::write(
            std::path::Path::new(&path).join("connection.svg"),
            svg,
        )?;
        std::fs::write(
            std::path::Path::new(&path).join("connection.txt"),
            &shared.stdout,
        )?;
    }
    let status = cli(vec!["direct".into(), "status".into()]).await??;
    assert!(status.status.success());
    let status: Value = serde_json::from_slice(&status.stdout)?;
    assert_eq!(status["external_reachability"], "unverified");
    assert_eq!(status["recent_listener_report"], false);
    let probe = cli(vec![
        "direct".into(),
        "probe".into(),
        listener.descriptor().to_link()?,
    ])
    .await??;
    assert!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let probe: Value = serde_json::from_slice(&probe.stdout)?;
    assert_eq!(probe["relay_enabled"], false);
    assert_eq!(probe["observation"], "from_this_machine");
    assert_eq!(probe["server_id"], server_id.to_string());
    let link = probe["link_ms"].as_u64().expect("link resolution time");
    let dial = probe["elapsed_ms"].as_u64().expect("direct handshake time");
    let total = probe["total_ms"].as_u64().expect("time to result");
    assert!(total >= link + dial);
    println!(
        "direct probe on loopback took {total} ms including {dial} ms to verify"
    );
    assert_eq!(
        client
            .post(format!("{}{}", bridge.base_url(), v1::setup::CREATE_ADMIN))
            .send()
            .await?
            .status(),
        403
    );
    client.put(format!("{}/api/v1/admin/users/{viewer}/content-access", bridge.base_url())).bearer_auth(token)
        .json(&json!({"expected_revision":1,"all_libraries":false,"library_ids":[]})).send().await?.error_for_status()?;
    assert_eq!(
        client
            .get(&stream_url)
            .bearer_auth(&viewer_token)
            .send()
            .await?
            .status(),
        404
    );
    sqlx::query("UPDATE auth_sessions SET revoked=true WHERE user_id=$1 AND scope='playback'").bind(owner).execute(&pool).await?;
    assert_eq!(
        client
            .get(&stream_url)
            .query(&[("access_token", playback_token)])
            .header("range", "bytes=8-11")
            .send()
            .await?
            .status(),
        401
    );
    let second: Value = client
        .get(format!("{}{ticket_path}", bridge.base_url()))
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let expired_token = second["data"]["access_token"].as_str().unwrap();
    sqlx::query("UPDATE auth_sessions SET created_at=now()-interval '2 days', expires_at=now()-interval '1 day' WHERE user_id=$1 AND scope='playback' AND NOT revoked").bind(owner).execute(&pool).await?;
    assert_eq!(
        client
            .get(&stream_url)
            .query(&[("access_token", expired_token)])
            .header("range", "bytes=4-7")
            .send()
            .await?
            .status(),
        401
    );
    bridge.close().await;
    listener.close().await;
    Ok(())
}
