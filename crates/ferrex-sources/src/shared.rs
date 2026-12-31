//! Reads one file of an origin for several at once.
//!
//! A converter reads the picture and the sound of a film on their own, and an
//! origin may allow a single stream. So there is one connection to it, and what
//! came last stays in memory for whoever is a little behind.

use crate::{
    error::SourceError,
    provider::{Opened, Part},
};
use bytes::{Bytes, BytesMut};
use futures_util::{
    Stream, StreamExt,
    future::BoxFuture,
    stream::{self, BoxStream},
};
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::{
    sync::Notify,
    task::AbortHandle,
    time::{Instant, sleep, timeout},
};

/// The file goes through memory in pieces of this size.
const BLOCK: u64 = 1024 * 1024;
/// Pieces that stay. That is a minute of a film with 16 megabits a second.
const KEPT: usize = 128;
/// So many stay while all films together have more than those.
const FEW: usize = 24;
const TOGETHER: usize = 384;
/// Pieces at the start and at the end that always stay. That is where a file
/// says what is in it, and everybody who jumps reads that first.
const START: u64 = 4;
const END: u64 = 16;
/// It reads so far ahead of whoever is furthest.
const AHEAD: u64 = 12;
/// A reader that is so little ahead waits, because a new request to the
/// origin takes longer.
const SKIP: u64 = 8;
/// Two who read far apart take turns. Whoever has the connection gets so many
/// pieces before it goes to the other.
const TURN: u64 = 16;
/// Somebody who has not read for so long has enough for now.
const LATELY: Duration = Duration::from_millis(500);
/// Nobody has read for so long. The origin gets its stream back, and the next
/// one who reads opens another.
const IDLE: Duration = Duration::from_secs(15);
/// How often to go on after a break without a single piece in between.
const TRIES: u32 = 4;

/// Pieces of all films that are in memory now.
static ALL: AtomicUsize = AtomicUsize::new(0);

type Open = dyn Fn(Part) -> BoxFuture<'static, Result<Opened, SourceError>>
    + Send
    + Sync;

/// A file that several read. The connection to the origin ends with the last
/// clone of this.
#[derive(Clone)]
pub struct Shared(Arc<Inner>);

struct Inner {
    total: u64,
    state: Mutex<State>,
    /// Another piece is there, or none will come.
    arrived: Notify,
    /// Somebody waits for a piece.
    wanted: Arc<Notify>,
    fetcher: OnceLock<AbortHandle>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(fetcher) = self.fetcher.get() {
            fetcher.abort();
        }
        ALL.fetch_sub(self.state().blocks.len(), Relaxed);
    }
}

#[derive(Default)]
struct State {
    /// By their number, with the time of the last use.
    blocks: HashMap<u64, (Bytes, u64)>,
    clock: u64,
    /// Pieces that somebody waits for, in the order in which they asked.
    waiting: BTreeMap<u64, u64>,
    asked: u64,
    /// Which piece everybody read last, and when.
    readers: HashMap<u64, (u64, Instant)>,
    /// The furthest piece that anybody has asked for lately.
    front: u64,
    /// Why the origin sends nothing more, and how often that has happened. Who
    /// waits gets it, and whoever comes later tries again.
    failed: Option<SourceError>,
    failures: u64,
}

impl fmt::Debug for Shared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shared")
            .field("total", &self.0.total)
            .finish_non_exhaustive()
    }
}

/// Takes somebody off the list who no longer waits, whatever the reason.
struct Waiting<'a>(&'a Inner, u64);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.state().waiting.remove(&self.1);
    }
}

/// Somebody who reads a part of the file.
struct Reader {
    shared: Shared,
    number: u64,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.shared.0.state().readers.remove(&self.number);
    }
}

impl Shared {
    /// Gets ready to read a file of `total` bytes. `open` opens a part of it,
    /// and is not called before somebody reads.
    pub fn new(
        total: u64,
        open: impl Fn(Part) -> BoxFuture<'static, Result<Opened, SourceError>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        let inner = Arc::new(Inner {
            total,
            state: Mutex::default(),
            arrived: Notify::new(),
            wanted: Arc::default(),
            fetcher: OnceLock::new(),
        });
        let fetcher = Fetcher {
            inner: Arc::downgrade(&inner),
            wanted: inner.wanted.clone(),
            total,
            open: Box::new(open),
            line: None,
            tag: None,
        };
        let running = tokio::spawn(fetcher.run()).abort_handle();
        inner.fetcher.get_or_init(|| running);
        Self(inner)
    }

    /// Size of the whole file.
    pub fn total(&self) -> u64 {
        self.0.total
    }

    /// Why nothing came the last time that somebody asked.
    pub fn trouble(&self) -> Option<SourceError> {
        self.0.state().failed.clone()
    }

    /// The bytes from `from` up to `end`, which is not part of it.
    pub fn read(
        &self,
        from: u64,
        end: u64,
    ) -> impl Stream<Item = Result<Bytes, SourceError>> + Send + 'static {
        let end = end.min(self.0.total);
        let mut state = self.0.state();
        state.asked += 1;
        let number = state.asked;
        drop(state);
        let shared = self.clone();
        let reader = Reader { shared, number };
        stream::try_unfold((from, reader), move |(at, reader)| async move {
            if at >= end {
                return Ok(None);
            }
            let block = reader.block(at / BLOCK).await?;
            let start = at % BLOCK;
            let stop = (end - (at - start)).min(block.len() as u64);
            let part = block.slice(start as usize..stop as usize);
            let next = at + part.len() as u64;
            Ok(Some((part, (next, reader))))
        })
    }
}

impl Reader {
    async fn block(&self, number: u64) -> Result<Bytes, SourceError> {
        let inner = &*self.shared.0;
        let mut ticket = None;
        let mut failures = None;
        loop {
            let arrived = inner.arrived.notified();
            tokio::pin!(arrived);
            // From here on no piece goes unnoticed.
            arrived.as_mut().enable();
            {
                let mut state = inner.state();
                state.clock += 1;
                let clock = state.clock;
                state.readers.insert(self.number, (number, Instant::now()));
                if let Some((block, used)) = state.blocks.get_mut(&number) {
                    *used = clock;
                    let block = block.clone();
                    state.front = number;
                    drop(state);
                    // It can go on reading ahead now.
                    inner.wanted.notify_one();
                    return Ok(block);
                }
                let before = *failures.get_or_insert(state.failures);
                if state.failures > before {
                    let failed = state.failed.clone();
                    return Err(failed.unwrap_or(SourceError::Unreachable));
                }
                if ticket.is_none() {
                    state.asked += 1;
                    let asked = state.asked;
                    state.waiting.insert(asked, number);
                    ticket = Some(Waiting(inner, asked));
                }
            }
            inner.wanted.notify_one();
            arrived.await;
        }
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn blocks(&self) -> u64 {
        self.total.div_ceil(BLOCK)
    }

    /// The piece to read next. The connection, if there is one, stands before
    /// a piece and has brought some. `None` while there is enough.
    fn next(&self, line: Option<(u64, u64)>) -> Option<u64> {
        let state = self.state();
        let missing = |number: &u64| !state.blocks.contains_key(number);
        // Whoever has waited longest comes first.
        let wanted = state.waiting.values().find(|one| missing(one));
        let Some((at, brought)) = line else {
            return wanted.copied();
        };
        let Some(wanted) = wanted else {
            let is_near = at <= state.front.saturating_add(AHEAD);
            return (at < self.blocks() && is_near).then_some(at);
        };
        // It comes by there anyway.
        if (at..=at + SKIP).contains(wanted) {
            return Some(at);
        }
        let along = at.saturating_sub(AHEAD)..=at + SKIP;
        let goes_on = brought < TURN
            && at < self.blocks()
            && state.readers.values().any(|(number, last)| {
                along.contains(number) && last.elapsed() < LATELY
            });
        Some(if goes_on { at } else { *wanted })
    }

    fn always_stays(&self, number: u64) -> bool {
        number < START || number + END >= self.blocks()
    }

    fn keep(&self, number: u64, block: Bytes) {
        let mut state = self.state();
        state.clock += 1;
        let clock = state.clock;
        if state.blocks.insert(number, (block, clock)).is_none() {
            ALL.fetch_add(1, Relaxed);
        }
        state.failed = None;
        let is_full = ALL.load(Relaxed) > TOGETHER;
        let most = if is_full { FEW } else { KEPT };
        loop {
            let others = state.blocks.iter();
            let others = others.filter(|(one, _)| !self.always_stays(**one));
            if others.clone().count() <= most {
                break;
            }
            // What somebody waits for has just come and is the newest.
            let oldest = others.min_by_key(|(_, (_, used))| *used);
            let Some(oldest) = oldest.map(|(one, _)| *one) else {
                break;
            };
            state.blocks.remove(&oldest);
            ALL.fetch_sub(1, Relaxed);
        }
        drop(state);
        self.arrived.notify_waiters();
    }

    fn fail(&self, error: SourceError) {
        let mut state = self.state();
        state.failed = Some(error);
        state.failures += 1;
        // They hear of it, and only somebody who asks anew is a reason to
        // bother the origin again.
        state.waiting.clear();
        drop(state);
        self.arrived.notify_waiters();
    }
}

/// The one that talks to the origin.
struct Fetcher {
    /// Whatever it waits for, it must not keep alive what nobody reads any
    /// more.
    inner: Weak<Inner>,
    wanted: Arc<Notify>,
    total: u64,
    open: Box<Open>,
    line: Option<Line>,
    /// What the origin calls this version of the file, once it is known.
    tag: Option<Option<String>>,
}

/// A connection to the origin, and the next piece that comes over it.
struct Line {
    body: BoxStream<'static, Result<Bytes, SourceError>>,
    at: u64,
    /// Pieces that came over it.
    brought: u64,
    rest: BytesMut,
}

impl Fetcher {
    async fn run(mut self) {
        let mut tries = 0;
        loop {
            let line = self.line.as_ref().map(|line| (line.at, line.brought));
            let next = self.inner.upgrade().map(|inner| inner.next(line));
            let Some(next) = next else { return };
            let Some(next) = next else {
                // A call that came since then is still there to be heard.
                let wanted = self.wanted.notified();
                if timeout(IDLE, wanted).await.is_err() {
                    self.line = None;
                }
                continue;
            };
            let fetched = self.fetch(next).await;
            let Some(inner) = self.inner.upgrade() else {
                return;
            };
            match fetched {
                Ok(block) => {
                    tries = 0;
                    inner.keep(next, block);
                }
                Err(error) => {
                    self.line = None;
                    tries += 1;
                    if error.passes() && tries < TRIES {
                        drop(inner);
                        sleep(Duration::from_millis(250) * tries).await;
                    } else {
                        tries = 0;
                        inner.fail(error);
                    }
                }
            }
        }
    }

    async fn fetch(&mut self, number: u64) -> Result<Bytes, SourceError> {
        if self.line.as_ref().is_none_or(|line| line.at != number) {
            // The origin must see the old one end first.
            self.line = None;
            self.line = Some(self.connect(number).await?);
        }
        let line = self.line.as_mut().ok_or(SourceError::Unreachable)?;
        let length = BLOCK.min(self.total - number * BLOCK);
        line.block(length as usize).await
    }

    async fn connect(&mut self, at: u64) -> Result<Line, SourceError> {
        let part = Part {
            from: at * BLOCK,
            to: None,
        };
        let opened = (self.open)(part).await?;
        // Pieces of two files would make neither.
        let known = self.tag.get_or_insert_with(|| opened.tag.clone());
        let is_other = opened.total.is_some_and(|total| total != self.total)
            || *known != opened.tag;
        if is_other {
            return Err(SourceError::Gone);
        }
        Ok(Line {
            body: opened.body,
            at,
            brought: 0,
            rest: BytesMut::new(),
        })
    }
}

impl Line {
    async fn block(&mut self, length: usize) -> Result<Bytes, SourceError> {
        while self.rest.len() < length {
            match self.body.next().await {
                Some(bytes) => self.rest.extend_from_slice(&bytes?),
                None => return Err(SourceError::Unreachable),
            }
        }
        self.at += 1;
        self.brought += 1;
        Ok(self.rest.split_to(length).freeze())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{FutureExt, TryStreamExt};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// An origin that allows one stream and counts what it is asked.
    #[derive(Clone, Default)]
    struct Origin {
        opened: Arc<Mutex<Vec<u64>>>,
        running: Arc<AtomicUsize>,
        most: Arc<AtomicUsize>,
        /// Streams that break after so many bytes.
        breaks: Arc<Mutex<Vec<usize>>>,
        refuses: Arc<Mutex<Option<SourceError>>>,
        /// Times it was asked, whatever it said.
        asked: Arc<AtomicUsize>,
    }

    struct Running(Arc<AtomicUsize>);

    impl Drop for Running {
        fn drop(&mut self) {
            self.0.fetch_sub(1, SeqCst);
        }
    }

    fn film(length: usize) -> Bytes {
        (0..length).map(|at| (at * 31 / 7 % 251) as u8).collect()
    }

    impl Origin {
        fn share(&self, film: &Bytes) -> Shared {
            let (origin, film) = (self.clone(), film.clone());
            Shared::new(film.len() as u64, move |part| {
                let (origin, film) = (origin.clone(), film.clone());
                async move { origin.open(&film, part) }.boxed()
            })
        }

        fn open(
            &self,
            film: &Bytes,
            part: Part,
        ) -> Result<Opened, SourceError> {
            self.asked.fetch_add(1, SeqCst);
            if let Some(error) = self.refuses.lock().unwrap().clone() {
                return Err(error);
            }
            self.opened.lock().unwrap().push(part.from);
            let running = self.running.fetch_add(1, SeqCst) + 1;
            self.most.fetch_max(running, SeqCst);
            let running = Running(self.running.clone());
            let breaks = self.breaks.lock().unwrap().pop();
            let rest = film.slice(part.from as usize..);
            let stop = breaks.unwrap_or(usize::MAX);
            let step = 100_000;
            let parts = stream::unfold((0, running), move |(at, running)| {
                let next = if at >= stop {
                    Some(Err(SourceError::Unreachable))
                } else if at < rest.len() {
                    let end = (at + step).min(rest.len()).min(stop);
                    Some(Ok(rest.slice(at..end)))
                } else {
                    None
                };
                async move {
                    // Lets the others have a turn, as a network would.
                    tokio::task::yield_now().await;
                    let next = next?;
                    let at = next
                        .as_ref()
                        .map_or(usize::MAX, |one: &Bytes| at + one.len());
                    Some((next, (at, running)))
                }
            });
            Ok(Opened {
                from: part.from,
                length: None,
                total: Some(film.len() as u64),
                seekable: true,
                tag: None,
                body: parts.boxed(),
            })
        }
    }

    async fn all(
        shared: &Shared,
        from: u64,
        end: u64,
    ) -> Result<Vec<u8>, SourceError> {
        let parts: Vec<Bytes> = shared.read(from, end).try_collect().await?;
        Ok(parts.concat())
    }

    const MIB: usize = BLOCK as usize;

    #[tokio::test]
    async fn two_who_read_together_take_one_stream() {
        let origin = Origin::default();
        let film = film(9 * MIB + 77);
        let shared = origin.share(&film);
        let end = film.len() as u64;
        let (one, two) =
            tokio::join!(all(&shared, 0, end), all(&shared, 500_000, end));
        assert!(one.unwrap() == film[..]);
        assert!(two.unwrap() == film[500_000..]);
        assert_eq!(*origin.opened.lock().unwrap(), [0]);
        assert_eq!(origin.most.load(SeqCst), 1);
    }

    #[tokio::test]
    async fn parts_come_from_anywhere_and_never_two_streams_at_once() {
        let origin = Origin::default();
        let film = film(60 * MIB + 5);
        let shared = origin.share(&film);
        for (from, end) in [
            (0, 10),
            (MIB - 3, MIB + 3),
            (50 * MIB, 50 * MIB + 9),
            (3 * MIB + 7, 4 * MIB),
            (film.len() - 5, film.len()),
            (film.len(), film.len()),
        ] {
            let got = all(&shared, from as u64, end as u64).await.unwrap();
            assert!(got == film[from..end], "{from}..{end}");
        }
        let past = all(&shared, 60 * MIB as u64, u64::MAX).await.unwrap();
        assert!(past == film[60 * MIB..], "it ends where the film does");
        assert_eq!(origin.most.load(SeqCst), 1);
    }

    #[tokio::test]
    async fn a_break_costs_nobody_a_byte() {
        let origin = Origin::default();
        origin.breaks.lock().unwrap().extend([2_300_000, 1_200_000]);
        let film = film(6 * MIB);
        let shared = origin.share(&film);
        let got = all(&shared, 0, film.len() as u64).await.unwrap();
        assert!(got == film[..]);
        let opened = origin.opened.lock().unwrap().clone();
        assert_eq!(opened, [0, BLOCK, 3 * BLOCK]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_origin_that_refuses_is_told_and_tried_again_later() {
        let origin = Origin::default();
        *origin.refuses.lock().unwrap() = Some(SourceError::Ended);
        let film = film(2 * MIB);
        let shared = origin.share(&film);
        let refused = all(&shared, 0, 10).await;
        assert_eq!(refused, Err(SourceError::Ended));
        sleep(IDLE * 3).await;
        assert_eq!(origin.asked.load(SeqCst), 1, "one refusal is enough");
        assert_eq!(shared.trouble(), Some(SourceError::Ended));
        *origin.refuses.lock().unwrap() = Some(SourceError::Unreachable);
        let silent = timeout(Duration::from_secs(60), all(&shared, 0, 10));
        assert_eq!(silent.await.unwrap(), Err(SourceError::Unreachable));
        *origin.refuses.lock().unwrap() = None;
        assert!(all(&shared, 0, 10).await.unwrap() == film[..10]);
        assert_eq!(shared.trouble(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn an_origin_gets_its_stream_back_when_nobody_reads() {
        let origin = Origin::default();
        let film = film(100 * MIB);
        let shared = origin.share(&film);
        all(&shared, 0, 10).await.unwrap();
        assert_eq!(origin.running.load(SeqCst), 1);
        sleep(IDLE * 3).await;
        assert_eq!(origin.running.load(SeqCst), 0, "a pause frees it");
        let ahead = shared.0.state().blocks.len() as u64;
        assert!(ahead <= AHEAD + 2, "it has read {ahead} pieces for nobody");
        assert!(all(&shared, 5, 9).await.unwrap() == film[5..9]);

        let far = 60 * BLOCK;
        all(&shared, far, far + 1).await.unwrap();
        assert_eq!(origin.running.load(SeqCst), 1);
        drop(shared);
        sleep(Duration::from_millis(1)).await;
        assert_eq!(origin.running.load(SeqCst), 0, "the end does at once");
    }

    #[tokio::test]
    async fn memory_stays_within_its_bounds() {
        let origin = Origin::default();
        let film = film((KEPT + 40) * MIB);
        let shared = origin.share(&film);
        let mut parts = std::pin::pin!(shared.read(0, film.len() as u64));
        let mut at = 0;
        while let Some(part) = parts.next().await {
            let part = part.unwrap();
            assert!(part == film[at..at + part.len()]);
            at += part.len();
            let kept = shared.0.state().blocks.len() as u64;
            assert!(kept <= KEPT as u64 + START + END);
        }
        assert_eq!(at, film.len());
        // Whoever jumps from here finds what a file says about itself.
        all(&shared, 0, 3 * BLOCK).await.unwrap();
        all(&shared, film.len() as u64 - 9 * BLOCK, u64::MAX)
            .await
            .unwrap();
        assert_eq!(*origin.opened.lock().unwrap(), [0]);
    }

    #[tokio::test]
    async fn two_who_read_far_apart_take_turns() {
        let origin = Origin::default();
        let far = KEPT + 20;
        let film = Bytes::from(vec![7; (far + 60) * MIB]);
        let shared = origin.share(&film);
        let from = |start: usize| {
            all(&shared, (start * MIB) as u64, ((start + 40) * MIB) as u64)
        };
        let (one, two) = tokio::join!(from(0), from(far));
        assert_eq!(one.unwrap().len(), 40 * MIB);
        assert_eq!(two.unwrap().len(), 40 * MIB);
        let opened = origin.opened.lock().unwrap().len();
        assert!(opened <= 8, "it went to and fro {opened} times");
        assert_eq!(origin.most.load(SeqCst), 1);
    }
}
