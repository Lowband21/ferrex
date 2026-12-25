//! Keeps keys, passwords and tokens out of the log.
//!
//! Libraries put addresses and headers into their errors, and some of those
//! carry a key. What the server knows to be secret is replaced wherever it
//! appears. The rest is recognised by the name in front of it, and a key for
//! this server by how it begins.

use crate::infra::connections::keys::{BEGIN, LENGTH};
use ferrex_settings::{Settings, Value, catalog};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    io::{self, Write},
    sync::{PoisonError, RwLock},
};

const HIDDEN: &str = "[hidden]";
/// Shorter ones would hide ordinary words.
const SHORTEST: usize = 6;
/// What stands before a secret in an address, a header or a record.
const NAMES: [&str; 12] = [
    "api_key",
    "apikey",
    "api-key",
    "access_token",
    "refresh_token",
    "token",
    "password",
    "passwd",
    "secret",
    "pepper",
    "authorization",
    "bearer",
];

static KNOWN: RwLock<Known> = RwLock::new(Known {
    from: BTreeMap::new(),
    all: Vec::new(),
});

struct Known {
    /// Who told what.
    from: BTreeMap<&'static str, Vec<String>>,
    /// All of it, the longest first, since one can contain another.
    all: Vec<String>,
}

/// Learns the keys and passwords among the settings.
pub fn learn(settings: &Settings) {
    let secrets = catalog::settings()
        .filter(|setting| setting.kind.is_secret())
        .filter_map(|setting| match settings.value(setting) {
            Value::Text(text) => Some(text),
            _ => None,
        })
        .chain(
            settings
                .get(&catalog::database::ADDRESS)
                .as_deref()
                .and_then(password),
        );
    remember("settings", secrets);
}

/// Learns what else must not be written down. It takes the place of what the
/// same part of the server said before.
pub fn remember(from: &'static str, secrets: impl Iterator<Item = String>) {
    let secrets = secrets.filter(|text| text.len() >= SHORTEST).collect();
    let mut known = KNOWN.write().unwrap_or_else(PoisonError::into_inner);
    known.from.insert(from, secrets);
    let mut all: Vec<String> = known.from.values().flatten().cloned().collect();
    all.sort_by_key(|text| std::cmp::Reverse(text.len()));
    known.all = all;
}

fn password(address: &str) -> Option<String> {
    let (_, rest) = address.split_once("://")?;
    let (sign_in, _) = rest.rsplit_once('@')?;
    Some(sign_in.split_once(':')?.1.to_owned())
}

/// The value of something that has a name.
pub fn hide_in(name: &str, value: &str) -> String {
    let name = name.to_lowercase();
    let secret = NAMES.iter().any(|secret| name.ends_with(secret));
    if secret && !value.is_empty() && !is_harmless(value) {
        return HIDDEN.into();
    }
    hide(value)
}

/// `token=false` or `secret=None` say something and give nothing away.
fn is_harmless(value: &str) -> bool {
    matches!(value, "true" | "false" | "None" | "null" | "0")
}

/// The same text without anything secret.
pub fn hide(text: &str) -> String {
    let known = KNOWN.read().unwrap_or_else(PoisonError::into_inner);
    let mut text = Cow::Borrowed(text);
    for secret in &known.all {
        if text.contains(secret.as_str()) {
            text = Cow::Owned(text.replace(secret.as_str(), HIDDEN));
        }
    }
    let text = without_sign_in(&text);
    let text = without_keys(&text);
    without_named(&text)
}

/// Keys for this server are hidden wherever they stand.
fn without_keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(BEGIN) {
        out.push_str(&rest[..at]);
        let key = &rest[at + BEGIN.len()..];
        let other = |c: char| !c.is_ascii_alphanumeric();
        let end = key.find(other).unwrap_or(key.len());
        // Our own code begins the same way, as in `ferrex_server::infra`.
        out.push_str(if end < LENGTH { BEGIN } else { HIDDEN });
        rest = if end < LENGTH { key } else { &key[end..] };
    }
    out + rest
}

/// `postgres://ferrex:password@host` without the password.
fn without_sign_in(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '"' | '?'))
            .unwrap_or(after.len());
        rest = after;
        if let Some((sign_in, _)) = after[..end].rsplit_once('@')
            && let Some((name, _)) = sign_in.split_once(':')
        {
            out.push_str(name);
            out.push(':');
            out.push_str(HIDDEN);
            rest = &after[sign_in.len()..];
        }
    }
    out + rest
}

/// `api_key=0123` and `Bearer 0123` without the numbers.
fn without_named(text: &str) -> String {
    // Lowering only ASCII keeps every position the same.
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    let mut from = 0;
    while let Some((at, name)) = NAMES
        .iter()
        .filter_map(|name| Some((lower[from..].find(name)? + from, name)))
        .min_by_key(|(at, name)| (*at, std::cmp::Reverse(name.len())))
    {
        let after = at + name.len();
        from = after;
        let rest = &text[after..];
        let gap = rest
            .find(|c: char| !matches!(c, '=' | ':' | '"' | '\'' | ' '))
            .unwrap_or(rest.len());
        let between = &rest[..gap];
        // "a token expired" is a sentence, "token: abc" is not.
        let named = between.contains(['=', ':'])
            || (*name == "bearer" && between == " ");
        if !named {
            continue;
        }
        let start = after + gap;
        let mut end = start
            + text[start..]
                .find(|c: char| {
                    c.is_whitespace()
                        || matches!(c, '&' | '"' | '\'' | ',' | ')' | '}')
                })
                .unwrap_or(text.len() - start);
        // `Authorization: Bearer abc` has its secret one word later.
        if text[start..end].eq_ignore_ascii_case("bearer")
            || text[start..end].eq_ignore_ascii_case("basic")
        {
            let more = text[end..].trim_start();
            let next = text.len() - more.len();
            end = next
                + more
                    .find(|c: char| {
                        c.is_whitespace() || matches!(c, '"' | '\'')
                    })
                    .unwrap_or(more.len());
        }
        let value = &text[start..end];
        if value.is_empty() || value == HIDDEN || is_harmless(value) {
            continue;
        }
        out.push_str(&text[done..start]);
        out.push_str(HIDDEN);
        done = end;
        from = end;
    }
    out.push_str(&text[done..]);
    out
}

/// Writes to the standard output, which a system or container may keep.
#[derive(Debug, Clone, Copy)]
pub struct Clean;

impl Write for Clean {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Every line arrives here in one piece.
        let text = hide(&String::from_utf8_lossy(bytes));
        io::stdout().lock().write_all(text.as_bytes())?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().lock().flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_that_opens_a_door_is_written_down() {
        let hidden = [
            (
                "error for url (https://api.example/3/movie?api_key=0f1e&page=2)",
                "error for url (https://api.example/3/movie?api_key=[hidden]&page=2)",
            ),
            (
                "Connecting to postgres://ferrex:p@ss/w@db/ferrex",
                "Connecting to postgres://ferrex:[hidden]@ss/w@db/ferrex",
            ),
            ("Authorization: Bearer abc.def", "Authorization: [hidden]"),
            ("used bearer abc.def twice", "used bearer [hidden] twice"),
            (
                r#"{"token":"abc","id":3}"#,
                r#"{"token":"[hidden]","id":3}"#,
            ),
            ("Ärger: password = abc", "Ärger: password = [hidden]"),
            (
                "asked with ferrex_abcdefghijklmnopqrstuvwxyz234567, twice",
                "asked with [hidden], twice",
            ),
        ];
        for (text, clean) in hidden {
            assert_eq!(hide(text), clean);
        }
        for harmless in [
            "the refresh token expired",
            "remember_token=false",
            "see https://example.org/a?b=c",
            "3 passwords were changed",
            "ferrex_server::infra::needs looks at ferrex_core",
        ] {
            assert_eq!(hide(harmless), harmless);
        }
        assert_eq!(hide_in("setup_token", "abc"), "[hidden]");
        assert_eq!(hide_in("token_age", "3 days"), "3 days");
    }
}
