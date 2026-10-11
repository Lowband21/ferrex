//! Checkpoint IO stays independent of the History network controller.
use super::*;
use crate::domains::ui::search_sessions::history_sync::controller::SourceLease;

/// This lock protects only a lease/token pair, never IO or a controller call.
#[derive(Debug)]
pub(crate) struct LeaseState(Mutex<(u64, u64, SourceLease)>);
impl LeaseState {
    pub(crate) fn new(generation: u64) -> Self {
        Self(Mutex::new((generation, generation, SourceLease::new())))
    }
    pub(crate) fn invalidate(&self, ticket: u64) {
        let mut s = self.0.lock().unwrap();
        s.0 = s.0.max(ticket);
        s.2.revoke();
    }
    pub(crate) fn publish(&self, ticket: u64, generation: u64) {
        let mut s = self.0.lock().unwrap();
        if s.0 == ticket {
            s.1 = generation;
            s.2 = SourceLease::new();
        }
    }
    pub(crate) fn snapshot(&self) -> (u64, SourceLease) {
        let s = self.0.lock().unwrap();
        (s.1, s.2.clone())
    }
}
#[derive(Debug, Clone)]
pub(crate) struct Page {
    pub namespace: String,
    pub generation: u64,
    pub lease: SourceLease,
    pub cutoff: u64,
    pub deleted: BTreeSet<Uuid>,
    pub records: Vec<(u64, Result<Checkpoint, String>)>,
    pub next: Option<String>,
}
impl Store {
    pub(crate) async fn source_page(
        &self,
        cursor: Option<(u64, String)>,
    ) -> Result<Page, String> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let index = this.index.lock().unwrap();
            let (generation, lease) = this.source.snapshot();
            if !this.active.load(Ordering::Acquire)
                || !lease.is_current()
                || generation != index.sequence
            {
                return Err("History source is changing.".into());
            }
            let offset = cursor
                .filter(|(g, _)| *g == generation)
                .and_then(|(_, c)| c.parse::<usize>().ok())
                .unwrap_or(0);
            let records = index
                .entries
                .values()
                .skip(offset)
                .take(50)
                .map(|entry| (entry.revision, this.read_entry(entry)))
                .collect::<Vec<_>>();
            let next = (offset + records.len() < index.entries.len())
                .then(|| (offset + records.len()).to_string());
            Ok(Page {
                namespace: this.root.to_string_lossy().into_owned(),
                generation,
                lease,
                cutoff: index.cleared_at,
                deleted: index.deleted.clone(),
                records,
                next,
            })
        })
        .await
        .map_err(|_| "History source read interrupted.".to_string())?
    }
    pub(super) fn read_entry(
        &self,
        entry: &Summary,
    ) -> Result<Checkpoint, String> {
        let id = entry.id;
        if !valid_name(id, &entry.checkpoint) {
            return Err("Invalid history checkpoint reference.".into());
        }
        let bytes = read(&self.root.join(&entry.checkpoint))?
            .ok_or("History checkpoint unavailable.")?;
        let digest = format!("{:x}", Sha256::digest(&bytes));
        if entry.checkpoint != format!("{id}-{digest}.json") {
            return Err("History checkpoint changed.".into());
        }
        let record: Checkpoint = serde_json::from_slice(&bytes)
            .map_err(|_| "History checkpoint cannot be decoded.")?;
        if record.version != 1 || record.id != id {
            return Err("History checkpoint incompatible.".into());
        }
        Ok(record)
    }
}
