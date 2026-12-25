//! Asks a server on this machine whether it is well, for the health check
//! of a container.

use crate::infra::config::store::{self, Store, replace};
use anyhow::{Context, ensure};
use axum_server::Handle;
use ferrex_settings::{Settings, catalog::network};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    process,
    time::Duration,
};
use tokio::task::spawn_blocking;
use tracing::warn;

const PATIENCE: Duration = Duration::from_secs(5);
/// Lies in the server's own folder. Backups leave it out because of the dot.
const RUNNING: &str = ".running.json";
const AGAIN: &str = "The server is starting again.";

/// What the server says about itself to whoever asks for its health.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Running {
    /// It answers at this address. The settings may name another one already,
    /// which counts after the next start.
    At(String),
    /// It stopped answering only to start again as the same process.
    Again(Process),
}

/// A process, and not a later one with the same number.
#[derive(Deserialize, PartialEq, Serialize)]
struct Process {
    id: u32,
    /// When it began, as the system counts. Another program in its place does
    /// not change that.
    began: u64,
}

impl Process {
    fn find(id: u32) -> Option<Self> {
        let stat = fs::read_to_string(format!("/proc/{id}/stat")).ok()?;
        // The name in parentheses can contain anything.
        let (_, after) = stat.rsplit_once(") ")?;
        let began = after.split(' ').nth(19)?.parse().ok()?;
        Some(Self { id, began })
    }

    fn lives(&self) -> bool {
        Self::find(self.id).as_ref() == Some(self)
    }
}

/// Writes down where the server answers, as soon as it does.
pub async fn tell(home: PathBuf, secure: bool, server: Handle<SocketAddr>) {
    if let Some(bound) = server.listening().await {
        let address = address(secure, &bound.ip().to_string(), bound.port());
        write_down(home, Running::At(address)).await;
    }
}

/// Writes down that this process stops answering only to start again.
pub async fn tell_again(home: &Path) {
    if let Some(process) = Process::find(process::id()) {
        write_down(home.to_owned(), Running::Again(process)).await;
    }
}

async fn write_down(home: PathBuf, running: Running) {
    let written = spawn_blocking(move || {
        let path = home.join(RUNNING);
        let text = serde_json::to_string(&running)?;
        replace(&path, &text).inspect_err(|_| {
            // What it said before can be wrong now.
            let _ = fs::remove_file(&path);
        })
    });
    if let Ok(Err(error)) = written.await {
        warn!(%error, "cannot write down where the server answers");
    }
}

/// Fails unless the server says that it is well.
pub async fn ask(port: Option<u16>) -> anyhow::Result<()> {
    println!("{}", look(&store::home(), port).await?);
    Ok(())
}

async fn look(home: &Path, port: Option<u16>) -> anyhow::Result<&'static str> {
    let running = fs::read(home.join(RUNNING)).ok();
    let running = running.and_then(|text| serde_json::from_slice(&text).ok());
    let address = match running {
        // Whatever watches the container would end it in the middle of a
        // restore. At the first start it waits by itself, and must not hear
        // too early that all is well.
        Some(Running::Again(server)) if server.lives() => return Ok(AGAIN),
        Some(Running::At(address)) if port.is_none() => address,
        _ => expected(&Store::open(home.to_owned()).settings(), port),
    };
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(PATIENCE)
        // It asks the server beside it, whose certificate has another name.
        .danger_accept_invalid_certs(true)
        .build()?;
    let answer = client
        .get(format!("{address}/health"))
        // A server behind a proxy sends everybody else to the proxy.
        .header("x-forwarded-proto", "https")
        .send()
        .await
        .context("the server does not answer")?;
    let status = answer.status();
    ensure!(status.is_success(), "the server is not well ({status})");
    Ok("The server is well.")
}

/// Where a server with these settings answers.
fn expected(settings: &Settings, port: Option<u16>) -> String {
    let secure = settings.get(&network::CERTIFICATE).is_some()
        && settings.get(&network::CERTIFICATE_KEY).is_some();
    let port = port.unwrap_or_else(|| settings.get(&network::PORT));
    address(secure, &settings.get(&network::LISTEN), port)
}

/// How to reach a server that listens there from the machine itself.
fn address(secure: bool, listens: &str, port: u16) -> String {
    let scheme = if secure { "https" } else { "http" };
    let host = match listens.parse::<IpAddr>() {
        Ok(IpAddr::V6(all)) if all.is_unspecified() => "[::1]".into(),
        Ok(IpAddr::V6(one)) => format!("[{one}]"),
        Ok(IpAddr::V4(all)) if all.is_unspecified() => "127.0.0.1".into(),
        _ => listens.to_owned(),
    };
    format!("{scheme}://{host}:{port}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use ferrex_settings::{Declared, Layer, Setting, Value};

    /// A server's own folder with settings that name a port where nobody is.
    fn home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let settings = home.path().join("ferrex.toml");
        fs::write(settings, "network.port = 1\n").unwrap();
        home
    }

    #[tokio::test]
    async fn the_server_is_asked_where_it_really_answers() {
        let home = home();
        let well = Router::new().route("/health", get(|| async {}));
        let server = Handle::new();
        let anywhere = SocketAddr::from(([0, 0, 0, 0], 0));
        let listens = axum_server::bind(anywhere).handle(server.clone());
        tokio::spawn(listens.serve(well.into_make_service()));
        assert!(look(home.path(), None).await.is_err(), "nobody told");

        tell(home.path().to_owned(), false, server).await;
        look(home.path(), None).await.unwrap();
        assert!(look(home.path(), Some(1)).await.is_err());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_server_that_starts_again_is_not_broken() {
        let home = home();
        let home = home.path();
        write_down(home.to_owned(), Running::At(address(false, "::1", 1)))
            .await;
        assert!(look(home, None).await.is_err());
        tell_again(home).await;
        assert_eq!(look(home, None).await.unwrap(), AGAIN);

        // The first process of a container always has the same number.
        let mut earlier = Process::find(process::id()).unwrap();
        earlier.began -= 1;
        write_down(home.to_owned(), Running::Again(earlier)).await;
        assert!(look(home, None).await.is_err());
    }

    #[test]
    fn https_needs_a_certificate_and_its_key() {
        let mut layer = Layer::default();
        let mut with = |setting: &Setting| {
            layer.set(setting, Some(Value::from("/tls.pem")));
            let settings = Settings::new(Declared::default(), layer.clone());
            expected(&settings, None)
        };
        let plain = "http://127.0.0.1:3000";
        assert_eq!(with(network::CERTIFICATE.setting()), plain);
        let secure = "https://127.0.0.1:3000";
        assert_eq!(with(network::CERTIFICATE_KEY.setting()), secure);
    }
}
