//! Slows down guessing.
//!
//! Every network address may fail a few times to sign in and then has to
//! wait. Nothing a visitor sends decides which address counts, and the counts
//! live in this process, so there is nothing to set up and nothing that can
//! be unreachable. Accounts and PINs have their own locks as well, which
//! protect one account against many addresses.
//!
//! Keys of other programs are guarded the same way, wherever they are used.
//! A program that goes on sending one wrong key is badly set up and guesses
//! nothing, and others may share its address. So only different keys count.

use crate::infra::{
    author::address_behind, connections::keys::Given,
    direct_connect::DirectPeer,
};
use axum::{
    body::Body,
    extract::{ConnectInfo, MatchedPath},
    http::{Request, StatusCode, header::RETRY_AFTER},
    middleware::Next,
    response::{IntoResponse, Response},
};
use ferrex_console::browser;
use ferrex_core::api::routes::v1::{auth, setup};
use std::{
    collections::{HashMap, hash_map::RandomState},
    hash::BuildHasher,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tracing::warn;

/// Addresses to remember before the quiet ones are forgotten.
const CROWD: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Limit {
    /// How often it may fail.
    tries: usize,
    /// Within which time.
    within: Duration,
    /// Whether success counts too, for requests that cost the server
    /// something or that nobody needs often.
    every: bool,
}

const fn failures(tries: usize, minutes: u64) -> Limit {
    let within = Duration::from_secs(minutes * 60);
    Limit {
        tries,
        within,
        every: false,
    }
}

const fn requests(tries: usize, minutes: u64) -> Limit {
    let within = Duration::from_secs(minutes * 60);
    Limit {
        tries,
        within,
        every: true,
    }
}

/// A household can share one address, and an app with an expired sign-in
/// tries again by itself, so the limits leave room for both.
fn limit(path: &str) -> Option<Limit> {
    Some(match path {
        auth::LOGIN | auth::device::LOGIN => failures(10, 5),
        browser::ENROLL => requests(20, 5),
        browser::OIDC_LOGIN
        | browser::OIDC_LINK
        | browser::OIDC_PLAYER
        | browser::OIDC_CALLBACK => requests(40, 5),
        auth::device::PIN_LOGIN => failures(20, 5),
        auth::device::PIN_CHALLENGE => requests(120, 5),
        auth::REFRESH => failures(120, 5),
        auth::REGISTER => requests(10, 60),
        setup::CLAIM_START | setup::CLAIM_CONFIRM => requests(20, 5),
        setup::CREATE_ADMIN => requests(10, 15),
        _ => return None,
    })
}

/// Whoever guesses passwords gains nothing by going from the app's door to the
/// browser's.
fn same_door(path: &str) -> &str {
    match path {
        browser::LOGIN | browser::SECURITY | auth::device::LOGIN => auth::LOGIN,
        browser::GO_ON => auth::REFRESH,
        path => path,
    }
}

/// Stands for the path of every request with a key.
const KEYS: &str = "keys";
/// So many different wrong keys are more than a slip.
const WRONG_KEYS: Limit = failures(10, 5);

/// Remembers who failed, and when.
#[derive(Debug, Clone, Default)]
pub struct Attempts(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    seen: Mutex<HashMap<(String, IpAddr), Vec<Try>>>,
    /// Tells keys apart without remembering them.
    marks: RandomState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Try {
    at: Instant,
    /// Which key it was. The same one again is no other try.
    mark: Option<u64>,
}

impl Attempts {
    /// Lets a request through, or says how long to wait.
    pub async fn guard(
        self,
        trusted_proxy: bool,
        request: Request<Body>,
        next: Next,
    ) -> Response {
        let path = request.extensions().get::<MatchedPath>();
        let path = path.map(|path| same_door(path.as_str()).to_owned());
        let guarded = path.and_then(|path| Some((limit(&path)?, path)));
        let given = request.extensions().get::<Given>();
        let mark = given.map(|Given(key)| self.0.marks.hash_one(key));
        let (limit, path, mark) = match (guarded, mark) {
            (Some((limit, path)), _) => (limit, path, None),
            (None, Some(mark)) => (WRONG_KEYS, KEYS.to_owned(), Some(mark)),
            (None, None) => return next.run(request).await,
        };
        let visitor = visitor(&request, trusted_proxy);
        let key = (path, visitor);
        let start = Try {
            at: Instant::now(),
            mark,
        };
        if let Err(wait) = self.begin(&key, limit, start) {
            warn!(%visitor, path = key.0, "too many attempts");
            let seconds = wait.as_secs().max(1);
            let minutes = seconds.div_ceil(60);
            let message = format!(
                "Too many attempts. Try again in {minutes} {}.",
                if minutes == 1 { "minute" } else { "minutes" }
            );
            let wait = [(RETRY_AFTER, seconds.to_string())];
            return (StatusCode::TOO_MANY_REQUESTS, wait, message)
                .into_response();
        }
        let response = next.run(request).await;
        let failed = match mark {
            // The right key can still ask for something that is not there.
            Some(_) => response.status() == StatusCode::UNAUTHORIZED,
            None => is_failure(response.status()),
        };
        if !limit.every && !failed {
            self.forget(&key, start);
        }
        response
    }

    /// Counts a try before anyone knows how it ends, so that a thousand
    /// guesses at the same moment are not all let through. Says how long to
    /// wait if there were too many.
    fn begin(
        &self,
        key: &(String, IpAddr),
        limit: Limit,
        new: Try,
    ) -> Result<(), Duration> {
        let mut seen = self.seen();
        let ago = |one: &Try| new.at.duration_since(one.at);
        if seen.len() >= CROWD && !seen.contains_key(key) {
            let longest = Duration::from_secs(3_600);
            seen.retain(|_, tries| {
                tries.last().is_some_and(|last| ago(last) < longest)
            });
        }
        let tries = seen.entry(key.clone()).or_default();
        tries.retain(|one| ago(one) < limit.within);
        if tries.len() >= limit.tries {
            // One more try becomes free when the oldest is forgotten.
            return Err(limit.within - ago(&tries[0]));
        }
        let known = |one: &Try| new.mark.is_some() && one.mark == new.mark;
        if !tries.iter().any(known) {
            tries.push(new);
        }
        Ok(())
    }

    /// Gives back a try that succeeded.
    fn forget(&self, key: &(String, IpAddr), start: Try) {
        let mut seen = self.seen();
        if let Some(tries) = seen.get_mut(key)
            && let Some(at) = tries.iter().position(|one| *one == start)
        {
            tries.remove(at);
            if tries.is_empty() {
                seen.remove(key);
            }
        }
    }

    fn seen(&self) -> MutexGuard<'_, HashMap<(String, IpAddr), Vec<Try>>> {
        self.0.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Answers that a wrong password, code or token gets.
fn is_failure(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::UNAUTHORIZED
            | StatusCode::FORBIDDEN
            | StatusCode::NOT_FOUND
            | StatusCode::LOCKED
            | StatusCode::TOO_MANY_REQUESTS
    )
}

/// The address that a request comes from.
pub fn address(request: &Request<Body>, trusted_proxy: bool) -> Option<IpAddr> {
    let direct = request.extensions().get::<DirectPeer>().is_some();
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
    let peer = peer.map(|ConnectInfo(peer)| peer.ip());
    address_behind(peer, request.headers(), trusted_proxy && !direct)
}

/// The address that a request counts for.
fn visitor(request: &Request<Body>, trusted_proxy: bool) -> IpAddr {
    let nobody = IpAddr::V6(Ipv6Addr::UNSPECIFIED);
    match address(request, trusted_proxy).unwrap_or(nobody) {
        // One visitor usually has a whole network of these.
        IpAddr::V6(address) => {
            let network = u128::from(address) & (u128::MAX << 64);
            IpAddr::V6(network.into())
        }
        address => address,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(address: &str) -> (String, IpAddr) {
        (auth::LOGIN.into(), address.parse().unwrap())
    }

    fn at(at: Instant) -> Try {
        Try { at, mark: None }
    }

    #[test]
    fn a_visitor_waits_until_the_oldest_failure_is_forgotten() {
        let attempts = Attempts::default();
        let limit = failures(3, 5);
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let begin = |address: &str, seconds| {
            attempts.begin(&key(address), limit, at(after(seconds)))
        };
        for second in [0, 10, 20] {
            assert_eq!(begin("192.0.2.1", second), Ok(()));
        }
        let wait = Err(Duration::from_secs(270));
        assert_eq!(begin("192.0.2.1", 30), wait);
        assert_eq!(begin("192.0.2.2", 30), Ok(()), "someone else");
        assert_eq!(begin("192.0.2.1", 300), Ok(()));
        let wait = Err(Duration::from_secs(9));
        assert_eq!(begin("192.0.2.1", 301), wait, "10 + 300 - 301");
    }

    #[test]
    fn whoever_succeeds_never_has_to_wait() {
        let attempts = Attempts::default();
        let limit = failures(1, 5);
        let (home, now) = (key("192.0.2.1"), Instant::now());
        for _ in 0..5 {
            assert_eq!(attempts.begin(&home, limit, at(now)), Ok(()));
            // A second one at the same moment does not slip through.
            assert!(attempts.begin(&home, limit, at(now)).is_err());
            attempts.forget(&home, at(now));
        }
        assert!(attempts.seen().is_empty());
    }

    #[test]
    fn only_different_keys_are_guesses() {
        let attempts = Attempts::default();
        let (home, now) = (key("192.0.2.1"), Instant::now());
        let begin = |mark| {
            let new = Try {
                at: now,
                mark: Some(mark),
            };
            attempts.begin(&home, WRONG_KEYS, new).is_ok()
        };
        for _ in 0..50 {
            assert!(begin(1), "a program with an old key");
        }
        for mark in 2..=10 {
            assert!(begin(mark));
        }
        assert!(!begin(11));
        assert!(!begin(1), "whoever guesses learns nothing now");
    }

    #[test]
    fn nothing_a_visitor_sends_makes_them_someone_else() {
        let from = |peer: &str, forwarded: &[&str], trusted: bool| {
            let mut request = Request::builder()
                .header("x-device-id", "0e8f6bb0-53b5-4d5c-9b0a-0c3a3a4b1f11");
            for value in forwarded {
                request = request.header("x-forwarded-for", *value);
            }
            let mut request = request.body(Body::empty()).unwrap();
            let peer: SocketAddr = peer.parse().unwrap();
            request.extensions_mut().insert(ConnectInfo(peer));
            visitor(&request, trusted).to_string()
        };
        let (home, claimed) = ("192.0.2.7:4000", "198.51.100.1");
        assert_eq!(from(home, &[claimed], false), "192.0.2.7");
        // The proxy at 192.0.2.7 adds the address it saw as the last one.
        assert_eq!(
            from(home, &["198.51.100.1, 203.0.113.9"], true),
            "203.0.113.9"
        );
        assert_eq!(from(home, &[claimed, "203.0.113.9"], true), "203.0.113.9");
        assert_eq!(from(home, &["nonsense"], true), "192.0.2.7");
        // Rotating through one's own IPv6 network does not help either.
        let (one, two) = ("[2001:db8:1:2::1]:1", "[2001:db8:1:2:ffff::9]:1");
        assert_eq!(from(one, &[], false), from(two, &[], false));
        assert_eq!(from("[::ffff:192.0.2.7]:1", &[], false), "192.0.2.7");
    }
}
