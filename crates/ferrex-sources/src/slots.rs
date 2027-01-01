//! The streams that an origin allows at once.

use crate::error::SourceError;
use std::{
    fmt,
    hash::Hash,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{sync::Notify, time::Instant};

/// How long a stream that has to make room gets to end.
const MAKING_ROOM: Duration = Duration::from_secs(3);
/// A player that has asked for nothing for so long has not only filled its
/// buffer. Whoever watched with it is gone.
const AWAY_AFTER: Duration = Duration::from_secs(120);

/// Counts streams of one origin and keeps them within what it allows.
///
/// `Key` stands for one viewer's playback. Seeking opens a new request before
/// the old one is gone. When there is no room for both, the old one ends, so a
/// viewer is never turned away because of their own film.
#[derive(Debug)]
pub struct Slots<Key> {
    state: Mutex<State<Key>>,
    freed: Notify,
}

#[derive(Debug)]
struct State<Key> {
    limit: Option<u32>,
    next: u64,
    open: Vec<Open<Key>>,
    /// Whose streams have ended lately, the last one at the end.
    ended: Vec<(Key, Instant)>,
    /// Those that began before this one did not end by themselves.
    counts_from: u64,
}

#[derive(Debug)]
struct Open<Key> {
    number: u64,
    key: Key,
    end: Arc<Notify>,
}

impl<Key: Clone + Eq + Hash + fmt::Debug> Slots<Key> {
    /// `limit` streams at once, or any number.
    pub fn new(limit: Option<u32>) -> Arc<Self> {
        let state = State {
            limit,
            next: 0,
            open: Vec::new(),
            ended: Vec::new(),
            counts_from: 0,
        };
        Arc::new(Self {
            state: Mutex::new(state),
            freed: Notify::new(),
        })
    }

    /// Changes what the origin allows. What runs already goes on.
    pub fn allow(&self, limit: Option<u32>) {
        self.state().limit = limit;
        self.freed.notify_waiters();
    }

    /// How many run now.
    pub fn in_use(&self) -> usize {
        self.state().open.len()
    }

    /// Who watches, and how many streams that takes. Somebody whose player has
    /// loaded enough for a while has none and still watches, of everything
    /// that they had what came last. `viewer` says who somebody is, or that
    /// nobody watches with this key.
    pub fn watching<Viewer: PartialEq>(
        &self,
        viewer: impl Fn(&Key) -> Option<Viewer>,
    ) -> (Vec<Key>, usize) {
        let state = self.state();
        let mut streams = state.open.len();
        let mut all: Vec<Key> = Vec::new();
        // Somebody who seeks can have two for a moment.
        for one in &state.open {
            if viewer(&one.key).is_some() && !all.contains(&one.key) {
                all.push(one.key.clone());
            }
        }
        for (key, since) in state.ended.iter().rev() {
            let who = viewer(key).filter(|_| since.elapsed() < AWAY_AFTER);
            let is_new = all.iter().all(|one| viewer(one) != who);
            if who.is_some() && is_new {
                all.push(key.clone());
                streams += 1;
            }
        }
        (all, streams)
    }

    /// Somebody ends all that runs, so nobody still watches after that.
    pub fn forget(&self) {
        let mut state = self.state();
        state.counts_from = state.next;
        state.ended.clear();
    }

    /// Whether `key` would get room now. Somebody else can still be faster.
    pub fn has_room(&self, key: &Key) -> bool {
        let state = self.state();
        let is_free = state
            .limit
            .is_none_or(|limit| state.open.len() < limit as usize);
        is_free || state.open.iter().any(|one| one.key == *key)
    }

    /// Room for one more stream of `key`. [`SourceError::Busy`] when others
    /// have all of it.
    pub async fn take(
        self: &Arc<Self>,
        key: Key,
    ) -> Result<Slot<Key>, SourceError> {
        let waited = tokio::time::timeout(MAKING_ROOM, async {
            loop {
                let freed = self.freed.notified();
                tokio::pin!(freed);
                // From here on nothing that ends goes unnoticed.
                freed.as_mut().enable();
                if let Some(slot) = self.try_take(&key)? {
                    return Ok(slot);
                }
                freed.await;
            }
        });
        waited.await.unwrap_or(Err(SourceError::Busy))
    }

    /// `None` while a stream of the same `key` makes room.
    fn try_take(
        self: &Arc<Self>,
        key: &Key,
    ) -> Result<Option<Slot<Key>>, SourceError> {
        let mut state = self.state();
        let limit = state.limit.map_or(usize::MAX, |limit| limit as usize);
        if state.open.len() >= limit {
            // The oldest one is what the player has left behind.
            let own = state.open.iter().find(|one| one.key == *key);
            let own = own.ok_or(SourceError::Busy)?;
            own.end.notify_one();
            return Ok(None);
        }
        let number = state.next;
        state.next += 1;
        let end = Arc::new(Notify::new());
        let open = Open {
            number,
            key: key.clone(),
            end: end.clone(),
        };
        state.open.push(open);
        drop(state);
        Ok(Some(Slot {
            slots: self.clone(),
            number,
            end,
        }))
    }

    fn state(&self) -> MutexGuard<'_, State<Key>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Room for one stream, until it is dropped.
#[derive(Debug)]
pub struct Slot<Key: Clone + Eq + Hash + fmt::Debug> {
    slots: Arc<Slots<Key>>,
    number: u64,
    end: Arc<Notify>,
}

impl<Key: Clone + Eq + Hash + fmt::Debug> Slot<Key> {
    /// Returns when the same viewer needs the room for something newer. End
    /// the stream then.
    pub async fn ends(&self) {
        self.end.notified().await;
    }
}

impl<Key: Clone + Eq + Hash + fmt::Debug> Drop for Slot<Key> {
    fn drop(&mut self) {
        let mut state = self.slots.state();
        let place = state.open.iter().position(|one| one.number == self.number);
        let gone = place.map(|place| state.open.remove(place));
        let counts = gone.filter(|one| one.number >= state.counts_from);
        if let Some(Open { key, .. }) = counts {
            let is_kept = |(one, since): &(Key, Instant)| {
                *one != key && since.elapsed() < AWAY_AFTER
            };
            state.ended.retain(is_kept);
            state.ended.push((key, Instant::now()));
        }
        drop(state);
        self.slots.freed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn others_wait_for_nobody() {
        let slots = Slots::new(Some(1));
        let one = slots.take("one").await.unwrap();
        let other = slots.take("other").await;
        assert_eq!(other.err(), Some(SourceError::Busy));
        drop(one);
        assert!(slots.take("other").await.is_ok());
        assert_eq!(slots.in_use(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn whoever_has_loaded_enough_still_watches() {
        // Who it is, and what they watch.
        let slots = Slots::<(&str, u8)>::new(Some(3));
        let all =
            || slots.watching(|(who, _)| (!who.is_empty()).then_some(*who));
        let (film, other) = (("dora", 1), ("dora", 2));
        let first = slots.take(film).await.unwrap();
        let second = slots.take(film).await.unwrap();
        assert_eq!(all(), (vec![film], 2), "she seeks");
        drop((first, second));
        assert_eq!((all(), slots.in_use()), ((vec![film], 1), 0));
        // What she watches now is what counts, and a question is nobody.
        let next = slots.take(other).await.unwrap();
        let question = slots.take(("", 1)).await.unwrap();
        assert_eq!(all(), (vec![other], 2));
        drop((next, question));
        let emil = slots.take(("emil", 1)).await.unwrap();
        assert_eq!(all(), (vec![("emil", 1), other], 2));
        drop(emil);
        tokio::time::advance(AWAY_AFTER).await;
        assert_eq!(all(), (Vec::new(), 0), "they are gone");

        // Nobody watches on after somebody has ended everything.
        let last = slots.take(film).await.unwrap();
        slots.forget();
        assert_eq!(all(), (vec![film], 1));
        drop(last);
        assert_eq!(all(), (Vec::new(), 0));
        drop(slots.take(film).await);
        assert_eq!(all(), (vec![film], 1), "and somebody began again");
    }

    #[tokio::test(start_paused = true)]
    async fn seeking_replaces_the_own_stream() {
        let slots = Slots::new(Some(1));
        let old = slots.take("one").await.unwrap();
        let ended = tokio::spawn(async move {
            old.ends().await;
        });
        let new = slots.take("one").await;
        assert!(new.is_ok());
        assert!(ended.await.is_ok());
        assert_eq!(slots.in_use(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_that_does_not_end_keeps_its_room() {
        let slots = Slots::new(Some(1));
        let _stuck = slots.take("one").await.unwrap();
        let new = slots.take("one").await;
        assert_eq!(new.err(), Some(SourceError::Busy));
        assert_eq!(slots.in_use(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn there_is_room_for_two_of_the_same_while_nobody_else_needs_it() {
        let slots = Slots::new(Some(2));
        let first = slots.take("one").await.unwrap();
        let _second = slots.take("one").await.unwrap();
        assert_eq!(slots.in_use(), 2);
        // The one that was opened first makes room.
        let ended = tokio::spawn(async move { first.ends().await });
        let _third = slots.take("one").await.unwrap();
        assert!(ended.await.is_ok());
        slots.allow(None);
        assert!(slots.take("other").await.is_ok());
    }
}
