//! Where a stream is cut into pieces.
//!
//! The whole playlist is written before anything is converted, so every
//! rendition of a film, and every later run of FFmpeg, has to cut at the same
//! places.

use crate::keyframes::KeyframeIndex;
use serde::{Deserialize, Serialize};

/// Presentation times in milliseconds from the start of the film: the start
/// of every piece, and the end of the last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grid {
    edges: Vec<u64>,
}

/// Short enough to start and seek quickly, long enough that a film does not
/// take thousands of requests.
const PIECE_MS: u64 = 4_000;
/// A leftover shorter than this joins the piece before it.
const SHORTEST_MS: u64 = 1_000;

impl Grid {
    /// Pieces for a film of `duration_ms`. A copied picture can only be cut at
    /// its keyframes, and anywhere once it is over. Cutting a converted one at
    /// keyframes too lets a conversion start without decoding anything before
    /// the cut, but there, long stretches between them are divided.
    pub fn new(
        duration_ms: u64,
        keyframes: Option<&KeyframeIndex>,
        copied: bool,
    ) -> Self {
        let mut edges = vec![0];
        let mut last = 0;
        let mut cut = |time: u64, edges: &mut Vec<u64>| {
            edges.push(time);
            last = time;
        };
        let points = keyframes.map(KeyframeIndex::points).unwrap_or_default();
        let over = keyframes
            .filter(|_| copied)
            .map(|index| index.picture_end_ms(duration_ms))
            .filter(|over| over + SHORTEST_MS <= duration_ms);
        let stops = points
            .iter()
            .map(|point| point.time_ms)
            .filter(|time| time + SHORTEST_MS <= duration_ms)
            .chain(over)
            .chain([duration_ms]);
        let mut from = 0;
        for stop in stops {
            if !copied || over.is_some_and(|over| from >= over) {
                // Twice the usual length still counts as one piece.
                while stop.saturating_sub(from) >= 2 * PIECE_MS {
                    from += PIECE_MS;
                    cut(from, &mut edges);
                }
            }
            let last = stop == duration_ms || Some(stop) == over;
            if stop - from >= PIECE_MS || last && stop > from {
                from = stop;
                cut(from, &mut edges);
            }
        }
        if edges.len() == 1 {
            edges.push(duration_ms.max(1));
        }
        Self { edges }
    }

    /// Number of pieces.
    pub fn len(&self) -> usize {
        self.edges.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// When piece `n` starts, or when the film ends.
    pub fn start_ms(&self, n: usize) -> u64 {
        self.edges[n.min(self.edges.len() - 1)]
    }

    pub fn edges(&self) -> &[u64] {
        &self.edges
    }

    /// The piece that is on screen at `time_ms`.
    pub fn piece_at(&self, time_ms: u64) -> usize {
        let after = self.edges.partition_point(|edge| *edge <= time_ms);
        after.saturating_sub(1).min(self.len() - 1)
    }

    pub fn duration_ms(&self, n: usize) -> u64 {
        self.start_ms(n + 1) - self.start_ms(n)
    }

    pub fn longest_ms(&self) -> u64 {
        (0..self.len())
            .map(|n| self.duration_ms(n))
            .max()
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyframes::KeyPoint;

    fn index(times: &[u64]) -> KeyframeIndex {
        let points = times.iter().map(|time_ms| KeyPoint {
            time_ms: *time_ms,
            offset_kib: 0,
        });
        KeyframeIndex::new(points.collect()).unwrap()
    }

    #[test]
    fn a_copy_is_cut_at_the_first_keyframe_after_four_seconds() {
        let keyframes = index(&[0, 1000, 3000, 4100, 14_500, 15_600, 19_500]);
        let grid = Grid::new(20_000, Some(&keyframes), true);
        assert_eq!(grid.edges(), [0, 4100, 14_500, 20_000]);
        assert_eq!(grid.longest_ms(), 10_400);
    }

    #[test]
    fn a_copy_is_cut_anywhere_once_its_picture_is_over() {
        let keyframes = index(&[0, 4100, 9000, 13_500]);
        let grid = Grid::new(40_000, Some(&keyframes), true);
        let over = [19_400, 23_400, 27_400, 31_400, 35_400, 40_000];
        assert_eq!(grid.edges()[..4], [0, 4100, 9000, 13_500]);
        assert_eq!(grid.edges()[4..], over);
        assert_eq!(keyframes.longest_gap_ms(40_000), 5900);
        // A long last scene, or nothing to compare it with.
        let grid = Grid::new(25_000, Some(&keyframes), true);
        assert_eq!(grid.edges(), [0, 4100, 9000, 13_500, 25_000]);
        let one = index(&[0]);
        assert_eq!(Grid::new(40_000, Some(&one), true).edges(), [0, 40_000]);
        assert_eq!(one.longest_gap_ms(40_000), 40_000);
    }

    #[test]
    fn a_conversion_also_divides_long_stretches() {
        let keyframes = index(&[0, 4100, 21_000, 25_500]);
        let grid = Grid::new(30_000, Some(&keyframes), false);
        assert_eq!(
            grid.edges(),
            [0, 4100, 8100, 12_100, 16_100, 21_000, 25_500, 30_000]
        );
        let grid = Grid::new(10_500, None, false);
        assert_eq!(grid.edges(), [0, 4000, 10_500]);
    }

    #[test]
    fn every_moment_belongs_to_one_piece() {
        let grid = Grid::new(10_500, None, false);
        assert_eq!(grid.piece_at(0), 0);
        assert_eq!(grid.piece_at(3999), 0);
        assert_eq!(grid.piece_at(4000), 1);
        assert_eq!(grid.piece_at(99_999), 1);
        assert_eq!((grid.start_ms(1), grid.duration_ms(1)), (4000, 6500));
        // A clip shorter than a piece, or of unknown length, is one piece.
        assert_eq!(Grid::new(700, None, true).edges(), [0, 700]);
        assert_eq!(Grid::new(0, None, true).len(), 1);
    }
}
