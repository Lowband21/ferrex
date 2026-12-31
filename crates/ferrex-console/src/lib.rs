//! The server's console, apart from drawing it.
//!
//! The desktop app and the browser draw the same console with different
//! tools. What they have in common lives here.

pub mod access;
pub mod activity;
pub mod ask;
pub mod backup;
pub mod broadcast;
pub mod browser;
pub mod changes;
pub mod clock;
pub mod connections;
pub mod console;
pub mod day;
pub mod desk;
pub mod find;
pub mod first;
pub mod health;
pub mod jobs;
pub mod libraries;
pub mod log;
pub mod machine;
mod meanwhile;
pub mod origins;
pub mod page;
pub mod people;
pub mod question;
pub mod review;
pub mod rights;
#[cfg(any(test, feature = "sample"))]
pub mod sample;
pub mod settings;
pub mod shares;
pub mod sharing;
pub mod sources;
pub mod viewing;

/// How something is, for the colour of the words about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    /// As it should be.
    Quiet,
    /// Something is being done.
    Busy,
    /// Something is wrong.
    Wrong,
}

/// What is known about something: names, and the value of each.
pub type Facts = Vec<(&'static str, String)>;

/// The same text with a capital letter.
pub fn capital(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters
        .next()
        .map(|letter| letter.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

/// Text as a part of an address.
pub(crate) fn escape(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => out.push(byte.into()),
            b'-' | b'.' | b'_' | b'~' => out.push(byte.into()),
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}
