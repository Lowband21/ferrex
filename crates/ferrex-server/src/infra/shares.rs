//! What other servers do with the shares that they have here, while it goes on.
//!
//! Nothing of this is stored. What a share allows is in the database and is
//! read for every request, so a change counts at once. This only knows the
//! streams that run, to count them and to cut them.

use crate::infra::{app_state::AppState, direct_identity};
use anyhow::{Context, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ferrex_connect::ConnectionDescriptor;
use ferrex_core::database::repositories::shares::Share;
use ferrex_sources::slots::Slots;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// What an invitation begins with, so that nobody takes it for the link of a
/// player.
const PREFIX: &str = "ferrex://share/v1/";
/// Nobody types an invitation. Whoever tries more than this is guessing.
const TRIES: u32 = 10;
const TRIES_WITHIN: Duration = Duration::from_secs(10 * 60);
/// Other servers that are remembered for that.
const GUESSERS: usize = 1_000;
/// Questions about the catalogue of one share at once, and how long another
/// one waits for its turn. Each of them is work for the database.
const QUESTIONS: usize = 3;
const TURN: Duration = Duration::from_secs(10);

/// Somebody at another server, by the name it made up, and what they watch.
pub type Watcher = (String, Uuid);

/// The streams of all shares.
#[derive(Debug, Clone, Default)]
pub struct Shares(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    /// Where others reach this server, if somebody else than its settings
    /// knows that.
    server: Mutex<Option<ConnectionDescriptor>>,
    running: Mutex<HashMap<Uuid, Arc<Running>>>,
    tries: Mutex<HashMap<String, (u32, Instant)>>,
}

/// The streams of one share.
#[derive(Debug)]
pub struct Running {
    pub slots: Arc<Slots<Watcher>>,
    stop: Mutex<CancellationToken>,
    questions: Arc<Semaphore>,
}

impl Running {
    /// Is cancelled when the share may no longer be used.
    pub fn stop(&self) -> CancellationToken {
        lock(&self.stop).clone()
    }

    /// A turn to ask about the catalogue. `None` if there are too many
    /// questions already.
    pub async fn turn(&self) -> Option<OwnedSemaphorePermit> {
        let turn = self.questions.clone().acquire_owned();
        timeout(TURN, turn).await.ok()?.ok()
    }
}

impl Shares {
    /// Says where others reach this server, in place of its settings. A test
    /// listens wherever there is room.
    pub fn listens_at(&self, server: ConnectionDescriptor) {
        *lock(&self.0.server) = Some(server);
    }

    /// What somebody has said about that.
    pub fn server(&self) -> Option<ConnectionDescriptor> {
        lock(&self.0.server).clone()
    }

    /// The streams of a share, within what it allows now.
    pub fn running(&self, share: &Share) -> Arc<Running> {
        let limit = u32::try_from(share.limits.streams).ok();
        let mut all = lock(&self.0.running);
        let running = all.entry(share.id).or_insert_with(|| {
            Arc::new(Running {
                slots: Slots::new(limit),
                stop: Mutex::default(),
                questions: Arc::new(Semaphore::new(QUESTIONS)),
            })
        });
        running.slots.allow(limit);
        running.clone()
    }

    /// Streams of a share that run now.
    pub fn in_use(&self, id: Uuid) -> usize {
        let all = lock(&self.0.running);
        all.get(&id).map_or(0, |running| running.slots.in_use())
    }

    /// Who watches from a share now, and what.
    pub fn watching(&self, id: Uuid) -> Vec<Watcher> {
        let all = lock(&self.0.running);
        let mut now: Vec<Watcher> = all
            .get(&id)
            .map(|running| running.slots.holders())
            .unwrap_or_default();
        // Somebody who seeks can have two streams for a moment, and one that
        // only asks how large a file is says nothing about who it is.
        now.retain(|(alias, _)| !alias.is_empty());
        now.sort_unstable();
        now.dedup();
        now
    }

    /// Ends every stream of a share. New ones begin only if it still allows
    /// them.
    pub fn cut(&self, id: Uuid) {
        if let Some(running) = lock(&self.0.running).get(&id) {
            let mut stop = lock(&running.stop);
            stop.cancel();
            *stop = CancellationToken::new();
        }
    }

    /// Whether another server may try an invitation once more.
    pub fn may_try(&self, caller: &str) -> bool {
        let mut tries = lock(&self.0.tries);
        tries.retain(|_, (_, since)| since.elapsed() < TRIES_WITHIN);
        if tries.len() >= GUESSERS && !tries.contains_key(caller) {
            // Somebody with a thousand keys must not keep everybody else out.
            let oldest = tries.iter().min_by_key(|(_, (_, since))| *since);
            if let Some(oldest) = oldest.map(|(key, _)| key.clone()) {
                tries.remove(&oldest);
            }
        }
        let (count, _) = tries
            .entry(caller.to_owned())
            .or_insert_with(|| (0, Instant::now()));
        *count += 1;
        *count <= TRIES
    }
}

/// What another server needs to ask for a share. It is as good as a key until
/// somebody has used it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invitation {
    /// Where this server is, and the key that it has.
    pub server: ConnectionDescriptor,
    /// Works once.
    pub secret: String,
    /// What the server that shares calls itself.
    pub name: String,
}

impl fmt::Debug for Invitation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invitation")
            .field("server", &self.server.server_id)
            .finish_non_exhaustive()
    }
}

impl Invitation {
    /// A new one that leads to `server`.
    pub fn new(server: ConnectionDescriptor, name: &str) -> Self {
        Self {
            server,
            secret: random(),
            name: name.to_owned(),
        }
    }

    /// What the database keeps of it.
    pub fn hash(secret: &str) -> Vec<u8> {
        Sha256::digest(secret.as_bytes()).to_vec()
    }

    /// The link that one owner sends to another.
    pub fn to_link(&self) -> anyhow::Result<String> {
        self.server.validate()?;
        let text = serde_json::to_vec(self)?;
        Ok(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(text)))
    }

    /// Reads such a link.
    pub fn from_link(link: &str) -> anyhow::Result<Self> {
        let link = link.trim();
        ensure!(link.len() <= 64 * 1024, "this link is too long");
        let text = link
            .strip_prefix(PREFIX)
            .context("this is no invitation from a Ferrex server")?;
        let broken = "this invitation is not complete";
        let text = URL_SAFE_NO_PAD.decode(text).context(broken)?;
        let read: Self = serde_json::from_slice(&text).context(broken)?;
        read.server.validate().context(broken)?;
        ensure!(!read.secret.is_empty(), broken);
        Ok(read)
    }
}

/// The key of this server, as others see it in a link.
pub async fn own_key(state: &AppState) -> anyhow::Result<String> {
    if let Some(server) = state.shares().server() {
        return Ok(server.endpoint_key);
    }
    let id = server_id(state).await?;
    let file = &state.config().direct.key_file;
    let home = state.settings_store().home();
    let key = direct_identity::load_or_create(file, home, id)?;
    Ok(key.public().to_string())
}

pub async fn server_id(state: &AppState) -> anyhow::Result<Uuid> {
    Ok(sqlx::query_scalar!(
        "SELECT server_id FROM content_access_server WHERE singleton = true"
    )
    .fetch_one(state.postgres().pool())
    .await?)
}

fn random() -> String {
    let mut bytes = [0; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// One server's half of the digits that both owners compare. Each of them
/// makes a new one for every attempt.
pub fn half() -> String {
    random()
}

/// Binds a server to its half before it knows the other one. Whoever stands in
/// between has to choose blindly, on both sides, and gets one try.
pub fn seal(half: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"ferrex/share/half/v1/");
    hash.update(half);
    URL_SAFE_NO_PAD.encode(hash.finalize())
}

/// Six digits that both owners see. They are the same only if the two servers
/// really talk to each other, and nobody stands between them.
pub fn code(
    [server_key, caller_key]: [&str; 2],
    [server_half, caller_half]: [&str; 2],
) -> String {
    let mut hash = Sha256::new();
    hash.update(b"ferrex/share/code/v1");
    for part in [
        &server_key.to_ascii_lowercase(),
        &caller_key.to_ascii_lowercase(),
        server_half,
        caller_half,
    ] {
        // Nothing can move from one part into the next.
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    let hash = hash.finalize();
    let number = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
    let number = number % 1_000_000;
    format!("{:03} {:03}", number / 1000, number % 1000)
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> ConnectionDescriptor {
        let key = ferrex_connect::SecretKey::from_bytes(&[7; 32]).public();
        let addresses = vec!["films.example.org:33111".into()];
        ConnectionDescriptor::new(
            Uuid::from_u128(1),
            key.to_string(),
            addresses,
            None,
            None,
        )
    }

    #[test]
    fn an_invitation_survives_its_way_and_shows_nothing() {
        let sent = Invitation::new(server(), "Films");
        let link = sent.to_link().unwrap();
        assert_eq!(Invitation::from_link(&format!(" {link}\n")).unwrap(), sent);
        assert!(!format!("{sent:?}").contains(&sent.secret));
        assert_ne!(Invitation::new(server(), "").secret, sent.secret);
        let player = server().to_link().unwrap();
        for wrong in
            ["", "https://example.org", &player, &link[..link.len() / 2]]
        {
            assert!(Invitation::from_link(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn both_sides_see_the_same_code_and_nobody_else() {
        let halves = ["one", "other"];
        let one = code(["AAAA", "bbbb"], halves);
        assert_eq!(one, code(["aaaa", "BBBB"], halves));
        assert_eq!(one.len(), 7);
        assert_ne!(one, code(["aaaa", "cccc"], halves));
        assert_ne!(one, code(["bbbb", "aaaa"], halves));
        assert_ne!(one, code(["aaaa", "bbbb"], ["other", "one"]));
        assert_ne!(one, code(["aaaa", "bbbb"], ["oneo", "ther"]));
        let mine = half();
        assert_ne!(mine, half());
        assert_eq!(seal(&mine), seal(&mine));
        assert_ne!(seal(&mine), seal("one"));
    }

    #[test]
    fn guessing_ends_soon() {
        let shares = Shares::default();
        assert!((0..TRIES).all(|_| shares.may_try("one")));
        assert!(!shares.may_try("one"));
        assert!(shares.may_try("other"));
        let many = (0..2 * GUESSERS).map(|key| key.to_string());
        assert!(many.into_iter().all(|key| shares.may_try(&key)));
        assert!(lock(&shares.0.tries).len() <= GUESSERS);
    }
}
