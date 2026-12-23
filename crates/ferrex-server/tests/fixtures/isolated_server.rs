//! A real loopback server over an SQLx-owned disposable database.
//! The child inherits no server settings, database credentials or media paths.
use anyhow::{Context, Result};
use ferrex_core::api::{
    routes::v1::catalog as routes,
    types::catalog::{VERSION, VERSION_HEADER},
};
use sqlx::{ConnectOptions, PgPool};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct Running {
    child: Child,
    pub endpoint: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    pub async fn start(
        pool: &PgPool,
        root: &Path,
        env: &Path,
        token: &str,
        enabled: bool,
    ) -> Result<Self> {
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        let endpoint = format!("http://127.0.0.1:{port}");
        // The in-process app constructs AuthCrypto from the integration
        // fixture keys. Match them here so both can verify the same login.
        let config = env.with_file_name("server.env");
        std::fs::write(
            &config,
            std::fs::read_to_string(env)?
                .replace("test-pepper", "integration-test-pepper")
                .replace("test-token-key", "integration-test-hmac"),
        )?;
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ferrex-server"));
        cmd.env_clear()
            .current_dir(env.parent().unwrap())
            .env(
                "PATH",
                std::env::var_os("PATH").context("media tools required")?,
            )
            .env("FERREX_ENV_FILE", &config)
            .env("FERREX_POSTGRES_AUTO_TUNE", "false")
            .env("FERREX_DIRECT_ENABLED", "false")
            .env("FERREX_DISABLE_FFMPEG", "1")
            .env("MEDIA_ROOT", root)
            .env(
                "DATABASE_URL",
                pool.connect_options().to_url_lossy().as_str(),
            )
            .env("RUST_LOG", "off")
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        if enabled {
            cmd.arg("--catalog-rehearsal");
        }
        let mut server = Self {
            child: cmd.spawn()?,
            endpoint,
        };
        let path = format!("{}{}", server.endpoint, routes::LIBRARIES);
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .build()?;
        let start = Instant::now();
        loop {
            if let Some(status) = server.child.try_wait()? {
                anyhow::bail!("isolated server exited {status}")
            }
            if let Ok(answer) = client
                .get(&path)
                .bearer_auth(token)
                .header(VERSION_HEADER, VERSION)
                .send()
                .await
            {
                assert_eq!(
                    answer.status().as_u16(),
                    if enabled { 200 } else { 404 }
                );
                if enabled {
                    assert_eq!(answer.headers()[VERSION_HEADER], VERSION);
                    assert_eq!(
                        client
                            .get(&path)
                            .bearer_auth(token)
                            .send()
                            .await?
                            .status()
                            .as_u16(),
                        426
                    );
                }
                break;
            }
            anyhow::ensure!(
                start.elapsed() < Duration::from_secs(40),
                "server did not become ready"
            );
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        Ok(server)
    }
}
