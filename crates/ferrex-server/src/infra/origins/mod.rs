//! Systems of other people that this server uses: providers and friends'
//! servers.
//!
//! Everything that needs one asks [`Origins::get`]. There is one connection
//! for each account, and one count of its streams, whoever uses them.

pub mod cover;
pub(crate) mod needs;
pub mod refresh;
pub mod stream;
pub mod take;
pub mod vault;
pub mod window;

use crate::infra::{direct_identity, log};
use ferrex_connect::{Bridge, ConnectionDescriptor, SecretKey};
use ferrex_core::{
    database::repositories::origins::{
        self, Kind, REMOTE, taken::RemoteFile, viewers,
    },
    error::MediaError,
};
use ferrex_sources::{
    Provider, SourceError,
    offer::Account,
    peer::Peer,
    slots::Slots,
    xtream::{Login, Panel, Xtream},
};
use sqlx::PgPool;
use std::time::{Duration, Instant};
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::{
    sync::{Notify, OnceCell},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use tracing::warn;
use uuid::Uuid;
use vault::{Vault, Words};

/// An origin that failed gets so long before somebody else waits for it.
const RESTS_FOR: Duration = Duration::from_secs(60);
/// Two files that break off within so long are more than one broken file.
const TOGETHER: Duration = Duration::from_secs(10 * 60);
/// What is wrong with an origin as a whole, and not with one of its titles.
const TROUBLE: [SourceError; 6] = [
    SourceError::Unreachable,
    SourceError::SignIn,
    SourceError::Ended,
    SourceError::Waiting,
    SourceError::Unexpected,
    SourceError::Forbidden,
];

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
    home: PathBuf,
    /// The key that players know this server by.
    key_file: PathBuf,
    calls: OnceCell<SecretKey>,
    open: Mutex<HashMap<Uuid, Arc<Connection>>>,
    refreshing: Mutex<HashMap<Uuid, refresh::Running>>,
    /// Origins that were looked through out of turn because they were back.
    early: Mutex<HashSet<Uuid>>,
    /// Titles that somebody counted before the first look through an origin.
    counted: Mutex<HashMap<Uuid, i64>>,
    /// Origins whose titles somebody takes in now, and whether something has
    /// changed since that began.
    taking: Mutex<HashMap<Uuid, bool>>,
    /// Titles of an origin that somebody has decided about one by one.
    picked: Mutex<HashMap<Uuid, VecDeque<Uuid>>>,
    /// Whoever finds out where a title belongs has a turn until it is there.
    storing: tokio::sync::Mutex<()>,
    /// What last went wrong with an origin.
    failed: Mutex<HashMap<Uuid, Failed>>,
    /// Somebody changed something that the background sees to.
    changed: Notify,
    /// Where the converter reads films, once it has to.
    window: OnceCell<Arc<window::Window>>,
}

#[derive(Debug, Clone, Copy)]
struct Failed {
    at: Instant,
    /// The file that broke off, if it was no more than that.
    file: Option<Uuid>,
}

/// An origin that is ready to be asked.
#[derive(Debug)]
pub struct Connection {
    pub id: Uuid,
    pub name: String,
    revision: i64,
    provider: Arc<dyn Provider>,
    panel: Option<Panel>,
    /// The way to a friend's server. It is there as long as this is.
    bridge: Option<Arc<Bridge>>,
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
    /// An administrator keeps it to other accounts.
    #[error("this account may not watch from the source")]
    NotAllowed,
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
            Self::NotAllowed => "source-not-allowed",
            Self::NoLogin => "source-sign-in",
            Self::Source(error) => error.code(),
            Self::Store(_) | Self::Vault(_) => "internal",
        }
    }
}

impl Origins {
    pub fn open(pool: PgPool, home: &Path, key_file: &Path) -> Self {
        Self(Arc::new(Inner {
            pool,
            vault: Vault::at(home),
            home: home.to_owned(),
            key_file: key_file.to_owned(),
            calls: OnceCell::new(),
            open: Mutex::default(),
            refreshing: Mutex::default(),
            early: Mutex::default(),
            counted: Mutex::default(),
            taking: Mutex::default(),
            picked: Mutex::default(),
            storing: tokio::sync::Mutex::default(),
            failed: Mutex::default(),
            changed: Notify::new(),
            window: OnceCell::new(),
        }))
    }

    pub fn vault(&self) -> &Vault {
        &self.0.vault
    }

    pub(super) fn pool(&self) -> &PgPool {
        &self.0.pool
    }

    /// Lets the background see to what somebody has just changed. If titles
    /// come in now, that ends after the current one, and begins again with
    /// what counts from now on.
    pub fn changed(&self) {
        for has_changed in lock(&self.0.taking).values_mut() {
            *has_changed = true;
        }
        self.0.changed.notify_one();
    }

    /// The same after somebody has decided about single titles of an origin.
    /// They wait for these, so these come before all others.
    pub fn picked(&self, id: Uuid, offers: &[Uuid]) {
        lock(&self.0.picked).entry(id).or_default().extend(offers);
        self.changed();
    }

    /// The connection for somebody who wants a stream, if they may have one.
    async fn get_for(
        &self,
        id: Uuid,
        holder: &Holder,
    ) -> Result<Arc<Connection>, GetError> {
        if let Holder::Viewer { user, .. } = holder
            && !viewers::may_watch(self.pool(), *user, id).await?
        {
            return Err(GetError::NotAllowed);
        }
        self.get(id).await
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
        let (provider, panel, bridge) = match origin.kind {
            Kind::Xtream => {
                let sealed = origins::login(self.pool(), id).await?;
                let sealed = sealed.ok_or(GetError::NoLogin)?;
                let words = self.0.vault.open(id, &sealed);
                let words = words.map_err(GetError::Vault)?;
                let words = words.ok_or(GetError::NoLogin)?;
                let panel =
                    connect(&origin.address, &words, origin.home).await?;
                let provider: Arc<dyn Provider> =
                    Arc::new(Xtream::new(panel.clone()));
                (provider, Some(panel), None)
            }
            Kind::Peer => {
                let bridge = self.bridge_to(&origin.address).await;
                let bridge = bridge.map_err(GetError::Vault)?;
                let peer = Peer::through(bridge.base_url())?;
                let provider: Arc<dyn Provider> = Arc::new(peer);
                (provider, None, Some(Arc::new(bridge)))
            }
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
            provider,
            panel,
            bridge,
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
                bridge: new.bridge.clone(),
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

    /// The key that this server calls friends' servers with.
    pub async fn calling_key(&self) -> anyhow::Result<SecretKey> {
        let key = self.0.calls.get_or_try_init(async || {
            let id = sqlx::query_scalar!(
                "SELECT server_id FROM content_access_server
                 WHERE singleton = true"
            );
            let id = id.fetch_one(self.pool()).await?;
            let (file, home) = (&self.0.key_file, &self.0.home);
            let own = direct_identity::load_or_create(file, home, id)?;
            Ok::<_, anyhow::Error>(direct_identity::calling_key(&own))
        });
        Ok(key.await?.clone())
    }

    async fn bridge_to(&self, address: &str) -> anyhow::Result<Bridge> {
        let server = ConnectionDescriptor::from_link(address)?;
        Bridge::start_as(server, self.calling_key().await?).await
    }

    /// Tells a friend's server that this one no longer uses its share. If it
    /// does not answer, its owner sees that nothing is watched any more.
    pub async fn say_goodbye(&self, id: Uuid) {
        let Ok(connection) = self.get(id).await else {
            return;
        };
        let Some(bridge) = &connection.bridge else {
            return;
        };
        let said = async { Peer::through(bridge.base_url())?.leave().await };
        if let Err(error) = said.await {
            tracing::info!(origin = %id, %error, "nobody heard the goodbye");
        }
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

    /// Who watches films and series of an origin now: each account with the
    /// file, and how many streams all that runs takes.
    pub fn watching(&self, id: Uuid) -> (Vec<(Uuid, Uuid)>, usize) {
        let open = lock(&self.0.open);
        let Some(one) = open.get(&id) else {
            return (Vec::new(), 0);
        };
        let (holders, streams) = one.slots.watching(|one| match one {
            Holder::Viewer { user, device, .. } => Some((*user, *device)),
            Holder::Shared(_) => None,
        });
        let now = holders.into_iter().filter_map(|one| match one {
            Holder::Viewer { user, file, .. } => Some((user, file)),
            Holder::Shared(_) => None,
        });
        let now: BTreeSet<_> = now.collect();
        (now.into_iter().collect(), streams)
    }

    /// Remembers how many titles there are in an origin that nobody has looked
    /// through yet.
    pub fn expect(&self, id: Uuid, titles: i64) {
        lock(&self.0.counted).insert(id, titles);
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
            Ok(account) => {
                lock(&self.0.failed).remove(&id);
                origins::answered(self.pool(), id, account).await
            }
            Err(error) if TROUBLE.contains(error) => {
                self.fails(id, None);
                origins::failed(self.pool(), id, error).await
            }
            Err(_) => Ok(()),
        }
    }

    /// Lets others that play the same come first for a while. Returns what
    /// went wrong before.
    fn fails(&self, id: Uuid, file: Option<Uuid>) -> Option<Failed> {
        let at = Instant::now();
        lock(&self.0.failed).insert(id, Failed { at, file })
    }

    /// Asks an origin for the account. That says how it is as a whole.
    async fn ask(&self, id: Uuid) -> Result<Account, GetError> {
        let connection = self.get(id).await?;
        Ok(connection.provider().account().await?)
    }

    /// Writes down that a file of an origin broke off. Others that play the
    /// same come first from now on. Whether the origin is the matter as well,
    /// and everybody should read that, it says itself in the background. If
    /// another file has just broken off too, it is.
    fn breaks_off(
        &self,
        file: &RemoteFile,
        error: &SourceError,
    ) -> Option<JoinHandle<()>> {
        if !TROUBLE.contains(error) {
            return None;
        }
        let (this, id, error) = (self.clone(), file.origin, error.clone());
        let before = self.fails(id, Some(file.id));
        let others = before.is_some_and(|last| {
            last.file != Some(file.id) && last.at.elapsed() < TOGETHER
        });
        // A friend's server only says this about all that it shares.
        let ends = matches!(error, SourceError::Ended | SourceError::Waiting);
        Some(tokio::spawn(async move {
            let pool = this.pool();
            let noted = if others || ends {
                origins::failed(pool, id, &error).await
            } else {
                match this.ask(id).await {
                    Ok(account) => origins::answered(pool, id, &account).await,
                    Err(GetError::Source(error)) => {
                        this.note(id, Err(&error)).await
                    }
                    Err(GetError::Store(error)) => Err(error),
                    // Somebody has just switched it off, or taken it out.
                    Err(_) => Ok(()),
                }
            };
            if let Err(error) = noted {
                warn!(origin = %id, %error, "nobody noted a break");
            }
        }))
    }

    /// An origin has sent something, whatever came of the request before.
    async fn sends(&self, id: Uuid) -> Result<(), MediaError> {
        let had_failed = lock(&self.0.failed).remove(&id).is_some();
        match had_failed {
            true => origins::sends(self.pool(), id).await,
            false => Ok(()),
        }
    }

    /// Whether an origin has just failed. Nobody waits for it again right
    /// away where something else plays the same.
    pub fn rests(&self, id: Uuid) -> bool {
        let failed = lock(&self.0.failed);
        failed
            .get(&id)
            .is_some_and(|last| last.at.elapsed() < RESTS_FOR)
    }
}

/// Whether an origin has the file. Its path is made up.
pub fn is_remote(path: &Path) -> bool {
    path.to_str().is_some_and(|path| path.starts_with(REMOTE))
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
        "source-waiting" => {
            "Its owner has not agreed yet. Compare the digits with them."
        }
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

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}
