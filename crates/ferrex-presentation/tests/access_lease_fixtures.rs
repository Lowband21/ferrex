//! Golden content-access lease fixtures (D6), replayed by every host binding.
//!
//! `PRESENTATION_FIXTURES_WRITE=1 cargo test -p ferrex-presentation --test access_lease_fixtures`
//! rewrites `fixtures/presentation/access-lease/`; otherwise a changed, missing
//! or orphaned fixture fails.
//!
//! Every case is one verification response: the snapshot, the `lease` field,
//! the request receipt, the session check and the host time read after
//! decoding, with the verdict. Accepted cases also list later host times
//! (`checks`) and whether the grant is current at each, in increasing
//! suspend-inclusive order, so a host that keeps its own copy of the deadline
//! can show it agrees.

use ferrex_presentation::Now;
use ferrex_presentation::access_lease::*;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/presentation/access-lease"
);

/// The server verified access at this instant ...
const VERIFIED: &str = "2026-11-10T12:00:00.123456789Z";
/// ... for 24 hours.
const EXPIRES: &str = "2026-11-11T12:00:00.123456789Z";
/// `VERIFIED` in Unix milliseconds, truncated.
const VERIFIED_MS: i64 = 1_794_312_000_123;
/// The server's clock reading 15 ms after it built the snapshot.
const SERVER_NOW: &str = "2026-11-10T12:00:00.138456789Z";
const NONCE: &str = "0123456789abcdef0123456789abcdef";
const ACCOUNT: &str = "0195f1c2-7a00-7000-8000-000000000001";
/// The client's suspend-inclusive clock when it sent the request.
const START: u64 = 5_000_000_000;
/// A 40 ms round trip.
const RTT: u64 = 40_000;
const DAY_US: u64 = 86_400_000_000;

fn snapshot() -> AccessSnapshot {
    AccessSnapshot {
        account_id: ACCOUNT.into(),
        server_id: "0195f1c2-7a00-7000-8000-0000000000aa".into(),
        policy_revision: 3,
        corpus_revision: 7,
        permitted_library_ids: vec![
            "0195f1c2-7a00-7000-8000-0000000000b1".into(),
            "0195f1c2-7a00-7000-8000-0000000000b2".into(),
        ],
        verified_at: VERIFIED.into(),
        expires_at: EXPIRES.into(),
    }
}

fn lease(server_now: &str) -> LeaseReply {
    LeaseReply::Lease {
        version: 2,
        request_nonce: NONCE.into(),
        server_now: server_now.into(),
    }
}

fn receipt() -> RequestReceipt {
    RequestReceipt {
        nonce: NONCE.into(),
        started_mono_us: START,
        requires_v2: false,
    }
}

fn session() -> SessionCheck {
    SessionCheck {
        account_id: ACCOUNT.into(),
        current: true,
    }
}

/// Host time after the round trip, with the client's wall clock `skew_ms` off
/// the server's (positive: the client is ahead). The response left the
/// server 25 ms after `SERVER_NOW`.
fn after(rtt_us: u64, skew_ms: i64) -> Now {
    Now {
        mono_us: START + rtt_us,
        unix_ms: VERIFIED_MS + 40 + skew_ms,
    }
}

/// The lease's deadline for a server reading `remaining_ns` before expiry:
/// 1000/1001 of it, rounded up to a whole microsecond, after `START`.
fn deadline(remaining_ns: u64) -> u64 {
    let budget_ns = u128::from(remaining_ns) * 1000 / 1001;
    START + u64::try_from(budget_ns.div_ceil(1000)).unwrap()
}

/// `SERVER_NOW` is 15 ms after `VERIFIED`, so 24 h minus 15 ms remain.
fn base_deadline() -> u64 {
    deadline(DAY_US * 1000 - 15_000_000)
}

struct Case {
    snapshot: AccessSnapshot,
    lease: LeaseReply,
    receipt: RequestReceipt,
    session: SessionCheck,
    now: Now,
}

impl Case {
    fn new(lease: LeaseReply, now: Now) -> Self {
        Self {
            snapshot: snapshot(),
            lease,
            receipt: receipt(),
            session: session(),
            now,
        }
    }
    fn leased(now: Now) -> Self {
        Self::new(lease(SERVER_NOW), now)
    }
    fn legacy(now: Now) -> Self {
        Self::new(LeaseReply::Absent, now)
    }
    fn snapshot(mut self, edit: impl FnOnce(&mut AccessSnapshot)) -> Self {
        edit(&mut self.snapshot);
        self
    }
    fn receipt(mut self, edit: impl FnOnce(&mut RequestReceipt)) -> Self {
        edit(&mut self.receipt);
        self
    }
    fn session(mut self, edit: impl FnOnce(&mut SessionCheck)) -> Self {
        edit(&mut self.session);
        self
    }
    fn verdict(&self) -> AccessVerdict {
        validate_verification(
            &self.snapshot,
            &self.lease,
            &self.receipt,
            &self.session,
            self.now,
        )
    }
}

struct Fixtures(BTreeMap<String, Value>);

impl Fixtures {
    fn record(
        &mut self,
        name: &str,
        description: &str,
        case: &Case,
        verdict: &AccessVerdict,
        checks: Vec<Value>,
    ) {
        let value = json!({
            "version": 1, "kind": "verification", "description": description,
            "snapshot": case.snapshot, "lease": case.lease, "receipt": case.receipt,
            "session": case.session, "now": case.now, "verdict": verdict,
            "checks": checks,
        });
        assert!(
            self.0.insert(format!("{name}.json"), value).is_none(),
            "duplicate fixture {name}"
        );
    }

    /// A case the validator must reject for `reason`.
    fn rejected(
        &mut self,
        name: &str,
        description: &str,
        case: Case,
        reason: VerificationFailure,
    ) {
        let verdict = case.verdict();
        assert_eq!(verdict, AccessVerdict::Rejected { reason }, "{name}");
        self.record(name, description, &case, &verdict, vec![]);
    }

    /// A case the validator must accept with `grant`, then judge current or
    /// not at each later host time.
    fn accepted(
        &mut self,
        name: &str,
        description: &str,
        case: Case,
        grant: AccessGrant,
        checks: &[(Now, bool)],
    ) {
        let verdict = case.verdict();
        assert_eq!(verdict, AccessVerdict::Accepted { grant }, "{name}");
        assert!(grant.is_current(case.now), "{name}: current when read");
        let mut previous = case.now.mono_us;
        let checks = checks
            .iter()
            .map(|&(now, current)| {
                assert!(now.mono_us >= previous, "{name}: checks run forward");
                previous = now.mono_us;
                assert_eq!(grant.is_current(now), current, "{name} at {now:?}");
                json!({ "now": now, "current": current })
            })
            .collect();
        self.record(name, description, &case, &verdict, checks);
    }
}

fn lease_grant(received: u64, deadline_mono_us: u64) -> AccessGrant {
    AccessGrant::Lease {
        received_mono_us: received,
        deadline_mono_us,
    }
}

/// `VERIFIED` rounded up, and `EXPIRES` truncated, to whole milliseconds.
const LEGACY: AccessGrant = AccessGrant::Legacy {
    not_before_unix_ms: VERIFIED_MS + 1,
    expires_unix_ms: VERIFIED_MS + 86_400_000,
};

fn at(mono_us: u64, unix_ms: i64) -> Now {
    Now { mono_us, unix_ms }
}

fn build() -> BTreeMap<String, Value> {
    use VerificationFailure as F;
    let mut f = Fixtures(BTreeMap::new());
    let received = START + RTT;
    let end = base_deadline();

    // C6: the client's wall clock never enters a lease.
    for (name, skew_ms, description) in [
        (
            "lease_client_wall_2s_ahead_accepted",
            2_000,
            "C6: the client's wall clock is 2 s ahead of the server's; the lease is accepted and lasts as long as on a synchronized client.",
        ),
        (
            "lease_client_wall_5min_ahead_accepted",
            300_000,
            "C6: the client's wall clock is 5 minutes ahead; the lease is accepted unchanged.",
        ),
        (
            "lease_client_wall_5min_behind_accepted",
            -300_000,
            "C6: the client's wall clock is 5 minutes behind, before verified_at; the lease is accepted unchanged.",
        ),
    ] {
        f.accepted(
            name,
            description,
            Case::leased(after(RTT, skew_ms)),
            lease_grant(received, end),
            &[
                (at(end - 1, VERIFIED_MS + skew_ms + 86_400_000), true),
                (at(end, VERIFIED_MS + skew_ms), false),
            ],
        );
    }
    f.accepted(
        "lease_server_clock_seconds_ahead_accepted_at_once",
        "The Steam Machine case: the server's clock is 3 s ahead of the client's, so verified_at is in the client's future. The lease is current as soon as the response is read: no wait and no refetch.",
        Case::leased(after(12_000, -3_000)),
        lease_grant(START + 12_000, end),
        &[(at(START + 12_001, VERIFIED_MS - 2_960), true)],
    );

    // C6, legacy twins: only a lease-less response consults the wall clock.
    f.accepted(
        "legacy_client_wall_2s_ahead_accepted",
        "C6 legacy twin: a lease-less response, client wall clock 2 s ahead, inside the verification interval: accepted on the wall clock.",
        Case::legacy(after(RTT, 2_000)),
        LEGACY,
        &[
            (at(received + DAY_US, VERIFIED_MS + 86_399_999), true),
            (at(received + DAY_US, VERIFIED_MS + 86_400_000), false),
        ],
    );
    f.accepted(
        "legacy_client_wall_5min_ahead_accepted",
        "C6 legacy twin: a lease-less response, client wall clock 5 minutes ahead: accepted on the wall clock.",
        Case::legacy(after(RTT, 300_000)),
        LEGACY,
        &[(at(received, VERIFIED_MS), false)],
    );
    f.rejected(
        "legacy_client_wall_5min_behind_rejects_legacy_clock",
        "C6 legacy twin: a lease-less response, client wall clock 5 minutes behind, before verified_at: LegacyClock. Only this path shows a clock mismatch.",
        Case::legacy(after(RTT, -300_000)),
        F::LegacyClock,
    );
    f.rejected(
        "legacy_server_clock_seconds_ahead_rejects_legacy_clock",
        "The Steam Machine case on a lease-less server: verified_at is 3 s in the client's future, so the wall clock rejects it as LegacyClock.",
        Case::legacy(after(12_000, -3_000)),
        F::LegacyClock,
    );
    f.rejected(
        "legacy_inside_the_verified_millisecond_rejects_legacy_clock",
        "verified_at is .123456789; a whole-millisecond wall reading of .123 is before it, so a lease-less response is not yet current.",
        Case::legacy(at(received, VERIFIED_MS)),
        F::LegacyClock,
    );
    f.rejected(
        "legacy_at_expiry_rejects_legacy_clock",
        "A lease-less response read at expires_at truncated to milliseconds is no longer current.",
        Case::legacy(at(received, VERIFIED_MS + 86_400_000)),
        F::LegacyClock,
    );

    // C5: suspend-inclusive time.
    let hour_left = deadline(3_600_000_000_000);
    f.accepted(
        "lease_lapses_by_suspend_inclusive_time",
        "C5: a lease with an hour left lapses by the suspend-inclusive clock. After a two-hour suspend it is no longer current, whatever the wall clock says.",
        Case::new(lease("2026-11-11T11:00:00.123456789Z"), after(RTT, 0)),
        lease_grant(received, hour_left),
        &[
            (at(received + 3_000_000_000, VERIFIED_MS + 3_000), true),
            (at(hour_left - 1, VERIFIED_MS), true),
            (at(hour_left, VERIFIED_MS), false),
            (at(received + 7_200_000_000, VERIFIED_MS - 86_400_000), false),
        ],
    );
    f.rejected(
        "deadline_passed_by_suspend_rejected",
        "C5: the server had 3 s of validity left and the client read the response 4 s after sending it (it suspended in between). The deadline has passed by suspend-inclusive time.",
        Case::new(lease("2026-11-11T11:59:57.123456789Z"), after(4_000_000, 0)),
        F::Expired,
    );
    f.accepted(
        "wall_jumps_neither_extend_nor_shorten_a_lease",
        "The wall clock jumping a year either way changes nothing about a lease.",
        Case::leased(after(RTT, 0)),
        lease_grant(received, end),
        &[
            (at(received + 1, VERIFIED_MS - 31_536_000_000), true),
            (at(received + 2, VERIFIED_MS + 31_536_000_000), true),
            (at(end, VERIFIED_MS), false),
        ],
    );

    // The drift budget: 1000/1001 of the server's remaining validity.
    let second_left = deadline(1_000_000_001);
    assert_eq!(second_left, START + 999_001);
    f.accepted(
        "drift_budget_shrinks_the_remaining_validity",
        "With 1.000000001 s left on the server's clock, the lease lasts 0.999001 s from the request's start: the round trip is charged and the server may run 1001/1000 fast.",
        Case::new(lease("2026-11-11T11:59:59.123456788Z"), after(RTT, 0)),
        lease_grant(received, second_left),
        &[(at(second_left - 1, 0), true), (at(second_left, 0), false)],
    );
    f.rejected(
        "drift_budget_below_a_microsecond_rejected",
        "With 1 ns left on the server's clock the budget is zero: expired.",
        Case::new(lease("2026-11-11T12:00:00.123456788Z"), after(RTT, 0)),
        F::Expired,
    );

    // The round trip.
    f.accepted(
        "round_trip_of_exactly_10s_accepted",
        "A round trip of exactly 10 s is accepted; the whole of it is charged.",
        Case::leased(after(MAX_VERIFICATION_RTT_US, 0)),
        lease_grant(START + MAX_VERIFICATION_RTT_US, end),
        &[],
    );
    f.rejected(
        "round_trip_over_10s_rejected",
        "A round trip 1 µs over 10 s is rejected.",
        Case::leased(after(MAX_VERIFICATION_RTT_US + 1, 0)),
        F::RoundTrip,
    );
    f.rejected(
        "round_trip_backwards_rejected",
        "Host time read after the response is before the request's start.",
        Case::leased(at(START - 1, VERIFIED_MS)),
        F::RoundTrip,
    );
    f.rejected(
        "deadline_overflow_rejected",
        "A start so late on the clock that the deadline overflows is expired.",
        Case::leased(at(u64::MAX, VERIFIED_MS))
            .receipt(|r| r.started_mono_us = u64::MAX - 1),
        F::Expired,
    );

    // The nonce and the protocol.
    f.rejected(
        "nonce_mismatch_rejected",
        "The lease echoes another request's nonce.",
        Case::new(
            LeaseReply::Lease {
                version: 2,
                request_nonce: "fedcba9876543210fedcba9876543210".into(),
                server_now: SERVER_NOW.into(),
            },
            after(RTT, 0),
        ),
        F::Nonce,
    );
    f.rejected(
        "malformed_request_nonce_rejected",
        "The receipt's own nonce is not 32 lowercase hexadecimal digits, even when echoed.",
        Case::new(
            LeaseReply::Lease {
                version: 2,
                request_nonce: NONCE.to_uppercase(),
                server_now: SERVER_NOW.into(),
            },
            after(RTT, 0),
        )
        .receipt(|r| r.nonce = NONCE.to_uppercase()),
        F::Nonce,
    );
    f.rejected(
        "null_lease_rejected",
        "A lease key whose value is null is a protocol failure, not a legacy response.",
        Case::new(LeaseReply::Null, after(RTT, 0)),
        F::Protocol,
    );
    f.rejected(
        "lease_version_3_rejected",
        "Only lease version 2 is understood.",
        Case::new(
            LeaseReply::Lease {
                version: 3,
                request_nonce: NONCE.into(),
                server_now: SERVER_NOW.into(),
            },
            after(RTT, 0),
        ),
        F::Protocol,
    );
    f.rejected(
        "v2_required_without_lease_rejected",
        "The session already holds a v2 lease, so a lease-less answer is a downgrade: MissingV2, even with a correct wall clock.",
        Case::legacy(after(RTT, 0)).receipt(|r| r.requires_v2 = true),
        F::MissingV2,
    );

    // The server's clock reading.
    f.rejected(
        "server_now_before_verified_rejected",
        "server_now 1 ns before verified_at lies outside the verification interval.",
        Case::new(lease("2026-11-10T12:00:00.123456788Z"), after(RTT, 0)),
        F::ServerTime,
    );
    f.accepted(
        "server_now_at_verified_accepted",
        "server_now equal to verified_at is inside the interval.",
        Case::new(lease(VERIFIED), after(RTT, 0)),
        lease_grant(received, deadline(DAY_US * 1000)),
        &[],
    );
    f.rejected(
        "server_now_at_expiry_rejected",
        "server_now equal to expires_at lies outside the interval.",
        Case::new(lease(EXPIRES), after(RTT, 0)),
        F::ServerTime,
    );
    f.rejected(
        "server_now_unparsable_rejected",
        "server_now that does not parse is a server-time failure.",
        Case::new(lease("bad"), after(RTT, 0)),
        F::ServerTime,
    );
    f.accepted(
        "server_now_with_an_offset_accepted",
        "server_now written with a numeric offset names the same instant.",
        Case::new(lease("2026-11-10T13:30:00.138456789+01:30"), after(RTT, 0)),
        lease_grant(received, end),
        &[],
    );

    // The session.
    f.rejected(
        "stale_session_rejected",
        "The host's session fence moved (another login, server or request) before the response was judged.",
        Case::leased(after(RTT, 0)).session(|s| s.current = false),
        F::Stale,
    );
    f.rejected(
        "snapshot_for_another_account_rejected",
        "The snapshot names another account than the session's.",
        Case::leased(after(RTT, 0)).session(|s| {
            s.account_id = "0195f1c2-7a00-7000-8000-000000000002".into()
        }),
        F::Stale,
    );

    // The snapshot's interval and identity.
    f.rejected(
        "interval_over_24h_rejected",
        "A verification interval 1 ns longer than 24 hours is invalid.",
        Case::leased(after(RTT, 0)).snapshot(|s| {
            s.expires_at = "2026-11-11T12:00:00.12345679Z".into()
        }),
        F::Interval,
    );
    f.rejected(
        "interval_empty_rejected",
        "expires_at equal to verified_at is an empty interval.",
        Case::leased(after(RTT, 0))
            .snapshot(|s| s.expires_at = VERIFIED.into()),
        F::Interval,
    );
    f.rejected(
        "unparsable_verified_at_rejected",
        "verified_at that does not parse invalidates the interval.",
        Case::leased(after(RTT, 0)).snapshot(|s| s.verified_at = "bad".into()),
        F::Interval,
    );
    f.rejected(
        "non_positive_policy_revision_rejected",
        "A policy revision of 0 is invalid.",
        Case::leased(after(RTT, 0)).snapshot(|s| s.policy_revision = 0),
        F::Interval,
    );
    f.rejected(
        "blank_library_id_rejected",
        "A blank permitted library id is invalid.",
        Case::leased(after(RTT, 0))
            .snapshot(|s| s.permitted_library_ids.push(" ".into())),
        F::Interval,
    );

    // Which reason wins when several apply.
    f.rejected(
        "stale_wins_over_an_invalid_interval",
        "A stale session is reported before an invalid interval.",
        Case::leased(after(RTT, 0))
            .snapshot(|s| s.policy_revision = 0)
            .session(|s| s.current = false),
        F::Stale,
    );
    f.rejected(
        "interval_wins_over_a_missing_lease",
        "An invalid interval is reported before a missing v2 lease.",
        Case::legacy(after(RTT, 0))
            .snapshot(|s| s.corpus_revision = 0)
            .receipt(|r| r.requires_v2 = true),
        F::Interval,
    );
    f.rejected(
        "nonce_wins_over_expiry",
        "A mismatched nonce is reported before an expired deadline.",
        Case::new(
            LeaseReply::Lease {
                version: 2,
                request_nonce: "fedcba9876543210fedcba9876543210".into(),
                server_now: "2026-11-11T11:59:57.123456789Z".into(),
            },
            after(4_000_000, 0),
        ),
        F::Nonce,
    );
    f.rejected(
        "expired_overflow_wins_over_round_trip",
        "An overflowing deadline is reported before a backwards round trip, as Android computes the deadline first.",
        Case::leased(at(0, VERIFIED_MS)).receipt(|r| r.started_mono_us = u64::MAX),
        F::Expired,
    );
    f.0
}

#[test]
fn access_lease_fixtures_are_current() {
    let fixtures = build();
    let dir = Path::new(DIR);
    let write = std::env::var_os("PRESENTATION_FIXTURES_WRITE").is_some();
    if write {
        std::fs::create_dir_all(dir).unwrap();
    }
    let present: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| {
                    let name = entry.ok()?.file_name().into_string().ok()?;
                    name.ends_with(".json").then_some(name)
                })
                .collect()
        })
        .unwrap_or_default();
    for orphan in present.iter().filter(|name| !fixtures.contains_key(*name)) {
        if write {
            std::fs::remove_file(dir.join(orphan)).unwrap();
        } else {
            panic!(
                "orphaned fixture {orphan}; regenerate with PRESENTATION_FIXTURES_WRITE=1"
            );
        }
    }
    for (name, value) in &fixtures {
        let rendered = serde_json::to_string_pretty(value).unwrap() + "\n";
        let path = dir.join(name);
        if write {
            std::fs::write(&path, &rendered).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap_or_default(),
            rendered,
            "{name} is stale; regenerate with PRESENTATION_FIXTURES_WRITE=1"
        );
    }
}

/// Fixtures replay through serde exactly as the bindings read them.
#[test]
fn fixture_inputs_round_trip_through_serde() {
    for (name, value) in build() {
        let snapshot: AccessSnapshot =
            serde_json::from_value(value["snapshot"].clone()).unwrap();
        let lease: LeaseReply =
            serde_json::from_value(value["lease"].clone()).unwrap();
        let receipt: RequestReceipt =
            serde_json::from_value(value["receipt"].clone()).unwrap();
        let session: SessionCheck =
            serde_json::from_value(value["session"].clone()).unwrap();
        let now: Now = serde_json::from_value(value["now"].clone()).unwrap();
        let verdict: AccessVerdict =
            serde_json::from_value(value["verdict"].clone()).unwrap();
        assert_eq!(
            validate_verification(&snapshot, &lease, &receipt, &session, now),
            verdict,
            "{name}"
        );
    }
}
