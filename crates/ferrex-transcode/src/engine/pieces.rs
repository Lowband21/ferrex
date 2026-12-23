//! Cutting one track into the pieces a playlist promised.
//!
//! A piece leaves in chunks of about half a second, so that a player can show
//! the start of a piece while the rest of it is still being made. Timestamps
//! are absolute, which makes a piece the same whichever run of FFmpeg it came
//! from.

use super::fragments::Sample;
use bytes::{BufMut, Bytes, BytesMut};

/// What the cutter hands on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Cut {
    /// The next part of a piece.
    Chunk(usize, Bytes),
    /// The piece is complete.
    End(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Picture,
    Sound,
}

#[derive(Debug)]
pub(crate) struct Cutter {
    kind: Kind,
    scale: u32,
    /// Starts of the pieces and the end of the last, in the track's own time.
    edges: Vec<u64>,
    piece: usize,
    /// How long after the start of its first piece the run began, in
    /// milliseconds.
    late: Option<u64>,
    /// The newest sample, whose length is only certain once the next arrives.
    held: Option<Sample>,
    ready: Vec<Sample>,
    /// Chunks already written for this piece.
    chunks: u32,
    /// How much too early decoding times are.
    lead: u64,
    /// Nothing has left yet.
    fresh: bool,
    /// Usual length of a block of sound.
    block: Option<u32>,
    expected: Option<u64>,
}

impl Cutter {
    /// Starts with piece `first`; whatever comes before it is dropped.
    /// `edges_ms` are presentation times as FFmpeg writes them.
    pub(crate) fn new(
        kind: Kind,
        codec: [u8; 4],
        scale: u32,
        edges_ms: impl Iterator<Item = u64>,
        first: usize,
    ) -> Self {
        let edges = edges_ms
            .map(|time| time * u64::from(scale) / 1000)
            .collect::<Vec<_>>();
        debug_assert!(first + 1 < edges.len());
        Self {
            kind,
            scale,
            edges,
            piece: first,
            late: None,
            held: None,
            ready: Vec::new(),
            chunks: 0,
            lead: 0,
            fresh: true,
            block: (kind == Kind::Sound).then(|| block_of(codec)).flatten(),
            expected: None,
        }
    }

    /// Takes back a lead that decoding times were given.
    pub(crate) fn with_lead(mut self, lead_ms: u64) -> Self {
        self.lead = self.ms(lead_ms);
        self
    }

    fn ms(&self, milliseconds: u64) -> u64 {
        milliseconds * u64::from(self.scale) / 1000
    }

    /// Number of pieces.
    fn count(&self) -> usize {
        self.edges.len() - 1
    }

    pub(crate) fn push(&mut self, mut sample: Sample, cuts: &mut Vec<Cut>) {
        if self.kind == Kind::Sound {
            self.straighten(&mut sample);
        }
        sample.decode += self.lead;
        sample.offset -= self.lead as i32;
        let shown = sample.shown();
        if self.late.is_none() {
            // Sound may begin a little before the film does.
            let start = match self.piece {
                0 => 0,
                piece => self.edges[piece],
            };
            // Containers round times to a millisecond.
            let early = match self.kind {
                Kind::Picture => shown + self.ms(10) < start,
                Kind::Sound => shown < start,
            };
            if !sample.key || early {
                return;
            }
            let after = shown.saturating_sub(self.edges[self.piece]);
            self.late = Some(after * 1000 / u64::from(self.scale));
        }
        if let Some(mut last) = self.held.take() {
            last.duration =
                u32::try_from(sample.decode.saturating_sub(last.decode))
                    .unwrap_or(last.duration);
            self.ready.push(last);
        }
        if self.piece + 1 < self.count() && self.opens_next(&sample) {
            let time = shown + self.tolerance();
            let next = self.edges[..self.count()]
                .partition_point(|edge| *edge <= time)
                .saturating_sub(1)
                .max(self.piece + 1);
            self.end_piece(cuts);
            // A gap in the film leaves pieces with nothing in them.
            for empty in self.piece + 1..next {
                self.piece = empty;
                self.end_piece(cuts);
            }
            self.piece = next;
        } else if self.ready.first().is_some_and(|first| {
            sample.decode.saturating_sub(first.decode) >= self.ms(500)
        }) {
            self.flush(cuts);
        }
        self.held = Some(sample);
    }

    /// Ends the last piece once FFmpeg has reached the end of the film.
    pub(crate) fn finish(&mut self, cuts: &mut Vec<Cut>) {
        self.ready.extend(self.held.take());
        self.end_piece(cuts);
        // The sound may be longer than the picture, or the other way round.
        while self.piece + 1 < self.count() {
            self.piece += 1;
            self.end_piece(cuts);
        }
    }

    /// How long after the start of its first piece the run began, once it
    /// has.
    pub(crate) fn late_ms(&self) -> Option<u64> {
        self.late
    }

    /// The piece that is being made.
    pub(crate) fn piece(&self) -> usize {
        self.piece
    }

    /// How much of the film has been made, in milliseconds.
    pub(crate) fn reached_ms(&self) -> Option<u64> {
        let newest = self.held.as_ref()?;
        Some(newest.decode * 1000 / u64::from(self.scale))
    }

    /// Whether the film goes on well after the length its file gives. All of
    /// that would become part of the last piece.
    pub(crate) fn is_past_end(&self) -> bool {
        let end = self.edges[self.count()] + self.ms(10_000);
        self.held
            .as_ref()
            .is_some_and(|sample| sample.shown() > end)
    }

    fn tolerance(&self) -> u64 {
        match self.kind {
            Kind::Picture => self.ms(10),
            Kind::Sound => 0,
        }
    }

    fn opens_next(&self, sample: &Sample) -> bool {
        let edge = self.edges[self.piece + 1];
        let shown = sample.shown();
        match self.kind {
            Kind::Sound => shown >= edge,
            Kind::Picture if sample.key => shown + self.tolerance() >= edge,
            // The keyframe that should be here is missing. A piece that
            // cannot be entered is better than one without an end.
            Kind::Picture => shown >= edge + self.ms(1000),
        }
    }

    /// Matroska stores times in milliseconds, which makes equally long blocks
    /// of sound look uneven. Gaps in the sound stay as they are.
    fn straighten(&mut self, sample: &mut Sample) {
        let Some(block) = self.block else { return };
        let near = self.ms(2);
        if let Some(expected) = self.expected
            && sample.decode.abs_diff(expected) <= near
        {
            sample.decode = expected;
        }
        // Some encoders use a half or double block.
        let actual = u64::from(sample.duration);
        let length = [block, block * 2, block / 2, block / 3, block / 6]
            .into_iter()
            .map(u64::from)
            .find(|length| actual.abs_diff(*length) <= near)
            .unwrap_or(actual);
        sample.duration = length as u32;
        self.expected = Some(sample.decode + length);
    }

    fn end_piece(&mut self, cuts: &mut Vec<Cut>) {
        self.flush(cuts);
        self.chunks = 0;
        cuts.push(Cut::End(self.piece));
    }

    fn flush(&mut self, cuts: &mut Vec<Cut>) {
        if self.ready.is_empty() {
            return;
        }
        let mut samples = std::mem::take(&mut self.ready);
        if std::mem::take(&mut self.fresh) && self.kind == Kind::Picture {
            settle(&mut samples);
        }
        self.chunks += 1;
        cuts.push(Cut::Chunk(
            self.piece,
            chunk(
                number(self.piece, self.chunks),
                samples[0].decode,
                &samples,
                self.kind,
            ),
        ));
    }

    /// A piece without any media, for times where a track has none.
    pub(crate) fn empty(
        scale: u32,
        start_ms: u64,
        piece: usize,
        kind: Kind,
    ) -> Bytes {
        let time = start_ms * u64::from(scale) / 1000;
        chunk(number(piece, 1), time, &[], kind)
    }
}

/// Gives the first pictures of a run evenly spaced decoding times. FFmpeg
/// guesses these, and too late when the pictures after a keyframe are shown
/// before it.
fn settle(samples: &mut [Sample]) {
    let mut lengths =
        samples.iter().map(|one| one.duration).collect::<Vec<_>>();
    lengths.sort_unstable();
    let usual = u64::from(lengths[lengths.len() / 2]);
    for n in (0..samples.len() - 1).rev() {
        let next = samples[n + 1].decode;
        let sample = &mut samples[n];
        if sample.decode + usual / 2 > next {
            let decode = next.saturating_sub(usual);
            sample.offset += sample.decode.saturating_sub(decode) as i32;
            sample.decode = decode;
        }
        sample.duration = (next - sample.decode) as u32;
    }
}

/// Numbers fragments the same way in every run, in rising order.
fn number(piece: usize, chunk: u32) -> u32 {
    piece as u32 * 1000 + chunk
}

/// How many samples a block of this kind of sound usually holds. Codecs whose
/// blocks vary are left out.
fn block_of(codec: [u8; 4]) -> Option<u32> {
    match &codec {
        b"mp4a" => Some(1024),
        b"ac-3" | b"ec-3" => Some(1536),
        b".mp3" => Some(1152),
        _ => None,
    }
}

const FROM_MOOF: u32 = 0x02_0000;
const NO_SAMPLES: u32 = 0x01_0000;
const KEYFRAME: u32 = 0x0200_0000;
const NEEDS_OTHERS: u32 = 0x0101_0000;

/// One `moof` and `mdat`.
fn chunk(sequence: u32, decode: u64, samples: &[Sample], kind: Kind) -> Bytes {
    let picture = kind == Kind::Picture;
    let row = if picture { 16 } else { 8 };
    // Media3 fails on a table of samples that has none.
    let run = match samples.len() {
        0 => 0,
        count => 20 + count * row,
    };
    let track = 8 + 16 + 20 + run;
    let moof = 8 + 16 + track;
    let media: usize = samples.iter().map(|sample| sample.data.len()).sum();
    let mut out = BytesMut::with_capacity(moof + 8 + media);
    let start = |out: &mut BytesMut, size: usize, kind: &[u8; 4]| {
        out.put_u32(size as u32);
        out.put_slice(kind);
    };
    start(&mut out, moof, b"moof");
    start(&mut out, 16, b"mfhd");
    out.put_u32(0);
    out.put_u32(sequence);
    start(&mut out, track, b"traf");
    start(&mut out, 16, b"tfhd");
    // Offsets count from the start of this moof.
    out.put_u32(if run == 0 { NO_SAMPLES } else { 0 } | FROM_MOOF);
    out.put_u32(1);
    start(&mut out, 20, b"tfdt");
    out.put_u32(0x0100_0000);
    out.put_u64(decode);
    if run > 0 {
        start(&mut out, run, b"trun");
        let fields = if picture { 0xf01 } else { 0x301 };
        // Version 1 has signed offsets.
        out.put_u32(0x0100_0000 | fields);
        out.put_u32(samples.len() as u32);
        out.put_u32(moof as u32 + 8);
    }
    for sample in samples {
        out.put_u32(sample.duration);
        out.put_u32(sample.data.len() as u32);
        if picture {
            out.put_u32(if sample.key { KEYFRAME } else { NEEDS_OTHERS });
            out.put_i32(sample.offset);
        }
    }
    start(&mut out, 8 + media, b"mdat");
    for sample in samples {
        out.put_slice(&sample.data);
    }
    out.freeze()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::fragments::{Part, Reader};

    fn picture(time: u64, key: bool) -> Sample {
        Sample {
            decode: time,
            offset: 0,
            duration: 40,
            key,
            data: Bytes::from(vec![time as u8; 3]),
        }
    }

    fn pieces(cuts: Vec<Cut>) -> Vec<(usize, Vec<Bytes>)> {
        let mut pieces = Vec::new();
        let mut open = Vec::new();
        for cut in cuts {
            match cut {
                Cut::Chunk(_, bytes) => open.push(bytes),
                Cut::End(piece) => {
                    pieces.push((piece, std::mem::take(&mut open)));
                }
            }
        }
        pieces
    }

    async fn read(chunks: &[Bytes]) -> Vec<Sample> {
        let bytes = chunks.concat();
        let mut reader = Reader::new(&bytes[..]);
        let mut samples = Vec::new();
        while let Some(part) = reader.next().await.unwrap() {
            match part {
                Part::Samples(more) => samples.extend(more),
                Part::Head(_) => panic!("no head expected"),
            }
        }
        samples
    }

    #[tokio::test]
    async fn pictures_are_cut_at_the_keyframe_of_each_edge() {
        let edges = [0, 1000, 2000, 3000];
        let mut cutter =
            Cutter::new(Kind::Picture, *b"avc1", 1000, edges.into_iter(), 1);
        let mut cuts = Vec::new();
        // The run starts early; the second edge was rounded by a little.
        for n in 20..75 {
            let time = n * 40;
            let key = matches!(time, 800 | 1000 | 1480 | 2000);
            let time = if time == 2000 { 1996 } else { time };
            cutter.push(picture(time, key), &mut cuts);
        }
        cutter.finish(&mut cuts);
        let pieces = pieces(cuts);
        assert_eq!(pieces.iter().map(|one| one.0).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(pieces[0].1.len(), 2, "half a second to a chunk");
        let first = read(&pieces[0].1).await;
        assert_eq!((first[0].decode, first.len()), (1000, 25));
        assert_eq!(first.last().unwrap().duration, 36, "until the next piece");
        let second = read(&pieces[1].1).await;
        assert_eq!((second[0].decode, second[0].key), (1996, true));
        assert_eq!(second[0].data, Bytes::from(vec![1996u64 as u8; 3]));
    }

    #[tokio::test]
    async fn a_missing_keyframe_does_not_stop_the_stream() {
        let edges = [0, 1000, 5000, 9000];
        let mut cutter =
            Cutter::new(Kind::Picture, *b"avc1", 1000, edges.into_iter(), 0);
        let mut cuts = Vec::new();
        for n in 0..60 {
            cutter.push(picture(n * 40, n == 0), &mut cuts);
        }
        cutter.finish(&mut cuts);
        let pieces = pieces(cuts);
        assert_eq!(pieces.len(), 3);
        assert_eq!(read(&pieces[1].1).await[0].decode, 2000);
        assert_eq!(pieces[2].1, Vec::<Bytes>::new());
    }

    #[tokio::test]
    async fn sound_is_cut_by_time_and_evened_out() {
        let edges = [0, 1000, 2000];
        let mut cutter =
            Cutter::new(Kind::Sound, *b"mp4a", 48_000, edges.into_iter(), 1);
        let mut cuts = Vec::new();
        // Blocks of 1024 samples whose times were stored in milliseconds.
        let blocks = 45..=100u64;
        for n in blocks {
            let milliseconds = n * 1024 / 48;
            cutter.push(
                Sample {
                    decode: milliseconds * 48,
                    offset: 0,
                    duration: 1008,
                    key: true,
                    data: Bytes::from_static(b"sound"),
                },
                &mut cuts,
            );
        }
        cutter.finish(&mut cuts);
        let pieces = pieces(cuts);
        let samples = read(&pieces[0].1).await;
        // Block 47 is the first to start after one second.
        assert_eq!(samples[0].decode / 1024, 47);
        assert!(samples.iter().all(|sample| sample.duration == 1024));
        let ends = samples
            .windows(2)
            .all(|pair| pair[0].decode + 1024 == pair[1].decode);
        assert!(ends);
    }

    #[tokio::test]
    async fn an_empty_piece_is_still_a_valid_one() {
        let bytes = Cutter::empty(48_000, 2500, 7, Kind::Sound);
        assert!(!bytes.windows(4).any(|kind| kind == b"trun"));
        assert_eq!(read(&[bytes]).await, []);
    }
}
