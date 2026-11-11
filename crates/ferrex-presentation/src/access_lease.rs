//! The v2 content-access lease (D6, user plan section 2.5): the one validator
//! desktop and Android run on a `/api/v1/users/me/content-access` response.
//!
//! Ported from Android's `validateVerification` (`ContentAccessLease.kt`). The
//! host sends a fresh nonce with `x-ferrex-content-lease: 2`, reads the start
//! of the request on its suspend-inclusive clock and, after decoding the
//! response, reads [`Now`] once more. The server echoes the nonce and its own
//! clock reading (`server_now`). The lease then lasts the server's remaining
//! validity `expires_at - server_now`, shrunk by a 1001/1000 drift budget and
//! counted from the request's start on `Now::mono_us`, so neither the client's
//! wall clock nor the round trip can lengthen it, and a suspend shortens it.
//!
//! The model is an assumption, not a measured device guarantee: a stable server
//! clock that advances at most 1001/1000 of the client's elapsed time. An
//! offline server wall-clock jump cannot be observed, and a nonce cannot
//! authenticate a malicious plaintext transport.
//!
//! A response without a `lease` key comes from a server that predates v2. It
//! is judged by the client's wall clock, as Android does, unless this session
//! already holds a v2 lease (no downgrade).

use crate::core::Now;
use serde::{Deserialize, Serialize};

/// The longest verification interval a snapshot may carry: 24 hours.
pub const MAX_VERIFICATION_NANOS: i128 = 86_400 * 1_000_000_000;

/// The longest round trip a lease tolerates, inclusive: 10 seconds.
pub const MAX_VERIFICATION_RTT_US: u64 = 10_000_000;

/// The only lease version this validator accepts.
pub const LEASE_VERSION: i64 = 2;

/// A content-access snapshot as the server sent it. Its two date-times stay
/// RFC 3339 text: the validator parses them, exactly, itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AccessSnapshot {
    /// Account the snapshot was issued to.
    pub account_id: String,
    /// Server that issued it.
    pub server_id: String,
    /// Access-policy revision; positive.
    pub policy_revision: i64,
    /// Content-corpus revision; positive.
    pub corpus_revision: i64,
    /// Libraries the account may browse.
    pub permitted_library_ids: Vec<String>,
    /// When the server verified access (RFC 3339).
    pub verified_at: String,
    /// When the verification lapses (RFC 3339), at most 24 hours later.
    pub expires_at: String,
}

/// The response's `lease` field, as the host decoded it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum LeaseReply {
    /// No `lease` key: a server without v2 leases.
    Absent,
    /// A `lease` key whose value is JSON null.
    Null,
    /// A decoded lease object.
    Lease {
        /// Lease protocol version; only 2 is accepted.
        version: i64,
        /// The nonce the server read from the request.
        request_nonce: String,
        /// The server's clock reading after it built the snapshot (RFC 3339).
        server_now: String,
    },
}

/// What the host recorded when it sent the verification request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RequestReceipt {
    /// The request's nonce: 32 lowercase hexadecimal digits.
    pub nonce: String,
    /// `Now::mono_us` read just before the request was sent.
    pub started_mono_us: u64,
    /// This session already holds a v2 lease, so a lease-less answer is a
    /// downgrade and is refused.
    pub requires_v2: bool,
}

/// The session the request was sent for, as the host sees it when it reads
/// [`Now`] after decoding the response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SessionCheck {
    /// The signed-in account; the snapshot must name it.
    pub account_id: String,
    /// The host's own fences still hold: the same server, login and request
    /// generation, and a well-formed session identity. A late response to a
    /// replaced session is stale.
    pub current: bool,
}

/// Why a verification response grants nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum VerificationFailure {
    /// The session holds a v2 lease and the response carries none.
    MissingV2,
    /// The `lease` field is null or has another version.
    Protocol,
    /// The receipt's nonce is malformed or the lease echoes another one.
    Nonce,
    /// The snapshot's identity, revisions or verification interval is invalid.
    Interval,
    /// `server_now` does not parse or lies outside the verification interval.
    ServerTime,
    /// The round trip ran backwards or took longer than 10 seconds.
    RoundTrip,
    /// The lease's deadline had already passed when the response was read.
    Expired,
    /// The session changed, or the snapshot names another account.
    Stale,
    /// A lease-less response that the client's wall clock does not place inside
    /// its verification interval.
    LegacyClock,
}

/// How long an accepted verification stays current.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum AccessGrant {
    /// A v2 lease, counted on the suspend-inclusive clock only.
    Lease {
        /// `Now::mono_us` when the response was read.
        received_mono_us: u64,
        /// The first `Now::mono_us` at which the lease has lapsed.
        deadline_mono_us: u64,
    },
    /// A lease-less response, judged by the wall clock on millisecond bounds.
    Legacy {
        /// The first `Now::unix_ms` at or after `verified_at`.
        not_before_unix_ms: i64,
        /// `expires_at` truncated to milliseconds; current strictly before it.
        expires_unix_ms: i64,
    },
}

impl AccessGrant {
    /// Whether the grant is current at host time `now`. A lease ignores the
    /// wall clock entirely; a clock reading before the response was read
    /// grants nothing (Android additionally latches that closed).
    pub fn is_current(&self, now: Now) -> bool {
        match *self {
            Self::Lease {
                received_mono_us,
                deadline_mono_us,
            } => {
                received_mono_us <= now.mono_us
                    && now.mono_us < deadline_mono_us
            }
            Self::Legacy {
                not_before_unix_ms,
                expires_unix_ms,
            } => {
                not_before_unix_ms <= now.unix_ms
                    && now.unix_ms < expires_unix_ms
            }
        }
    }

    /// Whether this is a v2 lease.
    pub fn is_lease(&self) -> bool {
        matches!(self, Self::Lease { .. })
    }
}

/// The validator's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum AccessVerdict {
    /// The snapshot is admitted for as long as the grant lasts.
    Accepted {
        /// How long it stays current.
        grant: AccessGrant,
    },
    /// The response grants nothing.
    Rejected {
        /// Why.
        reason: VerificationFailure,
    },
}

/// The verification interval `[verified_at, expires_at)` in nanoseconds since
/// the Unix epoch, or `None` when the snapshot's identity or revisions are
/// invalid, a date-time does not parse, or the interval is empty, negative or
/// longer than 24 hours.
pub fn verification_window(snapshot: &AccessSnapshot) -> Option<(i128, i128)> {
    if blank(&snapshot.account_id)
        || blank(&snapshot.server_id)
        || snapshot.policy_revision <= 0
        || snapshot.corpus_revision <= 0
        || snapshot.permitted_library_ids.iter().any(|id| blank(id))
    {
        return None;
    }
    let verified = parse_utc_nanos(&snapshot.verified_at)?;
    let expires = parse_utc_nanos(&snapshot.expires_at)?;
    let interval = expires - verified;
    (interval > 0 && interval <= MAX_VERIFICATION_NANOS)
        .then_some((verified, expires))
}

/// Judge one verification response. The host reads `now` after decoding the
/// response body and evaluates `session.current` with it.
///
/// The checks run in Android's order, which decides the reason when several
/// fail: the session, the interval, then either the legacy wall-clock check or
/// the lease's protocol, nonce, server clock, round trip and deadline. Android
/// also re-reads its session fence after the round trip; here the host reads it
/// once, alongside `now`.
pub fn validate_verification(
    snapshot: &AccessSnapshot,
    lease: &LeaseReply,
    receipt: &RequestReceipt,
    session: &SessionCheck,
    now: Now,
) -> AccessVerdict {
    match verdict(snapshot, lease, receipt, session, now) {
        Ok(grant) => AccessVerdict::Accepted { grant },
        Err(reason) => AccessVerdict::Rejected { reason },
    }
}

fn verdict(
    snapshot: &AccessSnapshot,
    lease: &LeaseReply,
    receipt: &RequestReceipt,
    session: &SessionCheck,
    now: Now,
) -> Result<AccessGrant, VerificationFailure> {
    use VerificationFailure as F;
    if !session.current || snapshot.account_id != session.account_id {
        return Err(F::Stale);
    }
    let (verified, expires) =
        verification_window(snapshot).ok_or(F::Interval)?;
    let (request_nonce, server_now) = match lease {
        LeaseReply::Absent => {
            if receipt.requires_v2 {
                return Err(F::MissingV2);
            }
            return legacy_grant(verified, expires, now).ok_or(F::LegacyClock);
        }
        LeaseReply::Null => return Err(F::Protocol),
        LeaseReply::Lease { version, .. } if *version != LEASE_VERSION => {
            return Err(F::Protocol);
        }
        LeaseReply::Lease {
            request_nonce,
            server_now,
            ..
        } => (request_nonce, server_now),
    };
    if !well_formed_nonce(&receipt.nonce) || *request_nonce != receipt.nonce {
        return Err(F::Nonce);
    }
    let server_now = parse_utc_nanos(server_now).ok_or(F::ServerTime)?;
    if server_now < verified || server_now >= expires {
        return Err(F::ServerTime);
    }
    let start = receipt.started_mono_us;
    let deadline = start
        .checked_add(budget_us(expires - server_now))
        .ok_or(F::Expired)?;
    let received = now.mono_us;
    let rtt = received.checked_sub(start).ok_or(F::RoundTrip)?;
    if rtt > MAX_VERIFICATION_RTT_US {
        return Err(F::RoundTrip);
    }
    if deadline <= received {
        return Err(F::Expired);
    }
    Ok(AccessGrant::Lease {
        received_mono_us: received,
        deadline_mono_us: deadline,
    })
}

/// The lease's length in whole microseconds for `remaining` server
/// nanoseconds (positive, at most 24 hours).
///
/// Android computes `remaining * 1000 / 1001` nanoseconds without overflow and
/// counts it from a nanosecond start. On microsecond host time the deadline is
/// rounded up to the next whole microsecond: for a microsecond start and
/// microsecond readings, `reading < start + ceil(budget / 1000)` holds exactly
/// when Android's nanosecond `reading < start + budget` does.
fn budget_us(remaining: i128) -> u64 {
    let budget_ns =
        (remaining / 1001) * 1000 + ((remaining % 1001) * 1000) / 1001;
    // At most 24 hours of nanoseconds, so the conversion cannot fail.
    u64::try_from((budget_ns + 999) / 1000).unwrap_or(u64::MAX)
}

/// Android's legacy check: `verified_at <= now` exactly, and
/// `verified_ms <= now_ms < expires_ms` on millisecond-truncated bounds. The
/// host's wall clock is whole milliseconds, read as that exact instant.
fn legacy_grant(
    verified: i128,
    expires: i128,
    now: Now,
) -> Option<AccessGrant> {
    let grant = AccessGrant::Legacy {
        not_before_unix_ms: i64::try_from(-(-verified).div_euclid(1_000_000))
            .ok()?,
        expires_unix_ms: i64::try_from(expires.div_euclid(1_000_000)).ok()?,
    };
    grant.is_current(now).then_some(grant)
}

fn well_formed_nonce(nonce: &str) -> bool {
    nonce.len() == 32
        && nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Android's `isBlank`: empty or only whitespace.
fn blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// Nanoseconds since the Unix epoch for an RFC 3339 date-time, or `None`.
///
/// Accepted: `YYYY-MM-DDTHH:MM:SS`, an optional `.` with one to nine
/// fractional digits, then `Z` or a `+HH:MM` / `-HH:MM` offset; `T` and `Z`
/// in either case; years 0000 to 9999. Refused, and so never current: leap
/// second 60, an offset with seconds, signed or longer years, and anything
/// else. The server writes `YYYY-MM-DDTHH:MM:SS[.fraction]Z`.
pub fn parse_utc_nanos(text: &str) -> Option<i128> {
    let b = text.as_bytes();
    let digits = |from: usize, to: usize| -> Option<i64> {
        let part = b.get(from..to)?;
        part.iter().try_fold(0i64, |value, &d| {
            d.is_ascii_digit().then(|| value * 10 + i64::from(d - b'0'))
        })
    };
    let at = |index: usize, wanted: &[u8]| {
        b.get(index).is_some_and(|c| wanted.contains(c))
    };
    if !(at(4, b"-")
        && at(7, b"-")
        && at(10, b"Tt")
        && at(13, b":")
        && at(16, b":"))
    {
        return None;
    }
    let (year, month, day) = (digits(0, 4)?, digits(5, 7)?, digits(8, 10)?);
    let (hour, minute, second) =
        (digits(11, 13)?, digits(14, 16)?, digits(17, 19)?);
    let mut index = 19;
    let mut fraction = 0i64;
    if at(index, b".") {
        let first = index + 1;
        index = first;
        while b.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        let count = index - first;
        if !(1..=9).contains(&count) {
            return None;
        }
        fraction = digits(first, index)? * 10i64.pow((9 - count) as u32);
    }
    let offset = match b.get(index) {
        Some(b'Z' | b'z') if b.len() == index + 1 => 0,
        Some(sign @ (b'+' | b'-'))
            if b.len() == index + 6 && at(index + 3, b":") =>
        {
            let (hours, minutes) =
                (digits(index + 1, index + 3)?, digits(index + 4, index + 6)?);
            if hours > 23 || minutes > 59 {
                return None;
            }
            let seconds = hours * 3600 + minutes * 60;
            if *sign == b'-' { -seconds } else { seconds }
        }
        _ => return None,
    };
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let seconds = days_from_civil(year, month, day) * 86_400
        + hour * 3600
        + minute * 60
        + second
        - offset;
    Some(i128::from(seconds) * 1_000_000_000 + i128::from(fraction))
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era =
        year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// A host's snapshot paired with the grant its verdict gave it. Desktop-only
/// (it never crosses the boundary) and process memory only: it is neither
/// serialized nor restored, so a lease cannot outlive the process that
/// measured it. It reads as its snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessReceipt<S> {
    snapshot: S,
    grant: AccessGrant,
}

impl<S> AccessReceipt<S> {
    /// Pair an accepted snapshot with its grant.
    pub fn new(snapshot: S, grant: AccessGrant) -> Self {
        Self { snapshot, grant }
    }

    /// Whether the snapshot is still current at host time `now`.
    pub fn is_current(&self, now: Now) -> bool {
        self.grant.is_current(now)
    }

    /// The grant the verdict gave.
    pub fn grant(&self) -> AccessGrant {
        self.grant
    }

    /// The snapshot.
    pub fn snapshot(&self) -> &S {
        &self.snapshot
    }
}

impl<S> core::ops::Deref for AccessReceipt<S> {
    type Target = S;

    fn deref(&self) -> &S {
        &self.snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_times_parse_exactly_and_refuse_what_the_server_never_writes() {
        let base = parse_utc_nanos("2026-10-12T12:00:00Z").unwrap();
        assert_eq!(base, 1_791_806_400 * 1_000_000_000);
        assert_eq!(parse_utc_nanos("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_utc_nanos("1969-12-31T23:59:59.999999999Z"), Some(-1));
        assert_eq!(
            parse_utc_nanos("2026-10-12t12:00:00.5z"),
            Some(base + 500_000_000)
        );
        assert_eq!(
            parse_utc_nanos("2026-10-12T12:00:00.123456789Z"),
            Some(base + 123_456_789)
        );
        assert_eq!(parse_utc_nanos("2026-10-12T14:30:00+02:30"), Some(base));
        assert_eq!(parse_utc_nanos("2026-10-12T09:00:00-03:00"), Some(base));
        assert_eq!(
            parse_utc_nanos("2024-02-29T00:00:00Z"),
            Some(1_709_164_800 * 1_000_000_000)
        );
        for bad in [
            "",
            "bad",
            "2026-10-12T12:00:00",
            "2026-10-12 12:00:00Z",
            "2026-10-12T12:00:00.Z",
            "2026-10-12T12:00:00.1234567890Z",
            "2026-10-12T12:00:60Z",
            "2026-10-12T24:00:00Z",
            "2026-13-12T12:00:00Z",
            "2025-02-29T12:00:00Z",
            "2026-10-12T12:00:00+02:00:00",
            "2026-10-12T12:00:00+24:00",
            "+1000000000-12-31T23:59:59.999999999Z",
            "2026-10-12T12:00:00Z ",
            "2026-1a-12T12:00:00Z",
        ] {
            assert_eq!(parse_utc_nanos(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_budget_is_the_rational_deadline_rounded_up_to_a_microsecond() {
        for remaining in [
            1i128,
            1000,
            1001,
            1002,
            1_000_000_001,
            MAX_VERIFICATION_NANOS,
        ] {
            let exact = remaining * 1000 / 1001;
            assert_eq!(
                i128::from(budget_us(remaining)),
                (exact + 999) / 1000,
                "{remaining}"
            );
        }
        assert_eq!(budget_us(1), 0);
        assert_eq!(budget_us(1002), 1);
    }
}
