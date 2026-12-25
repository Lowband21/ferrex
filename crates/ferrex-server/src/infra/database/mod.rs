//! The database that the server works with.
//!
//! Whoever has a PostgreSQL names it in `DATABASE_URL`. Otherwise the server
//! runs its own, if its package brings the programs along. The data is in
//! the server's home then, and there is nothing to set up.

mod cluster;
mod own;

pub use cluster::OtherVersion;

use crate::{
    db::validate_primary_database_url,
    infra::config::{
        Config,
        loader::db_url::{redact_database_url, resolve_effective_database_url},
    },
};
use anyhow::{bail, ensure};
use ferrex_settings::catalog::database::MOST_CONNECTIONS;
use std::{env, ffi::OsString, future::pending, path::Path};
use tracing::info;

/// Names the folder with PostgreSQL's programs. The package sets it.
const PROGRAMS: &str = "FERREX_POSTGRES_BIN";
/// They tell every program how to connect, and would lead the server away
/// from its own database.
const MISLEADING: [&str; 5] =
    ["PGHOST", "PG_SOCKET_DIR", "PGPORT", "PGUSER", "PGPASSWORD"];

/// Who needs the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// The server, which wants it for itself.
    Server,
    /// A command that somebody started, perhaps while the server runs.
    Command,
}

/// A database that is in use.
#[derive(Debug)]
pub struct Database {
    address: String,
    own: Option<own::Postgres>,
}

impl Database {
    /// Finds the database, and starts it if it is the server's own.
    pub async fn open(
        config: &Config,
        home: &Path,
        who: Who,
    ) -> anyhow::Result<Self> {
        if let Some(address) = resolve_effective_database_url(config) {
            validate_primary_database_url(&address)?;
            ensure!(
                address.starts_with("postgres://")
                    || address.starts_with("postgresql://"),
                "DATABASE_URL has to begin with postgresql://"
            );
            info!("the database is at {}", redact_database_url(&address));
            return Ok(Self { address, own: None });
        }
        let Some(programs) = given(PROGRAMS) else {
            bail!(
                "There is no database. Name a PostgreSQL in DATABASE_URL, \
                 such as postgresql://ferrex:PASSWORD@localhost/ferrex."
            );
        };
        if let Some(name) = MISLEADING.iter().find(|name| given(name).is_some())
        {
            bail!(
                "{name} is set, but no database is named. Name yours in \
                 DATABASE_URL, or remove {name} and Ferrex uses its own."
            );
        }
        let most = config.settings.get(&MOST_CONNECTIONS);
        let own =
            own::Postgres::start(programs.into(), home, who, most).await?;
        Ok(Self {
            address: own.address.clone(),
            own: Some(own),
        })
    }

    /// Whether a server has kept its own database in this home.
    pub fn is_in(home: &Path) -> bool {
        home.join(cluster::DATA).exists()
    }

    /// How to connect to it. It can hold a password.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Whether this server runs it.
    pub fn is_own(&self) -> bool {
        self.own.is_some()
    }

    /// Turns to another database of the same PostgreSQL.
    #[cfg(feature = "demo")]
    pub fn look_at(&mut self, address: String) {
        self.address = address;
    }

    /// Why the server's own database ended, if it did.
    pub fn ended(&self) -> Option<String> {
        self.own.as_ref()?.ended()
    }

    /// Waits for the end of the server's own database. Nobody else's
    /// concerns this server.
    pub fn end(&self) -> impl Future<Output = ()> + Send + use<> {
        let ended = self.own.as_ref().and_then(own::Postgres::watch);
        async move {
            let Some(mut ended) = ended else {
                return pending().await;
            };
            let _ = ended.wait_for(|ended| *ended).await;
        }
    }

    /// Lets the server's own database write everything down in the
    /// background, so that it can stop quickly.
    pub fn write_down(&self) {
        if let Some(own) = &self.own {
            own.write_down();
        }
    }

    /// Stops the server's own database after everything that uses it.
    pub async fn stop(self) {
        if let Some(own) = self.own {
            own.stop().await;
        }
    }
}

fn given(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}
