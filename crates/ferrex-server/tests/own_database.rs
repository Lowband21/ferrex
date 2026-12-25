//! A server that brings its own database, from an empty folder on.
//!
//! It runs as a process of its own, and everything goes over HTTP, signals
//! and the command line, as it does for the person who owns it.
#![cfg(target_os = "linux")]

use anyhow::{Context, Result, ensure};
use ferrex_console::backup;
use ferrex_core::api::routes::v1;
use reqwest::StatusCode;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use sqlx::{ConnectOptions, PgPool};
use std::{
    env,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::time::sleep;

const NAME: &str = "anna";
const PASSWORD: &str = "Quiet-Evening-9!";

/// The folders of one person, and the programs that the package brings.
struct Place {
    root: TempDir,
    programs: PathBuf,
}

impl Place {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        for name in ["config", "media", "cache"] {
            fs::create_dir(root.path().join(name))?;
        }
        Ok(Self {
            root,
            programs: programs()?,
        })
    }

    fn config(&self) -> PathBuf {
        self.root.path().join("config")
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferrex-server"));
        command.env_clear().current_dir(self.root.path());
        for name in ["PATH", "LOCALE_ARCHIVE", "LD_LIBRARY_PATH"] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("FERREX_CONFIG_DIR", self.config())
            .env("FERREX_POSTGRES_BIN", &self.programs)
            .env("MEDIA_ROOT", self.root.path().join("media"))
            .env("CACHE_DIR", self.root.path().join("cache"))
            .env("FERREX_DISABLE_FFMPEG", "1");
        command
    }

    fn start(&self) -> Result<Server> {
        self.start_as(self.command())
    }

    fn start_as(&self, mut command: Command) -> Result<Server> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        drop(listener);
        let output = self.root.path().join(format!("output-{port}"));
        let file = File::create(&output)?;
        let process = command
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .stdout(file.try_clone()?)
            .stderr(file)
            .spawn()?;
        Ok(Server {
            process,
            output,
            address: format!("http://127.0.0.1:{port}"),
            client: reqwest::Client::builder().no_proxy().build()?,
        })
    }

    /// Runs a command that somebody typed and returns what it printed.
    fn run(&self, words: &[&str]) -> Result<String> {
        let done = self.command().args(words).output()?;
        let text = String::from_utf8_lossy(&done.stdout).into_owned();
        let complaint = String::from_utf8_lossy(&done.stderr);
        ensure!(done.status.success(), "{words:?}: {text}{complaint}");
        Ok(text)
    }

    /// The processes of PostgreSQL that work with this person's data.
    fn postgres(&self) -> Vec<String> {
        let data = self.config().join("postgres");
        let all = fs::read_dir("/proc").into_iter().flatten().flatten();
        all.filter(|entry| {
            fs::read_link(entry.path().join("cwd")).is_ok_and(|cwd| cwd == data)
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
    }

    /// The first process of PostgreSQL.
    fn postmaster(&self) -> Result<String> {
        let file = self.config().join("postgres/postmaster.pid");
        let text = fs::read_to_string(file)?;
        Ok(text.lines().next().context("an empty file")?.to_owned())
    }

    /// Who started PostgreSQL, once for every one that runs.
    fn started_by(&self) -> Vec<String> {
        let all = self.postgres();
        let parents = all.iter().filter_map(|process| parent(process));
        parents.filter(|parent| !all.contains(parent)).collect()
    }
}

struct Server {
    process: Child,
    output: PathBuf,
    address: String,
    client: reqwest::Client,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Server {
    fn printed(&self) -> String {
        fs::read_to_string(&self.output).unwrap_or_default()
    }

    async fn answers(&mut self, wanted: StatusCode) -> Result<String> {
        let until = Instant::now() + Duration::from_secs(120);
        loop {
            let health = format!("{}/health", self.address);
            if let Ok(answer) = self.client.get(health).send().await
                && answer.status() == wanted
            {
                return Ok(answer.text().await?);
            }
            let ended = self.process.try_wait()?;
            ensure!(
                ended.is_none() && Instant::now() < until,
                "{ended:?}: {}",
                self.printed()
            );
            sleep(Duration::from_millis(100)).await;
        }
    }

    async fn post(
        &self,
        path: &str,
        body: Value,
        token: &str,
    ) -> Result<(StatusCode, Value)> {
        let request = self.client.post(format!("{}{path}", self.address));
        let answer = request.bearer_auth(token).json(&body).send().await?;
        let status = answer.status();
        let text = answer.text().await?;
        let value = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok((status, value["data"].clone()))
    }

    /// The first account, with the code from the log.
    async fn set_up(&self) -> Result<()> {
        let printed = self.printed();
        let (_, code) = printed
            .rsplit_once("setup code is ")
            .context("the log has no code for the first account")?;
        let (code, _) = code.split_once(". ").context("no end")?;
        let start = json!({ "device_name": "A browser" });
        let (_, claim) = self.post(v1::setup::CLAIM_START, start, "").await?;
        let confirm = json!({ "claim_code": claim["claim_code"] });
        let (_, claim) =
            self.post(v1::setup::CLAIM_CONFIRM, confirm, "").await?;
        let account = json!({
            "username": NAME,
            "display_name": "Anna",
            "password": PASSWORD,
            "setup_token": code,
            "claim_token": claim["claim_token"],
        });
        let (status, _) =
            self.post(v1::setup::CREATE_ADMIN, account, "").await?;
        ensure!(status == StatusCode::OK, "{status}: {}", self.printed());
        Ok(())
    }

    async fn sign_in(&self) -> Result<String> {
        let who = json!({ "username": NAME, "password": PASSWORD });
        let (status, tokens) = self.post(v1::auth::LOGIN, who, "").await?;
        ensure!(status == StatusCode::OK, "{status}: {}", self.printed());
        let token = tokens["access_token"].as_str().context("no token")?;
        Ok(token.to_owned())
    }

    /// Waits until a new server stands in its place, with its database.
    async fn starts_again(&mut self, place: &Place, old: &str) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(60);
        while place.postmaster().is_ok_and(|now| now == old) {
            ensure!(Instant::now() < until, "{}", self.printed());
            sleep(Duration::from_millis(50)).await;
        }
        self.answers(StatusCode::OK).await?;
        let process = self.process.id().to_string();
        assert_eq!(place.started_by(), [process], "one, by the same process");
        Ok(())
    }

    async fn ends(&mut self) -> Result<ExitStatus> {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = self.process.try_wait()? {
                return Ok(status);
            }
            ensure!(Instant::now() < until, "{}", self.printed());
            sleep(Duration::from_millis(50)).await;
        }
    }

    async fn stop(mut self) -> Result<()> {
        signal(Signal::TERM, &self.process.id().to_string())?;
        let status = self.ends().await?;
        ensure!(status.success(), "{status}: {}", self.printed());
        Ok(())
    }
}

fn signal(signal: Signal, process: &str) -> Result<()> {
    let process = Pid::from_raw(process.parse()?).context("no process")?;
    Ok(kill_process(process, signal)?)
}

fn parent(process: &str) -> Option<String> {
    let status = fs::read_to_string(format!("/proc/{process}/status")).ok()?;
    let parent = status.lines().find_map(|line| line.strip_prefix("PPid:"))?;
    Some(parent.trim().to_owned())
}

fn printed_by(program: &Path, words: &[&str]) -> Result<String> {
    let done = Command::new(program).args(words).output()?;
    ensure!(done.status.success(), "{}", program.display());
    Ok(String::from_utf8(done.stdout)?.trim().to_owned())
}

#[tokio::test]
async fn a_server_brings_its_own_database() -> Result<()> {
    let place = Place::new()?;
    let mut server = place.start()?;
    server.answers(StatusCode::OK).await?;
    server.set_up().await?;
    // Whoever stops it now does not have to wait for the disk.
    let until = Instant::now() + Duration::from_secs(60);
    while !server.printed().contains("has written everything down") {
        ensure!(Instant::now() < until, "{}", server.printed());
        sleep(Duration::from_millis(50)).await;
    }

    // Nobody else reaches it, and a person who asks for a backup does.
    let socket =
        fs::read_to_string(place.config().join("postgres/postmaster.pid"))?;
    let lines: Vec<_> = socket.lines().collect();
    assert_eq!(lines[5], "", "it answers on no network");
    place.run(&["backup", "make"])?;
    let listed = place.run(&["backup", "list"])?;
    let name = listed.split_whitespace().next().context("no backup")?;

    server.stop().await?;
    assert_eq!(place.postgres(), Vec::<String>::new());
    let data = place.config().join("postgres");
    let state = printed_by(
        &place.programs.join("pg_controldata"),
        &["-D", data.to_str().context("no text")?],
    )?;
    let state = state.lines().find(|line| line.contains("cluster state"));
    assert!(
        state.is_some_and(|line| line.ends_with("shut down")),
        "{state:?}"
    );

    // Everything is there after a power cut, too.
    let mut server = place.start()?;
    server.answers(StatusCode::OK).await?;
    server.sign_in().await?;
    drop(server);
    assert_ne!(place.postgres(), Vec::<String>::new(), "it was left behind");
    let mut server = place.start()?;
    server.answers(StatusCode::OK).await?;
    let token = server.sign_in().await?;

    // A restore starts the server again in its place, and the database too.
    let restore = backup::RESTORE.replace("{name}", name);
    let before = place.postmaster()?;
    let (status, _) = server.post(&restore, json!({}), &token).await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    server.starts_again(&place, &before).await?;
    server.sign_in().await?;
    assert!(server.printed().contains("restored a backup"));

    // Without its database it does not pretend to work.
    signal(Signal::KILL, &place.postmaster()?)?;
    let status = server.ends().await?;
    assert_eq!(status.code(), Some(1), "{}", server.printed());
    let printed = server.printed();
    let last = printed.lines().last().unwrap_or_default();
    assert!(last.contains("The database in"), "{last}");
    Ok(())
}

#[tokio::test]
async fn it_starts_from_nothing_as_often_as_somebody_wishes() -> Result<()> {
    let place = Place::new()?;
    let mut server = place.start()?;
    server.answers(StatusCode::OK).await?;
    for _ in 0..2 {
        server.set_up().await?;
        let token = server.sign_in().await?;
        let before = place.postmaster()?;
        let start = backup::START_FROM_NOTHING;
        let (status, _) = server.post(start, json!({}), &token).await?;
        assert_eq!(status, StatusCode::OK, "{}", server.printed());
        server.starts_again(&place, &before).await?;
    }
    server.set_up().await?;
    server.stop().await?;
    assert_eq!(place.postgres(), Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn a_command_starts_the_database_if_no_server_runs() -> Result<()> {
    let place = Place::new()?;
    place.run(&["db", "migrate"])?;
    assert_eq!(place.postgres(), Vec::<String>::new());
    place.run(&["db", "preflight"])?;
    assert_eq!(place.postgres(), Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn an_older_database_is_explained_and_not_touched() -> Result<()> {
    let place = Place::new()?;
    let data = place.config().join("postgres");
    fs::create_dir(&data)?;
    fs::write(data.join("PG_VERSION"), "12\n")?;
    let mut server = place.start()?;
    let page = server.answers(StatusCode::SERVICE_UNAVAILABLE).await?;
    assert!(page.contains("PostgreSQL 12"), "{page}");
    assert!(page.contains("make a backup"), "{page}");
    assert_eq!(fs::read_dir(&data)?.count(), 1);
    // It stays, since no restart would help, and still stops when asked to.
    sleep(Duration::from_secs(1)).await;
    server.answers(StatusCode::SERVICE_UNAVAILABLE).await?;
    server.stop().await
}

/// PostgreSQL's programs, as the development shell names them or in PATH.
fn programs() -> Result<PathBuf> {
    if let Some(folder) = env::var_os("FERREX_POSTGRES_BIN") {
        return Ok(folder.into());
    }
    let path = env::var_os("PATH").context("there is no PATH")?;
    env::split_paths(&path)
        .find(|folder| folder.join("initdb").is_file())
        .context("these tests need PostgreSQL's programs")
}

/// Nobody waits for a long update, and the system does not have to kill it.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn it_stops_while_it_still_starts(pool: PgPool) -> Result<()> {
    let place = Place::new()?;
    let mut command = place.command();
    let database = pool.connect_options().to_url_lossy();
    command.env("DATABASE_URL", database.as_str());

    // It cannot find out which updates the database has had.
    let mut busy = pool.begin().await?;
    sqlx::query("LOCK TABLE _sqlx_migrations")
        .execute(&mut *busy)
        .await?;
    let server = place.start_as(command)?;
    let waits = "SELECT EXISTS (SELECT FROM pg_locks \
                 WHERE relation = '_sqlx_migrations'::regclass \
                   AND database = (SELECT oid FROM pg_database \
                                   WHERE datname = current_database()) \
                   AND NOT granted)";
    let until = Instant::now() + Duration::from_secs(60);
    while !sqlx::query_scalar::<_, bool>(waits)
        .fetch_one(&pool)
        .await?
    {
        ensure!(Instant::now() < until, "{}", server.printed());
        sleep(Duration::from_millis(50)).await;
    }
    server.stop().await
}
