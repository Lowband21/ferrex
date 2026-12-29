//! The display duration has millisecond precision. A codec boundary
//! often falls inside a millisecond. Keep the sample time until playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AacClock {
    pub(crate) frames: u64,
    pub(crate) rate: u32,
}

impl AacClock {
    /// Size of the bounded prefix needed for the server's fast-start M4A.
    pub const PREFIX: usize = 128;

    /// A stream probe has already applied the MP4 edit list. Check the
    /// length against this playback plan in case another cut is selected.
    pub fn source(
        frames: u64,
        rate: u32,
        duration_ms: Option<u64>,
    ) -> Option<Self> {
        let value = Self::new(frames, rate)?;
        let ms = (frames * 1000 + u64::from(rate) / 2) / u64::from(rate);
        (duration_ms?.abs_diff(ms) <= 1).then_some(value)
    }

    fn new(frames: u64, rate: u32) -> Option<Self> {
        ((7350..=192000).contains(&rate)
            && frames != 0
            && frames <= u64::from(rate) * 86400)
            .then_some(Self { frames, rate })
    }

    /// Ferrex writes a single 48 kHz stream with one movie tick per
    /// output sample. Read just the ftyp/moov/mvhd prefix of that output.
    /// Older conversions with a coarser clock keep normal decoder behavior.
    pub fn converted(data: &[u8]) -> Option<Self> {
        fn be32(b: &[u8], at: usize) -> Option<u32> {
            Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
        }
        let data = data.get(..Self::PREFIX)?;
        if data.get(4..8)? != b"ftyp" {
            return None;
        }
        let ftyp = be32(data, 0)? as usize;
        if !(16..=64).contains(&ftyp) {
            return None;
        }
        let movie = data.get(ftyp..)?;
        if movie.get(4..8)? != b"moov" || movie.get(12..16)? != b"mvhd" {
            return None;
        }
        let size = be32(movie, 8)?;
        if size.checked_add(8)? > be32(movie, 0)? {
            return None;
        }
        let h = movie.get(16..)?;
        let (scale, frames) = match *h.first()? {
            0 if size >= 28 => (be32(h, 12)?, u64::from(be32(h, 16)?)),
            1 if size >= 40 => (
                be32(h, 20)?,
                u64::from_be_bytes(h.get(24..32)?.try_into().ok()?),
            ),
            _ => return None,
        };
        if scale != 48_000 {
            return None;
        }
        Self::new(frames, scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_aac_clock_rejects_another_edit_and_coarse_or_truncated_boxes() {
        let clock = AacClock::source(11913, 48000, Some(248)).unwrap();
        assert!(AacClock::source(11913, 48000, Some(260)).is_none());
        assert!(AacClock::source(u64::MAX, 48000, Some(248)).is_none());
        assert!(AacClock::source(11913, 0, None).is_none());
        let mut raw = [0_u8; 128];
        raw[..8].copy_from_slice(b"\0\0\0\x1cftyp");
        raw[28..44].copy_from_slice(b"\0\0\x04\0moov\0\0\0\x6cmvhd");
        raw[56..60].copy_from_slice(&48000u32.to_be_bytes());
        raw[60..64].copy_from_slice(&11913u32.to_be_bytes());
        assert_eq!(AacClock::converted(&raw), Some(clock));
        for n in 0..raw.len() {
            assert!(AacClock::converted(&raw[..n]).is_none());
        }
        raw[56..60].copy_from_slice(&1000u32.to_be_bytes());
        assert_eq!(AacClock::converted(&raw), None);
        raw[44] = 1;
        raw[64..68].copy_from_slice(&48000u32.to_be_bytes());
        raw[68..76].copy_from_slice(&11913u64.to_be_bytes());
        assert_eq!(AacClock::converted(&raw), Some(clock));
        raw[0] = 255;
        assert_eq!(AacClock::converted(&raw), None);
    }
}
