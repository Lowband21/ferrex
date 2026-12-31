//! The two sides of the sound that is heard, as 64 bars each.
//!
//! The steps are those of the visualizer that this follows,
//! <https://github.com/Lowband21/bevy_audioviz>: a Hann window, an FFT, buckets
//! on a logarithmic scale, smoothing between them, a gate, and movement towards
//! each new reading. Two things differ. Both sides share one scale, so that a
//! quiet side looks quiet, and the movement follows time, not calls.
use std::time::Duration;

pub const SPECTRUM_BUCKETS: usize = 64;

const LOWEST: f32 = 20.;
const HIGHEST: f32 = 20_000.;
const SMOOTHING_PASSES: usize = 4;
const SMOOTHING_SIZE: usize = 4;
const GATE: f32 = 0.01;
/// The share of the way to a new reading, for each 60th of a second.
const APPROACH: f32 = 0.3;

type Buckets = [f32; SPECTRUM_BUCKETS];

/// Levels from 0 to 1, from low to high frequencies.
#[derive(Debug, Clone, PartialEq)]
pub struct StereoSpectrum {
    /// Another one means a seek, another recording or a new start. Nothing of
    /// an earlier epoch is in these levels.
    pub epoch: i64,
    /// The place in the recording that these levels are from.
    pub at: Duration,
    pub left: Buckets,
    pub right: Buckets,
}

/// Works on one session. Holds nothing but the last levels and its tables.
#[derive(Default)]
pub(crate) struct StereoAnalyzer {
    window: Vec<f32>,
    turns: Vec<(f32, f32)>,
    last: Option<(i64, [Buckets; 2])>,
}

impl StereoAnalyzer {
    /// `frames` are left and right, a power of two in number, around `at`.
    /// `elapsed` is the time since the last call.
    pub(crate) fn analyze(
        &mut self,
        epoch: i64,
        at: Duration,
        rate: u32,
        frames: &[[f32; 2]],
        elapsed: Duration,
    ) -> Option<StereoSpectrum> {
        if !frames.len().is_power_of_two() || frames.len() < 2 || rate == 0 {
            return None;
        }
        let mut now = self.buckets(rate, frames);
        for side in &mut now {
            for _ in 0..SMOOTHING_PASSES {
                *side = smooth(side);
            }
            gate(side);
        }
        let last = self
            .last
            .take()
            .filter(|(last, _)| *last == epoch)
            .map_or([[0.; SPECTRUM_BUCKETS]; 2], |(_, last)| last);
        let steps = elapsed.as_secs_f32().min(0.25) * 60.;
        let share = 1. - (1. - APPROACH).powf(steps);
        for (now, last) in now.iter_mut().zip(&last) {
            // A gated side is silent at once.
            if now.iter().any(|level| *level > 0.) {
                for (now, last) in now.iter_mut().zip(last) {
                    *now = last + (*now - last) * share;
                }
            }
        }
        self.last = Some((epoch, now));
        let most = now.iter().flatten().copied().fold(0., f32::max);
        if most > 0. {
            now.iter_mut().flatten().for_each(|level| *level /= most);
        }
        let [left, right] = now;
        Some(StereoSpectrum {
            epoch,
            at,
            left,
            right,
        })
    }

    fn buckets(&mut self, rate: u32, frames: &[[f32; 2]]) -> [Buckets; 2] {
        let count = frames.len();
        if self.window.len() != count {
            let turn =
                |i: usize| std::f32::consts::TAU * i as f32 / count as f32;
            self.window =
                (0..count).map(|i| 0.5 * (1. - turn(i).cos())).collect();
            self.turns = (0..count / 2)
                .map(|i| (turn(i).cos(), -turn(i).sin()))
                .collect();
        }
        // One transform does for both: left is the real part of its input and
        // right the imaginary one.
        let finite = |v: f32| if v.is_finite() { v } else { 0. };
        let mut data: Vec<(f32, f32)> = frames
            .iter()
            .zip(&self.window)
            .map(|([l, r], w)| (finite(*l) * w, finite(*r) * w))
            .collect();
        fft(&mut data, &self.turns);

        let scale = 0.5 / (count as f32).sqrt();
        let span = (HIGHEST / LOWEST).ln();
        let mut buckets = [[0.; SPECTRUM_BUCKETS]; 2];
        for bin in 1..=count / 2 {
            let frequency = bin as f32 * rate as f32 / count as f32;
            if frequency < LOWEST || frequency > HIGHEST {
                continue;
            }
            let place = (frequency / LOWEST).ln() / span;
            let bucket = (place * (SPECTRUM_BUCKETS - 1) as f32) as usize;
            let bucket = bucket.min(SPECTRUM_BUCKETS - 1);
            let (a, b) = data[bin];
            let (c, d) = data[count - bin];
            buckets[0][bucket] += (a + c).hypot(b - d) * scale;
            buckets[1][bucket] += (b + d).hypot(c - a) * scale;
        }
        buckets
    }
}

/// In place, for a power of two.
fn fft(data: &mut [(f32, f32)], turns: &[(f32, f32)]) {
    let count = data.len();
    let bits = count.trailing_zeros();
    for i in 0..count {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            data.swap(i, j);
        }
    }
    let mut half = 1;
    while half < count {
        let stride = count / (half * 2);
        for block in data.chunks_exact_mut(half * 2) {
            let (low, high) = block.split_at_mut(half);
            for (i, (a, b)) in low.iter_mut().zip(high).enumerate() {
                let (cos, sin) = turns[i * stride];
                let turned = (b.0 * cos - b.1 * sin, b.0 * sin + b.1 * cos);
                *b = (a.0 - turned.0, a.1 - turned.1);
                *a = (a.0 + turned.0, a.1 + turned.1);
            }
        }
        half *= 2;
    }
}

fn smooth(levels: &Buckets) -> Buckets {
    std::array::from_fn(|i| {
        let from = i.saturating_sub(SMOOTHING_SIZE);
        let to = (i + SMOOTHING_SIZE).min(SPECTRUM_BUCKETS - 1);
        let (sum, weights) = (from..=to).fold((0., 0.), |(sum, weights), j| {
            let far = i.abs_diff(j) as f32;
            let weight = (-far * far / (2. * SMOOTHING_SIZE as f32)).exp();
            (sum + levels[j] * weight, weights + weight)
        });
        sum / weights
    })
}

fn gate(levels: &mut Buckets) {
    if levels.iter().sum::<f32>() <= GATE {
        *levels = [0.; SPECTRUM_BUCKETS];
        return;
    }
    for (i, level) in levels.iter_mut().enumerate() {
        if *level < GATE * (i as f32 / SPECTRUM_BUCKETS as f32).sqrt() {
            *level = 0.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(16);

    fn tones(left: f32, right: f32) -> Vec<[f32; 2]> {
        (0..4096)
            .map(|i| {
                [left, right].map(|hz| {
                    let turn = i as f32 / 48_000. * std::f32::consts::TAU;
                    if hz > 0. { (turn * hz).sin() * 0.5 } else { 0. }
                })
            })
            .collect()
    }

    fn peak(levels: &Buckets) -> usize {
        (0..SPECTRUM_BUCKETS)
            .max_by(|a, b| levels[*a].total_cmp(&levels[*b]))
            .unwrap()
    }

    fn bucket(hz: f32) -> usize {
        ((hz / LOWEST).ln() / (HIGHEST / LOWEST).ln() * 63.) as usize
    }

    #[test]
    fn each_side_shows_its_own_tone() {
        let mut analyzer = StereoAnalyzer::default();
        let at = Duration::from_secs(3);
        let seen = analyzer
            .analyze(1, at, 48_000, &tones(440., 5000.), TICK)
            .unwrap();
        assert_eq!((seen.epoch, seen.at), (1, at));
        assert!(peak(&seen.left).abs_diff(bucket(440.)) <= 1);
        assert!(peak(&seen.right).abs_diff(bucket(5000.)) <= 1);
        assert!(seen.left[bucket(5000.)] < 0.01);
        assert!(seen.right[bucket(440.)] < 0.01);
        let most = seen.left.iter().chain(&seen.right).copied();
        assert_eq!(most.fold(0., f32::max), 1.);
    }

    #[test]
    fn silence_is_empty_and_never_undefined() {
        let mut analyzer = StereoAnalyzer::default();
        let mut see = |frames: &[[f32; 2]]| {
            analyzer
                .analyze(1, Duration::ZERO, 48_000, frames, TICK)
                .unwrap()
        };
        assert_eq!(see(&tones(0., 0.)).left, [0.; SPECTRUM_BUCKETS]);
        let one = see(&tones(440., 0.));
        assert_eq!(one.right, [0.; SPECTRUM_BUCKETS]);
        assert!(one.left.iter().all(|v| (0. ..=1.).contains(v)));
        let broken = see(&vec![[f32::NAN, f32::INFINITY]; 4096]);
        assert_eq!(broken.left, [0.; SPECTRUM_BUCKETS]);
    }

    #[test]
    fn a_new_epoch_starts_without_the_old_levels() {
        let mut analyzer = StereoAnalyzer::default();
        let mut see = |epoch, hz| {
            analyzer
                .analyze(epoch, Duration::ZERO, 48_000, &tones(hz, hz), TICK)
                .unwrap()
                .left
        };
        see(1, 200.);
        // The bars are still on their way from the old tone to the new.
        assert!(see(1, 8000.)[bucket(200.)] > 0.1);
        assert!(see(2, 8000.)[bucket(200.)] < 0.01);
    }

    #[test]
    fn unusable_windows_are_refused() {
        let mut analyzer = StereoAnalyzer::default();
        for (rate, count) in [(48_000, 0), (48_000, 1000), (0, 1024)] {
            let frames = vec![[0.; 2]; count];
            assert!(
                analyzer
                    .analyze(1, Duration::ZERO, rate, &frames, TICK)
                    .is_none()
            );
        }
    }
}
