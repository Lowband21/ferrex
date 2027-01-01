//! The streams that an origin allows at once.

use crate::error::SourceError;
use std::{
    fmt,
    hash::Hash,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::sync::Notify;

/// How long a stream that has to make room gets to end.
const MAKING_ROOM: Duration = Duration::from_secs(3);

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

    /// Whose they are. Somebody who seeks can have two for a moment.
    pub fn holders(&self) -> Vec<Key> {
        self.state()
            .open
            .iter()
            .map(|one| one.key.clone())
            .collect()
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
        state.open.retain(|one| one.number != self.number);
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
        assert_eq!(slots.holders(), ["one"]);
        drop(one);
        assert!(slots.take("other").await.is_ok());
        assert_eq!(slots.in_use(), 0);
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
