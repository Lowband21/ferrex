//! Private dialogue extraction is stricter than drawing a subtitle during
//! playback. Never borrow words from an overlapping or untimed packet, or
//! synthesize its end. Bound the work before accumulating any one track.

use super::{Form, Inside, Line, Packet, Timed, matroska};
use crate::read_at::{ReadAt, exact};
use std::{cell::Cell, fs::File, io, ops::Range};

const TEXT_BYTES: usize = 4 << 20;
const LINES: usize = 16_000;
const PACKET_BYTES: usize = 16 << 10;
const NS_PER_MS: u64 = 1_000_000;

/// Compare on the source clock, including a fractional or negative start.
/// Round the beginning of a cue down and its end up, so no rounding can
/// bring a crossing cue inside a span. A pre-origin start is never clamped.
struct Coverage {
    origin_ns: i64,
    spans: Vec<(u64, u64)>,
}

impl Coverage {
    fn new(start: f64, spans: &[Range<u64>]) -> Self {
        let mut spans = spans
            .iter()
            .map(|span| (span.start, span.end))
            .collect::<Vec<_>>();
        spans.sort_unstable();
        let mut last = 0;
        for (_, end) in &mut spans {
            last = last.max(*end);
            *end = last;
        }
        Self {
            origin_ns: (start * 1_000_000_000.0).round() as i64,
            spans,
        }
    }

    // Furthest end of a single interval beginning at or before this time.
    fn through(&self, ms: u64) -> u64 {
        let n = self.spans.partition_point(|&(start, _)| start <= ms);
        if n == 0 { 0 } else { self.spans[n - 1].1 }
    }

    fn contains(&self, time_ns: u64, duration_ns: u64) -> Option<(u64, u64)> {
        let start = time_ns.checked_add_signed(-self.origin_ns)?;
        let end = start.checked_add(duration_ns)?.div_ceil(NS_PER_MS);
        let start = start / NS_PER_MS;
        (duration_ns > 0 && end <= self.through(start)).then_some((start, end))
    }

    fn overlaps(&self, start_ns: u64, end_ns: u64) -> bool {
        if start_ns >= end_ns {
            return false;
        }
        let first = start_ns.saturating_add_signed(-self.origin_ns) / NS_PER_MS;
        let last =
            (end_ns - 1).saturating_add_signed(-self.origin_ns) / NS_PER_MS;
        self.through(last) > first
    }
}

/// Even with no subtitle index, do not walk an unbounded number of blocks.
pub(super) struct Limited<'a> {
    file: &'a File,
    remaining: Cell<usize>,
}

impl<'a> Limited<'a> {
    pub(super) fn new(file: &'a File, bytes: usize) -> Self {
        Self {
            file,
            remaining: Cell::new(bytes),
        }
    }
}

impl ReadAt for Limited<'_> {
    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
        // Charge a minimum cost even for an empty read or a short header.
        let left = self
            .remaining
            .get()
            .checked_sub(buffer.len().max(32))
            .ok_or(io::ErrorKind::FileTooLarge)?;
        self.remaining.set(left);
        self.file.read_at(offset, buffer)
    }
}

#[derive(Default)]
struct Track {
    bytes: usize,
    read: usize,
    packets: Vec<Timed>,
}

impl Track {
    fn charge(&mut self, size: usize) -> io::Result<()> {
        if size > PACKET_BYTES
            || size > TEXT_BYTES - self.bytes
            || self.read >= LINES
        {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes += size;
        self.read += 1;
        Ok(())
    }

    fn include(
        &mut self,
        coverage: &Coverage,
        packet: Packet,
    ) -> io::Result<()> {
        self.charge(packet.data.len().saturating_add(packet.beside.len()))?;
        if let Some(duration) = packet.duration_ns
            && let Some((start_ms, end_ms)) =
                coverage.contains(packet.time_ns, duration)
        {
            self.packets.push(Timed {
                start_ms,
                end_ms,
                data: packet.data,
                beside: packet.beside,
            });
        }
        Ok(())
    }
}

impl Inside {
    /// One embedded track. All times are relative to the beginning of the
    /// file. Preserve each input boundary, even when two spans touch.
    pub(crate) fn complete(
        file: File,
        container: &str,
        start: f64,
        index: u32,
        spans: &[Range<u64>],
    ) -> io::Result<Vec<Line>> {
        Self::from_file(file, container, start, Some(index))?
            .contained(index, start, spans)
    }

    pub(super) fn contained(
        &self,
        index: u32,
        start: f64,
        spans: &[Range<u64>],
    ) -> io::Result<Vec<Line>> {
        if self.settings(index).len() > 128 << 10 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let kind = self.kind(index)?;
        let mut track = Track::default();
        let source = Limited::new(&self.file, 32 << 20);
        let coverage = Coverage::new(start, spans);
        match &self.form {
            Form::Mp4(tracks) => {
                for sample in tracks
                    .iter()
                    .filter(|(id, _)| *id == index)
                    .flat_map(|(_, samples)| samples)
                {
                    let (first, end) = (sample.start_ms, sample.end_ms);
                    if sample.size <= 2 || end <= first {
                        continue;
                    }
                    let Some((start_ms, end_ms)) = coverage.contains(
                        first.saturating_mul(NS_PER_MS),
                        (end - first).saturating_mul(NS_PER_MS),
                    ) else {
                        continue;
                    };
                    track.charge(sample.size as usize)?;
                    track.packets.push(Timed {
                        start_ms,
                        end_ms,
                        data: exact(
                            &source,
                            sample.offset,
                            sample.size as usize,
                        )?,
                        beside: Vec::new(),
                    });
                }
            }
            Form::Matroska {
                film,
                entries,
                places,
            } => {
                let words =
                    film.stream(index).ok_or(io::ErrorKind::InvalidData)?;
                let wanted = |time| coverage.contains(time, 1).is_some();
                if let Some(own) = entries
                    .get(&words.number)
                    .filter(|own| own.iter().all(|e| e.relative.is_some()))
                {
                    for entry in own.iter().filter(|e| wanted(e.time_ns)) {
                        if let Some(d) = entry.duration_ns
                            && coverage.contains(entry.time_ns, d).is_none()
                        {
                            continue;
                        }
                        if let Some(packet) = film
                            .verified_packet(&source, words, entry)
                            .map_err(matroska)?
                        {
                            track.include(&coverage, packet)?;
                        }
                    }
                } else {
                    // Use the picture index to visit just the cluster ranges
                    // touching played spans, then qualify each block by PTS.
                    for (n, &(time, from)) in places.iter().enumerate() {
                        let (until, to) = places
                            .get(n + 1)
                            .copied()
                            .unwrap_or((u64::MAX, u64::MAX));
                        if from >= to || !coverage.overlaps(time, until) {
                            continue;
                        }
                        film.visit_packets(
                            &source,
                            words,
                            from..to,
                            wanted,
                            |one| {
                                track
                                    .include(&coverage, one)
                                    .map_err(Into::into)
                            },
                        )
                        .map_err(matroska)?;
                    }
                }
            }
        }
        track.packets.sort_by_key(|one| one.start_ms);
        // ASS drawing fragments must not be rejoined across a short gap.
        Ok(Self::decode(kind, &track.packets, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_complete_span_must_cover_even_fractional_timestamps() {
        let clock =
            Coverage::new(7.7505, &[200..350, 0..100, 20..80, 100..190]);
        let zero = 7_750_500_000;
        assert_eq!(clock.contains(zero - 1, 10), None);
        assert_eq!(clock.contains(zero, 1), Some((0, 1)));
        assert_eq!(clock.contains(zero, 100_000_000), Some((0, 100)));
        // Touching spans and a short skipped gap are independent.
        assert_eq!(clock.contains(zero, 100_000_001), None);
        assert_eq!(clock.contains(zero + 185_000_000, 20_000_000), None);
        assert_eq!(
            clock.contains(zero + 210_500_000, 9_800_000),
            Some((210, 221))
        );
        assert_eq!(clock.contains(zero + 350_000_000, 1), None);
        assert_eq!(clock.contains(zero, 0), None);
        assert!(!clock.overlaps(zero + 190_000_000, zero + 200_000_000));
        let early = Coverage::new(-0.0075, &[0..50, 100..200]);
        assert_eq!(early.contains(0, 42_500_000), Some((7, 50)));
        assert_eq!(early.contains(0, 42_500_001), None);
    }

    #[test]
    fn missing_durations_are_never_guessed_and_every_packet_costs_budget() {
        let coverage = Coverage::new(0.0, &[0..10, 20..30]);
        let mut track = Track::default();
        let packet = |end| Packet {
            time_ns: 0,
            duration_ns: end,
            data: vec![b'x'; 16],
            beside: vec![b'!'],
        };
        track.include(&coverage, packet(None)).unwrap();
        track.include(&coverage, packet(Some(10_000_001))).unwrap();
        assert!(track.packets.is_empty());
        assert_eq!((track.read, track.bytes), (2, 34));
        track.include(&coverage, packet(Some(10_000_000))).unwrap();
        assert_eq!(track.packets.len(), 1);
        assert!(track.charge(PACKET_BYTES + 1).is_err());
        track.read = LINES;
        assert!(track.charge(1).is_err());
        track.read = 0;
        track.bytes = TEXT_BYTES;
        assert!(track.charge(1).is_err());
    }
}
