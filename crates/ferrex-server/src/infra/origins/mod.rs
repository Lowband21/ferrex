//! Systems of other people that this server uses: providers and, later,
//! friends' servers.
//!
//! Everything that needs one asks [`Origins::get`]. There is one connection
//! for each account, and one count of its streams, whoever uses them.

pub mod refresh;
pub mod stream;
pub mod take;
pub mod vault;

use crate::infra::log;
use ferrex_core::{
    database::repositories::origins::{self, Kind, Origin},
    error::MediaError,
};
use ferrex_sources::{
    Provider, SourceError,
    offer::Account,
    slots::Slots,
    xtream::{Login, Panel, Xtream},
};
use sqlx::PgPool;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use vault::{Vault, Words};

/// Who has a stream of an origin.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Holder {
    /// Somebody who watches a title.
    Viewer {
        user: Uuid,
        /// The device, if it is a registered one.
        device: Option<Uuid>,
        /// The file they watch.
        file: Uuid,
    },
    /// One stream that several people share, such as a live channel.
    Shared(Uuid),
}

/// All origins of this server.
#[derive(Debug, Clone)]
pub struct Origins(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    pool: PgPool,
    vault: Vault,
    open: Mutex<HashMap<Uuid, Arc<Connection>>>,
    refreshing: Mutex<HashMap<Uuid, refresh::Running>>,
    /// Origins whose titles somebody takes in now.
    taking: Mutex<HashSet<Uuid>>,
    /// Whoever finds out where a title belongs has a turn until it is there.
    storing: tokio::sync::Mutex<()>,
    /// Somebody changed something that the background sees to.
    changed: Notify,
}

/// An origin that is ready to be asked.
#[derive(Debug)]
pub struct Connection {
    pub id: Uuid,
    pub name: String,
    revision: i64,
    provider: Arc<dyn Provider>,
    panel: Option<Panel>,
    slots: Arc<Slots<Holder>>,
    /// Is cancelled once nobody may use it any more.
    stop: CancellationToken,
}

impl Connection {
    /// For films and series.
    pub fn provider(&self) -> &Arc<dyn Provider> {
        &self.provider
    }

    /// The account itself, for what [`Provider`] does not have.
    pub fn panel(&self) -> Option<&Panel> {
        self.panel.as_ref()
    }

    /// Take one before you open a stream, and keep it as long as that runs.
    pub fn slots(&self) -> &Arc<Slots<Holder>> {
        &self.slots
    }

    /// Returns once nobody may use this any more, for example because an
    /// administrator has switched the origin off. What runs has to end then.
    pub async fn ends(&self) {
        self.stop.cancelled().await;
    }
}

/// Why there is no connection.
#[derive(Debug, thiserror::Error)]
pub enum GetError {
    /// Nobody has connected such an origin, or somebody took it out.
    #[error("there is no such source")]
    Unknown,
    /// An administrator has switched it off.
    #[error("the source is switched off")]
    Off,
    /// Its login cannot be opened. Somebody has to enter it again.
    #[error("the sign-in for the source has to be entered again")]
    NoLogin,
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error(transparent)]
    Store(#[from] MediaError),
    #[error("{0:#}")]
    Vault(anyhow::Error),
}

impl GetError {
    /// A stable word for apps and for the log.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unknown => "source-gone",
            Self::Off => "source-off",
            Self::NoLogin => "source-sign-in",
            Self::Source(error) => error.code(),
            Self::Store(_) | Self::Vault(_) => "internal",
        }
    }
}

impl Origins {
    pub fn open(pool: PgPool, home: &Path) -> Self {
        Self(Arc::new(Inner {
            pool,
            vault: Vault::at(home),
            open: Mutex::default(),
            refreshing: Mutex::default(),
            taking: Mutex::default(),
            storing: tokio::sync::Mutex::default(),
            changed: Notify::new(),
        }))
    }

    pub fn vault(&self) -> &Vault {
        &self.0.vault
    }

    pub(super) fn pool(&self) -> &PgPool {
        &self.0.pool
    }

    /// Lets the background see to what somebody has just changed.
    pub fn changed(&self) {
        self.0.changed.notify_one();
    }

    /// The connection to an origin. It is made at the first use, and anew when
    /// somebody has changed the origin.
    pub async fn get(&self, id: Uuid) -> Result<Arc<Connection>, GetError> {
        let origin = origins::find(self.pool(), id).await?;
        let origin = origin.ok_or(GetError::Unknown)?;
        if !origin.enabled {
            return Err(GetError::Off);
        }
        let known = lock(&self.0.open).get(&id).cloned();
        if let Some(known) = &known
            && known.revision == origin.revision
        {
            known.slots.allow(origin.streams());
            return Ok(known.clone());
        }
        let sealed = origins::login(self.pool(), id).await?;
        let sealed = sealed.ok_or(GetError::NoLogin)?;
        let words = self.0.vault.open(id, &sealed).map_err(GetError::Vault)?;
        let words = words.ok_or(GetError::NoLogin)?;
        let panel = match origin.kind {
            Kind::Xtream => {
                connect(&origin.address, &words, origin.home).await?
            }
            Kind::Peer => return Err(GetError::Unknown),
        };
        let stop = known.as_ref().map(|known| known.stop.clone());
        let stop = stop.unwrap_or_default();
        // What runs over the old connection still counts.
        let slots = known.map(|known| known.slots.clone());
        let slots = slots.unwrap_or_else(|| Slots::new(origin.streams()));
        slots.allow(origin.streams());
        let new = Arc::new(Connection {
            id,
            name: origin.name,
            revision: origin.revision,
            provider: Arc::new(Xtream::new(panel.clone())),
            panel: Some(panel),
            slots,
            stop,
        });
        let mut open = lock(&self.0.open);
        // Two can come here at once. There must be only one count of streams.
        let now = open.entry(id).or_insert_with(|| new.clone());
        if now.revision < new.revision {
            *now = Arc::new(Connection {
                id,
                name: new.name.clone(),
                revision: new.revision,
                provider: new.provider.clone(),
                panel: new.panel.clone(),
                slots: now.slots.clone(),
                stop: now.stop.clone(),
            });
        }
        let now = now.clone();
        let panels = open.values().filter_map(|one| one.panel.as_ref());
        let words = panels.flat_map(|panel| panel.login().words());
        log::remember("origins", words.map(|word| word.reveal().to_owned()));
        Ok(now)
    }

    /// Forgets the connection to an origin, and ends all that comes over it.
    /// Whoever may still watch asks again, and gets a new one.
    pub fn forget(&self, id: Uuid) {
        if let Some(gone) = lock(&self.0.open).remove(&id) {
            gone.stop.cancel();
        }
    }

    /// Streams of an origin that run now.
    pub fn in_use(&self, id: Uuid) -> usize {
        let open = lock(&self.0.open);
        open.get(&id).map_or(0, |one| one.slots.in_use())
    }

    /// Writes down what a request to an origin came to, so that people see how
    /// it is without asking it again. `error` is only a sign that something is
    /// wrong when it is about the origin as a whole.
    pub async fn note(
        &self,
        id: Uuid,
        found: Result<&Account, &SourceError>,
    ) -> Result<(), MediaError> {
        match found {
            Ok(account) => origins::answered(self.pool(), id, account).await,
            Err(
                error @ (SourceError::Unreachable
                | SourceError::SignIn
                | SourceError::Ended
                | SourceError::Unexpected
                | SourceError::Forbidden),
            ) => origins::failed(self.pool(), id, error).await,
            Err(_) => Ok(()),
        }
    }
}

/// Gets ready to ask a provider at `address`, which was at `home` or outside
/// when somebody connected it.
pub async fn connect(
    address: &str,
    words: &Words,
    home: bool,
) -> Result<Panel, SourceError> {
    let (user, password) = (words.user.reveal(), words.password.reveal());
    let login = Login::new(address, user, password)
        .map_err(|_| SourceError::Unexpected)?;
    Panel::kept(login, home).await
}

/// What an administrator reads about a kind of trouble.
pub fn sentence(code: &str) -> &'static str {
    match code {
        "source-offline" => {
            "It does not answer. Check its address, and whether it is running."
        }
        "source-sign-in" => {
            "It does not accept the user name and password. Enter them again."
        }
        "source-ended" => "Access to it has ended.",
        "source-busy" => "Every stream that it allows is in use.",
        "source-slow-down" => "It asks for fewer requests. Try again later.",
        "source-gone" => "It no longer has this title.",
        "source-off" => "It is switched off.",
        "source-forbidden" => {
            "It leads to an address that a provider has no business with."
        }
        _ => "Its answer makes no sense. Is this the right address?",
    }
}

/// Whether an origin needs somebody, for the overview.
pub fn is_well(origin: &Origin) -> bool {
    origin.trouble.is_none()
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}
