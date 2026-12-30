//! A server with one administrator, Anna, who is signed in. A database that
//! knows her already keeps her.

use super::common;
use anyhow::{Result, anyhow};
use axum_test::TestServer;
use ferrex_server::{
    handlers::users::{UserService, user_service::CreateUserParams},
    infra::{
        app_state::AppState, http_app::create_app, startup::NoopStartupHooks,
    },
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use tempfile::TempDir;

pub struct Console {
    pub server: TestServer,
    pub state: AppState,
    /// What Anna's requests have as `authorization`.
    pub bearer: String,
    _folder: TempDir,
}

impl Console {
    pub async fn open(pool: &PgPool) -> Result<Self> {
        let hooks = &NoopStartupHooks;
        let app = common::build_test_app_with_hooks(pool.clone(), hooks);
        Self::start(pool, app.await?).await
    }

    #[allow(unused)]
    pub(super) async fn into_folder(self) -> Result<TempDir> {
        self.state.scan_control().orchestrator().shutdown().await?;
        Ok(self._folder)
    }

    /// The same server after a restart.
    #[allow(unused)]
    pub async fn restart(self, pool: &PgPool) -> Result<Self> {
        let Self {
            _folder: folder, ..
        } = self;
        let hooks = &NoopStartupHooks;
        let app = common::build_test_app_again(pool.clone(), hooks, folder);
        Self::start(pool, app.await?).await
    }

    pub(super) async fn start(
        pool: &PgPool,
        app: common::TestApp,
    ) -> Result<Self> {
        let (_, state, folder) = app.into_parts();
        // It takes orders for scans, but nobody works on them.
        state
            .scan_control()
            .orchestrator()
            .runtime()
            .start_mailbox_runner()
            .await?;
        // With everything that is around the routes on a real server.
        let router = create_app(state.clone(), false);
        let server = TestServer::builder()
            .http_transport()
            .build(router.into_make_service_with_connect_info::<SocketAddr>())
            .map_err(|e| anyhow!(e.to_string()))?;
        let known = "SELECT EXISTS (SELECT FROM users WHERE username='anna')";
        let is_known: bool = sqlx::query_scalar(known).fetch_one(pool).await?;
        if !is_known {
            let role =
                sqlx::query_scalar("SELECT id FROM roles WHERE name='admin'")
                    .fetch_one(pool)
                    .await?;
            UserService::new(&state)
                .create_user(CreateUserParams {
                    username: "anna".into(),
                    display_name: "Anna".into(),
                    password: "Password#123".into(),
                    is_active: true,
                    role_ids: vec![role],
                    ..Default::default()
                })
                .await?;
        }
        let login = json!({"username": "anna", "password": "Password#123"});
        let answer = server.post("/api/v1/auth/login").json(&login).await;
        let token = answer.json::<Value>()["data"]["access_token"].clone();
        let bearer = format!("Bearer {}", token.as_str().unwrap());
        Ok(Self {
            server,
            state,
            bearer,
            _folder: folder,
        })
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> T {
        let request = self.server.get(path);
        let answer = request.add_header("authorization", &self.bearer).await;
        answer.assert_status_ok();
        data(answer.json())
    }
}

/// What an answer carries.
pub fn data<T: DeserializeOwned>(body: Value) -> T {
    serde_json::from_value(body["data"].clone()).unwrap()
}

/// The HTTP fixture runs the scanner mailbox even with no scan workers.
/// A websocket can also be completing its disconnect when the last
/// response arrives. Keep one independent connection to this isolated
/// test database until PostgreSQL has observed the other clients leave.
pub async fn finish_server(c: Console, pool: PgPool) -> Result<()> {
    use sqlx::Connection;
    c.state.scan_control().orchestrator().shutdown().await?;
    drop(c);
    let mut observer = pool.acquire().await?.detach();
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    // A dropped SQLx connection pings asynchronously before returning
    // to the idle queue. Let those returns complete before closing the
    // pool, including the last request from a disconnecting screen.
    while pool.num_idle() < pool.size() as usize {
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!("test pool still has checked-out connections");
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    loop {
        tokio::time::timeout_at(deadline, pool.close()).await?;
        let clients = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()
               AND pid <> pg_backend_pid() AND backend_type='client backend'",
        ).fetch_one(&mut observer).await?;
        if clients == 0 {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            // Exclude statement text and parameters from diagnostics.
            let remaining = sqlx::query_as::<_, (String, String, i64, i64)>(
                "SELECT coalesce(state,'unknown'), coalesce(wait_event,'-'),
                    (1000 * extract(epoch FROM now() - backend_start))::bigint,
                    coalesce((1000 * extract(epoch FROM now() - state_change))::bigint,-1)
                 FROM pg_stat_activity WHERE datname=current_database()
                   AND pid <> pg_backend_pid() AND backend_type='client backend'",
            ).fetch_all(&mut observer).await?;
            let size = pool.size();
            anyhow::bail!("test pool size {size}, remaining: {remaining:?}");
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    observer.close().await?;
    Ok(())
}
