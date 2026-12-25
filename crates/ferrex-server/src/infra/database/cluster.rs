//! The folder with the data, and what has to be right before PostgreSQL
//! works in it.

use anyhow::{Context, ensure};
use rustix::process::{Pid, Signal, getgid, getuid, kill_process};
use std::{
    env,
    error::Error,
    fmt,
    fs::{self, File, TryLockError},
    io::{self, ErrorKind, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    thread::sleep,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use tracing::{info, warn};

/// What the folder with the data is called in the server's home.
pub const DATA: &str = "postgres";
/// What a leftover PostgreSQL gets to write everything down.
const PATIENCE: Duration = Duration::from_secs(60);
/// What the programs may know about the machine. Everything else is meant for
/// others, such as `PGPORT` or a library that a converter needs.
const PASSED_ON: [&str; 4] = ["PATH", "TZ", "TZDIR", "LOCALE_ARCHIVE"];

/// The data was written by programs of another major version.
///
/// No restart changes that, so whoever starts the server has to read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherVersion {
    data: PathBuf,
    theirs: u32,
    ours: u32,
}

impl Error for OtherVersion {}

impl fmt::Display for OtherVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { data, theirs, ours } = self;
        let data = data.display();
        if theirs > ours {
            return write!(
                f,
                "The database in {data} was written by PostgreSQL {theirs}, \
                 but this older version of Ferrex brings PostgreSQL {ours}. \
                 Go back to the version of Ferrex that ran here last."
            );
        }
        write!(
            f,
            "The database in {data} was written by PostgreSQL {theirs}, and \
             PostgreSQL {ours} in this version of Ferrex cannot read it. \
             Nothing is lost. Go back to the version of Ferrex that ran here \
             last and make a backup in its console. Then update again and \
             rename the folder {data}: Ferrex makes a new database and \
             restores the latest backup."
        )
    }
}

/// The database in the server's home, and the programs for it.
#[derive(Debug, Clone)]
pub struct Cluster {
    programs: PathBuf,
    home: PathBuf,
    data: PathBuf,
}

impl Cluster {
    pub fn new(programs: PathBuf, home: &Path) -> Self {
        let (home, data) = (home.to_owned(), home.join(DATA));
        Self {
            programs,
            home,
            data,
        }
    }

    /// Where the data is.
    pub fn data(&self) -> &Path {
        &self.data
    }

    /// Where the server keeps everything.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// One of PostgreSQL's programs.
    pub fn program(&self, name: &str) -> Command {
        let mut command = Command::new(self.programs.join(name));
        command.env_clear().env("LC_ALL", "C");
        for name in PASSED_ON {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        command
    }

    /// Keeps all other processes of this server away from the data for as
    /// long as the file is open. There is none if another one was first.
    pub fn claim(&self) -> anyhow::Result<Option<File>> {
        let home = self.home.display();
        fs::create_dir_all(&self.home)
            .with_context(|| format!("cannot create the folder {home}"))?;
        let mut options = File::options();
        options.create(true).append(true).mode(0o600);
        let file = options
            .open(self.home.join("postgres.lock"))
            .with_context(|| must_own(&self.home))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => {
                warn!(
                    %error,
                    "{home} cannot be locked. Never let two servers use it"
                );
                Ok(Some(file))
            }
        }
    }

    /// The folder with the socket of a database that is ready.
    pub fn socket(&self) -> Option<PathBuf> {
        let about =
            fs::read_to_string(self.data.join("postmaster.pid")).ok()?;
        // Process, data, start, port, socket, network, memory, state.
        let lines: Vec<_> = about.lines().collect();
        let ready = lines.get(7)?.trim() == "ready";
        ready.then(|| lines[4].into())
    }

    /// Makes sure that there is data, that the programs can read it, and that
    /// nobody else works with it.
    pub fn prepare(&self) -> anyhow::Result<()> {
        let ours = self.version()?;
        match fs::read_to_string(self.data.join("PG_VERSION")) {
            Ok(theirs) => {
                let theirs = major(&theirs).with_context(|| {
                    format!("{} is damaged", self.data.display())
                })?;
                if theirs != ours {
                    let data = self.data.clone();
                    return Err(OtherVersion { data, theirs, ours }.into());
                }
                self.clear()
            }
            Err(error) if error.kind() == ErrorKind::NotFound => self.create(),
            Err(error) => Err(error).with_context(|| must_own(&self.data)),
        }
    }

    /// The major version of the programs.
    fn version(&self) -> anyhow::Result<u32> {
        let printed = self.program("postgres").arg("--version").output();
        let printed = printed.with_context(|| {
            format!("cannot run PostgreSQL from {}", self.programs.display())
        })?;
        major(&String::from_utf8_lossy(&printed.stdout))
            .with_context(|| complaint(&printed))
    }

    /// Makes an empty database beside the place where it belongs. One that a
    /// power cut left unfinished can never be mistaken for a whole one.
    fn create(&self) -> anyhow::Result<()> {
        let data = self.data.display();
        let inside = fs::read_dir(&self.data);
        ensure!(
            inside.is_err() || inside.is_ok_and(|mut all| all.next().is_none()),
            "{data} holds something else than a database. Move it away."
        );
        info!(folder = %data, "making a new database");
        let new = self.home.join("postgres.new");
        match fs::remove_dir_all(&new) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(error).with_context(|| must_own(&new));
            }
            _ => {}
        }
        let mut initdb = self.program("initdb");
        initdb.arg("--pgdata").arg(&new).args([
            "--username=postgres",
            "--auth=trust",
            "--data-checksums",
            "--encoding=UTF8",
            // The order of text comes with PostgreSQL. That of the system
            // changes with its updates, which breaks indexes.
            "--locale-provider=builtin",
            "--builtin-locale=C.UTF-8",
            "--locale=C",
            // Searching needs to know what a letter is in any language.
            "--lc-ctype=C.UTF-8",
            "--no-instructions",
        ]);
        let _names = self.lend_a_name(&mut initdb)?;
        let made = initdb.output().context("cannot run initdb")?;
        ensure!(
            made.status.success(),
            "Cannot make a database in {}. PostgreSQL says: {}",
            self.home.display(),
            complaint(&made)
        );
        fs::rename(&new, &self.data).with_context(|| {
            format!("cannot move the new database to {data}")
        })?;
        // Not every file system can do this, and the folder is in place.
        let _ = File::open(&self.home).and_then(|folder| folder.sync_all());
        Ok(())
    }

    /// `initdb` refuses to work for a user without a name, which is what a
    /// number in a container's settings usually is. A library that comes with
    /// the programs answers for the system then.
    fn lend_a_name(
        &self,
        command: &mut Command,
    ) -> anyhow::Result<Option<[NamedTempFile; 2]>> {
        let (user, group) = (getuid().as_raw(), getgid().as_raw());
        let known = fs::read_to_string("/etc/passwd").unwrap_or_default();
        let user_of = |line: &str| line.split(':').nth(2)?.parse::<u32>().ok();
        let library = self.programs.parent();
        let library = library.map(|all| all.join("lib/libnss_wrapper.so"));
        let Some(library) = library.filter(|library| library.exists()) else {
            return Ok(None);
        };
        if known.lines().any(|line| user_of(line) == Some(user)) {
            return Ok(None);
        }
        // A container that may only write to its folders has no other place.
        let file = |text: String| -> io::Result<NamedTempFile> {
            let mut file = NamedTempFile::new_in(&self.home)?;
            file.write_all(text.as_bytes())?;
            Ok(file)
        };
        let users = file(format!("ferrex:x:{user}:{group}::/:/bin/false\n"))?;
        let groups = file(format!("ferrex:x:{group}:\n"))?;
        command
            .env("LD_PRELOAD", library)
            .env("NSS_WRAPPER_PASSWD", users.path())
            .env("NSS_WRAPPER_GROUP", groups.path());
        Ok(Some([users, groups]))
    }

    /// A server that was killed can leave PostgreSQL running, and always
    /// leaves the file that names its process.
    ///
    /// In a container the same number soon belongs to another process, or to
    /// a thread of this one. PostgreSQL would take that for a database that
    /// is still running and refuse to start, so the file has to go.
    fn clear(&self) -> anyhow::Result<()> {
        let file = self.data.join("postmaster.pid");
        let Ok(about) = fs::read_to_string(&file) else {
            return Ok(());
        };
        // Without a list of processes, PostgreSQL has to find out by itself.
        let Some(running) = self.running() else {
            return Ok(());
        };
        let first = about.lines().next().and_then(|line| line.parse().ok());
        if let Some(first) = first
            && running.contains(&first)
            && let Some(first) = Pid::from_raw(first)
        {
            warn!("PostgreSQL still runs from before. It is stopped first");
            let _ = kill_process(first, Signal::INT);
        }
        let until = Instant::now() + PATIENCE;
        while self.running().is_some_and(|running| !running.is_empty()) {
            ensure!(
                Instant::now() < until,
                "Another PostgreSQL works in {} and does not stop.",
                self.data.display()
            );
            sleep(Duration::from_millis(50));
        }
        match fs::remove_file(&file) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(error).with_context(|| must_own(&file))
            }
            _ => Ok(()),
        }
    }

    /// All processes of PostgreSQL that work with this data. Each of them
    /// stays in its folder.
    fn running(&self) -> Option<Vec<i32>> {
        let data = fs::canonicalize(&self.data).ok()?;
        let all = fs::read_dir("/proc").ok()?.flatten();
        let ours = all.filter_map(|entry| {
            let id = entry.file_name().to_str()?.parse().ok()?;
            let name = fs::read_to_string(entry.path().join("comm")).ok()?;
            let folder = fs::read_link(entry.path().join("cwd")).ok()?;
            (name.contains("postgres") && folder == data).then_some(id)
        });
        Some(ours.collect())
    }
}

/// Says whom a folder has to belong to.
fn must_own(path: &Path) -> String {
    format!(
        "Ferrex cannot use {}. It has to belong to user {} and group {}",
        path.display(),
        getuid().as_raw(),
        getgid().as_raw()
    )
}

/// 17 from `17` as well as from `postgres (PostgreSQL) 17.10`.
fn major(text: &str) -> Option<u32> {
    let digit = |letter: char| letter.is_ascii_digit();
    let number = text
        .split_whitespace()
        .find(|word| word.starts_with(digit))?;
    number
        .split(|letter: char| !digit(letter))
        .next()?
        .parse()
        .ok()
}

/// The end of what a program complained about, on one line.
fn complaint(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    let lines = text.lines().map(|line| {
        line.trim_start_matches("initdb: ")
            .trim_start_matches("error: ")
    });
    let lines: Vec<_> = lines.filter(|line| !line.trim().is_empty()).collect();
    match lines.len() {
        0 => "nothing at all".into(),
        count => lines[count.saturating_sub(3)..].join(" "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_read_as_programs_and_folders_write_it() {
        for (text, number) in [
            ("17\n", Some(17)),
            ("postgres (PostgreSQL) 17.10\n", Some(17)),
            ("postgres (PostgreSQL) 18beta1", Some(18)),
            (
                "postgres (PostgreSQL) 16.9 (Debian 16.9-1.pgdg120+1)",
                Some(16),
            ),
            ("", None),
        ] {
            assert_eq!(major(text), number, "{text}");
        }
    }
}
