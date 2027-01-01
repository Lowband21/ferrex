//! Writes parties down as they change, and hands them to the hub of the next
//! server. The hub never waits for the database. It leaves its changes here,
//! and only the newest of each party is written.
use ferrex_core::database::repositories::{
    channels::ProgrammeReport, watch_parties::WatchParties,
};
use ferrex_remote_core::hub::SavedParty;
use ferrex_remote_core::{HubCore, Now};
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

type Changes = BTreeMap<Uuid, (Option<SavedParty>, Option<ProgrammeReport>)>;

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

    pub fn keep(
        &self,
        changes: Vec<(Uuid, Option<SavedParty>)>,
        core: &mut HubCore,
        now: Now,
    ) {
        if changes.is_empty() {
            return;
        }
        self.changes.lock().unwrap().extend(changes.into_iter().map(
            |(room, party)| {
                let report = core.programme_mark(room, now).map(|mark| {
                    ProgrammeReport {
                        owner: mark.owner,
                        room,
                        channel: mark.channel,
                        session: mark.session,
                        entry: mark.entry,
                        position_ms: mark.position_ms,
                        sequence: mark.sequence,
                        release: party.is_none(),
                    }
                });
                (room, (party, report))
            },
        ));
        self.changed.notify_one();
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
        let changes = std::mem::take(&mut *self.changes.lock().unwrap());
        let mut ordinary = Vec::new();
        let mut scheduled = Vec::new();
        for (id, (party, report)) in changes {
            match report {
                Some(report) => scheduled.push((id, party, report)),
                None => ordinary.push((id, party)),
            }
        }
        let mut result = Ok(());
        if !ordinary.is_empty()
            && let Err(error) = self.parties.save(&ordinary).await
        {
            let mut newer = self.changes.lock().unwrap();
            for (id, party) in ordinary {
                newer.entry(id).or_insert((party, None));
            }
            result = Err(error);
        }
        // One stalled channel must not roll back other households' rooms.
        for (id, party, report) in scheduled {
            if let Err(error) =
                self.parties.save_programme(report, party.as_ref()).await
            {
                self.changes
                    .lock()
                    .unwrap()
                    .entry(id)
                    .or_insert((party, Some(report)));
                result = Err(error);
            }
        }
        result
    }
}
