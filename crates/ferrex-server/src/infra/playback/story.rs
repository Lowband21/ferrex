//! Short, private story replays live only on this server, never in the
//! conversion cache, the ordinary load registry, or a progress ledger.
use axum::body::Bytes;
use ferrex_core::application::story::Clip;
use ferrex_core::database::repositories::story::Evidence;
use parking_lot::Mutex;
use std::{collections::HashMap, fmt, sync::Arc, time::Duration};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(crate) mod group;

const LIFETIME: Duration = Duration::from_secs(10 * 60);
const MEMORY_LIMIT: usize = 128 << 20;
const MAX_REELS: usize = 32;
const MAX_PREPARING: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Viewer {
    pub account: Uuid,
    pub login: Uuid,
}

pub(crate) struct Replay {
    pub viewer: Viewer,
    pub evidence: Evidence,
    pub bytes: Bytes,
    pub clock: Option<Clock>,
    /// Exact intervals, in order, for the viewer's optional local draft.
    pub intervals: Vec<Clip>,
    /// Includes presentation bounds, soundtrack selection and caption text.
    /// Exact file revisions and consent are compared separately in evidence.
    content: [u8; 32],
    expires: Instant,
}

/// Only explicit edits can issue a checkpoint. A protected callback to an
/// edited scene never carries a clock.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Clock {
    pub edit: Uuid,
    pub start_ms: u64,
    pub end_ms: u64,
}

impl fmt::Debug for Replay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Replay")
            .field("bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

#[derive(Default, Debug)]
struct Store {
    active: HashMap<Uuid, Arc<Replay>>,
    preparing: HashMap<Uuid, CancellationToken>,
    contexts: HashMap<Uuid, CancellationToken>,
    digests: HashMap<(Uuid, String), String>,
    meetings: HashMap<Uuid, group::Meeting>,
    readers: Option<Arc<tokio::sync::Semaphore>>,
}

#[derive(Default, Debug)]
pub(crate) struct Reels(Arc<Mutex<Store>>);

/// The request owns its reservation even if a client goes away before the
/// compiler starts. A stop or opt-out prevents publication of in-flight work.
pub(crate) struct Preparation {
    store: Arc<Mutex<Store>>,
    viewer: Viewer,
    pub stop: CancellationToken,
}

impl Drop for Preparation {
    fn drop(&mut self) {
        self.store.lock().preparing.remove(&self.viewer.account);
    }
}

/// Metadata on pause cannot consume or hold the user's conversion slot.
/// The last handle (including a running blocking planner) releases the slot.
pub(crate) struct ContextRead {
    store: Arc<Mutex<Store>>,
    account: Uuid,
    pub stop: CancellationToken,
}

impl Drop for ContextRead {
    fn drop(&mut self) {
        self.store.lock().contexts.remove(&self.account);
    }
}

impl Reels {
    pub fn context(&self, viewer: Viewer) -> Option<Arc<ContextRead>> {
        let mut store = self.0.lock();
        if store.contexts.len() >= MAX_PREPARING
            || store.contexts.contains_key(&viewer.account)
        {
            return None;
        }
        let stop = CancellationToken::new();
        store.contexts.insert(viewer.account, stop.clone());
        Some(Arc::new(ContextRead {
            store: self.0.clone(),
            account: viewer.account,
            stop,
        }))
    }

    /// Keep the permit on the blocking thread even when a user cancels.
    pub async fn reader(
        &self,
        limit: usize,
    ) -> Option<tokio::sync::OwnedSemaphorePermit> {
        let semaphore = self
            .0
            .lock()
            .readers
            .get_or_insert_with(|| {
                Arc::new(tokio::sync::Semaphore::new(
                    limit.clamp(1, MAX_PREPARING),
                ))
            })
            .clone();
        semaphore.acquire_owned().await.ok()
    }

    pub fn begin(&self, viewer: Viewer) -> Option<Preparation> {
        let mut store = self.0.lock();
        if store.preparing.len() >= MAX_PREPARING
            || store.preparing.contains_key(&viewer.account)
        {
            return None;
        }
        let stop = CancellationToken::new();
        store.preparing.insert(viewer.account, stop.clone());
        Some(Preparation {
            store: self.0.clone(),
            viewer,
            stop,
        })
    }

    pub fn get(&self, viewer: Viewer, id: Uuid) -> Option<Arc<Replay>> {
        self.0
            .lock()
            .active
            .get(&id)
            .filter(|replay| {
                replay.viewer == viewer && replay.expires > Instant::now()
            })
            .cloned()
    }

    pub fn forget(&self, account: Uuid) {
        let mut store = self.0.lock();
        if let Some(job) = store.contexts.get(&account) {
            job.cancel();
        }
        if let Some(job) = store.preparing.get(&account) {
            job.cancel();
        }
        store
            .active
            .retain(|_, reel| reel.viewer.account != account);
        store.digests.retain(|(owner, _), _| *owner != account);
        store.meetings.retain(|_, m| !m.includes(account));
    }

    pub fn remove(&self, account: Uuid, edit: Uuid) {
        self.0.lock().active.retain(|_, reel| {
            reel.viewer.account != account || reel.evidence.edit() != Some(edit)
        });
    }

    pub fn clear(&self) {
        let mut store = self.0.lock();
        for job in store.preparing.values().chain(store.contexts.values()) {
            job.cancel();
        }
        store.active.clear();
        store.digests.clear();
        store.meetings.clear();
    }
}

impl Preparation {
    /// A repeat request still goes through selection and authorization.
    /// Only reuse encoded bytes from this login's unexpired private reels.
    /// Publication gives each request an independent clock and read lease.
    pub fn rendered(
        &self,
        evidence: &Evidence,
        content: [u8; 32],
    ) -> Option<Bytes> {
        let store = self.store.lock();
        if self.stop.is_cancelled() {
            return None;
        }
        let now = Instant::now();
        store
            .active
            .values()
            .find(|replay| {
                replay.viewer == self.viewer
                    && replay.expires > now
                    && replay.content == content
                    && &replay.evidence == evidence
            })
            .map(|replay| replay.bytes.clone())
    }

    pub fn digest(&self, revision: &str) -> Option<String> {
        self.store
            .lock()
            .digests
            .get(&(self.viewer.account, revision.to_owned()))
            .cloned()
    }

    pub fn remember(&self, revision: String, digest: String) {
        let mut store = self.store.lock();
        if self.stop.is_cancelled() {
            return;
        }
        if store.digests.len() >= 1024 {
            store.digests.clear();
        }
        store
            .digests
            .insert((self.viewer.account, revision), digest);
    }

    pub fn publish(
        self,
        evidence: Evidence,
        bytes: Bytes,
        clock: Option<Clock>,
        intervals: Vec<Clip>,
        content: [u8; 32],
    ) -> Option<Uuid> {
        let mut store = self.store.lock();
        if self.stop.is_cancelled() || bytes.is_empty() {
            return None;
        }
        let now = Instant::now();
        store.active.retain(|_, reel| reel.expires > now);
        // A lost prefetch response can cause two requests for the same
        // next page. Protect the page that leads into it, even when the
        // lost response is newer. Its lease still owns the next checkpoint.
        let previous = store
            .active
            .iter()
            .filter(|(_, replay)| replay.viewer == self.viewer)
            .max_by_key(|(_, replay)| {
                let adjacent = matches!((replay.clock,clock),
                    (Some(old),Some(next)) if old.edit==next.edit && old.end_ms==next.start_ms);
                (adjacent, replay.expires)
            })
            .map(|(id,_)|*id);
        // Only retire an existing lease if its replacement fits. A busy
        // response must leave every live reader and checkpoint usable.
        let keep = |id: &Uuid, replay: &Replay| {
            replay.viewer != self.viewer || Some(*id) == previous
        };
        let mut count = 1;
        let mut occupied = bytes.len();
        for (id, replay) in &store.active {
            if keep(id, replay) {
                count += 1;
                occupied += replay.bytes.len();
            }
        }
        if count > MAX_REELS || occupied > MEMORY_LIMIT {
            return None;
        }
        store.active.retain(|id, replay| keep(id, replay));
        let id = Uuid::new_v4();
        let expires = now + LIFETIME;
        store.active.insert(
            id,
            Arc::new(Replay {
                viewer: self.viewer,
                evidence,
                bytes,
                expires,
                clock,
                intervals,
                content,
            }),
        );
        drop(store);
        let weak = Arc::downgrade(&self.store);
        tokio::spawn(async move {
            tokio::time::sleep_until(expires).await;
            if let Some(store) = weak.upgrade() {
                store.lock().active.remove(&id);
            }
        });
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewer() -> Viewer {
        Viewer {
            account: Uuid::now_v7(),
            login: Uuid::now_v7(),
        }
    }

    #[test]
    fn context_reads_are_bounded_revocable_and_independent_of_clicks() {
        let reels = Reels::default();
        let me = viewer();
        let guard = reels.context(me).unwrap();
        let worker = guard.clone();
        drop(guard);
        assert!(reels.context(me).is_none());
        let preparation = reels.begin(me).unwrap();
        let others: Vec<_> = (1..MAX_PREPARING)
            .map(|_| reels.context(viewer()).unwrap())
            .collect();
        assert!(reels.context(viewer()).is_none());
        reels.forget(me.account);
        assert!(worker.stop.is_cancelled() && preparation.stop.is_cancelled());
        assert!(others.iter().all(|job| !job.stop.is_cancelled()));
        drop(worker);
        assert!(reels.context(me).is_some());
        reels.clear();
        assert!(others.iter().all(|job| job.stop.is_cancelled()));
        assert!(reels.0.lock().active.is_empty());
    }

    fn make(reels: &Reels, me: Viewer) -> Uuid {
        reels
            .begin(me)
            .unwrap()
            .publish(
                Evidence::default(),
                Bytes::from_static(b"preview"),
                None,
                vec![],
                [1; 32],
            )
            .unwrap()
    }

    #[tokio::test]
    async fn cancellation_releases_exactly_one_slot_and_prevents_publication() {
        let reels = Reels::default();
        let me = viewer();
        let old = make(&reels, me);
        let another = viewer();
        let theirs = make(&reels, another);
        let new = reels.begin(me).unwrap();
        let login = Viewer {
            account: me.account,
            ..viewer()
        };
        assert!(reels.begin(login).is_none());
        assert!(reels.get(login, old).is_none());
        assert!(reels.get(another, old).is_none());
        reels.forget(me.account);
        assert!(new.stop.is_cancelled());
        assert!(reels.get(me, old).is_none());
        assert!(
            new.publish(
                Evidence::default(),
                Bytes::from_static(b"late"),
                None,
                vec![],
                [1; 32]
            )
            .is_none()
        );
        assert!(reels.get(another, theirs).is_some());
        assert!(reels.begin(login).is_some());

        let jobs: Vec<_> = (0..MAX_PREPARING)
            .map(|_| reels.begin(viewer()).unwrap())
            .collect();
        assert!(reels.begin(me).is_none());
        reels.clear();
        assert!(jobs.iter().all(|job| job.stop.is_cancelled()));
        assert!(reels.get(another, theirs).is_none());
        drop(jobs);
        assert!(reels.begin(me).is_some());
    }

    #[tokio::test]
    async fn reencoding_can_only_be_skipped_inside_one_authorized_login() {
        let reels = Reels::default();
        let me = viewer();
        let id = make(&reels, me);
        let proof = Evidence::default();
        let other = Viewer {
            account: me.account,
            ..viewer()
        };
        assert!(
            reels
                .begin(other)
                .unwrap()
                .rendered(&proof, [1; 32])
                .is_none()
        );
        let prep = reels.begin(me).unwrap();
        let cached = prep.rendered(&proof, [1; 32]).unwrap();
        assert_eq!(cached.as_ptr(), reels.get(me, id).unwrap().bytes.as_ptr());
        assert!(prep.rendered(&proof, [2; 32]).is_none());
        let mut changed = proof.clone();
        changed.dialogue_revision = Some(7);
        assert!(prep.rendered(&changed, [1; 32]).is_none());
        reels.forget(me.account);
        assert!(prep.rendered(&proof, [1; 32]).is_none());
        assert!(prep.publish(proof, cached, None, vec![], [1; 32]).is_none());
    }

    #[tokio::test]
    async fn busy_replay_storage_preserves_other_viewers_and_bounds_the_lease_count()
     {
        let reels = Reels::default();
        let page = Bytes::from(vec![0; (MEMORY_LIMIT / 3) + 1]);
        let publish = |who| {
            reels.begin(who).unwrap().publish(
                Evidence::default(),
                page.clone(),
                None,
                vec![],
                [2; 32],
            )
        };
        let first = viewer();
        let second = viewer();
        let waiting = viewer();
        let old = publish(first).unwrap();
        let new = publish(second).unwrap();
        let playing = make(&reels, waiting);
        let buffered = make(&reels, waiting);
        assert!(publish(waiting).is_none());
        assert!(reels.get(waiting, playing).is_some());
        assert!(reels.get(waiting, buffered).is_some());
        assert!(reels.get(first, old).is_some());
        assert!(reels.get(second, new).is_some());
        // Shared allocations are charged conservatively per issued lease.
        // Retiring a viewer frees just their own space.
        reels.forget(first.account);
        assert!(publish(waiting).is_some());
        assert!(reels.get(first, old).is_none());
        assert!(reels.get(second, new).is_some());

        let bounded = Reels::default();
        for _ in 0..MAX_REELS {
            make(&bounded, viewer());
        }
        assert!(
            bounded
                .begin(first)
                .unwrap()
                .publish(
                    Evidence::default(),
                    Bytes::from_static(b"one more"),
                    None,
                    vec![],
                    [3; 32]
                )
                .is_none()
        );
        assert_eq!(bounded.0.lock().active.len(), MAX_REELS);
    }

    #[tokio::test]
    async fn a_reader_cannot_revive_an_expired_page() {
        let reels = Reels::default();
        let me = viewer();
        let id = make(&reels, me);
        {
            let mut store = reels.0.lock();
            Arc::get_mut(store.active.get_mut(&id).unwrap())
                .unwrap()
                .expires = Instant::now();
        }
        assert!(reels.get(me, id).is_none());
        assert!(
            reels
                .begin(me)
                .unwrap()
                .rendered(&Evidence::default(), [1; 32])
                .is_none()
        );
    }
}
