//! The code that lets someone create the first account.
//!
//! A server without accounts has nobody who could vouch for its first
//! visitor, and being on the same network proves little. Unless its operator
//! chose a setup token, the server makes up a code and writes it to its own
//! log, which only the operator can read.

use rand::Rng;
use std::{
    fmt,
    sync::{Arc, OnceLock},
};
use tracing::warn;

/// Without the letters and digits that are easily taken for each other.
const LETTERS: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
const GROUPS: usize = 3;
const GROUP: usize = 4;

/// Made up when it is first needed, and the same until the server stops.
#[derive(Clone, Default)]
pub struct SetupCode(Arc<OnceLock<String>>);

impl SetupCode {
    /// Makes up the code and writes it to the log, once.
    pub fn announce(&self) {
        self.code();
    }

    /// Whether this is the code, whatever its case and separators.
    pub fn matches(&self, given: &str) -> bool {
        same(&plain(self.code()), &plain(given))
    }

    /// The code itself. Show it only to the server's operator.
    pub fn code(&self) -> &str {
        self.0.get_or_init(|| {
            let code = make_up();
            warn!(
                "This server has no accounts. Its setup code is {code}. \
                 Enter it in Ferrex to create the first one."
            );
            code
        })
    }
}

impl fmt::Debug for SetupCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let made_up = self.0.get().is_some();
        f.debug_struct("SetupCode")
            .field("made_up", &made_up)
            .finish()
    }
}

fn make_up() -> String {
    let mut random = rand::rng();
    let mut group = || -> String {
        let mut letter =
            || LETTERS[random.random_range(0..LETTERS.len())] as char;
        (0..GROUP).map(|_| letter()).collect()
    };
    let groups: Vec<_> = (0..GROUPS).map(|_| group()).collect();
    groups.join("-")
}

fn plain(code: &str) -> String {
    let letters = code.chars().filter(char::is_ascii_alphanumeric);
    letters.map(|letter| letter.to_ascii_uppercase()).collect()
}

/// Takes as long for a near miss as for a wild guess.
pub fn same(expected: &str, given: &str) -> bool {
    let differences = expected
        .bytes()
        .zip(given.bytes())
        .fold(0, |sum, (a, b)| sum | (a ^ b));
    expected.len() == given.len() && differences == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_accepted_as_people_type_it() {
        let code = SetupCode::default();
        let shown = code.code().to_owned();
        assert_eq!(shown.len(), GROUPS * GROUP + GROUPS - 1);
        assert!(code.matches(&shown));
        assert!(code.matches(&shown.to_lowercase().replace('-', " ")));
        assert_eq!(code.code(), shown, "one code until the server stops");
        for wrong in ["", "-", &shown[1..], &format!("{shown}2")] {
            assert!(!code.matches(wrong), "{wrong}");
        }
        assert!(!SetupCode::default().matches(&shown));
        assert!(!format!("{code:?}").contains(&shown));
    }
}
