//! Keeps the server's identity, libraries, accounts and the titles that people
//! chose when the database is deleted.
//!
//! Four files in the server's folder mirror them. While there is a database
//! it is the truth, and what changes there is in the files a moment later. A
//! database without accounts and libraries takes in what the files hold, ids
//! included. Paired devices then still find their server, and everybody signs
//! in with the password they had.
//!
//! Each file names the server it belongs to, and the database notes that it
//! goes with the files. That tells a deleted database from one that somebody
//! emptied on purpose, and it keeps a server from writing over the files of
//! another one, or over files that it could not put back.
//!
//! Only a database that came back from a backup is behind the files. Whoever
//! restores it says so with [`files_are_newer`], and it catches up with them.
//! Whoever empties the database for good says so with [`files_follow`], and
//! nothing comes back from them.

mod database;
mod files;

pub use files::Trouble;

use crate::infra::folders::PATIENCE;
use serde::Deserialize;
use sqlx::{PgConnection, PgExecutor, PgPool, postgres::PgListener};
use std::{
    future::pending,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info};
use uuid::Uuid;

/// The file with the server's identity.
pub const SERVER: &str = <files::Server as files::Document>::NAME;
/// Where the database tells of changes.
const CHANNEL: &str = "ferrex_kept";
/// Changes that follow each other this closely are written together.
const QUIET: Duration = Duration::from_secs(1);
/// But they are not held back for longer than this.
const LONGEST: Duration = Duration::from_secs(10);
/// A notification can get lost, so the files are compared this often anyway.
const COMPARE: Duration = Duration::from_secs(600);
/// After something failed.
const AGAIN: Duration = Duration::from_secs(30);
/// The migration that brings what the database notes about the files.
pub const SINCE: i64 = 88;

/// Notes that this database came back from an older backup. The next
/// [`Keeper::start`] on it gives accounts and libraries the values of the
/// files, once, and only then do the files follow it again.
///
/// Do not call this when somebody restores a backup on purpose, files and
/// all: then the database counts, as always.
///
/// The note is in the database, since the restore may happen in another
/// process, as `ferrex-server db migrate` on NixOS. It also outlives a server
/// that stops too early and files that are of no use at first. In the
/// transaction of the restore itself, nothing can come in between.
pub async fn files_are_newer(on: impl PgExecutor<'_>) -> Result<(), Trouble> {
    Ok(database::files_are_newer(on).await?)
}

/// Notes that this database goes with the files, whatever is in them. It has
/// to be in the transaction that empties a database on purpose: without the
/// note, the next [`Keeper::start`] would take it for one that was lost.
pub async fn files_follow(
    connection: &mut PgConnection,
) -> Result<(), Trouble> {
    Ok(database::join(connection).await?)
}

/// The server that a file from the folder belongs to, if it says so.
pub fn server_in(file: &[u8]) -> Option<Uuid> {
    #[derive(Deserialize)]
    struct Named {
        server_id: Uuid,
    }
    let named: Named = serde_json::from_slice(file).ok()?;
    Some(named.server_id)
}

/// How the database and the files came together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    /// There was nothing to put back.
    Joined,
    /// The database was empty, and everything is back.
    Restored { accounts: usize, libraries: usize },
    /// The database was behind, and has what the files have.
    CaughtUp { accounts: usize, libraries: usize },
}

/// Keeps one folder up to date with one database.
#[derive(Debug, Clone)]
pub struct Keeper {
    pool: PgPool,
    folder: Arc<Path>,
    started: Result<Start, Trouble>,
    trouble: Arc<Mutex<Option<Trouble>>>,
    /// Whoever holds it writes the files.
    writing: Arc<tokio::sync::Mutex<()>>,
}

impl Keeper {
    /// Puts back what an empty database has lost. This has to come before
    /// anything reads the identity, the libraries or the accounts.
    ///
    /// If it fails, neither the database nor the files change, now or later,
    /// and the server starts all the same: someone has to see what is wrong.
    pub async fn start(pool: &PgPool, folder: &Path) -> Self {
        let started = bring_together(pool, folder).await;
        let place = folder.display();
        match &started {
            Ok(Start::Joined) => {
                info!(folder = %place, "accounts and libraries are kept here");
            }
            Ok(Start::Restored {
                accounts,
                libraries,
            }) => info!(
                folder = %place,
                accounts,
                libraries,
                "the database was empty, and everything is back. Passwords \
                 need the AUTH_PASSWORD_PEPPER they were set with"
            ),
            Ok(Start::CaughtUp {
                accounts,
                libraries,
            }) => info!(
                folder = %place,
                accounts,
                libraries,
                "the database came from an older backup, and has caught up"
            ),
            Err(trouble) => error!(
                "accounts and libraries are neither put back from {place} nor \
                 kept there. {trouble}"
            ),
        }
        Self {
            pool: pool.clone(),
            folder: folder.into(),
            trouble: Arc::new(Mutex::new(started.clone().err())),
            writing: Arc::default(),
            started,
        }
    }

    /// What happened when the server started.
    pub fn started(&self) -> &Result<Start, Trouble> {
        &self.started
    }

    /// Why nothing is kept at the moment, if that is so.
    pub fn trouble(&self) -> Option<Trouble> {
        self.lock().clone()
    }

    /// Writes the files whose content changed, and returns their names.
    pub async fn write(&self) -> Result<Vec<&'static str>, Trouble> {
        let _writing = self.writing.lock().await;
        self.update().await
    }

    async fn update(&self) -> Result<Vec<&'static str>, Trouble> {
        if let Err(trouble) = &self.started {
            return Err(trouble.clone());
        }
        let kept = database::read(&self.pool).await?;
        let kept = kept.ok_or(Trouble::Replaced)?;
        blocking(&self.folder, move |folder| files::update(folder, &kept)).await
    }

    /// Gives the files what a server has that started from nothing. That goes
    /// for files that were of no use as well, and nothing of what was in them
    /// stays beside them: a backup has it.
    pub async fn write_anew(&self) -> Result<(), Trouble> {
        let _writing = self.writing.lock().await;
        let kept = database::read(&self.pool).await?;
        let kept = kept.ok_or(Trouble::Replaced)?;
        blocking(&self.folder, move |folder| files::write_anew(folder, &kept))
            .await
    }

    /// Follows the database until the server stops.
    pub async fn run(self, stop: CancellationToken) {
        if self.started.is_err() {
            // The files are of use to someone, so they stay as they are.
            return;
        }
        let mut listener = None;
        loop {
            // Listening comes first, so that nothing falls in between.
            if listener.is_none() {
                listener = listen(&self.pool).await;
            }
            let written = self.write_and_tell().await;
            let fine = written && listener.is_some();
            let pause = if fine { COMPARE } else { AGAIN };
            tokio::select! {
                () = stop.cancelled() => return,
                () = sleep(pause) => {}
                () = changed(&mut listener) => {}
            }
        }
    }

    /// Tries again right now, for someone who just repaired something, and
    /// waits a moment for the result. What was wrong at the start needs
    /// another start.
    pub async fn try_again(&self) {
        if self.started.is_err() || self.trouble().is_none() {
            return;
        }
        let keeper = self.clone();
        // It goes on to the end, even if the folder does not answer in time.
        let tried = tokio::spawn(async move { keeper.write_and_tell().await });
        let _ = timeout(PATIENCE, tried).await;
    }

    /// The log hears once of trouble, and once when it is over.
    async fn write_and_tell(&self) -> bool {
        // Whoever tried last is also the last to say how it went.
        let _writing = self.writing.lock().await;
        let written = self.update().await;
        let mut known = self.lock();
        match written {
            Ok(names) => {
                if known.take().is_some() {
                    info!("accounts and libraries are kept again");
                }
                if !names.is_empty() {
                    debug!(?names, "wrote what changed in the database");
                }
                true
            }
            Err(trouble) => {
                if known.as_ref() != Some(&trouble) {
                    error!("accounts and libraries are not kept. {trouble}");
                }
                *known = Some(trouble);
                false
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Trouble>> {
        self.trouble.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn bring_together(
    pool: &PgPool,
    folder: &Path,
) -> Result<Start, Trouble> {
    let mut tx = pool.begin().await?;
    let found = database::look(&mut tx).await?;
    if found.joined && found.used {
        return Ok(Start::Joined);
    }
    let mut start = Start::Joined;
    if let Some(kept) = blocking(folder, files::read).await? {
        let accounts = kept.people.accounts.len();
        let libraries = kept.libraries.libraries.len();
        let ours = kept.server.server_id == found.server_id;
        // Files of this very server beside an empty database mean that
        // somebody cleared it. All others are there to be put back, even if
        // their folder was missing when the server first started.
        let cleared = ours && found.joined;
        if ours && found.files_newer {
            database::make_room(&mut tx, &kept).await?;
            database::put_back(&mut tx, &kept).await?;
            start = Start::CaughtUp {
                accounts,
                libraries,
            };
        } else if !found.used && !cleared {
            database::put_back(&mut tx, &kept).await?;
            start = Start::Restored {
                accounts,
                libraries,
            };
        } else if !ours && !kept.is_empty() {
            return Err(Trouble::OtherServer(folder.into()));
        }
    }
    database::join(&mut tx).await?;
    tx.commit().await?;
    Ok(start)
}

/// The folder may be on a share that does not answer. That must not hold up
/// anything else.
async fn blocking<T: Send + 'static>(
    folder: &Path,
    work: impl FnOnce(&Path) -> Result<T, Trouble> + Send + 'static,
) -> Result<T, Trouble> {
    let path = folder.to_owned();
    tokio::task::spawn_blocking(move || work(&path))
        .await
        .unwrap_or_else(|error| {
            Err(Trouble::Unwritten {
                path: folder.into(),
                why: error.to_string(),
            })
        })
}

/// Without a listener, the comparison finds what changed.
async fn listen(pool: &PgPool) -> Option<PgListener> {
    let mut listener = PgListener::connect_with(pool).await.ok()?;
    listener.listen(CHANNEL).await.ok()?;
    Some(listener)
}

/// Waits for a change, and then until no other follows.
async fn changed(listener: &mut Option<PgListener>) {
    let Some(open) = listener else {
        return pending().await;
    };
    if let Ok(Some(_)) = open.try_recv().await {
        let latest = Instant::now() + LONGEST;
        while Instant::now() < latest
            && let Ok(Ok(Some(_))) = timeout(QUIET, open.try_recv()).await
        {
        }
    } else {
        // It lost its connection, and may have missed something.
        *listener = None;
        sleep(QUIET).await;
    }
}
