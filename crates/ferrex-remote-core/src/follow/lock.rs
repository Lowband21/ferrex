//! Keeps screens in step that can be heard together. What is left once a
//! screen has caught up with a party, up to 40 ms, is nothing to somebody at
//! home far away and an echo to somebody in the same room.
//!
//! All it may do is play up to a thousandth faster or slower, which is 1.7
//! cents of pitch, by resampling. It never jumps, mutes or waits, so there is
//! nothing to hear when it is wrong either.
use std::collections::VecDeque;

/// The most that the speed may differ by.
pub(super) const LIMIT_PPM: i32 = 1_000;
/// How often the error is judged.
const EVERY_US: u64 = 1_000_000;
/// The clock between a screen and its server wanders by about a millisecond.
/// One stray reading in five says nothing.
const JUDGED: usize = 5;
/// An error is on its way out in about this long.
const CLOSE_S: f64 = 12.0;
/// How much of that is put down to the crystals of the two devices, which
/// part for good. Learning it ends the need to touch the speed again.
const LEARN: f64 = 0.006;
/// A gap that is still being closed says nothing of them, and what is learned
/// from it would have to be forgotten again.
const LEARN_WITHIN_US: i64 = 4_000;
const MOST_LEARNED_PPM: f64 = 200.0;
/// A change smaller than this is not worth making.
const STEP_PPM: f64 = 50.0;

#[derive(Debug, Default)]
pub(super) struct Lock {
    due: u64,
    errors: VecDeque<i64>,
    learned: f64,
    pace: i32,
}

impl Lock {
    pub(super) fn due(&self, now: u64) -> bool {
        now >= self.due
    }

    /// An error in microseconds, positive when this screen is behind. Returns
    /// the speed to play at from now on, if that is another than before.
    pub(super) fn judge(&mut self, now: u64, error: i64) -> Option<i32> {
        self.due = now.saturating_add(EVERY_US);
        if self.errors.len() == JUDGED {
            self.errors.pop_front();
        }
        self.errors.push_back(error);
        if self.errors.len() * 2 <= JUDGED {
            return None;
        }
        let mut sorted: Vec<_> = self.errors.iter().copied().collect();
        sorted.sort_unstable();
        // A microsecond a second is one part in a million.
        let middle = sorted[sorted.len() / 2];
        let push = middle as f64 / CLOSE_S;
        let limit = f64::from(LIMIT_PPM);
        if middle.abs() < LEARN_WITHIN_US {
            self.learned = (self.learned + LEARN * push)
                .clamp(-MOST_LEARNED_PPM, MOST_LEARNED_PPM);
        }
        let wanted = (push + self.learned).clamp(-limit, limit);
        let now_at = f64::from(self.pace);
        if (wanted - now_at).abs() < STEP_PPM
            && (wanted.abs() < limit || now_at.abs() >= limit)
        {
            return None;
        }
        let pace = (wanted / 10.0).round() as i32 * 10;
        (pace != self.pace).then(|| {
            self.pace = pace;
            pace
        })
    }

    /// Back to normal speed, if it was another. What it learned about the
    /// devices stays true.
    pub(super) fn release(&mut self) -> Option<i32> {
        self.errors.clear();
        self.due = 0;
        (std::mem::take(&mut self.pace) != 0).then_some(0)
    }
}
