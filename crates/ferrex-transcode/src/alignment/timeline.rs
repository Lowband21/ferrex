//! Find a local correspondence for each interval independently. This lets
//! whole scenes move between cuts. A single interval may not jump over a
//! deletion or silently absorb a scene added in the other cut.

use super::{
    Interval, Projection, Status,
    scan::{Film, Frame},
    signatures::{Picture, SOUND_MS},
};
use std::{collections::BTreeMap, ops::Range};

const STEP: u32 = 100;
const SEEDS: usize = 18;
const HITS: usize = 12;
const MIN_ANCHORS: usize = 4;
const MAX_POSTINGS: usize = 512;
const TOLERANCE: f64 = 75.0;

pub(super) struct Timeline {
    a: Film,
    b: Film,
    postings: Vec<(u32, u32)>,
}

#[derive(Clone, Copy)]
struct Hit {
    at: u32,
    cost: u32,
}

struct Anchor {
    at: u32,
    hits: Vec<Hit>,
}

#[derive(Clone, Copy)]
struct Line {
    offset: f64,
    rate: f64,
}

impl Line {
    fn at(self, at: u32) -> f64 {
        self.offset + self.rate * f64::from(at)
    }

    fn inverse(self) -> Self {
        Self {
            offset: -self.offset / self.rate,
            rate: 1.0 / self.rate,
        }
    }

    fn bounds(self, range: &Range<u32>, duration: u32) -> Option<Range<u32>> {
        let start = self.at(range.start);
        let end = self.at(range.end);
        if start < -40.0 || end > f64::from(duration) + 40.0 {
            return None;
        }
        let start = start.round() as u32;
        let end = (end.round() as u32).min(duration);
        (start < end).then_some(start..end)
    }

    /// Robust initial hypotheses come from pairs sampled far apart. Refit
    /// only the agreeing anchors, using at most one vote per source time.
    fn refine(self, anchors: &[Anchor], width: u32) -> Option<Self> {
        let mut pairs = Vec::with_capacity(anchors.len());
        for anchor in anchors {
            let predicted = self.at(anchor.at);
            let best = anchor
                .hits
                .iter()
                .filter_map(|hit| {
                    let miss = (predicted - f64::from(hit.at)).abs();
                    (miss <= TOLERANCE)
                        .then_some((miss as u32 + 3 * hit.cost, hit.at))
                })
                .min();
            if let Some((_, at)) = best {
                pairs.push((f64::from(anchor.at), f64::from(at)));
            }
        }
        if pairs.len() < MIN_ANCHORS
            || pairs.len() * 2 < anchors.len()
            || pairs.last()?.0 - pairs.first()?.0 < f64::from(width) * 0.5
        {
            return None;
        }
        let n = pairs.len() as f64;
        let x = pairs.iter().map(|p| p.0).sum::<f64>() / n;
        let y = pairs.iter().map(|p| p.1).sum::<f64>() / n;
        let variance = pairs.iter().map(|p| (p.0 - x).powi(2)).sum::<f64>();
        let covariance =
            pairs.iter().map(|p| (p.0 - x) * (p.1 - y)).sum::<f64>();
        let rate = covariance / variance;
        if !(0.94..=1.06).contains(&rate) {
            return None;
        }
        // Prefer the standard video clocks when they agree within a fraction
        // of a frame. Keep measured drift for other conversions.
        let rate = [
            1.0,
            1000. / 1001.,
            1001. / 1000.,
            24. / 25.,
            25. / 24.,
            24000. / 25025.,
            25025. / 24000.,
        ]
        .into_iter()
        .find(|r| (rate - r).abs() * f64::from(width) < 12.)
        .unwrap_or(rate);
        let mut offsets =
            pairs.iter().map(|(a, b)| b - a * rate).collect::<Vec<_>>();
        offsets.sort_unstable_by(f64::total_cmp);
        Some(Self {
            offset: offsets[offsets.len() / 2],
            rate,
        })
    }
}

fn nearest(frames: &[Frame], time: u32) -> &Frame {
    let i = frames.partition_point(|f| f.at < time);
    let before = &frames[i.saturating_sub(1)];
    let after = &frames[i.min(frames.len() - 1)];
    if before.at.abs_diff(time) < after.at.abs_diff(time) {
        before
    } else {
        after
    }
}

fn within<'a>(frames: &'a [Frame], range: &Range<u32>) -> &'a [Frame] {
    let start = frames.partition_point(|f| f.at < range.start);
    let end = frames.partition_point(|f| f.at < range.end);
    &frames[start..end]
}

fn acoustic(film: &Film, at: u32) -> Option<u32> {
    let i = at as usize / SOUND_MS;
    let start = film.sound.get(i)?.landmark()?;
    let end = film.sound.get(i + 200 / SOUND_MS)?.landmark()?;
    // Bands 0..4 belong to the visual keys. A sustained single tone or
    // silence can't locate an instant reliably.
    (start != end).then_some((4 << 14) | (start << 7) | end)
}

impl Timeline {
    pub(super) fn new(a: Film, b: Film) -> Self {
        let mut postings = Vec::new();
        let mut next = 0;
        let mut next_sound = 0;
        for (i, frame) in b.frames.iter().enumerate() {
            if frame.at >= next_sound {
                next_sound = (frame.at / 60 + 1) * 60;
                if let Some(key) = acoustic(&b, frame.at) {
                    postings.push((key, i as u32));
                }
            }
            if frame.at < next {
                continue;
            }
            next = (frame.at / STEP + 1) * STEP;
            for key in frame.picture.keys() {
                postings.push((key, i as u32));
            }
        }
        postings.sort_unstable();
        Self { a, b, postings }
    }

    /// Retrieve a short list by ordinal comparisons, then find the best
    /// native frame near each coarse hit. Ignore common keys such as fades.
    fn hits(&self, a: &Frame) -> Vec<Hit> {
        let mut positions = Vec::new();
        let sound = acoustic(&self.a, a.at);
        for key in a.picture.keys().into_iter().chain(sound) {
            let first = self.postings.partition_point(|x| x.0 < key);
            let end = self.postings.partition_point(|x| x.0 <= key);
            if end - first <= MAX_POSTINGS {
                positions.extend(self.postings[first..end].iter().map(|x| x.1));
            }
        }
        positions.sort_unstable();
        positions.dedup();
        let frames = &self.b.frames;
        let mut hits = Vec::new();
        for i in positions {
            let coarse = &frames[i as usize];
            if a.picture.distance(&coarse.picture) > 14 {
                continue;
            }
            let near = coarse.at.saturating_sub(STEP)..coarse.at + STEP;
            let best = within(frames, &near)
                .iter()
                .map(|f| (a.picture.distance(&f.picture), f.at))
                .min();
            if let Some((cost, at)) = best.filter(|h| h.0 <= 9) {
                hits.push(Hit { at, cost });
            }
        }
        hits.sort_unstable_by_key(|h| (h.cost, h.at));
        let mut best: Vec<Hit> = Vec::new();
        for hit in hits {
            if best.iter().all(|b| hit.at.abs_diff(b.at) > 160) {
                best.push(hit);
                if best.len() == HITS {
                    break;
                }
            }
        }
        best
    }

    pub(super) fn project(&self, interval: Interval) -> Projection {
        let range = interval.start_ms as u32..interval.end_ms as u32;
        let width = range.end - range.start;
        let source = within(&self.a.frames, &range);
        if width < 600 || source.len() < MIN_ANCHORS {
            return Projection::AMBIGUOUS;
        }
        let mut chosen = Vec::new();
        let mut varied: Vec<Picture> = Vec::new();
        for k in 0..SEEDS as u32 {
            let time = range.start + width * (2 * k + 1) / (2 * SEEDS as u32);
            let frame = nearest(source, time);
            if !frame.picture.textured()
                || chosen.last().is_some_and(|p: &&Frame| p.at == frame.at)
            {
                continue;
            }
            if varied.iter().all(|p| p.distance(&frame.picture) >= 3) {
                varied.push(frame.picture);
            }
            chosen.push(frame);
        }
        if varied.len() < 3 || chosen.len() < MIN_ANCHORS {
            return Projection::AMBIGUOUS;
        }
        let anchors = chosen
            .into_iter()
            .map(|frame| Anchor {
                at: frame.at,
                hits: self.hits(frame),
            })
            .collect::<Vec<_>>();
        let mut matches = Vec::new();
        for line in hypotheses(&anchors, &range) {
            let Some(target) = line.bounds(&range, self.b.duration_ms) else {
                continue;
            };
            let dest = within(&self.b.frames, &target);
            if let Some(cost) = check(source, dest, line, &range, &target) {
                matches.push((cost, target, line));
            }
        }
        matches.sort_unstable_by_key(|m| m.0);
        let Some((cost, target, line)) = matches.first() else {
            return Projection::GAP;
        };
        // A repeated sequence deserves an explicit choice. Adjacent fits of
        // the same occurrence within a few frames are not separate choices.
        if matches[1..].iter().any(|(other_cost, other, _)| {
            *other_cost <= cost + 100
                && (other.start.abs_diff(target.start) > 100
                    || other.end.abs_diff(target.end) > 100)
        }) {
            return Projection::AMBIGUOUS;
        }
        // A new voiceover during silence is evidence against the sound
        // match, even when all the original speech remains in place.
        let status = if hears(&self.a, &self.b, *line, &range, target)
            && hears(&self.b, &self.a, line.inverse(), target, &range)
        {
            Status::Matched
        } else {
            Status::VisualOnly
        };
        Projection {
            status,
            start_ms: Some(u64::from(target.start)),
            end_ms: Some(u64::from(target.end)),
        }
    }
}

fn hypotheses(anchors: &[Anchor], range: &Range<u32>) -> Vec<Line> {
    let width = range.end - range.start;
    let mut bins = BTreeMap::new();
    for (i, p) in anchors.iter().enumerate() {
        for q in &anchors[i + 1..] {
            if q.at - p.at < width / 3 {
                continue;
            }
            for a in &p.hits {
                for b in &q.hits {
                    let rate = (f64::from(b.at) - f64::from(a.at))
                        / f64::from(q.at - p.at);
                    if !(0.94..=1.06).contains(&rate) {
                        continue;
                    }
                    let line = Line {
                        offset: f64::from(a.at) - rate * f64::from(p.at),
                        rate,
                    };
                    let bin = |t| (line.at(t) / 60.).round() as i32;
                    let key = (bin(range.start), bin(range.end));
                    let entry = bins.entry(key).or_insert((0u32, line));
                    entry.0 += 20 - a.cost - b.cost;
                }
            }
        }
    }
    let mut votes = bins.into_values().collect::<Vec<_>>();
    votes.sort_by_key(|x| std::cmp::Reverse(x.0));
    let mut models: Vec<Line> = Vec::new();
    for (_, line) in votes.into_iter().take(32) {
        let Some(line) = line.refine(anchors, width) else {
            continue;
        };
        if models.iter().all(|other| {
            (other.at(range.start) - line.at(range.start)).abs() > 10.
                || (other.at(range.end) - line.at(range.end)).abs() > 10.
        }) {
            models.push(line);
        }
    }
    models
}

/// Check both directions at the native frame cadence. Checking only original
/// to alternate would miss a newly inserted shot between matching pictures.
fn check(
    a: &[Frame],
    b: &[Frame],
    line: Line,
    source: &Range<u32>,
    target: &Range<u32>,
) -> Option<u32> {
    let cost = |a: &[Frame], b: &[Frame], line: Line, span: &Range<u32>| {
        if a.first()?.at - span.start > 100 || span.end - a.last()?.at > 100 {
            return None;
        }
        let mut total = 0u64;
        let mut previous = span.start;
        let mut j = 0;
        for frame in a {
            if frame.at - previous > 150 {
                return None;
            }
            previous = frame.at;
            let predicted = line.at(frame.at);
            while j + 1 < b.len() && f64::from(b[j + 1].at) <= predicted {
                j += 1;
            }
            let best = b[j..]
                .iter()
                .take(2)
                .filter_map(|other| {
                    let miss = (f64::from(other.at) - predicted).abs();
                    if miss > 60. {
                        return None;
                    }
                    let difference = frame.picture.distance(&other.picture);
                    (difference <= 17).then_some(difference * 100 + miss as u32)
                })
                .min()?;
            total += u64::from(best);
        }
        let mean = (total / a.len() as u64) as u32;
        (mean <= 600).then_some(mean)
    };
    Some(cost(a, b, line, source)? + cost(b, a, line.inverse(), target)?)
}

/// Require the soundtrack to agree across the interval. Matching a single
/// loud effect is not enough. A dub or missing track leaves a visual proposal
/// that the author can distinguish from a match backed by both modalities.
fn hears(
    a: &Film,
    b: &Film,
    line: Line,
    span: &Range<u32>,
    target: &Range<u32>,
) -> bool {
    if a.sound.is_empty() || b.sound.is_empty() {
        return false;
    }
    let start = (span.start as usize).div_ceil(SOUND_MS);
    let wanted = span.end as usize / SOUND_MS;
    let end = wanted.min(a.sound.len());
    let from = (target.start as usize).div_ceil(SOUND_MS);
    let until = (target.end as usize / SOUND_MS).min(b.sound.len());
    if start >= end {
        return false;
    }
    let mut heard = 0;
    let mut agree = 0;
    let mut missed = 0;
    for i in start..end {
        let original = a.sound[i];
        if !original.audible() {
            continue;
        }
        heard += 1;
        let t = line.at((i * SOUND_MS) as u32) / SOUND_MS as f64;
        let j = t.round() as usize;
        let nearby = j.saturating_sub(1).max(from)..(j + 2).min(until);
        if b.sound.get(nearby).is_some_and(|parts| {
            parts
                .iter()
                .any(|s| s.audible() && s.distance(&original) <= 45)
        }) {
            agree += 1;
            missed = 0;
        } else {
            missed += 1;
            if missed > 25 {
                return false;
            }
        }
    }
    heard >= 20 && heard * 5 >= wanted - start && agree * 4 >= heard * 3
}
