//! The server's console, apart from drawing it.
//!
//! The desktop app and the browser draw the same console with different
//! tools. What they have in common lives here.

pub mod activity;
pub mod ask;
pub mod backup;
pub mod clock;
pub mod console;
pub mod health;
pub mod jobs;
pub mod log;
pub mod machine;
pub mod page;
pub mod settings;
pub mod viewing;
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
