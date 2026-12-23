//! Whether the connection carries a film, told by how the film loads.
//!
//! The original plays first, on every connection. It is too much for one when
//! playback waits although more keeps coming. How fast it came then goes to
//! the server, which makes less of the film. From then on a few megabytes of
//! the original, loaded now and then, show whether the connection has
//! recovered. They also show whether it is to blame at all, where a player does
//! not say whether anything comes, and where the server may be too slow for
//! what it makes.

use std::collections::VecDeque;

/// What a player says about its loading.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FilmLoading {
    /// Playback should go on, but the player waits for more.
    pub waiting: bool,
    pub position_ms: u64,
    /// How far the film is loaded. Absent where the player does not say.
    pub loaded_ms: Option<u64>,
    /// Bytes that have come so far, where the app can count them.
    pub received: Option<u64>,
    /// How fast the viewer has it play, in percent. Absent while the app does
    /// not say, which changes nothing.
    pub pace: Option<u32>,
}

/// What to do about the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilmAdvice {
    GoOn,
    /// Send another request. What plays goes on until the answer is there.
    Ask,
    /// Load so many bytes of the original, for no longer than this, and say
    /// how that went.
    Measure {
        bytes: u64,
        within_ms: u64,
    },
}

/// What the connection has to carry, in bits per second.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Load {
    pub now: Option<u64>,
    /// The same where the connection does not matter.
    pub most: Option<u64>,
    /// No more than this, if the viewer said so.
    pub limit: Option<u64>,
    /// The server makes what plays while it plays.
    pub made: bool,
    /// The player moves between qualities by itself.
    pub adapts: bool,
}

impl Load {
    /// The same for a film that plays at another speed, in percent.
    pub(super) fn at(self, pace: u32) -> Self {
        let times = |rate: u64| rate * u64::from(pace) / 100;
        Self {
            now: self.now.map(times),
            most: self.most.map(times),
            limit: self.limit.map(times),
            ..self
        }
    }

    /// What it may come to on a better connection.
    fn most(self) -> Option<u64> {
        let most = self.most?;
        Some(self.limit.map_or(most, |limit| most.min(limit)))
    }

    /// Playback waits this long before anything is to blame.
    fn proof_ms(self) -> u64 {
        if self.made { MADE_PROOF_MS } else { PROOF_MS }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Connection {
    /// Bits per second, once they proved too few.
    pub speed: Option<u64>,
    /// They did since the server last answered.
    pub fell_short: bool,
    /// The last that was found out about it, be it enough or not, and when.
    seen: Option<(u64, u64)>,
    /// The last seconds of waiting.
    waits: VecDeque<Mark>,
    last: Option<Mark>,
    /// What a measurement under way is for, and where it began.
    measuring: Option<(Question, Mark)>,
    /// When the server could not make less of the film.
    exhausted_at: Option<u64>,
    recovered_at: Option<u64>,
    recovery: Pause,
    blame: Pause,
}

#[derive(Debug, Clone, Copy)]
struct Mark {
    at: u64,
    loading: FilmLoading,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    /// Whether the connection has recovered.
    Recovered,
    /// Whether it is why playback waits.
    ToBlame,
}

/// Until something is worth another try: longer each time that it was in vain.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Pause {
    until: u64,
    length: u64,
}

impl Pause {
    pub(super) fn is_over(&self, now: u64) -> bool {
        now >= self.until
    }

    pub(super) fn begin(&mut self, now: u64, first: u64) {
        self.length = (self.length * 2).clamp(first, LONGEST_PAUSE_MS);
        self.until = now + self.length;
    }
}

const PROOF_MS: u64 = 3_000;
/// The server has to begin with what it makes, and by then a connection that
/// carries it has brought enough to play.
const MADE_PROOF_MS: u64 = 6_000;
/// The same when what comes is not steady, but in large pieces.
const LONG_PROOF_MS: u64 = 10_000;
/// Between two looks further apart the app did not run.
const GAP_MS: u64 = 5_000;

/// The connection is measured this long after it was too slow, or not to blame.
const PAUSE_MS: u64 = 20_000;
const LONGEST_PAUSE_MS: u64 = 320_000;
/// This much is loaded ahead before anything else may use the connection.
const RESERVE_MS: u64 = 10_000;
/// A connection that recovered for so long starts anew.
const STEADY_MS: u64 = 300_000;
/// Whatever the app does is over by then, even if it said nothing.
pub(super) const PATIENCE_MS: u64 = 60_000;
/// What was found out about a connection holds for this long.
pub(super) const REMEMBER_MS: u64 = 600_000;

/// A measurement takes no longer, and no more data, whatever the film needs.
const MEASURE_MS: u64 = 2_500;
const MEASURE_BYTES: [u64; 2] = [2 << 20, 8 << 20];

impl Connection {
    /// To be called about once a second while a film should play. Whether the
    /// connection falls short shows in [`Self::speed`]. Returns what to load of
    /// the original where that tells more.
    pub(super) fn look(
        &mut self,
        now: u64,
        loading: FilmLoading,
        load: Load,
    ) -> Option<FilmAdvice> {
        let mark = Mark { at: now, loading };
        self.last = Some(mark);
        let slow = self.too_slow(mark, load);
        let lately = |at: Option<u64>, ms| at.is_some_and(|at| now < at + ms);
        let measuring = self.measuring.map(|(_, since)| since.at);
        if lately(measuring, PATIENCE_MS) {
            return None;
        }
        if !load.adapts && !lately(self.exhausted_at, STEADY_MS) {
            let waits = slow.is_some() || self.waits_in_silence(load);
            match (slow, load.now) {
                (Some(speed), _) if !load.made => {
                    self.was_too_slow(now, speed);
                    return None;
                }
                (_, Some(needed)) if waits && self.blame.is_over(now) => {
                    return Some(self.measure(Question::ToBlame, needed, mark));
                }
                _ => {}
            }
        }
        let before = self.speed?;
        if load.limit.is_some_and(|limit| is_ample(before, limit)) {
            // More of it would change nothing.
            return None;
        }
        let most = load.most()?;
        let reserve = loading
            .loaded_ms
            .is_none_or(|loaded| loaded >= loading.position_ms + RESERVE_MS);
        if loading.waiting || !reserve || !self.recovery.is_over(now) {
            return None;
        }
        self.recovery.begin(now, PAUSE_MS);
        Some(self.measure(Question::Recovered, most, mark))
    }

    /// Loads enough to tell whether the connection carries `rate`.
    fn measure(
        &mut self,
        question: Question,
        rate: u64,
        since: Mark,
    ) -> FilmAdvice {
        self.measuring = Some((question, since));
        let [least, most] = MEASURE_BYTES;
        let bytes = rate / 8 * MEASURE_MS / 1000 / 2 * 3;
        FilmAdvice::Measure {
            bytes: bytes.clamp(least, most),
            within_ms: MEASURE_MS,
        }
    }

    fn was_too_slow(&mut self, now: u64, speed: u64) {
        if self.recovered_at.is_none_or(|at| now >= at + STEADY_MS) {
            self.recovery = Pause::default();
        }
        self.speed = Some(speed);
        self.seen = Some((speed, now));
        self.fell_short = true;
        self.recovery.begin(now, PAUSE_MS);
    }

    /// How fast the film comes while it waits, if that is too slow.
    fn too_slow(&mut self, last: Mark, load: Load) -> Option<u64> {
        let Mark { at: now, loading } = last;
        let goes_on = |mark: &Mark| {
            // Otherwise it moved on, or the viewer jumped.
            mark.loading.position_ms == loading.position_ms
                && now.saturating_sub(mark.at) <= GAP_MS
        };
        if !loading.waiting || !self.waits.back().is_some_and(goes_on) {
            self.waits.clear();
        }
        if !loading.waiting {
            return None;
        }
        self.waits.push_back(last);
        if self.waits.len() > 32 {
            self.waits.pop_front();
        }
        let needed = load.now?;
        let comes = |from: &Mark, to: &Mark| speed(from, to, needed) > Some(0);
        // A server that takes its time to answer is not slow. When something
        // comes at last, only what follows it shows how fast that is.
        let mut pairs = self.waits.iter().zip(self.waits.iter().skip(1));
        let begun = pairs.position(|(from, to)| comes(from, to))? + 1;
        let before = |ms: u64| {
            let mut marks = self.waits.iter().skip(begun).rev();
            marks.find(|mark| mark.at + ms <= now)
        };
        // Neither is a connection that broke off: something has to come all the
        // time.
        let steady = || {
            let proof = load.proof_ms();
            let from = before(proof)?;
            let between = [before(proof / 3 * 2)?, before(proof / 3)?];
            let marks = [from, between[0], between[1], &last];
            let steady = marks.windows(2).all(|pair| comes(pair[0], pair[1]));
            speed(from, &last, needed).filter(|_| steady)
        };
        let overall = || {
            before(LONG_PROOF_MS)?;
            let lately = comes(before(LONG_PROOF_MS / 2)?, &last);
            speed(&self.waits[begun], &last, needed).filter(|_| lately)
        };
        let speed = steady().or_else(overall)?;
        is_short(speed, needed).then_some(speed)
    }

    /// Whether playback waits, and as far as its player says for nothing. That
    /// is all some know before a film is open, or in the middle of a picture.
    fn waits_in_silence(&self, load: Load) -> bool {
        let Some(last) = self.waits.back() else {
            return false;
        };
        let mut marks = self.waits.iter().rev();
        let from = marks.find(|mark| mark.at + load.proof_ms() <= last.at);
        from.is_some_and(|from| speed(from, last, 1000).unwrap_or(0) == 0)
    }

    /// So many bytes of the original took `ms`.
    pub(super) fn measured(
        &mut self,
        now: u64,
        bytes: u64,
        ms: u64,
        load: Load,
    ) {
        let Some((question, from)) = self.measuring.take() else {
            return;
        };
        let own = bytes * 8 * 1000 / ms.max(1);
        // What plays was loading too, and shared the connection.
        let share = match question {
            Question::ToBlame => own,
            Question::Recovered => {
                let last = self.last.filter(|last| last.at >= from.at + 1000);
                let needed = load.now.unwrap_or(0);
                let share = last.and_then(|last| speed(&from, &last, needed));
                share.unwrap_or(0).min(own)
            }
        };
        let speed = own + share;
        if speed > 0 {
            self.seen = Some((speed, now));
        }
        match (question, self.speed, load.most()) {
            (Question::ToBlame, ..) => {
                let needed = load.now.unwrap_or(0);
                if speed > 0 && is_short(speed, needed) {
                    self.was_too_slow(now, speed);
                } else {
                    self.blame.begin(now, PAUSE_MS);
                }
            }
            (_, Some(_), Some(most)) if is_ample(speed, most) => {
                self.speed = None;
                self.recovered_at = Some(now);
                // This time was not in vain.
                self.recovery.length /= 2;
            }
            // Another quality is worth an interruption only if it is better.
            (_, Some(before), _) if !load.adapts && speed / 3 * 2 >= before => {
                self.speed = Some(speed);
            }
            _ => {}
        }
    }

    /// What it carried when anyone last knew.
    pub(super) fn seen(&self, now: u64) -> Option<u64> {
        let (speed, at) = self.seen?;
        (now < at + REMEMBER_MS).then_some(speed)
    }

    /// What is worth knowing for another film.
    pub(super) fn kept(&self) -> Self {
        Self {
            speed: self.speed,
            seen: self.seen,
            recovered_at: self.recovered_at,
            recovery: self.recovery,
            ..Self::default()
        }
    }

    /// The server has answered. `same` when nothing changes.
    pub(super) fn answered(&mut self, now: u64, same: bool) {
        self.waits.clear();
        self.measuring = None;
        let in_vain = std::mem::take(&mut self.fell_short) && same;
        self.exhausted_at = in_vain.then_some(now);
    }
}

/// Whether playback stops now and then with so much of what it needs.
fn is_short(speed: u64, needed: u64) -> bool {
    speed < needed / 10 * 11
}

/// Whether so much is enough for more than a while. Not much more: 100 Mb/s are
/// all that many televisions can take, whatever the film needs.
pub(super) fn is_ample(speed: u64, needed: u64) -> bool {
    speed >= needed / 5 * 6
}

/// Bits per second that came between two marks. A player that counts seconds
/// instead of bytes gets `needed` bits with each.
fn speed(from: &Mark, to: &Mark, needed: u64) -> Option<u64> {
    let bits = match (from.loading.received, to.loading.received) {
        (Some(before), Some(after)) => after.saturating_sub(before) * 8,
        _ => {
            let (before, after) =
                (from.loading.loaded_ms?, to.loading.loaded_ms?);
            needed / 1000 * after.saturating_sub(before)
        }
    };
    Some(bits * 1000 / (to.at - from.at).max(1))
}
