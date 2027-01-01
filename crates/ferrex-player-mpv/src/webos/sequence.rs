//! HEVC metadata fallback for a demuxer with no software video decoder.
//! A file can have no colour tags in the container and still carry PQ or
//! HLG in its sequence parameter set. Read only the colour description and
//! static mastering messages. Never remove these headers from the stream.
//! ITU-T H.265 sections 7.3.2.2, 7.3.3, 7.3.4, 7.3.7 and annexes D and E.

use crate::packet::Mastering;

#[derive(Default)]
pub(super) struct Headers {
    pub color: Option<(i32, i32, i32, bool)>,
    pub mastering: Mastering,
}

impl Headers {
    pub fn inspect(mut data: &[u8], mastering: Mastering) -> Self {
        let mut out = Self {
            color: None,
            mastering,
        };
        // Inspect only parameter sets before the first coded picture.
        for _ in 0..64 {
            let Some(offset) = super::hdr::start(data) else {
                break;
            };
            data = &data[offset..];
            let prefix = if data.starts_with(&[0, 0, 0, 1]) {
                4
            } else {
                3
            };
            let Some(raw) = data.get(prefix..) else {
                break;
            };
            if raw.len() < 2 || raw[0] & 0x80 != 0 || raw[1] & 7 == 0 {
                break;
            }
            let kind = raw[0] >> 1;
            if kind < 32 {
                break;
            }
            let n = super::hdr::start(raw).unwrap_or(raw.len());
            if !(2..=65536).contains(&n) {
                break;
            }
            if matches!(kind, 33 | 39) {
                let payload = unescape(&raw[2..n]);
                if kind == 33 {
                    out.color = sequence(&payload).or(out.color);
                } else {
                    out.sei(&payload);
                }
            }
            data = &raw[n..];
        }
        out
    }

    fn sei(&mut self, mut data: &[u8]) {
        // Each extended tag or size is a run of FF bytes followed by
        // a remainder. Summing cannot overflow within the NAL limit.
        fn field(data: &mut &[u8]) -> Option<usize> {
            let end = data.iter().position(|&v| v != 255)?;
            let n = 255 * end + usize::from(data[end]);
            *data = &data[end + 1..];
            Some(n)
        }
        while let Some(kind) = field(&mut data) {
            let Some(size) = field(&mut data) else {
                break;
            };
            let Some((body, rest)) = data.split_at_checked(size) else {
                break;
            };
            data = rest;
            let short = |i: usize| {
                u32::from(u16::from_be_bytes([body[i], body[i + 1]]))
            };
            let long = |i| short(i) << 16 | short(i + 2);
            match (kind, size) {
                (137, 24) => {
                    // HEVC orders primaries G, B, R. Our ABI uses R, G, B.
                    let rgb = [8, 0, 4].map(|i| [short(i), short(i + 2)]);
                    let white = [short(12), short(14)];
                    let luminance = [long(20), long(16)];
                    if rgb
                        .iter()
                        .flatten()
                        .chain(white.iter())
                        .all(|&n| n <= 50000)
                        && luminance[0] < luminance[1]
                        && luminance[1] <= 100_000_000
                    {
                        self.mastering.rgb = rgb;
                        self.mastering.white = white;
                        self.mastering.luminance = luminance;
                    }
                }
                (144, 4) => self.mastering.light = [short(0), short(2)],
                _ => {}
            }
        }
    }
}

fn unescape(data: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len());
    let mut zeros = 0;
    for &b in data {
        if zeros == 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        output.push(b);
    }
    output
}

struct Bits<'a>(&'a [u8], usize);
impl Bits<'_> {
    fn take(&mut self, n: usize) -> Option<usize> {
        if n > 32 || n + self.1 > self.0.len() * 8 {
            return None;
        }
        let mut v = 0;
        for _ in 0..n {
            let mask = 0x80 >> (self.1 % 8);
            v = (v << 1) | usize::from(self.0[self.1 / 8] & mask != 0);
            self.1 += 1;
        }
        Some(v)
    }
    fn flag(&mut self) -> Option<bool> {
        Some(self.take(1)? != 0)
    }
    fn skip(&mut self, n: usize) -> Option<()> {
        self.1 = self.1.checked_add(n)?;
        (self.1 <= self.0.len() * 8).then_some(())
    }
    fn ue(&mut self) -> Option<usize> {
        let mut n = 0;
        while !self.flag()? {
            n += 1;
            if n > 30 {
                return None;
            }
        }
        Some((1usize << n) - 1 + self.take(n)?)
    }
    fn codes(&mut self, n: usize) -> Option<()> {
        for _ in 0..n {
            self.ue()?;
        }
        Some(())
    }
    fn scaling(&mut self) -> Option<()> {
        for size in 0..4 {
            for _ in 0..if size == 3 { 2 } else { 6 } {
                if self.flag()? {
                    self.codes(if size == 0 {
                        16
                    } else {
                        64 + usize::from(size > 1)
                    })?;
                } else {
                    self.ue()?;
                }
            }
        }
        Some(())
    }
    fn references(&mut self) -> Option<()> {
        let count = self.ue()?;
        if count > 64 {
            return None;
        }
        let mut previous = 0;
        for i in 0..count {
            if i != 0 && self.flag()? {
                self.skip(1)?;
                self.ue()?;
                let mut included = 0;
                for _ in 0..=previous {
                    if self.flag()? || self.flag()? {
                        included += 1;
                    }
                }
                previous = included;
            } else {
                previous = self.ue()? + self.ue()?;
                if previous > 16 {
                    return None;
                }
                for _ in 0..previous {
                    self.ue()?;
                    self.skip(1)?;
                }
            }
        }
        Some(())
    }
}

fn sequence(rbsp: &[u8]) -> Option<(i32, i32, i32, bool)> {
    let mut b = Bits(rbsp, 0);
    b.skip(4)?;
    let layers = b.take(3)?;
    if layers > 6 {
        return None;
    }
    b.skip(1 + 96)?; // nesting, general profile/tier/level
    if layers > 0 {
        let mut profile_bits = 0;
        for _ in 0..layers {
            profile_bits += b.take(1)? * 88 + b.take(1)? * 8;
        }
        b.skip(2 * (8 - layers) + profile_bits)?;
    }
    b.ue()?;
    match b.ue()? {
        0..=2 => (),
        3 => b.skip(1)?,
        _ => return None,
    }
    b.codes(2)?; // dimensions
    if b.flag()? {
        b.codes(4)?;
    }
    b.codes(2)?; // bit depths
    let poc = b.ue()? + 4;
    if poc > 16 {
        return None;
    }
    let orderings = if b.flag()? { layers + 1 } else { 1 };
    b.codes(3 * orderings + 6)?;
    if b.flag()? && b.flag()? {
        b.scaling()?;
    }
    b.skip(2)?; // AMP and sample adaptive offset
    if b.flag()? {
        b.skip(8)?;
        b.codes(2)?;
        b.skip(1)?;
    }
    b.references()?;
    if b.flag()? {
        let long = b.ue()?;
        if long > 32 {
            return None;
        }
        b.skip(long * (poc + 1))?;
    }
    b.skip(2)?;
    if !b.flag()? {
        return None;
    } // no VUI
    if b.flag()? && b.take(8)? == 255 {
        b.skip(32)?;
    }
    if b.flag()? {
        b.skip(1)?;
    }
    if !b.flag()? {
        return None;
    } // no signal description
    b.skip(3)?;
    let full = b.flag()?;
    if !b.flag()? {
        return None;
    }
    Some((
        b.take(8)? as i32,
        b.take(8)? as i32,
        b.take(8)? as i32,
        full,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_headers_and_reference_limits_are_bounded() {
        for len in 0..192 {
            for value in [0, 1, 127, 255] {
                let data = vec![value; len];
                let _ = sequence(&data);
                let _ = Headers::inspect(&data, Mastering::default());
            }
        }
        assert_eq!(unescape(&[0, 0, 3, 1, 0, 0, 3, 3]), [0, 0, 1, 0, 0, 3]);
    }

    #[test]
    fn supplemental_light_levels_and_display_order() {
        let mut h = Headers::default();
        let mut data = vec![144, 4, 3, 232, 1, 144, 137, 24];
        for n in [13250u16, 34500, 7500, 3000, 34000, 16000, 15635, 16450] {
            data.extend(n.to_be_bytes());
        }
        data.extend(10_000_000u32.to_be_bytes());
        data.extend(1u32.to_be_bytes());
        h.sei(&data);
        assert_eq!(h.mastering.rgb[0], [34000, 16000]);
        assert_eq!(h.mastering.luminance, [1, 10_000_000]);
        assert_eq!(h.mastering.light, [1000, 400]);
    }
}
