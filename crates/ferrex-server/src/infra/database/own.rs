//! Runs PostgreSQL as a part of the server.
//!
//! Nobody else can reach it: it answers on a socket in a folder that only
//! this user can enter, and on no network. So it needs no password.

use super::{Who, cluster::Cluster};
use crate::infra::machine;
use anyhow::{Context, bail, ensure};
use rustix::process::{Pid, Signal, geteuid, kill_process};
use sqlx::{
    ConnectOptions, Connection, PgConnection,
    postgres::{PgConnectOptions, PgSslMode},
};
use std::{
    env,
    fs::{File, Permissions},
    io::{BufRead, BufReader, Read},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::{sync::watch, task::spawn_blocking, time::timeout};
use tracing::{debug, error, info, warn};
use url::Url;

/// It only makes up the name of the socket.
const PORT: u16 = 5432;
/// The system allows this many bytes for the path of a socket.
const LONGEST: usize = 107;
/// Connections beyond those of the server, for commands and repairs.
const SPARE: u32 = 20;
/// How often a database that starts is asked whether it is ready.
const PAUSE: Duration = Duration::from_millis(50);
/// Writing everything down can take a while on a slow disk.
const PATIENCE: Duration = Duration::from_secs(60);

/// The database of this server while it is in use.
#[derive(Debug)]
pub struct Postgres {
    /// How to connect to it.
    pub address: String,
    data: PathBuf,
    /// Nothing if another process of this server runs it.
    process: Option<Process>,
}

impl Postgres {
    /// Starts it. A command uses the one of a server that is running.
    pub async fn start(
        programs: PathBuf,
        home: &Path,
        who: Who,
        connections: u32,
    ) -> anyhow::Result<Self> {
        ensure!(
            !geteuid().is_root(),
            "PostgreSQL never works for root. Start Ferrex as another user. \
             In a container, PUID and PGID say which one."
        );
        let cluster = Cluster::new(programs, home);
        let data = cluster.data().to_owned();
        let Some(alone) = cluster.claim()? else {
            ensure!(
                who == Who::Command,
                "Ferrex is running already and uses {}.",
                home.display()
            );
            let socket = theirs(&cluster).await?;
            let address = address(&socket)?;
            return Ok(Self {
                address,
                data,
                process: None,
            });
        };
        let cluster = spawn_blocking(move || {
            cluster.prepare()?;
            anyhow::Ok(cluster)
        });
        let cluster = cluster.await??;
        let process = Process::start(&cluster, alone, connections)?;
        let mut first = process.first_connection(&data).await?;
        make_room(&mut first).await?;
        first.close().await?;
        info!("the database is ready");
        let address = address(process.socket.path())?;
        Ok(Self {
            address,
            data,
            process: Some(process),
        })
    }

    /// Why it ended, if it did so by itself.
    pub fn ended(&self) -> Option<String> {
        let process = self.process.as_ref()?;
        let ended = *process.ended.borrow();
        ended.then(|| process.reason(&self.data))
    }

    /// Tells when it has ended, for whatever reason.
    pub fn watch(&self) -> Option<watch::Receiver<bool>> {
        self.process.as_ref().map(|process| process.ended.clone())
    }

    /// Lets it write everything down while nobody waits for that.
    ///
    /// A database that was just made or restored has a thousand new files,
    /// and waits for the disk with each of them. It would do so when it is
    /// stopped, but a container has only ten seconds for its end.
    pub fn write_down(&self) {
        let Some(process) = &self.process else { return };
        let options = admin(process.socket.path());
        tokio::spawn(async move {
            let since = Instant::now();
            let written = async {
                let mut own = options.connect().await?;
                sqlx::query!("CHECKPOINT").execute(&mut own).await?;
                own.close().await
            };
            match written.await {
                Ok(()) => info!(
                    elapsed_ms = since.elapsed().as_millis() as u64,
                    "the database has written everything down"
                ),
                // It stops already, or says by itself what is wrong.
                Err(error) => debug!(%error, "the database was interrupted"),
            }
        });
    }

    /// Lets it write everything down and waits for its end.
    pub async fn stop(self) {
        let Some(process) = self.process else { return };
        let mut ended = process.ended.clone();
        if *ended.borrow() {
            return;
        }
        let mut end = async |patience| {
            let ended = ended.wait_for(|ended| *ended);
            timeout(patience, ended).await.is_ok()
        };
        // Whoever is still connected is sent away.
        process.signal(Signal::INT);
        if !end(PATIENCE).await {
            warn!("the database takes too long to stop, and is cut off");
            process.signal(Signal::QUIT);
            end(PATIENCE).await;
        }
        info!("the database has stopped");
    }
}

/// The process that everything else of PostgreSQL belongs to.
#[derive(Debug)]
struct Process {
    id: Pid,
    /// Its last words that explain an end.
    words: Arc<Mutex<String>>,
    ended: watch::Receiver<bool>,
    socket: TempDir,
    /// Keeps others away until all of this is gone.
    _alone: File,
}

impl Process {
    fn start(
        cluster: &Cluster,
        alone: File,
        connections: u32,
    ) -> anyhow::Result<Self> {
        let socket = private_folder(cluster.home())?;
        let mut command = cluster.program("postgres");
        command.arg("-D").arg(cluster.data());
        for (name, value) in parameters(socket.path(), connections) {
            command.arg("-c").arg(format!("{name}={value}"));
        }
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            // Ctrl-C reaches every process of a group at once, but the server
            // has to end first.
            .process_group(0)
            .spawn()
            .context("cannot start PostgreSQL")?;
        let id = Pid::from_child(&child);
        let output = child.stderr.take();
        let words = Arc::<Mutex<String>>::default();
        let (tell, ended) = watch::channel(false);
        let heard = Arc::clone(&words);
        // PostgreSQL stops if nobody reads what it says, so this must not
        // depend on anything that the server does or stops doing.
        thread::Builder::new()
            .name("postgres".into())
            .spawn(move || {
                if let Some(output) = output {
                    listen(output, &heard);
                }
                let _ = child.wait();
                let _ = tell.send(true);
            })?;
        Ok(Self {
            id,
            words,
            ended,
            socket,
            _alone: alone,
        })
    }

    /// Waits until it answers, however long it repairs itself after a power
    /// cut.
    async fn first_connection(
        &self,
        data: &Path,
    ) -> anyhow::Result<PgConnection> {
        let options = admin(self.socket.path());
        let mut told = Instant::now();
        loop {
            match options.connect().await {
                Ok(connection) => return Ok(connection),
                // There is no socket yet.
                Err(sqlx::Error::Io(_)) => {}
                // "The database system is starting up."
                Err(sqlx::Error::Database(error))
                    if error.code().as_deref() == Some("57P03") => {}
                Err(error) => return Err(error.into()),
            }
            if *self.ended.borrow() {
                bail!(self.reason(data));
            }
            if told.elapsed() > Duration::from_secs(10) {
                told = Instant::now();
                info!(
                    "the database is still starting. After a power cut it \
                     repairs itself, which can take minutes"
                );
            }
            tokio::time::sleep(PAUSE).await;
        }
    }

    fn reason(&self, data: &Path) -> String {
        let words = self.words.lock().unwrap_or_else(PoisonError::into_inner);
        let data = data.display();
        if words.is_empty() {
            return format!("The database in {data} ended without a word.");
        }
        format!("The database in {data} ended. PostgreSQL says: {words}")
    }

    fn signal(&self, signal: Signal) {
        // Once it has ended, its number may belong to another process.
        if !*self.ended.borrow() {
            let _ = kill_process(self.id, signal);
        }
    }
}

impl Drop for Process {
    /// Whoever gives up early does not leave PostgreSQL behind.
    fn drop(&mut self) {
        self.signal(Signal::INT);
        let until = Instant::now() + PATIENCE;
        while !*self.ended.borrow() && Instant::now() < until {
            thread::sleep(PAUSE);
        }
    }
}

/// What it is told at every start, so that an update can change it. The
/// server adds more for each of its connections.
fn parameters(socket: &Path, connections: u32) -> Vec<(&'static str, String)> {
    let socket = socket.display().to_string().replace('"', "\"\"");
    let memory = machine::all_memory().unwrap_or(0);
    let shared = (memory / 8).clamp(128 << 20, 1 << 30) >> 20;
    let mut all = vec![
        ("listen_addresses", String::new()),
        ("unix_socket_directories", format!("\"{socket}\"")),
        ("unix_socket_permissions", "0700".into()),
        ("port", PORT.to_string()),
        ("max_connections", (connections + SPARE).to_string()),
        ("shared_buffers", format!("{shared}MB")),
        // Fewer writes, which matters most on the disks of a home server.
        ("checkpoint_timeout", "15min".into()),
        ("wal_compression", "on".into()),
        // Compiling short questions takes longer than answering them.
        ("jit", "off".into()),
        // All that it says goes into the server's log, see `listen`.
        ("logging_collector", "off".into()),
        ("log_destination", "stderr".into()),
        ("log_line_prefix", "%b|".into()),
        ("log_checkpoints", "off".into()),
    ];
    if cfg!(target_os = "linux") {
        // A container has 64 MB at `/dev/shm`. One large question that
        // several processes answer together needs more.
        all.push(("dynamic_shared_memory_type", "sysv".into()));
    }
    all
}

/// A folder that nobody else can enter, with a path that is short enough.
fn private_folder(home: &Path) -> anyhow::Result<TempDir> {
    let mut why = None;
    for parent in [env::temp_dir(), home.to_owned()] {
        let made = tempfile::Builder::new()
            .prefix("ferrex-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(&parent);
        match made {
            Ok(folder) => {
                let socket = folder.path().join(format!(".s.PGSQL.{PORT}"));
                if socket.as_os_str().len() <= LONGEST {
                    return Ok(folder);
                }
                let long =
                    format!("the path of {} is too long", parent.display());
                why.get_or_insert(long);
            }
            Err(error) => {
                why.get_or_insert(format!("{}: {error}", parent.display()));
            }
        }
    }
    let why = why.unwrap_or_default();
    bail!("There is no place for the database's socket. {why}")
}

/// The address of the database in a server that is running.
async fn theirs(cluster: &Cluster) -> anyhow::Result<PathBuf> {
    let until = Instant::now() + PATIENCE;
    loop {
        // It has none while it starts or stops.
        if let Some(socket) = cluster.socket() {
            return Ok(socket);
        }
        ensure!(
            Instant::now() < until,
            "The database of the running server does not answer."
        );
        tokio::time::sleep(PAUSE).await;
    }
}

/// How to connect to it as the one who may do everything.
fn admin(socket: &Path) -> PgConnectOptions {
    PgConnectOptions::new_without_pgpass()
        .socket(socket)
        .port(PORT)
        .username("postgres")
        .database("postgres")
        .ssl_mode(PgSslMode::Disable)
        // What it does here takes as long as the disk needs.
        .disable_statement_logging()
}

fn address(socket: &Path) -> anyhow::Result<String> {
    let socket = socket.to_str().context("the path of a socket is no text")?;
    let parts = [("host", socket), ("user", "ferrex"), ("sslmode", "disable")];
    Ok(Url::parse_with_params("postgresql:///ferrex", parts)?.into())
}

/// Makes the role and the database that Ferrex works with. The role may do
/// what one on somebody's own server may, and no more.
async fn make_room(admin: &mut PgConnection) -> sqlx::Result<()> {
    let known = sqlx::query!(
        r#"SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'ferrex')
                      AS "role!",
                  EXISTS (SELECT 1 FROM pg_database WHERE datname = 'ferrex')
                      AS "database!""#
    )
    .fetch_one(&mut *admin)
    .await?;
    if !known.role {
        sqlx::query!("CREATE ROLE ferrex LOGIN")
            .execute(&mut *admin)
            .await?;
    }
    if !known.database {
        sqlx::query!("CREATE DATABASE ferrex OWNER ferrex")
            .execute(&mut *admin)
            .await?;
    }
    Ok(())
}

/// Passes on what PostgreSQL says until it ends. Every line begins with who
/// says it, and then how serious it is.
fn listen(output: impl Read, words: &Mutex<String>) {
    let mut explaining = false;
    for line in BufReader::new(output).split(b'\n') {
        let Ok(line) = line else { return };
        let line = String::from_utf8_lossy(&line);
        let (who, said) = line.split_once('|').unwrap_or(("", &*line));
        let (kind, text) = said.split_once(":  ").unwrap_or(("", said));
        // The server hears by itself what is wrong with its own questions,
        // and that something ends because it was asked to is no news.
        let news = who != "client backend"
            && !text.ends_with("due to administrator command");
        let mut words = words.lock().unwrap_or_else(PoisonError::into_inner);
        match kind {
            "PANIC" | "FATAL" if news => {
                error!(target: "postgres", "{text}");
                *words = text.to_owned();
                explaining = true;
            }
            "DETAIL" | "HINT" if explaining => {
                error!(target: "postgres", "{text}");
                words.push(' ');
                words.push_str(text);
            }
            "ERROR" | "WARNING" if news => {
                warn!(target: "postgres", "{text}");
                explaining = false;
            }
            _ => {
                debug!(target: "postgres", "{said}");
                explaining = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_last_words_say_why_it_ended() {
        let said = "postmaster|LOG:  starting PostgreSQL 17.10\n\
            client backend|ERROR:  duplicate key value\n\
            client backend|DETAIL:  Key (id)=(1) already exists.\n\
            checkpointer|PANIC:  could not write to file \"pg_wal/x\": \
            No space left on device\n\
            postmaster|LOG:  checkpointer process was terminated\n\
            postmaster|FATAL:  could not open file \"a|b\"\n\
            postmaster|HINT:  Free some space.\n\
            autovacuum worker|FATAL:  terminating autovacuum process due to \
            administrator command\n\
            client backend|FATAL:  the database system is shutting down\n";
        let words = Mutex::default();
        listen(said.as_bytes(), &words);
        assert_eq!(
            *words.lock().unwrap(),
            "could not open file \"a|b\" Free some space."
        );
    }

    #[test]
    fn nobody_else_can_enter_the_folder_of_the_socket() {
        let home = tempfile::tempdir().unwrap();
        let folder = private_folder(home.path()).unwrap();
        let mode = folder.path().metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
