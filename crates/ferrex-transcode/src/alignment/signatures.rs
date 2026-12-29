//! Small descriptors, never the source pictures or samples themselves.
//! Decode each native frame once so the final check includes even a single
//! different frame between two of the coarse lookup positions.

const W: usize = 32;
const H: usize = 24;
pub(super) const PICTURE_BYTES: usize = W * H * 3 / 2;
pub(super) const SAMPLE_RATE: usize = 8000;
pub(super) const SOUND_MS: usize = 20;
const SAMPLES: usize = SAMPLE_RATE * SOUND_MS / 1000;
pub(super) const SOUND_BYTES: usize = 2 * SAMPLES;

#[derive(Clone, Copy)]
pub(super) struct Picture {
    cells: [u8; 48],
    y: u8,
    u: u8,
    v: u8,
}

impl Picture {
    #[cfg(target_os = "linux")]
    pub(super) fn pack(self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.cells);
        out.extend_from_slice(&[self.y, self.u, self.v]);
    }

    #[cfg(target_os = "linux")]
    pub(super) fn unpack(bytes: &[u8]) -> Option<Self> {
        Some(Self {
            cells: bytes.get(..48)?.try_into().ok()?,
            y: *bytes.get(48)?,
            u: *bytes.get(49)?,
            v: *bytes.get(50)?,
        })
    }

    pub(super) fn read(data: &[u8; PICTURE_BYTES]) -> Self {
        let (luma, chroma) = data.split_at(W * H);
        let (u, v) = chroma.split_at(W * H / 4);
        // Remove paired letterbox/pillarbox bars before sampling the grid.
        // A dark region on only one side is part of the composition.
        let row = |r: usize| luma[r * W..][..W].iter().all(|&p| p < 25);
        let col = |c: usize| luma[c..].iter().step_by(W).all(|&p| p < 25);
        let top = (0..H / 4).take_while(|&r| row(r) && row(H - r - 1)).count();
        let left = (0..W / 4).take_while(|&c| col(c) && col(W - c - 1)).count();
        let x = |c: usize| left + (W - 2 * left) * c / 8;
        let y = |r: usize| top + (H - 2 * top) * r / 6;
        let cells = std::array::from_fn(|i| {
            let (c, r) = (i % 8, i / 8);
            let mut sum = 0;
            for j in y(r)..y(r + 1) {
                for k in x(c)..x(c + 1) {
                    sum += usize::from(luma[j * W + k]);
                }
            }
            (sum / ((y(r + 1) - y(r)) * (x(c + 1) - x(c)))) as u8
        });
        let average = |bytes: &[u8]| {
            let sum: usize = bytes.iter().copied().map(usize::from).sum();
            (sum / bytes.len()) as u8
        };
        let colour = |plane: &[u8]| {
            let x = left.div_ceil(2);
            let y = top.div_ceil(2);
            let mut sum = 0;
            for r in y..H / 2 - y {
                for c in x..W / 2 - x {
                    sum += usize::from(plane[r * (W / 2) + c]);
                }
            }
            (sum / ((W / 2 - 2 * x) * (H / 2 - 2 * y))) as u8
        };
        Self {
            y: average(&cells),
            cells,
            u: colour(u),
            v: colour(v),
        }
    }

    /// Separate comparisons of regions. A re-encode need only keep one of
    /// the four orderings to be considered. The full grid decides similarity.
    pub(super) fn keys(self) -> [u32; 4] {
        std::array::from_fn(|band| {
            let mut key = band as u32;
            for bit in 0..14 {
                let i = (bit * 17 + band * 13) % 48;
                let j = (bit * 7 + band * 5 + 19) % 48;
                key = key * 2 + u32::from(self.cells[i] > self.cells[j]);
            }
            key
        })
    }

    /// Tolerate a modest whole-frame change of exposure, but keep colour
    /// and brightness in the test. A black frame is not a white frame.
    pub(super) fn distance(&self, other: &Self) -> u32 {
        let bias = (i16::from(self.y) - i16::from(other.y)).clamp(-16, 16);
        let mut shape = 0;
        for (&a, &b) in self.cells.iter().zip(&other.cells) {
            shape +=
                u32::from((i16::from(a) - i16::from(b) - bias).unsigned_abs());
        }
        let colour = u32::from(self.u.abs_diff(other.u))
            + u32::from(self.v.abs_diff(other.v));
        (shape + 24) / 48 + u32::from(self.y.abs_diff(other.y)) / 6 + colour / 4
    }

    pub(super) fn textured(&self) -> bool {
        self.cells
            .iter()
            .filter(|&&n| n.abs_diff(self.y) > 14)
            .count()
            > 6
    }

    /// A low whole-picture cost can hide a new inset in one corner. Reject
    /// large local departures too when verifying an uninterrupted route.
    #[cfg(target_os = "linux")]
    pub(super) fn same_content(&self, other: &Self) -> bool {
        self.distance(other) <= 16
            && self
                .cells
                .iter()
                .zip(&other.cells)
                .all(|(&a, &b)| a.abs_diff(b) <= 64)
    }
}

/// Short-time energy in successive octaves, sign changes and loudness.
/// A dyadic filter bank needs no FFT dependency or retained PCM.
#[derive(Clone, Copy, Default)]
pub(super) struct Sound {
    bands: [u8; 5],
    crossings: u8,
    level: u8,
}

impl Sound {
    #[cfg(target_os = "linux")]
    pub(super) fn pack(self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.bands);
        out.extend_from_slice(&[self.crossings, self.level]);
    }

    #[cfg(target_os = "linux")]
    pub(super) fn unpack(bytes: &[u8]) -> Option<Self> {
        Some(Self {
            bands: bytes.get(..5)?.try_into().ok()?,
            crossings: *bytes.get(5)?,
            level: *bytes.get(6)?,
        })
    }

    pub(super) fn read(bytes: &[u8; SOUND_BYTES]) -> Self {
        let mut samples = [0i32; SAMPLES];
        for (s, b) in samples.iter_mut().zip(bytes.chunks_exact(2)) {
            *s = i32::from(i16::from_le_bytes([b[0], b[1]]));
        }
        let level = samples.iter().map(|v| v.unsigned_abs()).sum::<u32>()
            / SAMPLES as u32;
        if level < 40 {
            return Self::default();
        }
        let crossings = samples
            .windows(2)
            .filter(|w| (w[0] < 0) != (w[1] < 0))
            .count() as u8;
        let mut sizes = [0u32; 5];
        let mut count = SAMPLES;
        for size in &mut sizes {
            count /= 2;
            for n in 0..count {
                let (a, b) = (samples[2 * n], samples[2 * n + 1]);
                *size += a.abs_diff(b);
                samples[n] = (a + b) / 2;
            }
            *size /= count as u32;
        }
        let total = sizes.iter().sum::<u32>().max(1);
        Self {
            bands: sizes.map(|v| (v * 255 / total) as u8),
            crossings,
            level: level.ilog2() as u8,
        }
    }

    pub(super) fn audible(self) -> bool {
        self.level > 0
    }

    /// Seven bits per instant. Pair two of these from different times to
    /// look up a change in the sound independently of the picture.
    pub(super) fn landmark(self) -> Option<u32> {
        if !self.audible() {
            return None;
        }
        let band = self.bands.iter().enumerate().max_by_key(|(_, v)| **v)?.0;
        Some((band as u32) * 16 + u32::from((self.crossings / 4).min(15)))
    }

    pub(super) fn distance(&self, other: &Self) -> u32 {
        let energy: u32 = self
            .bands
            .iter()
            .zip(&other.bands)
            .map(|(&a, &b)| u32::from(a.abs_diff(b)))
            .sum();
        energy / 2
            + u32::from(self.crossings.abs_diff(other.crossings)) * 2
            + u32::from(self.level.abs_diff(other.level)) * 3
    }
}
