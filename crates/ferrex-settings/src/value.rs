//! What a setting can hold, and how people write it down.

use serde::{Deserialize, Serialize};
use std::{fmt, path::PathBuf, time::Duration};

/// The value of a setting.
///
/// Times and sizes are kept as text such as `5m` or `20 GB` wherever people
/// or other programs see them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    /// On or off.
    Switch(bool),
    /// A whole number.
    Number(i64),
    /// A number with decimals.
    Decimal(f64),
    /// A text, a choice, a path, a time or a size.
    Text(String),
    /// Several texts, in order.
    List(Vec<String>),
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

/// The word that leaves a number to Ferrex.
pub const AUTOMATIC: &str = "automatic";

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Switch(true) => f.write_str("on"),
            Self::Switch(false) => f.write_str("off"),
            Self::Number(number) => write!(f, "{number}"),
            Self::Decimal(number) => write!(f, "{number}"),
            Self::Text(text) => f.write_str(text),
            Self::List(texts) => f.write_str(&texts.join(", ")),
        }
    }
}

const TIMES: &[(&str, u64)] = &[
    ("d", 86_400_000),
    ("h", 3_600_000),
    ("m", 60_000),
    ("s", 1_000),
    ("ms", 1),
];
const SIZES: &[(&str, u64)] = &[
    ("TB", 1 << 40),
    ("GB", 1 << 30),
    ("MB", 1 << 20),
    ("KB", 1 << 10),
    ("B", 1),
];

/// Writes a time as `90s`, `5m` or `1h 30m`, without losing anything.
pub fn write_time(time: Duration) -> String {
    let mut left = u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
    if left == 0 {
        return "0s".to_owned();
    }
    let mut parts = Vec::new();
    for (unit, length) in TIMES {
        if left >= *length {
            parts.push(format!("{}{unit}", left / length));
            left %= length;
        }
    }
    parts.join(" ")
}

/// Reads `90s`, `5m`, `1h 30m` or `250 ms`.
pub fn read_time(text: &str) -> Option<Duration> {
    measure(text, |unit| {
        let unit = match unit {
            "day" | "days" => "d",
            "hour" | "hours" => "h",
            "min" | "minute" | "minutes" => "m",
            "sec" | "second" | "seconds" => "s",
            other => other,
        };
        TIMES
            .iter()
            .find(|(name, _)| *name == unit)
            .map(|(_, size)| *size)
    })
    .map(Duration::from_millis)
}

/// Writes a size in the largest unit that keeps it whole.
pub fn write_size(bytes: u64) -> String {
    let whole = |(_, size): &&(&str, u64)| {
        bytes >= *size && bytes.is_multiple_of(*size)
    };
    match SIZES.iter().find(whole) {
        Some((unit, size)) => format!("{} {unit}", bytes / size),
        None => format!("{bytes} B"),
    }
}

/// Reads `20 GB`, `512MB` or a plain number of bytes.
pub fn read_size(text: &str) -> Option<u64> {
    measure(text, |unit| {
        let unit = unit.trim_end_matches("iB").trim_end_matches('B');
        SIZES
            .iter()
            .find(|(name, _)| {
                name.trim_end_matches('B').eq_ignore_ascii_case(unit)
            })
            .map(|(_, size)| *size)
    })
}

/// Adds up numbers that each have a unit. Every part needs one.
fn measure(text: &str, unit: impl Fn(&str) -> Option<u64>) -> Option<u64> {
    let mut rest = text.trim();
    let mut sum = 0_u64;
    while !rest.is_empty() {
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let number: u64 = rest[..digits].parse().ok()?;
        rest = rest[digits..].trim_start();
        let letters = rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        sum = sum.checked_add(number.checked_mul(unit(&rest[..letters])?)?)?;
        rest = rest[letters..].trim_start();
    }
    (!text.trim().is_empty()).then_some(sum)
}

/// A type that server code reads a setting as.
pub trait Typed: Sized {
    /// `None` when the value has another shape. The catalog's own tests rule
    /// that out for every setting.
    fn read(value: &Value) -> Option<Self>;
}

impl Typed for bool {
    fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Switch(on) => Some(*on),
            _ => None,
        }
    }
}

macro_rules! whole_numbers {
    ($($number:ty),*) => {$(
        impl Typed for $number {
            fn read(value: &Value) -> Option<Self> {
                match value {
                    Value::Number(number) => (*number).try_into().ok(),
                    _ => None,
                }
            }
        }

        /// `None` stands for automatic.
        impl Typed for Option<$number> {
            fn read(value: &Value) -> Option<Self> {
                match value {
                    Value::Text(text) if text == AUTOMATIC => Some(None),
                    other => <$number>::read(other).map(Some),
                }
            }
        }
    )*};
}
whole_numbers!(u8, u16, u32, u64, usize, i64);

impl Typed for f32 {
    fn read(value: &Value) -> Option<Self> {
        f64::read(value).map(|number| number as f32)
    }
}

impl Typed for f64 {
    fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Decimal(number) => Some(*number),
            Value::Number(number) => Some(*number as f64),
            _ => None,
        }
    }
}

impl Typed for Duration {
    fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Text(text) => read_time(text),
            _ => None,
        }
    }
}

/// A number of bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Size(pub u64);

impl Typed for Size {
    fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Text(text) => read_size(text).map(Self),
            _ => None,
        }
    }
}

impl Typed for String {
    fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Text(text) => Some(text.clone()),
            _ => None,
        }
    }
}

/// `None` stands for a text that was left empty.
impl Typed for Option<String> {
    fn read(value: &Value) -> Option<Self> {
        String::read(value).map(|text| (!text.is_empty()).then_some(text))
    }
}

impl Typed for Option<PathBuf> {
    fn read(value: &Value) -> Option<Self> {
        Option::<String>::read(value).map(|path| path.map(PathBuf::from))
    }
}

impl Typed for Vec<String> {
    fn read(value: &Value) -> Option<Self> {
        match value {
            Value::List(texts) => Some(texts.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_sizes_read_back_as_written() {
        for millis in [0, 1, 250, 1_000, 90_000, 5_400_000, 604_800_001] {
            let time = Duration::from_millis(millis);
            assert_eq!(read_time(&write_time(time)), Some(time));
        }
        for bytes in [0, 1, 1_023, 4 << 20, (20 << 30) + 1, 3 << 40] {
            assert_eq!(read_size(&write_size(bytes)), Some(bytes));
        }
        assert_eq!(write_time(Duration::from_secs(5_400)), "1h 30m");
        assert_eq!(read_time("2 minutes"), Some(Duration::from_secs(120)));
        assert_eq!(read_size("512MB"), Some(512 << 20));
        assert_eq!(read_size("4 GiB"), Some(4 << 30));
    }

    #[test]
    fn a_measure_without_a_unit_is_not_guessed() {
        for text in ["", " ", "5", "m", "5 parsecs", "-5m", "1h 30"] {
            assert_eq!(read_time(text), None, "{text:?}");
        }
        assert_eq!(read_size("99999999999999 TB"), None, "too large to hold");
    }
}
