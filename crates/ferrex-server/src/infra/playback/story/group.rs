//! A short-lived rendezvous over a paused, existing watch party. Votes are
//! bound to exact active screens, logins, membership, occurrence and pause.
//! The ordinary party is never sent a play, seek or completion command.
use super::{Reels, Viewer};
use crate::infra::remote::StoryParty;
use axum::body::Bytes;
use ferrex_core::{
    api::types::story::{
        StoryReel,
        together::{Phase, Selection, Shared},
    },
    database::repositories::story::Evidence,
};
use ferrex_remote_core::wire::DeviceKey;
use std::{collections::BTreeMap, fmt, sync::Arc, time::Duration};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_MEETINGS: usize = 2;
const KEEP_ALIVE: Duration = Duration::from_secs(10);
// Players refresh while parked. A screen might still have an open socket
// after its decoder starts buffering or goes into the background.
const READY_FOR: Duration = Duration::from_secs(3);
const WAIT: Duration = Duration::from_secs(45);
const MAX_AGE: Duration = Duration::from_secs(300);
const LEAD_US: u64 = 2_000_000;

#[derive(Clone)]
pub(crate) struct Seat {
    pub viewer: Viewer,
    pub key: DeviceKey,
    pub revision: String,
    pub position_ms: u64,
}

#[derive(Clone)]
pub(crate) struct Assembly {
    pub id: Uuid,
    pub party: StoryParty,
    pub selection: Selection,
    pub seats: BTreeMap<DeviceKey, Seat>,
    pub stop: CancellationToken,
}

pub(crate) struct GroupReplay {
    pub assembly: Assembly,
    pub evidence: BTreeMap<Uuid, Evidence>,
    pub reel: StoryReel,
    pub bytes: Bytes,
    pub ranges: RangeChecks,
}

/// Rule for a burst of synchronized range reads from several screens.
/// Every request must pass a check that *began after it arrived*. An
/// in-flight check can never serve a later request, even a microsecond
/// later. Requests queued behind it can share the next round.
#[derive(Default)]
pub(crate) struct RangeChecks {
    started: std::sync::atomic::AtomicU64,
    passed: tokio::sync::Mutex<u64>,
}

impl RangeChecks {
    pub async fn authorize(
        &self,
        check: impl std::future::Future<Output = bool>,
    ) -> bool {
        use std::sync::atomic::Ordering;
        let after = self.started.load(Ordering::Acquire);
        let mut passed = self.passed.lock().await;
        if *passed > after {
            return true;
        }
        let Some(next) = self.started.load(Ordering::Relaxed).checked_add(1)
        else {
            return false;
        };
        self.started.store(next, Ordering::Release);
        if !check.await {
            return false;
        }
        *passed = next;
        true
    }
}

pub(super) struct Meeting {
    assembly: Assembly,
    opened: Instant,
    last: BTreeMap<DeviceKey, Instant>,
    ready: BTreeMap<DeviceKey, Instant>,
    phase: Phase,
    replay: Option<Arc<GroupReplay>>,
    start_us: Option<u64>,
}

impl fmt::Debug for Meeting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoryMeeting")
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

impl Drop for Meeting {
    fn drop(&mut self) {
        self.assembly.stop.cancel();
    }
}

impl Meeting {
    fn new(party: StoryParty, selection: Selection) -> Self {
        Self {
            assembly: Assembly {
                id: Uuid::new_v4(),
                party,
                selection,
                seats: BTreeMap::new(),
                stop: CancellationToken::new(),
            },
            opened: Instant::now(),
            last: BTreeMap::new(),
            ready: BTreeMap::new(),
            phase: Phase::Waiting,
            replay: None,
            start_us: None,
        }
    }
    pub(super) fn includes(&self, account: Uuid) -> bool {
        self.assembly
            .party
            .members
            .iter()
            .any(|key| key.account_id == account)
    }
    fn seated(&self, viewer: Viewer, key: DeviceKey) -> bool {
        self.assembly
            .seats
            .get(&key)
            .is_some_and(|s| s.viewer == viewer)
    }
    fn live(&self) -> bool {
        !self.assembly.stop.is_cancelled()
            && self.opened.elapsed() < MAX_AGE
            && (self.phase != Phase::Waiting || self.opened.elapsed() < WAIT)
            && self.last.values().all(|at| at.elapsed() < KEEP_ALIVE)
    }
    fn all_ready(&self) -> bool {
        self.phase == Phase::Loading
            && self.ready.len() == self.assembly.seats.len()
            && self.ready.values().all(|at| at.elapsed() < READY_FOR)
    }
    fn view(&self) -> Shared {
        Shared {
            id: self.assembly.id,
            clock_id: self.assembly.party.clock_id,
            phase: self.phase,
            reel: self.replay.as_ref().map(|r| r.reel.clone()),
            start_us: self.start_us,
        }
    }
}

impl Reels {
    pub(crate) fn join(
        &self,
        party: StoryParty,
        selection: Selection,
        seat: Seat,
    ) -> Option<(Shared, Option<Assembly>)> {
        if !party.members.contains(&seat.key)
            || seat.viewer.account != seat.key.account_id
            || !(2..=10).contains(&party.members.len())
        {
            return None;
        }
        let mut store = self.0.lock();
        store.meetings.retain(|_, m| {
            m.live()
                && (m.assembly.party.room != party.room
                    || m.assembly.party == party)
        });
        let id = if let Some(m) =
            store.meetings.values().find(|m| m.assembly.party == party)
        {
            m.assembly.id
        } else {
            if store.meetings.len() >= MAX_MEETINGS {
                return None;
            }
            let m = Meeting::new(party, selection);
            let id = m.assembly.id;
            store.meetings.insert(id, m);
            let weak = Arc::downgrade(&self.0);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let Some(inner) = weak.upgrade() else {
                        break;
                    };
                    let mut store = inner.lock();
                    if !store.meetings.get(&id).is_some_and(Meeting::live) {
                        store.meetings.remove(&id);
                        break;
                    }
                }
            });
            id
        };
        let meeting = store.meetings.get_mut(&id)?;
        if meeting.assembly.selection != selection
            || meeting.assembly.seats.get(&seat.key).is_some_and(|old| {
                old.viewer != seat.viewer
                    || old.revision != seat.revision
                    || old.position_ms != seat.position_ms
            })
        {
            return None;
        }
        meeting.last.insert(seat.key, Instant::now());
        meeting.assembly.seats.insert(seat.key, seat);
        let launch = if meeting.phase == Phase::Waiting
            && meeting.assembly.seats.len()
                == meeting.assembly.party.members.len()
        {
            meeting.phase = Phase::Preparing;
            Some(meeting.assembly.clone())
        } else {
            None
        };
        Some((meeting.view(), launch))
    }

    pub(crate) fn finish(&self, id: Uuid, replay: Option<GroupReplay>) {
        let mut store = self.0.lock();
        if let Some(m) = store.meetings.get_mut(&id)
            && m.live()
            && m.phase == Phase::Preparing
        {
            if let Some(replay) = replay {
                m.replay = Some(Arc::new(replay));
                m.phase = Phase::Loading;
            } else {
                m.phase = Phase::NoMatch;
            }
        }
    }

    pub(crate) fn poll(
        &self,
        viewer: Viewer,
        key: DeviceKey,
        party: &StoryParty,
        id: Uuid,
        ready: bool,
        now_us: u64,
    ) -> Option<Shared> {
        let mut store = self.0.lock();
        let m = store.meetings.get_mut(&id)?;
        if !m.seated(viewer, key) {
            return None;
        }
        if !m.live() || &m.assembly.party != party {
            store.meetings.remove(&id);
            return None;
        }
        m.last.insert(key, Instant::now());
        if m.phase == Phase::Loading {
            if ready {
                m.ready.insert(key, Instant::now());
            } else {
                m.ready.remove(&key);
            }
        }
        if let (Some(start), Some(replay)) = (m.start_us, &m.replay)
            && now_us >= start.saturating_add(replay.reel.duration_ms * 1000)
        {
            return stop(&mut store, id);
        }
        Some(m.view())
    }

    /// Every screen may have buffered the whole replay before a permission
    /// changed. Release the lock while the server rechecks every login.
    pub(crate) fn awaiting_start(&self, id: Uuid) -> Option<Arc<GroupReplay>> {
        let store = self.0.lock();
        let meeting = store.meetings.get(&id)?;
        if !meeting.live() || !meeting.all_ready() {
            return None;
        }
        meeting.replay.clone()
    }

    pub(crate) fn start_verified(
        &self,
        replay: &Arc<GroupReplay>,
        now_us: u64,
    ) -> Option<Shared> {
        let mut store = self.0.lock();
        let meeting = store.meetings.get_mut(&replay.assembly.id)?;
        if !meeting.live() || !Arc::ptr_eq(meeting.replay.as_ref()?, replay) {
            return None;
        }
        if meeting.all_ready() {
            meeting.phase = Phase::Playing;
            meeting.start_us = Some(now_us.saturating_add(LEAD_US));
        }
        Some(meeting.view())
    }

    pub(crate) fn leave(&self, viewer: Viewer, id: Uuid) -> Option<Shared> {
        let mut store = self.0.lock();
        if !store
            .meetings
            .get(&id)?
            .assembly
            .seats
            .values()
            .any(|s| s.viewer == viewer)
        {
            return None;
        }
        stop(&mut store, id)
    }

    pub(crate) fn shared(
        &self,
        viewer: Viewer,
        id: Uuid,
    ) -> Option<Arc<GroupReplay>> {
        let store = self.0.lock();
        let m = store.meetings.get(&id)?;
        (m.live() && m.assembly.seats.values().any(|s| s.viewer == viewer))
            .then(|| m.replay.clone())
            .flatten()
    }
}

fn stop(store: &mut super::Store, id: Uuid) -> Option<Shared> {
    let m = store.meetings.remove(&id)?;
    Some(Shared {
        id,
        clock_id: m.assembly.party.clock_id,
        phase: Phase::Ended,
        reel: None,
        start_us: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seat() -> Seat {
        let account = Uuid::now_v7();
        Seat {
            viewer: Viewer {
                account,
                login: Uuid::now_v7(),
            },
            key: DeviceKey {
                account_id: account,
                client_device_id: Uuid::now_v7(),
            },
            position_ms: 12_000,
            revision: String::from("version"),
        }
    }

    fn party(a: &Seat, b: &Seat) -> StoryParty {
        StoryParty {
            room: Uuid::now_v7(),
            revision: 8,
            occurrence: Uuid::now_v7(),
            file_id: Uuid::now_v7(),
            position_ms: 12_000,
            clock_id: Uuid::now_v7(),
            members: vec![a.key, b.key],
            host: a.key,
            admissions: Default::default(),
        }
    }

    fn prepare(store: &Reels, p: &StoryParty, a: &Seat, b: &Seat) -> Assembly {
        let (view, job) =
            store.join(p.clone(), Selection::Recap, a.clone()).unwrap();
        assert_eq!(view.phase, Phase::Waiting);
        assert!(job.is_none());
        assert!(
            store
                .join(p.clone(), Selection::Callback, b.clone())
                .is_none()
        );
        assert!(
            store
                .join(p.clone(), Selection::Recap, a.clone())
                .unwrap()
                .1
                .is_none()
        );
        assert!(store.leave(b.viewer, view.id).is_none());
        let (both, job) =
            store.join(p.clone(), Selection::Recap, b.clone()).unwrap();
        assert_eq!(both.id, view.id);
        assert_eq!(both.phase, Phase::Preparing);
        assert!(
            store
                .join(p.clone(), Selection::Recap, b.clone())
                .unwrap()
                .1
                .is_none()
        );
        job.unwrap()
    }

    fn load(store: &Reels, job: Assembly) {
        store.finish(
            job.id,
            Some(GroupReplay {
                ranges: RangeChecks::default(),
                reel: StoryReel {
                    id: job.id,
                    duration_ms: 4000,
                    bytes: 1,
                    clips: 1,
                    next_offset: None,
                    moments: vec![],
                },
                evidence: BTreeMap::new(),
                bytes: Bytes::from_static(b"x"),
                assembly: job,
            }),
        );
    }

    #[tokio::test]
    async fn overlapping_range_reads_require_a_fresh_verification_after_arrival()
     {
        use std::sync::atomic::Ordering;
        let checks = RangeChecks::default();
        let (a, b, c) = tokio::join!(biased;
            checks.authorize(async {tokio::task::yield_now().await;true}),
            checks.authorize(async {true}),
            checks.authorize(async {panic!("already included in round two")}),
        );
        assert!(a && b && c);
        assert_eq!(checks.started.load(Ordering::Relaxed), 2);
        assert!(!checks.authorize(async { false }).await);
        assert!(!checks.authorize(async { false }).await);
        assert_eq!(checks.started.load(Ordering::Relaxed), 4);
    }

    #[tokio::test]
    async fn all_screens_must_load_before_anyone_starts() {
        let store = Reels::default();
        let (a, b) = (seat(), seat());
        let p = party(&a, &b);
        let job = prepare(&store, &p, &a, &b);
        let id = job.id;
        load(&store, job);
        let other = Viewer {
            login: Uuid::now_v7(),
            ..b.viewer
        };
        assert!(store.shared(other, id).is_none());
        assert!(store.poll(other, b.key, &p, id, true, 500).is_none());
        assert!(store.shared(a.viewer, id).is_some());
        for _ in 0..2 {
            let view = store.poll(a.viewer, a.key, &p, id, true, 500).unwrap();
            assert_eq!(view.phase, Phase::Loading);
            assert_eq!(view.start_us, None);
        }
        assert_eq!(
            store
                .poll(b.viewer, b.key, &p, id, true, 600)
                .unwrap()
                .phase,
            Phase::Loading
        );
        let pending = store.awaiting_start(id).unwrap();
        let playing = store.start_verified(&pending, 600).unwrap();
        assert_eq!(playing.phase, Phase::Playing);
        assert_eq!(playing.start_us, Some(600 + LEAD_US));
        assert_eq!(store.start_verified(&pending, 650).unwrap(), playing);
        assert_eq!(
            store.poll(a.viewer, a.key, &p, id, false, 700),
            Some(playing)
        );
        assert_eq!(
            store
                .poll(a.viewer, a.key, &p, id, false, 6_000_600)
                .unwrap()
                .phase,
            Phase::Ended
        );
        assert!(store.shared(b.viewer, id).is_none());
    }

    #[tokio::test]
    async fn a_buffering_or_silent_player_withdraws_readiness_even_during_verification()
     {
        let store = Reels::default();
        let (a, b) = (seat(), seat());
        let p = party(&a, &b);
        let job = prepare(&store, &p, &a, &b);
        let id = job.id;
        load(&store, job);
        store.poll(a.viewer, a.key, &p, id, true, 100).unwrap();
        assert!(store.awaiting_start(id).is_none());
        store.poll(b.viewer, b.key, &p, id, true, 200).unwrap();
        let pending = store.awaiting_start(id).unwrap();
        store.poll(a.viewer, a.key, &p, id, false, 300).unwrap();
        assert_eq!(
            store.start_verified(&pending, 400).unwrap().phase,
            Phase::Loading
        );
        store.poll(a.viewer, a.key, &p, id, true, 500).unwrap();
        store
            .0
            .lock()
            .meetings
            .get_mut(&id)
            .unwrap()
            .ready
            .insert(b.key, Instant::now() - READY_FOR);
        assert!(store.awaiting_start(id).is_none());
        assert!(
            store
                .start_verified(&pending, 600)
                .unwrap()
                .start_us
                .is_none()
        );
        store.poll(b.viewer, b.key, &p, id, true, 700).unwrap();
        let pending = store.awaiting_start(id).unwrap();
        store.leave(a.viewer, id).unwrap();
        assert!(store.start_verified(&pending, 800).is_none());
    }

    #[tokio::test]
    async fn seek_back_consent_and_lost_screen_invalidate_the_whole_replay() {
        let store = Reels::default();
        let (a, b) = (seat(), seat());
        let mut p = party(&a, &b);
        let job = prepare(&store, &p, &a, &b);
        p.revision += 1;
        assert!(
            store
                .poll(a.viewer, a.key, &p, job.id, false, 500)
                .is_none()
        );
        assert!(job.stop.is_cancelled());
        load(&store, job.clone());
        assert!(store.shared(b.viewer, job.id).is_none());
        let job = prepare(&store, &p, &a, &b);
        store.leave(b.viewer, job.id).unwrap();
        assert!(job.stop.is_cancelled());
        let job = prepare(&store, &p, &a, &b);
        load(&store, job.clone());
        store.forget(a.viewer.account);
        assert!(store.shared(b.viewer, job.id).is_none());
        let job = prepare(&store, &p, &a, &b);
        load(&store, job.clone());
        store
            .0
            .lock()
            .meetings
            .get_mut(&job.id)
            .unwrap()
            .last
            .insert(a.key, Instant::now() - KEEP_ALIVE);
        assert!(store.shared(b.viewer, job.id).is_none());
        assert!(
            store
                .poll(a.viewer, a.key, &p, job.id, false, 500)
                .is_none()
        );
    }
}
