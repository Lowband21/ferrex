//! Read-only export from the existing journal owner; never a pending-command owner.
use super::*;
use crate::domains::ui::search_sessions::history_sync::controller::SourceLease;
use crate::domains::ui::search_sessions::{
    SearchCheckpoint, history::source::LeaseState,
};
#[derive(Debug, Clone)]
pub(crate) struct Record {
    pub namespace: String,
    pub generation: u64,
    pub lease: SourceLease,
    pub server: String,
    pub authority: DiscoveryAuthority,
    pub request: Option<Uuid>,
    pub search: Option<SearchCheckpoint>,
}
pub(crate) fn request(j: &Journal) -> Option<Uuid> {
    let mut ids = vec![];
    if let Some(id) = j.current_request {
        ids.push(id);
    }
    if let Some(id) = j.preview_request {
        ids.push(id);
    }
    if let Some(p) = &j.pending {
        if matches!(p.command, Command::Discover(_) | Command::Refine(_)) {
            ids.push(p.command.id());
        }
    }
    ids.sort();
    ids.dedup();
    (ids.len() == 1 && !ids[0].is_nil()).then(|| ids[0])
}
impl Store {
    pub(crate) async fn history_record(
        &self,
    ) -> Result<Option<Record>, String> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let clock = this
                .clock
                .lock()
                .map_err(|_| "Journal source unavailable.")?;
            if clock.epoch != this.epoch || !this.active.load(Ordering::Acquire)
            {
                return Err("Journal source changed.".into());
            }
            let Some(stored) = this.load_blocking()? else {
                return Ok(None);
            };
            let (generation, lease) = this.history_source.snapshot();
            if !lease.is_current() {
                return Err("Journal source is changing.".into());
            }
            let (server, authority, request, search) = match stored {
                StoredJournal::Typed { journal: j, .. } => {
                    let search = None; // No complete portable Search/time in this recovery format.
                    (
                        j.server_url.clone(),
                        j.authority.clone(),
                        request(&j),
                        search,
                    )
                }
                StoredJournal::Historical(h) => (
                    h.server_url,
                    h.authority,
                    if h.pending_creation {
                        None
                    } else {
                        h.pending_id
                    },
                    None,
                ),
            };
            Ok(Some(Record {
                namespace: this.path.to_string_lossy().into_owned(),
                generation,
                lease,
                server,
                authority,
                request,
                search,
            }))
        })
        .await
        .map_err(|_| "Journal export interrupted.".to_string())?
    }
}
// Reopening a writer invalidates the previous writer's source grants too.
pub(super) fn source(path: &PathBuf) -> Arc<LeaseState> {
    static SOURCES: OnceLock<Mutex<HashMap<PathBuf, Weak<LeaseState>>>> =
        OnceLock::new();
    let mut sources = SOURCES.get_or_init(Default::default).lock().unwrap();
    sources.retain(|_, v| v.strong_count() > 0);
    if let Some(old) = sources.get(path).and_then(Weak::upgrade) {
        old.invalidate(u64::MAX);
    }
    let source = Arc::new(LeaseState::new(0));
    sources.insert(path.clone(), Arc::downgrade(&source));
    source
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn history_b2_historical_decoder_requires_actual_account_server_fields()
     {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("journal.json");
        let authority = DiscoveryAuthority {
            owner_id: Uuid::new_v4(),
            server_id: Uuid::new_v4(),
            policy_revision: 1,
            corpus_revision: 1,
        };
        let store = Store::at(path.clone());
        let journal =
            Journal::new("http://localhost:3000".into(), authority.clone());
        store.write(store.ticket(), journal.clone()).await.unwrap();
        let source = store.history_record().await.unwrap().unwrap();
        assert_eq!(source.authority, authority);
        let lease = source.lease;
        let ticket = store.ticket();
        assert!(!lease.is_current());
        store.write(ticket, journal.clone()).await.unwrap();
        let mut old = serde_json::to_value(journal).unwrap();
        old["version"] = 1.into();
        old.as_object_mut().unwrap().remove("pipeline");
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(matches!(
            store.load().await.unwrap(),
            Some(StoredJournal::Historical(_))
        ));
        old.as_object_mut().unwrap().remove("authority");
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(store.load().await.is_err());
        assert!(store.history_record().await.is_err());
        assert!(path.exists(), "unsupported bytes are preserved");
    }
}
