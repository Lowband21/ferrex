//! Where a video can be entered.
//!
//! A copied stream can only be cut at keyframes, so the whole playlist is
//! known as soon as these are. Matroska and MP4 files list them; reading that
//! list takes a few hundred kilobytes even for a 70 GB film.

/// One place where decoding can start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyPoint {
    /// Presentation time in milliseconds.
    pub time_ms: u64,
    /// Position in the file in KiB: enough to tell how many bytes lie between
    /// two points, not to find one.
    pub offset_kib: u64,
}

/// Keyframes in presentation order, at most one a second. Files made of
/// nothing but keyframes would otherwise take megabytes to describe.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyframeIndex {
    points: Vec<KeyPoint>,
}

const SPACING_MS: u64 = 1000;
const ENCODING: u8 = 1;
/// A day of video with a keyframe every second.
const MAX_POINTS: usize = 86_400;

impl KeyframeIndex {
    /// `None` when there is nothing to seek to.
    pub fn new(mut points: Vec<KeyPoint>) -> Option<Self> {
        points.sort_by_key(|point| point.time_ms);
        let mut next = 0;
        points.retain(|point| {
            let keep = point.time_ms >= next;
            if keep {
                next = point.time_ms + SPACING_MS;
            }
            keep
        });
        (!points.is_empty() && points.len() <= MAX_POINTS)
            .then_some(Self { points })
    }

    pub fn points(&self) -> &[KeyPoint] {
        &self.points
    }

    /// The last one that is no later than `time_ms`.
    pub fn last_before(&self, time_ms: u64) -> Option<u64> {
        let after = self.points.partition_point(|one| one.time_ms <= time_ms);
        Some(self.points[..after].last()?.time_ms)
    }

    /// The longest stretch that cannot be entered, in a film of `end_ms`.
    pub fn longest_gap_ms(&self, end_ms: u64) -> u64 {
        let rest = self.picture_end_ms(end_ms).saturating_sub(self.last_ms());
        self.longest_stretch_ms().unwrap_or(0).max(rest)
    }

    /// When the picture is over at the latest, in a film of `end_ms`. Where
    /// far more follows the last keyframe than lies between any two, only the
    /// sound goes on.
    pub fn picture_end_ms(&self, end_ms: u64) -> u64 {
        let last = self.last_ms();
        match self.longest_stretch_ms() {
            // Keyframes less than a second after this one are not listed.
            Some(longest) if end_ms > last + 2 * (longest + SPACING_MS) => {
                last + longest + SPACING_MS
            }
            _ => end_ms,
        }
    }

    pub fn last_ms(&self) -> u64 {
        self.points.last().map_or(0, |point| point.time_ms)
    }

    /// Between two keyframes.
    fn longest_stretch_ms(&self) -> Option<u64> {
        let pairs = self.points.windows(2);
        pairs.map(|pair| pair[1].time_ms - pair[0].time_ms).max()
    }

    /// The same places counted from `start_ms` on the file's own clock.
    pub fn moved_back(&self, start_ms: u64) -> Self {
        let points = self.points.iter().map(|point| KeyPoint {
            time_ms: point.time_ms.saturating_sub(start_ms),
            ..*point
        });
        Self {
            points: points.collect(),
        }
    }

    /// The most bits per second the file needs between two of `edges_ms`.
    pub fn peak_rate(&self, edges_ms: &[u64]) -> u64 {
        let place = |edge: &u64| {
            let at = self.points.partition_point(|point| point.time_ms < *edge);
            self.points.get(at).map(|point| (*edge, point.offset_kib))
        };
        let places = edges_ms.iter().filter_map(place).collect::<Vec<_>>();
        places
            .windows(2)
            .map(|pair| {
                let kib = pair[1].1.saturating_sub(pair[0].1);
                kib * 1024 * 8 * 1000 / (pair[1].0 - pair[0].0).max(1)
            })
            .max()
            .unwrap_or(0)
    }

    /// Differences between neighbours, seven bits to a byte: about four bytes
    /// for each keyframe.
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(8 + self.points.len() * 5);
        bytes.push(ENCODING);
        write_number(&mut bytes, self.points.len() as u64);
        let (mut time, mut offset) = (0, 0);
        for point in &self.points {
            write_number(&mut bytes, point.time_ms - time);
            // Positions go backwards in files that were not written in order.
            let step = point.offset_kib.wrapping_sub(offset) as i64;
            write_number(&mut bytes, ((step << 1) ^ (step >> 63)) as u64);
            (time, offset) = (point.time_ms, point.offset_kib);
        }
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (&version, mut rest) = bytes.split_first()?;
        if version != ENCODING {
            return None;
        }
        let count = usize::try_from(read_number(&mut rest)?).ok()?;
        if count == 0 || count > MAX_POINTS {
            return None;
        }
        let mut points = Vec::with_capacity(count);
        let (mut time, mut offset) = (0u64, 0u64);
        for _ in 0..count {
            time = time.checked_add(read_number(&mut rest)?)?;
            let step = read_number(&mut rest)?;
            let step = (step >> 1) as i64 ^ -((step & 1) as i64);
            offset = offset.checked_add_signed(step)?;
            points.push(KeyPoint {
                time_ms: time,
                offset_kib: offset,
            });
        }
        rest.is_empty().then_some(Self { points })
    }
}

fn write_number(bytes: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        bytes.push(value as u8 | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
}

fn read_number(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(points: &[(u64, u64)]) -> KeyframeIndex {
        KeyframeIndex::new(
            points
                .iter()
                .map(|&(time_ms, offset_kib)| KeyPoint {
                    time_ms,
                    offset_kib,
                })
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn stored_form_is_small_and_exact() {
        let film: Vec<_> = (0..1800)
            .map(|n| (n * 4004 + n % 3, 40 + n * 38_000))
            .collect();
        let film = index(&film);
        let bytes = film.encode();
        assert!(bytes.len() < 1800 * 6, "{} bytes", bytes.len());
        assert_eq!(KeyframeIndex::decode(&bytes), Some(film));
    }

    #[test]
    fn unordered_files_and_damaged_rows_are_handled() {
        let mixed = index(&[(5000, 90), (0, 700), (12_000, 10)]);
        assert_eq!(
            mixed.points().iter().map(|p| p.time_ms).collect::<Vec<_>>(),
            [0, 5000, 12_000]
        );
        let bytes = mixed.encode();
        assert_eq!(KeyframeIndex::decode(&bytes), Some(mixed));
        assert_eq!(KeyframeIndex::decode(&bytes[..bytes.len() - 1]), None);
        assert_eq!(KeyframeIndex::decode(&[]), None);
        assert_eq!(KeyframeIndex::decode(&[9, 1, 0, 0]), None);
        assert_eq!(KeyframeIndex::decode(&[1, 0xff, 0xff, 0xff, 0x7f]), None);
    }

    #[test]
    fn all_keyframe_files_are_thinned() {
        let frames: Vec<_> = (0..240).map(|n| (n * 42, n)).collect();
        let thinned = index(&frames);
        assert_eq!(thinned.points().len(), 10);
        assert!(
            thinned
                .points()
                .windows(2)
                .all(|pair| pair[1].time_ms - pair[0].time_ms >= 1000)
        );
    }

    #[test]
    fn longest_gap_includes_the_end_of_the_film() {
        let points = index(&[(0, 0), (4000, 1), (9000, 2)]);
        assert_eq!(points.longest_gap_ms(12_000), 5000);
        assert_eq!(points.longest_gap_ms(16_000), 7000);
        // The picture is over long before that.
        assert_eq!(points.longest_gap_ms(30_000), 6000);
    }
}
