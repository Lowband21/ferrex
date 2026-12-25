//! Backups of everything that cannot be found out again.
//!
//! One is made every day, before an update changes the database and before a
//! restore replaces it. A restore happens while the server starts, before
//! anything uses the database. That is also when a database that was lost
//! comes back by itself.

pub mod archive;
mod copy;
pub mod missed;
pub mod nothing;
mod waiting;

use crate::infra::{
    app_state::AppState,
    config::{
        AuthConfig,
        store::{Author, Store},
    },
    connections::{Connections, restored_keys},
    folders::{self, EMPTY, MISSING, Wrong},
    http_app::release_version,
    keep, keys,
    regular::Task,
};
use anyhow::{Context, bail, ensure};
use archive::Files;
use chrono::{
    DateTime, Days, Local, NaiveDateTime, SecondsFormat, TimeDelta, TimeZone,
    Utc,
};
use ferrex_console::backup::{self as wire, Holds, Why};
use ferrex_core::domain::server_changes::{self, Change, Target};
use ferrex_settings::{
    catalog::{backup as settings, remote},
    write_size,
};
use ferrexctl::folders::{patiently, trouble};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sqlx::PgPool;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::task::spawn_blocking;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use uuid::Uuid;

/// How a file begins while it is being uploaded.
const UPLOADING: &str = ".uploading-";
/// What to restore at the next start.
const NEXT: &str = "restore-next.json";
/// How the last restore ended.
const LAST: &str = "restored.json";
/// Why the last backup could not be made, until another one works.
const FAILED: &str = "backup-failed.json";
/// What the server notes about its backups is no part of one.
const NOTES: [&str; 5] = [NEXT, LAST, FAILED, missed::MADE, missed::MISSED];
/// How many to keep of those that were made before something else.
const KEPT_BEFORE: usize = 5;
/// How often a restore may begin.
const TRIES: u32 = 3;
/// What a backup leaves free on its disk. Often the database is on the same
/// one, and it stops when nothing is left.
const SPARE: u64 = 1 << 30;
/// The server has more important things to do right after its start.
const SETTLE: Duration = Duration::from_secs(300);
/// After a backup that could not be made.
const TRY_AGAIN: TimeDelta = TimeDelta::hours(1);

/// Where the backups are and what goes into them.
#[derive(Debug, Clone)]
pub struct Places {
    /// The server's home.
    pub home: PathBuf,
    /// The folder with the backups.
    pub folder: PathBuf,
    /// The key for remote access, if somebody chose a place for it.
    pub key: Option<PathBuf>,
}

impl Places {
    /// The places that the settings name.
    pub fn of(store: &Store) -> Self {
        let home = store.home().to_path_buf();
        let chosen = store.settings();
        let folder = chosen.get(&settings::FOLDER);
        let folder = folder.unwrap_or_else(|| home.join("backups"));
        let key = chosen.get(&remote::IDENTITY);
        Self { home, folder, key }
    }
}

/// What is going on with backups in this process.
#[derive(Debug, Clone, Default)]
pub struct Backups(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    /// Only one is made at a time.
    alone: tokio::sync::Mutex<()>,
    busy: Mutex<Option<(DateTime<Utc>, f32)>>,
    failed: Mutex<Option<Failed>>,
}

/// A backup that could not be made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Failed {
    at: DateTime<Utc>,
    /// What it was wanted for.
    why: Why,
    /// What went wrong.
    error: String,
}

impl Failed {
    /// What went wrong, and what comes next.
    pub fn told(&self) -> String {
        let next = match self.why {
            Why::Schedule => "The server tries again in an hour",
            // Nobody repeats what somebody asked for.
            _ => "Make another one when that is corrected",
        };
        format!("{}. {next}.", self.error)
    }
}

/// A backup that was just made.
#[derive(Debug, Clone)]
pub struct Made {
    pub name: String,
    pub holds: Holds,
}

impl Backups {
    /// As they were when the server stopped. A backup that failed before is
    /// still missing after a start.
    pub fn open(home: &Path) -> Self {
        let all = Self::default();
        *lock(&all.0.failed) = read_json(&home.join(FAILED));
        all
    }

    /// Everything the console shows.
    pub fn view(&self, store: &Store) -> wire::Backups {
        wire::Backups {
            list: list(&Places::of(store).folder),
            ..self.view_without(store, None)
        }
    }

    /// The same without the backups themselves, if their folder is `closed`.
    fn view_without(
        &self,
        store: &Store,
        closed: Option<Wrong>,
    ) -> wire::Backups {
        let places = Places::of(store);
        let restored: Option<Restored> = read_json(&places.home.join(LAST));
        wire::Backups {
            folder: places.folder.display().to_string(),
            closed: closed.map(Into::into),
            next_at: due(store).map(|(_, next)| said(next)),
            busy: lock(&self.0.busy).map(|(since, done)| wire::Busy {
                since: said(since),
                done,
            }),
            failed: self.failed().map(|failed| failed.error),
            restored: restored.map(|one| wire::Restored {
                name: one.name,
                at: said(one.at),
                failed: one.failed,
            }),
            list: Vec::new(),
        }
    }

    /// The last one, if it could not be made.
    pub fn failed(&self) -> Option<Failed> {
        lock(&self.0.failed).clone()
    }

    /// Whether one is being made.
    pub fn is_busy(&self) -> bool {
        lock(&self.0.busy).is_some()
    }

    /// Makes a backup and removes those that are too many afterwards.
    pub async fn make(
        &self,
        pool: PgPool,
        store: &Store,
        chosen: &AuthConfig,
        why: Why,
    ) -> anyhow::Result<Made> {
        let Ok(_alone) = self.0.alone.try_lock() else {
            bail!("a backup is already being made");
        };
        let places = Places::of(store);
        let keep = store.settings().get(&settings::KEEP);
        let since = Utc::now();
        *lock(&self.0.busy) = Some((since, 0.0));
        let progress = {
            let inner = Arc::clone(&self.0);
            move |done| *lock(&inner.busy) = Some((since, done))
        };
        let chosen = chosen.clone();
        let made = make(pool, places, chosen, why, keep, progress).await;
        *lock(&self.0.busy) = None;
        let failed = made.as_ref().err();
        let failed = failed.map(|error| note_failed(store.home(), why, error));
        *lock(&self.0.failed) = failed;
        made
    }

    /// When one could not be made, there is no use in trying at once again.
    fn may_try(&self) -> bool {
        let failed = lock(&self.0.failed);
        // Somebody may have put the clock back since then.
        failed
            .as_ref()
            .is_none_or(|one| (Utc::now() - one.at).abs() > TRY_AGAIN)
    }
}

/// Why nobody can look into the folder with the backups, as in `does not
/// answer`. Nobody waits long to hear that.
pub async fn closed(state: &AppState) -> Option<Wrong> {
    let folder = Places::of(state.settings_store()).folder;
    let said = state.folders().ask(&folder).await;
    said.wrong.filter(|why| ![EMPTY, MISSING].contains(why))
}

/// Everything the console shows.
pub async fn view(state: &AppState) -> anyhow::Result<wire::Backups> {
    let store = state.settings_store().clone();
    let backups = state.backups().clone();
    let closed = closed(state).await;
    // Another disk can take a while to wake up.
    let view = spawn_blocking(move || match closed {
        None => backups.view(&store),
        closed => backups.view_without(&store, closed),
    });
    Ok(view.await?)
}

async fn make(
    pool: PgPool,
    places: Places,
    chosen: AuthConfig,
    why: Why,
    keep: usize,
    progress: impl FnMut(f32) + Send + 'static,
) -> anyhow::Result<Made> {
    let started = std::time::Instant::now();
    // Compressing keeps a thread busy, so it does not take one of those that
    // answer people.
    let runtime = tokio::runtime::Handle::current();
    let made = spawn_blocking(move || {
        if let Some(why) = trouble(&places.folder) {
            bail!(why);
        }
        // The new one must not hide that those from before are gone.
        missed::look(&places, true);
        runtime.block_on(ensure_room(&pool, &places.folder))?;
        let name = name(Utc::now(), why);
        let file = places.folder.join(&name);
        let version = release_version();
        let sample = keys::sample(&chosen, &places.home);
        let sample = sample.unwrap_or_else(|error| {
            // Better one that says less than none.
            warn!("the backup does not say what its passwords need: {error:#}");
            None
        });
        let about = runtime.block_on(archive::write(
            &pool, &places, &file, why, &version, sample, progress,
        ))?;
        let bytes = fs::metadata(&file)?.len();
        thin_out(&places.folder, keep, missed::begun(&places.home));
        forget_failed(&places.home);
        missed::remember(&places);
        anyhow::Ok((
            Made {
                name,
                holds: about.holds,
            },
            bytes,
        ))
    });
    let (made, bytes) = made.await??;
    let seconds = started.elapsed().as_secs();
    info!(name = made.name, bytes, seconds, "made a backup");
    Ok(made)
}

/// Keeps in mind that one could not be made, also after a start.
fn note_failed(home: &Path, why: Why, error: &anyhow::Error) -> Failed {
    let (at, error) = (Utc::now(), format!("{error:#}"));
    let failed = Failed { at, why, error };
    if let Err(error) = write_json(&home.join(FAILED), &failed) {
        warn!(%error, "cannot write down that a backup failed");
    }
    failed
}

/// Whatever failed before, there is a backup now.
fn forget_failed(home: &Path) {
    if let Err(error) = forget(&home.join(FAILED)) {
        warn!(%error, "cannot forget that a backup failed");
    }
}

/// Removes a file, if it is there.
fn forget(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Better no backup than a database that stops.
async fn ensure_room(pool: &PgPool, folder: &Path) -> anyhow::Result<()> {
    let size = sqlx::query_scalar!(
        r#"SELECT pg_database_size(current_database()) AS "size!""#
    )
    .fetch_one(pool)
    .await?;
    // Compressed rows take much less than tables with their indexes.
    let wanted = u64::try_from(size).unwrap_or(0) / 2 + SPARE;
    let free = folders::free(folder).unwrap_or(u64::MAX);
    ensure!(
        free >= wanted,
        "the disk of {} has {} left, and a backup may need up to {}",
        folder.display(),
        write_size(free >> 20 << 20),
        write_size(wanted >> 20 << 20)
    );
    Ok(())
}

/// Removes what a server that was stopped in the middle left behind.
fn clean(folder: &Path) {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let gone = if name.starts_with(archive::MAKING) {
            fs::remove_dir_all(entry.path())
        } else if name.starts_with(UPLOADING) {
            fs::remove_file(entry.path())
        } else {
            continue;
        };
        if let Err(error) = gone {
            warn!(name = %name, %error, "cannot remove an unfinished backup");
        }
    }
}

/// Removes the oldest ones. Those that somebody asked for or brought here
/// stay until somebody removes them. If a new history has `begun`, those from
/// before it stay as well, because they can still bring the other one back.
fn thin_out(folder: &Path, keep: usize, begun: Option<DateTime<Utc>>) {
    let mut all = names(folder);
    all.retain(|name| parse(name).0 >= begun);
    all.sort();
    for (why, keep) in [
        (Why::Schedule, keep.max(1)),
        (Why::Update, KEPT_BEFORE),
        (Why::Restore, KEPT_BEFORE),
    ] {
        let such = all.iter().rev().filter(|name| parse(name).1 == why);
        for name in such.skip(keep) {
            if let Err(error) = fs::remove_file(folder.join(name)) {
                warn!(name, %error, "cannot remove an old backup");
            }
        }
    }
}

fn name(at: DateTime<Utc>, why: Why) -> String {
    format!("ferrex-{}-{}.tar", at.format("%Y%m%d-%H%M%S"), why.name())
}

/// When and why a backup was made, from its name.
fn parse(name: &str) -> (Option<DateTime<Utc>>, Why) {
    let parse = || {
        let rest = name.strip_prefix("ferrex-")?.strip_suffix(".tar")?;
        let (at, why) = rest.split_at_checked(15)?;
        let at = NaiveDateTime::parse_from_str(at, "%Y%m%d-%H%M%S").ok()?;
        let why = why.strip_prefix('-')?;
        let why = Why::ALL.into_iter().find(|one| one.name() == why)?;
        Some((at.and_utc(), why))
    };
    parse().map_or((None, Why::Unknown), |(at, why)| (Some(at), why))
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| parse(name).0.is_some())
        .collect()
}

/// The file of a backup, if there is one with exactly this name.
pub fn file(store: &Store, name: &str) -> Option<PathBuf> {
    let folder = Places::of(store).folder;
    let known = names(&folder).iter().any(|one| one == name);
    known.then(|| folder.join(name))
}

/// All backups in a folder, the latest first.
fn list(folder: &Path) -> Vec<wire::Backup> {
    let mut names = names(folder);
    names.sort_by(|a, b| b.cmp(a));
    names
        .into_iter()
        .map(|name| {
            let file = folder.join(&name);
            let bytes = fs::metadata(&file).map_or(0, |about| about.len());
            let (at, why) = parse(&name);
            let about = archive::about(&file);
            let problem = match &about {
                Ok(about) if about.migration > copy::latest() => {
                    Some("It comes from a newer version of Ferrex.".into())
                }
                Ok(_) => None,
                Err(error) => Some(format!("It cannot be read: {error:#}")),
            };
            let (version, holds, at) = match about {
                Ok(about) => (about.version, about.holds, about.made_at),
                Err(_) => {
                    (String::new(), Holds::default(), at.unwrap_or_default())
                }
            };
            let made_at = said(at);
            wire::Backup {
                name,
                made_at,
                why,
                bytes,
                version,
                holds,
                problem,
            }
        })
        .collect()
}

/// Where a backup from somewhere else goes until all of it is there, and the
/// same file to write to.
pub fn new_upload(
    store: &Store,
) -> anyhow::Result<(tempfile::NamedTempFile, fs::File)> {
    let folder = Places::of(store).folder;
    if let Some(why) = trouble(&folder) {
        bail!(why);
    }
    let mut new = tempfile::Builder::new();
    let new = new.prefix(UPLOADING).tempfile_in(folder)?;
    let file = new.reopen()?;
    Ok((new, file))
}

/// Takes a file from somewhere else into the folder, if it is a backup.
/// Returns its name there.
pub fn take_in(
    store: &Store,
    file: tempfile::NamedTempFile,
) -> anyhow::Result<String> {
    let about = archive::about(file.path())?;
    let name = name(about.made_at, Why::Uploaded);
    file.persist(Places::of(store).folder.join(&name))?;
    Ok(name)
}

/// A restore that somebody asked for.
#[derive(Debug, Serialize, Deserialize)]
struct Wanted {
    name: String,
    by: Author,
    /// How often it has begun.
    #[serde(default)]
    tries: u32,
}

#[derive(Debug, Serialize, Deserialize)]
struct Restored {
    name: String,
    at: DateTime<Utc>,
    failed: Option<String>,
}

/// Has a backup restored when the server starts the next time.
pub fn restore_next(
    store: &Store,
    chosen: &AuthConfig,
    name: &str,
    by: Author,
) -> anyhow::Result<()> {
    let file = file(store, name).context("there is no such backup")?;
    let about = archive::about(&file)?;
    ensure!(
        about.migration <= copy::latest(),
        "this backup comes from a newer version of Ferrex"
    );
    // Otherwise only the server itself can tell, when it starts.
    if keys::are_known(chosen, store.home())?
        && let Some(why) = objection(store.home(), chosen, &file)?
    {
        bail!(why);
    }
    info!(name, by = by.name, "restoring a backup");
    let wanted = Wanted {
        name: name.into(),
        by,
        tries: 0,
    };
    write_json(&store.home().join(NEXT), &wanted)?;
    Ok(())
}

/// Why nobody could sign in here after a restore, if that is so.
fn objection(
    home: &Path,
    chosen: &AuthConfig,
    file: &Path,
) -> anyhow::Result<Option<&'static str>> {
    let about = archive::about(file)?;
    if about.holds.people == 0 {
        return Ok(None);
    }
    let sample = about.password_sample.as_deref();
    let keys = archive::home_file(file, keys::FILE)?;
    let theirs = archive::home_file(file, keep::SERVER)?;
    let theirs = theirs.and_then(|file| keep::server_in(&file));
    let is_foreign = theirs.zip(server_of(home)).is_some_and(|(a, b)| a != b);
    keys::objection(chosen, home, sample, keys.as_deref(), is_foreign)
}

/// The server that this home belongs to, if it says so.
fn server_of(home: &Path) -> Option<Uuid> {
    keep::server_in(&fs::read(home.join(keep::SERVER)).ok()?)
}

/// The latest backup that a lost database can come back from.
fn latest_usable(
    places: &Places,
    chosen: &AuthConfig,
) -> anyhow::Result<Option<String>> {
    let mut refused = None;
    for backup in list(&places.folder) {
        if backup.problem.is_some() {
            continue;
        }
        let file = places.folder.join(&backup.name);
        // The restore itself tells best what is wrong with a file.
        match objection(&places.home, chosen, &file).unwrap_or_default() {
            Some(why) => refused = refused.or(Some((backup.name, why))),
            None => return Ok(Some(backup.name)),
        }
    }
    // With an empty database it would look like a new server, and as if
    // everything was lost.
    if let Some((name, why)) = refused {
        bail!(
            "the database is gone, and {name} cannot bring it back. {why} To \
             begin anew instead, take the backups out of {}",
            places.folder.display()
        );
    }
    Ok(None)
}

/// What a restore did that is not on record yet.
pub type News = Vec<(server_changes::Author, Change)>;

/// Does what has to be done before the server uses its database: a restore
/// that somebody asked for, the return of a database that was lost, or a
/// backup before an update changes it.
///
/// Returns what [`tell`] has to put on record.
pub async fn before_start(
    pool: &PgPool,
    store: &Store,
    chosen: &AuthConfig,
) -> anyhow::Result<News> {
    let mut news = News::new();
    let places = Places::of(store);
    let folder = places.folder.clone();
    // A share that is gone never answers, and the server starts without it.
    let cleaned = spawn_blocking(|| patiently(move || clean(&folder)));
    let answers = cleaned.await?.is_some();
    let silent = format!("{} does not answer", places.folder.display());
    if !answers {
        warn!("{silent}, so the server knows of no backup");
    }
    let keep = store.settings().get(&settings::KEEP);
    let next = places.home.join(NEXT);
    copy::settle(pool, &places.home).await?;
    let version = copy::version(pool).await?;
    if let Some(mut wanted) = read_json::<Wanted>(&next) {
        // Whoever stops the server in the middle of it still wants it. But a
        // server that dies of it has to start normally some time.
        wanted.tries += 1;
        let counted = write_json(&next, &wanted);
        let Wanted { name, by, tries } = wanted;
        let done = async {
            counted?;
            ensure!(
                tries <= TRIES,
                "the server ended in the middle of it {TRIES} times"
            );
            ensure!(answers, silent);
            let file = places.folder.join(&name);
            if let Some(why) = objection(&places.home, chosen, &file)? {
                bail!(why);
            }
            if version.is_some() && !is_empty(pool).await? {
                let (pool, places) = (pool.clone(), places.clone());
                let (chosen, before) = (chosen.clone(), Why::Restore);
                make(pool, places, chosen, before, keep, |_| ()).await?;
            }
            bring_back(pool, &places, &name, Files::All).await
        };
        let done = done.await.map(|keys| {
            // What an account asked for was recorded then.
            if by.id.is_none() {
                news.push(restored(Some(by.name), "Restored", &name));
            }
            news.extend(keys);
        });
        fs::remove_file(&next)
            .with_context(|| format!("cannot remove {}", next.display()))?;
        remember(&places.home, &name, done);
    } else if version.is_none()
        && answers
        && let Some(name) = latest_usable(&places, chosen)?
    {
        // Not even its tables are there. Somebody who wants to begin anew
        // deletes the backups as well.
        warn!(name, "the database is gone, restoring it");
        let done = bring_back(pool, &places, &name, Files::Missing).await;
        let done = done.map(|keys| {
            let words = "Lost its database and restored";
            news.push(restored(None, words, &name));
            news.extend(keys);
        });
        remember(&places.home, &name, done);
    }

    copy::settle(pool, &places.home).await?;
    let version = copy::version(pool).await?;
    if version.is_none() {
        missed::lost(&places, answers);
    }
    if version.is_some_and(|version| version < copy::latest())
        && !is_empty(pool).await?
    {
        let (pool, chosen) = (pool.clone(), chosen.clone());
        let made = make(pool, places, chosen, Why::Update, keep, |_| ()).await;
        if let Err(error) = made {
            // Without the update there would be no server at all.
            error!("no backup before the update: {error:#}");
            note_failed(store.home(), Why::Update, &error);
        }
    }
    Ok(news)
}

/// Puts a restore on record, once the update has made a place for that. The
/// log has it when that fails.
pub async fn tell(pool: &PgPool, news: News) {
    for (author, change) in news {
        let _ = author.record(pool, change).await;
    }
}

fn restored(
    by: Option<String>,
    words: &str,
    name: &str,
) -> (server_changes::Author, Change) {
    let author = server_changes::Author {
        name: by,
        ..Default::default()
    };
    let summary = format!("{words} the backup {name}");
    (
        author,
        Change::new("backup.restore", Target::backup(name), summary),
    )
}

/// Restores a backup. Returns what to record about keys that came with it.
async fn bring_back(
    pool: &PgPool,
    places: &Places,
    name: &str,
    files: Files,
) -> anyhow::Result<Option<(server_changes::Author, Change)>> {
    let started = std::time::Instant::now();
    let connections = || Connections::open(&places.home).now();
    let before = connections();
    let runtime = tokio::runtime::Handle::current();
    let (pool, home) = (pool.clone(), places.home.clone());
    let file = places.folder.join(name);
    let done = spawn_blocking(move || {
        runtime.block_on(archive::restore(&pool, &home, &file, files))
    });
    let about = done.await??;
    missed::restored(&places.home, name);
    let seconds = started.elapsed().as_secs();
    info!(name, seconds, holds = ?about.holds, "restored a backup");
    let keys = restored_keys(&before, &connections(), name);
    Ok(keys.map(|change| (server_changes::Author::default(), change)))
}

fn remember(home: &Path, name: &str, done: anyhow::Result<()>) {
    let failed = done.err().map(|error| format!("{error:#}"));
    if let Some(error) = &failed {
        error!(name, error, "the backup was not restored");
    }
    let last = Restored {
        name: name.into(),
        at: Utc::now(),
        failed,
    };
    if let Err(error) = write_json(&home.join(LAST), &last) {
        warn!(%error, "cannot write down how the restore ended");
    }
}

/// Whether nobody would miss what is in the database.
async fn is_empty(pool: &PgPool) -> anyhow::Result<bool> {
    let empty = sqlx::query_scalar!(
        r#"SELECT NOT EXISTS (SELECT 1 FROM users)
              AND NOT EXISTS (SELECT 1 FROM libraries) AS "empty!""#
    );
    Ok(empty.fetch_one(pool).await?)
}

/// Makes the daily backup until the server stops, and one whenever somebody
/// has the task done now.
pub async fn watch(state: AppState, stop: CancellationToken) {
    let started = tokio::time::Instant::now();
    let regular = state.regular().clone();
    let mut looks = tokio::time::interval(Duration::from_secs(60));
    looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let asked = tokio::select! {
            () = stop.cancelled() => return,
            _ = looks.tick() => false,
            () = regular.wanted(Task::Backup) => true,
        };
        let store = state.settings_store();
        let due = due(store);
        regular.due(Task::Backup, due.map(|(_, next)| next));
        let may_try = started.elapsed() >= SETTLE && state.backups().may_try();
        let late = match due {
            Some((last, _)) if may_try => !has_one_since(&state, last).await,
            _ => false,
        };
        let why = match (asked, late) {
            (true, _) => Why::Asked,
            (false, true) => Why::Schedule,
            (false, false) => continue,
        };
        // Someone who stops the server does not wait for a backup.
        tokio::select! {
            () = stop.cancelled() => return,
            made = make_and_tell(&state, why) => {
                if let Err(error) = made {
                    error!("the backup failed: {error:#}");
                }
            }
        }
    }
}

/// Makes a backup, and keeps how it went among the regular tasks.
pub async fn make_and_tell(state: &AppState, why: Why) -> anyhow::Result<Made> {
    let (regular, store) = (state.regular(), state.settings_store());
    let pool = state.postgres().pool().clone();
    let chosen = &state.config().auth;
    regular.begin(Task::Backup);
    let made = state.backups().make(pool, store, chosen, why).await;
    regular.end(
        Task::Backup,
        match &made {
            Ok(_) => Ok("Made a backup".into()),
            Err(error) => Err(format!("{error:#}")),
        },
    );
    made
}

/// When the last daily backup was due, and when the next one is.
fn due(store: &Store) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let chosen = store.settings();
    chosen.get(&settings::DAILY).then(|| {
        let hour = chosen.get(&settings::HOUR);
        let (last, next) = times(Local::now().naive_local(), hour);
        (utc(last), utc(next))
    })
}

async fn has_one_since(state: &AppState, due: DateTime<Utc>) -> bool {
    if closed(state).await.is_some() {
        return false;
    }
    let folder = Places::of(state.settings_store()).folder;
    let names = spawn_blocking(move || names(&folder)).await;
    names
        .unwrap_or_default()
        .iter()
        .map(|name| parse(name))
        .any(|(at, why)| why == Why::Schedule && at.is_some_and(|at| at >= due))
}

/// The last time it was this hour, and the next.
fn times(now: NaiveDateTime, hour: u32) -> (NaiveDateTime, NaiveDateTime) {
    let today = now.date().and_hms_opt(hour.min(23), 0, 0).unwrap_or(now);
    let day = Days::new(1);
    if now >= today {
        (today, today + day)
    } else {
        (today - day, today)
    }
}

/// A clock that is put forward skips an hour, which counts as the next one.
fn utc(local: NaiveDateTime) -> DateTime<Utc> {
    let hour = chrono::TimeDelta::hours(1);
    let found = Local.from_local_datetime(&local).earliest();
    found
        .or_else(|| Local.from_local_datetime(&(local + hour)).earliest())
        .map_or_else(|| local.and_utc(), |time| time.to_utc())
}

fn said(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn read_json<T: DeserializeOwned>(file: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

fn write_json(file: &Path, value: &impl Serialize) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, serde_json::to_vec_pretty(value)?)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daily_backup_has_one_hour() {
        let at = |text: &str| {
            NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
        };
        let four = |now| times(at(now), 4);
        let (first, second) = (at("2026-01-02 04:00"), at("2026-01-03 04:00"));
        assert_eq!(four("2026-01-02 04:00"), (first, second));
        assert_eq!(four("2026-01-03 03:59"), (first, second));
    }

    #[test]
    fn only_the_daily_one_is_tried_again_by_itself() {
        let told = |why| {
            let (at, error) = (Utc::now(), "It is full".into());
            Failed { at, why, error }.told()
        };
        let daily = "It is full. The server tries again in an hour.";
        assert_eq!(told(Why::Schedule), daily);
        let asked = "It is full. Make another one when that is corrected.";
        assert_eq!(told(Why::Asked), asked);
    }

    #[test]
    fn what_was_not_finished_is_removed_and_nothing_else() {
        let folder = tempfile::tempdir().unwrap();
        let place = |name: &str| folder.path().join(name);
        fs::create_dir(place(".making-a1b2")).unwrap();
        fs::write(place(".making-a1b2/0"), "half").unwrap();
        fs::write(place(".uploading-c3"), "half").unwrap();
        fs::write(place(".making-notes"), "a file of someone").unwrap();
        fs::write(place("letter.tar"), "").unwrap();
        clean(folder.path());
        assert!(!place(".making-a1b2").exists());
        assert!(!place(".uploading-c3").exists());
        assert!(place(".making-notes").exists());
        assert!(place("letter.tar").exists());
    }

    #[test]
    fn only_old_ones_that_nobody_asked_for_are_removed() {
        let folder = tempfile::tempdir().unwrap();
        let at = |day| Utc.with_ymd_and_hms(2026, 1, day, 4, 0, 0).unwrap();
        let day = |day: u32, why| {
            let name = name(at(day), why);
            fs::write(folder.path().join(&name), "").unwrap();
            name
        };
        let left = || {
            let mut left = names(folder.path());
            left.sort();
            left
        };
        let asked = day(1, Why::Asked);
        let old = day(2, Why::Schedule);
        let kept = [3, 4, 5].map(|one| day(one, Why::Schedule));
        fs::write(folder.path().join("ferrex-notes.tar"), "").unwrap();
        // One from before can still bring a lost history back.
        thin_out(folder.path(), 2, Some(at(3)));
        let all = [&[asked.clone(), old][..], &kept[1..]].concat();
        assert_eq!(left(), all);
        thin_out(folder.path(), 2, None);
        assert_eq!(left(), [&[asked][..], &kept[1..]].concat());
        assert!(folder.path().join("ferrex-notes.tar").exists());
    }
}
