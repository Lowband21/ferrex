//! Writes parties down as they change, and hands them to the hub of the next
//! server. The hub never waits for the database. It leaves its changes here,
//! and only the newest of each party is written.
use ferrex_core::database::repositories::watch_parties::WatchParties;
use ferrex_remote_core::hub::SavedParty;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Notify;
use uuid::Uuid;

/// How long the devices wait at a start for what the database has.
const LOAD: Duration = Duration::from_secs(10);
/// A server that stops does not wait longer than this for the last change.
const LAST: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(1);

type Changes = BTreeMap<Uuid, Option<SavedParty>>;

#[derive(Clone, Debug)]
pub(super) struct PartyStore {
    parties: WatchParties,
    changes: Arc<Mutex<Changes>>,
    changed: Arc<Notify>,
    /// Two writes at once could leave the older one behind.
    writing: Arc<tokio::sync::Mutex<()>>,
}

impl PartyStore {
    pub fn new(parties: WatchParties) -> Self {
        Self {
            parties,
            changes: Arc::default(),
            changed: Arc::default(),
            writing: Arc::default(),
        }
    }

    pub async fn load(&self) -> Vec<SavedParty> {
        match tokio::time::timeout(LOAD, self.parties.load()).await {
            Ok(Ok(parties)) => parties,
            Ok(Err(error)) => {
                tracing::warn!(%error, "watch parties could not be read, so they are over");
                Vec::new()
            }
            Err(_) => {
                tracing::warn!(
                    "watch parties could not be read in time, so they are over"
                );
                Vec::new()
            }
        }
    }

    pub fn keep(&self, changes: Vec<(Uuid, Option<SavedParty>)>) {
        if !changes.is_empty() {
            self.changes.lock().unwrap().extend(changes);
            self.changed.notify_one();
        }
    }

    /// Runs as long as the hub does.
    pub async fn write(self) {
        loop {
            self.changed.notified().await;
            let mut told = false;
            while let Err(error) = self.flush().await {
                if !std::mem::replace(&mut told, true) {
                    tracing::warn!(%error, "watch parties could not be saved. A restart would end them now");
                }
                tokio::time::sleep(RETRY).await;
            }
        }
    }

    /// Writes what is left when the server stops.
    pub async fn finish(&self) {
        match tokio::time::timeout(LAST, self.flush()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::warn!(%error, "the last change of a watch party was not saved");
            }
            Err(_) => {
                tracing::warn!(
                    "the last change of a watch party was not saved in time"
                );
            }
        }
    }

    async fn flush(&self) -> ferrex_core::error::Result<()> {
        let _one = self.writing.lock().await;
        let changes: Vec<_> =
            std::mem::take(&mut *self.changes.lock().unwrap())
                .into_iter()
                .collect();
        if changes.is_empty() {
            return Ok(());
        }
        let saved = self.parties.save(&changes).await;
        if saved.is_err() {
            let mut newer = self.changes.lock().unwrap();
            for (room, party) in changes {
                newer.entry(room).or_insert(party);
            }
        }
        saved
    }
}
