//! Starting from nothing: every account and every library goes, with
//! everything that anybody did, and the server asks for its first
//! administrator again.
//!
//! One transaction decides. Before it everything is as it was. After it
//! nothing comes back: the database notes that the files beside it follow, so
//! a server that dies before it has emptied them does so when it starts.
//!
//! What belongs to the machine stays: the settings, and the identity by which
//! paired devices know the server. So does the record of who changed what, and
//! it tells who did this.

use super::{Made, Why, make_and_tell};
use crate::{
    handlers::media::handle_library::with_libraries_at_rest,
    infra::{
        app_state::AppState,
        keep::{self, Trouble},
        lifecycle,
    },
};
use ferrex_core::domain::server_changes::{Author, Change, Target};
use sqlx::PgPool;
use thiserror::Error;
use tracing::{error, warn};

/// Why everything is as it was.
#[derive(Debug, Error)]
pub enum Refused {
    #[error("A backup is being made right now. Try again when it is done")]
    Busy,
    /// An empty server would take in what another one has left there.
    #[error("Nothing was deleted. {0}")]
    Files(Trouble),
    #[error("Nothing was deleted, because there is no backup of it: {0:#}")]
    NoBackup(anyhow::Error),
    #[error("Nothing was deleted, because the database refused: {0:#}")]
    Database(anyhow::Error),
    #[error("The server broke off: {0}. Its log says more")]
    Broken(#[from] tokio::task::JoinError),
}

/// Makes a backup, deletes everything, and has the server start again, so
/// that nothing in its memory is left either. Returns the backup.
pub async fn start_from_nothing(
    state: &AppState,
    author: Author,
) -> Result<Made, Refused> {
    // It goes on to the end, even if whoever asked does not wait for it.
    let state = state.clone();
    let done = async move { delete_everything(&state, &author).await };
    tokio::spawn(done).await?
}

async fn delete_everything(
    state: &AppState,
    author: &Author,
) -> Result<Made, Refused> {
    if state.backups().is_busy() {
        return Err(Refused::Busy);
    }
    if let Some(keeper) = state.keeper()
        && let Err(trouble @ Trouble::OtherServer(_)) = keeper.write().await
    {
        return Err(Refused::Files(trouble));
    }
    let made = make_and_tell(state, Why::Asked).await;
    let made = made.map_err(Refused::NoBackup)?;
    let pool = state.postgres().pool().clone();
    let deleted = async {
        state.playbacks().stop_all().await?;
        let empty = empty(&pool, author, &made);
        with_libraries_at_rest(state, state.broadcast.during_reset(empty)).await
    };
    deleted.await.map_err(Refused::Database)?;
    warn!(backup = made.name, "every account and library was deleted");
    if let Some(keeper) = state.keeper()
        && let Err(trouble) = keeper.write_anew().await
    {
        error!("the next start empties the files. {trouble}");
    }
    lifecycle::start_again(state).await;
    Ok(made)
}

/// Empties the database, or changes nothing at all. `backup` has what goes.
pub async fn empty(
    pool: &PgPool,
    author: &Author,
    backup: &Made,
) -> anyhow::Result<()> {
    let mut all = pool.begin().await?;
    // Somebody may still read. Nobody does so for long.
    sqlx::query!("SET LOCAL lock_timeout = '20s'")
        .execute(&mut *all)
        .await?;
    // Recorded first: afterwards the account has no name.
    let summary = format!(
        "Deleted every account and library. The backup {} has them",
        backup.name
    );
    let change = Change::new("server.reset", Target::server(), summary)
        .before(serde_json::to_value(backup.holds)?);
    author.record(&mut *all, change).await?;
    sqlx::query_file!("src/infra/backup/sql/empty.sql")
        .execute(&mut *all)
        .await?;
    keep::files_follow(&mut all).await?;
    all.commit().await?;
    Ok(())
}
