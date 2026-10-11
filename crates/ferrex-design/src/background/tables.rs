use super::{GenerateError, Result};

pub(crate) const Q: i64 = 65536;
pub(crate) const TRIG_Q: i64 = 1 << 30;
pub(crate) const SOURCE: &[u8] =
    include_bytes!("../../assets/background/source-flow-fixed-v1/source.rgba");
const EXP: &[u8] = include_bytes!(
    "../../assets/background/source-flow-fixed-v1/exp-q16.u32le"
);
const TAPER_X: &[u8] = include_bytes!(
    "../../assets/background/source-flow-fixed-v1/taper-x-q16.u32le"
);
const TAPER_Y: &[u8] = include_bytes!(
    "../../assets/background/source-flow-fixed-v1/taper-y-q16.u32le"
);
const TRIG: &[u8] = include_bytes!(
    "../../assets/background/source-flow-fixed-v1/trig-q30.i32le"
);

/// Signed nearest division, ties to even, with a positive denominator.
pub(crate) fn rd(n: i64, d: i64) -> Result<i64> {
    if d <= 0 {
        return Err(GenerateError::ArithmeticRange);
    }
    let base = n / d;
    let rem = n % d;
    let magnitude = rem.unsigned_abs();
    // Compare to d/2 without overflowing by doubling the remainder.
    let complement = d as u64 - magnitude;
    if magnitude > complement || (magnitude == complement && base % 2 != 0) {
        base.checked_add(if n < 0 { -1 } else { 1 })
            .ok_or(GenerateError::ArithmeticRange)
    } else {
        Ok(base)
    }
}

pub(crate) fn add(a: i64, b: i64) -> Result<i64> {
    a.checked_add(b).ok_or(GenerateError::ArithmeticRange)
}

pub(crate) fn sub(a: i64, b: i64) -> Result<i64> {
    a.checked_sub(b).ok_or(GenerateError::ArithmeticRange)
}

pub(crate) fn md(a: i64, b: i64, d: i64) -> Result<i64> {
    rd(a.checked_mul(b).ok_or(GenerateError::ArithmeticRange)?, d)
}

pub(crate) fn qm(a: i64, b: i64) -> Result<i64> {
    md(a, b, Q)
}

pub(crate) fn qd(a: i64, b: i64) -> Result<i64> {
    md(a, Q, b)
}

pub(crate) fn lerp(a: i64, b: i64, f: i64) -> Result<i64> {
    add(a, qm(sub(b, a)?, f)?)
}

fn unsigned(bytes: &[u8], index: usize) -> i64 {
    let offset = index * 4;
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as i64
}

pub(crate) fn exp(z: i64) -> Result<i64> {
    if z < 0 {
        return Err(GenerateError::ArithmeticRange);
    }
    if z >= 16 * Q {
        return Ok(0);
    }
    let index = (z / 256) as usize;
    let a = unsigned(EXP, index);
    add(a, md(sub(unsigned(EXP, index + 1), a)?, z % 256, 256)?)
}

pub(crate) fn taper(x: usize, y: usize) -> Result<i64> {
    qm(unsigned(TAPER_X, x), unsigned(TAPER_Y, y))
}

pub(crate) fn sin(turn: u16) -> i64 {
    let offset = usize::from(turn) * 4;
    i32::from_le_bytes(TRIG[offset..offset + 4].try_into().unwrap()) as i64
}

pub(crate) fn cos(turn: u16) -> i64 {
    sin(turn.wrapping_add(16384))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_rounding_wrap_and_range_boundaries() {
        for (n, d, expected) in [
            (1, 2, 0),
            (3, 2, 2),
            (5, 2, 2),
            (7, 2, 4),
            (-1, 2, 0),
            (-3, 2, -2),
            (-5, 2, -2),
            (-7, 2, -4),
            (i64::MIN, 1, i64::MIN),
            (i64::MAX, 1, i64::MAX),
            (i64::MIN, i64::MAX, -1),
        ] {
            assert_eq!(rd(n, d).unwrap(), expected);
        }
        assert!(rd(1, 0).is_err());
        assert!(rd(1, -1).is_err());
        assert!(qm(i64::MAX, 2).is_err());
        assert!(add(i64::MAX, 1).is_err());
        assert!(sub(i64::MIN, 1).is_err());
        assert_eq!(exp(0).unwrap(), Q);
        assert_eq!(exp(16 * Q).unwrap(), 0);
        assert!(exp(-1).is_err());
        assert_eq!(
            [sin(0), sin(16384), sin(32768), sin(49152)],
            [0, TRIG_Q, 0, -TRIG_Q]
        );
        assert_eq!(cos(65535), sin(16383));
        assert_eq!(taper(0, 512).unwrap(), 0);
        assert_eq!(taper(1535, 512).unwrap(), 0);
    }
}
