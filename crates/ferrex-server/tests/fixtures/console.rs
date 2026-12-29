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
