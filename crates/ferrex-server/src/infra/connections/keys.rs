//! Keys that other programs use instead of an account.
//!
//! Only the hash of a key is kept, in `connections.toml` and not in the
//! database. There it outlives a database that is lost, whoever has the
//! machine can revoke it without the console, and nobody has to ask the
//! database whose key it is.

use super::{ChangeError, Connections, file::Entry};
use crate::infra::{
    app_state::AppState,
    config::store::Author,
    needs::{self, Found},
};
use axum::{
    extract::Request,
    http::{
        HeaderMap, Uri,
        header::{AUTHORIZATION, USER_AGENT},
        uri::PathAndQuery,
    },
    middleware::Next,
    response::Response,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use ferrex_console::{
    connections::{May, NewKey, Part, WantedKey},
    health::Weight,
};
use ferrex_core::domain::server_changes::Target;
use rand::Rng;
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{fmt, net::IpAddr};
use uuid::Uuid;

/// How every key begins, so that it is recognised wherever it turns up.
pub const BEGIN: &str = "ferrex_";
/// Five bits each, which nobody can guess.
pub(super) const LETTERS: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
/// How many of them follow.
pub const LENGTH: usize = 32;
/// How a hash begins, in case there is a better way one day.
const HASHED: &str = "sha256:";
const HEADER: &str = "x-api-key";
const PARAMETER: &str = "apikey";

/// A key as the file has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Key {
    /// What people call it.
    pub name: String,
    /// What it opens.
    #[serde(deserialize_with = "one_of_ours")]
    pub may: May,
    /// `sha256:` and the hash of the key in hexadecimal digits.
    pub hash: String,
    /// When it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_at: Option<DateTime<Utc>>,
    /// The administrator who made it. Nobody, if somebody with access to the
    /// machine wrote it into the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_by: Option<Author>,
}

/// A slip of the pen must not pass for something that a newer server knows.
fn one_of_ours<'de, D: Deserializer<'de>>(from: D) -> Result<May, D::Error> {
    match May::deserialize(from)? {
        May::Unknown => Err(D::Error::custom(
            "`may` has to be \"look\", \"scan\" or \"everything\"",
        )),
        may => Ok(may),
    }
}

impl Entry for Key {
    const GROUP: &'static str = "keys";
    const ACTIONS: [&'static str; 3] = [
        "connection.make_key",
        "connection.change_key",
        "connection.revoke_key",
    ];

    fn check(&self) -> Result<(), String> {
        check_hash(&self.hash)?;
        if matches!(self.may, May::Music(_))
            && self.made_by.as_ref().and_then(|a| a.id).is_none()
        {
            return Err(
                "A music key must name the administrator who created it".into(),
            );
        }
        super::check_name(&self.name)
    }

    fn called(&self) -> String {
        format!("the key {}", self.name)
    }

    fn target(&self, id: &str) -> Target {
        Target::key(id, &self.name)
    }

    fn values(&self) -> Value {
        json!({
            "name": self.name,
            "opens": self.may.title(),
            "made_by": self.made_by.as_ref().map(|by| &by.name),
        })
    }

    fn secrets_in(&self, after: &Self) -> Vec<(&'static str, bool)> {
        vec![("new_key", self.hash != after.hash)]
    }
}

/// Somebody may have written it by hand.
pub(super) fn check_hash(hash: &str) -> Result<(), String> {
    let digits = hash.strip_prefix(HASHED).unwrap_or_default();
    let whole = digits.len() == 64
        && digits
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if whole {
        return Ok(());
    }
    Err(format!(
        "`hash` has to be \"{HASHED}\" and 64 hexadecimal digits"
    ))
}

impl Key {
    /// Who stands behind it: the administrator who made it, for as long as
    /// they are one. If it was written into the file by hand, it is the
    /// administrator who was here first.
    pub fn stands(&self, administrators: &[Uuid]) -> Option<Uuid> {
        match &self.made_by {
            Some(by) => by.id.filter(|id| administrators.contains(id)),
            None => administrators.first().copied(),
        }
    }

    /// Why it does not work, if nobody stands behind it.
    pub fn problem(&self, administrators: &[Uuid]) -> Option<String> {
        if self.stands(administrators).is_some() {
            return None;
        }
        Some(self.made_by.as_ref().map_or_else(
            || "This server has no administrator".into(),
            |by| format!("{}, who made it, is no administrator now", by.name),
        ))
    }
}

/// Everybody who may do everything here, those who came first at the front.
pub async fn administrators(pool: &PgPool) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar!(
        "SELECT u.id FROM users u
         WHERE u.is_active AND EXISTS (
             SELECT 1 FROM user_roles ur
             JOIN roles r ON r.id = ur.role_id
             WHERE ur.user_id = u.id AND r.name = 'admin'
         )
         ORDER BY u.created_at, u.id"
    )
    .fetch_all(pool)
    .await
}

/// Keys that stopped working, if the database answers.
pub(super) async fn needs(state: &AppState) -> Option<Vec<Found>> {
    let now = state.connections().now();
    if now.keys.is_empty() {
        return Some(Vec::new());
    }
    let database = state.postgres();
    let all = needs::stored(administrators(database.pool())).await?;
    let lost = now.keys.iter().filter_map(|(id, key)| {
        let why = key.problem(&all)?;
        Some(Found {
            key: format!("connection:{id}"),
            weight: Weight::Attention,
            title: format!("The key {} does not work any more", key.name),
            detail: format!(
                "{why}. Make a new key for the program and revoke this one."
            ),
            remedy: super::opens(Part::Key, id),
            unnamed: None,
        })
    });
    Some(lost.collect())
}

/// When a key was used last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Use {
    /// When.
    pub at: DateTime<Utc>,
    /// From which address.
    pub from: Option<IpAddr>,
    /// What the program calls itself.
    pub by: Option<String>,
}

pub(super) fn hash(key: &str) -> String {
    format!("{HASHED}{:x}", Sha256::digest(key.as_bytes()))
}

pub(super) fn make_up() -> String {
    let mut random = rand::rng();
    let letters = (0..LENGTH)
        .map(|_| LETTERS[random.random_range(0..LETTERS.len())] as char);
    BEGIN.chars().chain(letters).collect()
}

impl Connections {
    /// Makes a key. Only the answer ever has it.
    pub fn make_key(
        &self,
        wanted: &WantedKey,
        by: Author,
    ) -> Result<NewKey, ChangeError> {
        let key = make_up();
        let name = wanted.name.trim().to_owned();
        let entry = Key {
            name: name.clone(),
            may: wanted.may,
            hash: hash(&key),
            made_at: Some(Utc::now()),
            made_by: Some(by),
        };
        if wanted.may == May::Unknown {
            return Err(ChangeError::refused("There is no such kind of key"));
        }
        entry.check().map_err(ChangeError::Refused)?;
        let id = self.change(|all| {
            if all.keys.values().any(|one| super::same(&one.name, &name)) {
                let why = format!("There is a key called {name} already");
                return Err(ChangeError::Refused(why));
            }
            let id = super::new_id(&name, |id| all.keys.contains_key(id));
            all.keys.insert(id.clone(), entry);
            Ok(id)
        })?;
        Ok(NewKey { id, key })
    }

    /// Revokes a key. The next request with it is refused.
    pub fn revoke_key(&self, id: &str) -> Result<Key, ChangeError> {
        let key =
            self.change(|all| all.keys.remove(id).ok_or(ChangeError::Gone))?;
        self.note(|seen| seen.keys.remove(id).is_some());
        Ok(key)
    }

    /// Whose key this is.
    pub fn find_key(&self, key: &str) -> Option<(String, Key)> {
        let hash = hash(key);
        let now = self.now();
        let mut all = now.keys.iter();
        let found = all.find(|(_, one)| one.hash == hash);
        found.map(|(id, one)| (id.clone(), one.clone()))
    }

    /// Remembers that a key was used.
    pub fn key_was_used(&self, id: &str, how: Use) {
        self.note(|seen| {
            seen.keys.insert(id.to_owned(), how);
            true
        });
    }

    /// When a key was used last.
    pub fn last_use(&self, id: &str) -> Option<Use> {
        self.seen(|seen| seen.keys.get(id).cloned())
    }
}

/// The key that came with a request. It is nowhere else in the request any
/// more, so that nothing can write it down.
#[derive(Clone, PartialEq, Eq)]
pub struct Given(pub String);

impl fmt::Debug for Given {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Given([hidden])")
    }
}

/// More than one credential is an error for OpenSubsonic. Preserve that
/// fact without retaining any extra credential or putting one in the URI.
#[derive(Clone, Copy)]
pub(crate) struct ConflictingKeys;

/// Takes the key out of a request before anything else looks at it.
pub async fn take_out(mut request: Request, next: Next) -> Response {
    if request.uri().path().starts_with("/rest/") {
        let keys = url::form_urlencoded::parse(
            request.uri().query().unwrap_or_default().as_bytes(),
        )
        .filter(|(k, _)| k.eq_ignore_ascii_case(PARAMETER))
        .count()
            + request.headers().get_all(HEADER).iter().count();
        if keys > 1 || request.headers().contains_key(AUTHORIZATION) {
            request.extensions_mut().insert(ConflictingKeys);
        }
    }
    let in_address = out_of_address(request.uri_mut());
    let in_header = out_of_headers(request.headers_mut());
    if let Some(key) = in_header.or(in_address) {
        request.extensions_mut().insert(Given(key));
    }
    next.run(request).await
}

/// Takes `apikey` out of an address, however it is written.
fn out_of_address(address: &mut Uri) -> Option<String> {
    let query = address.query()?;
    let mut key = None;
    let rest: Vec<&str> = query
        .split('&')
        .filter(|part| {
            // Use the same decoding as the endpoint. Otherwise an escaped
            // spelling of the parameter can reach a redirect or take part
            // in authentication without being removed here.
            let Some((name, value)) =
                url::form_urlencoded::parse(part.as_bytes()).next()
            else {
                return true;
            };
            if name.eq_ignore_ascii_case(PARAMETER) {
                key = Some(value.into_owned());
                return false;
            }
            true
        })
        .collect();
    let key = key?;
    let path = address.path();
    let left = match rest.join("&").as_str() {
        "" => path.to_owned(),
        rest => format!("{path}?{rest}"),
    };
    let mut parts = address.clone().into_parts();
    // Less of a valid address is one as well.
    parts.path_and_query = PathAndQuery::try_from(left).ok();
    *address = Uri::from_parts(parts).unwrap_or_default();
    Some(key)
}

fn out_of_headers(headers: &mut HeaderMap) -> Option<String> {
    if let Some(key) = headers.remove(HEADER) {
        return Some(String::from_utf8_lossy(key.as_bytes()).into_owned());
    }
    // Some programs can only send a name and a password. A proxy in front of
    // us may have passwords of its own, so only one of ours counts.
    let basic = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let basic = basic.strip_prefix("Basic ")?;
    let sign_in = STANDARD.decode(basic.trim()).ok()?;
    let sign_in = String::from_utf8(sign_in).ok()?;
    let (_, password) = sign_in.split_once(':')?;
    let key = password.starts_with(BEGIN).then(|| password.to_owned())?;
    headers.remove(AUTHORIZATION);
    Some(key)
}

/// What a program calls itself, without everything it can do.
pub fn program(headers: &HeaderMap) -> Option<String> {
    let name = headers.get(USER_AGENT)?.to_str().ok()?;
    let name = name.split_whitespace().next()?;
    Some(name.chars().take(60).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn a_key_in_the_address_is_taken_out_of_it() {
        for (before, after, key) in [
            ("/a?apikey=k", "/a", Some("k")),
            ("/rest/ping?api%4Bey=f%65&v=1", "/rest/ping?v=1", Some("fe")),
            ("/a?apiKey=k&days=3", "/a?days=3", Some("k")),
            ("/a?x=1&APIKEY=k&y=%26", "/a?x=1&y=%26", Some("k")),
            ("/a?apikey", "/a", Some("")),
            ("http://b:1/a?apikey=k", "http://b:1/a", Some("k")),
            ("/a?my_apikey=k", "/a?my_apikey=k", None),
            ("/apikey=k", "/apikey=k", None),
        ] {
            let mut address: Uri = before.parse().unwrap();
            assert_eq!(out_of_address(&mut address).as_deref(), key);
            assert_eq!(address, after, "{before}");
        }
    }

    #[test]
    fn a_password_counts_only_if_it_is_a_key_of_ours() {
        let given = |password: &str| {
            let sign_in = STANDARD.encode(format!("ferrex:{password}"));
            let value = format!("Basic {sign_in}").parse().unwrap();
            let mut headers = HeaderMap::from_iter([(AUTHORIZATION, value)]);
            let key = out_of_headers(&mut headers);
            (key, headers.contains_key(AUTHORIZATION))
        };
        let key = make_up();
        assert_eq!(given(&key), (Some(key), false));
        assert_eq!(given("of the proxy"), (None, true));

        let mut both = HeaderMap::new();
        both.insert(HEADER, HeaderValue::from_static("abc"));
        both.insert(AUTHORIZATION, HeaderValue::from_static("Bearer x"));
        assert_eq!(out_of_headers(&mut both).as_deref(), Some("abc"));
        assert!(!both.contains_key(HEADER));
    }

    #[test]
    fn a_key_is_long_and_never_the_same() {
        let (one, other) = (make_up(), make_up());
        assert_ne!(one, other);
        assert_eq!(one.len(), BEGIN.len() + LENGTH);
        assert!(!format!("{:?}", Given(one.clone())).contains(&one));
    }
}
