//! Golden connection-lifecycle fixtures (D6), replayed by every host binding.
//!
//! `PRESENTATION_FIXTURES_WRITE=1 cargo test -p ferrex-presentation --test connection_lifecycle_fixtures`
//! rewrites `fixtures/presentation/connection-lifecycle/`; otherwise a
//! changed, missing or orphaned fixture fails.
//!
//! Every `trace` fixture is one controller run: the events with their host
//! time, and the step each produced. The traces cover the failure suite C1–C8
//! of user plan section 2.5 (C5 and C7 also have physical halves, run by the
//! user), and the stage 2 pins: the order in which Authority is minted, what
//! bumps the epoch, a corpus revision under the same epoch, one refresh per
//! epoch, the failure mapping, Quit availability and the two authority
//! signals. `composition` fixtures run the lifecycle beside collection save,
//! routing `AuthorityChanged` to `Bind` and `AuthorityRestored` to `Resumed`
//! as hosts must; each event names the controller it went to.

use ferrex_presentation::access_lease::{
    AccessSnapshot, LeaseReply, VerificationFailure,
};
use ferrex_presentation::collection_save::*;
use ferrex_presentation::connection_lifecycle::*;
use ferrex_presentation::play_intent::MediaKey;
use ferrex_presentation::{
    AccountKey, Authority, Availability, Controller, Now, OpId, ServerKey, Step,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use uuid::Uuid;

const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/presentation/connection-lifecycle"
);

const SERVER: &str = "https://ferrex.test";
const OTHER_SERVER: &str = "https://other.test";
const ACCOUNT: &str = "0195f1c2-7a00-7000-8000-000000000001";
const OTHER_ACCOUNT: &str = "0195f1c2-7a00-7000-8000-000000000002";
const SERVER_ID: &str = "0195f1c2-7a00-7000-8000-0000000000aa";
const SEED: u64 = 0x00c0_ffee_d6d6_0002;
/// The host's suspend-inclusive clock when a trace starts.
const MONO0: u64 = 5_000_000_000;
/// The server's wall clock then: 2026-11-10T12:00:00Z.
const WALL0: i64 = 1_794_312_000_000;
/// Every answer arrives 40 ms after its request.
const RTT: u64 = 40_000;
const SECOND: u64 = 1_000_000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;
const DAY_MS: i64 = 86_400_000;

type LifeStep = Step<ConnectionView, ConnectionEffect>;

fn server() -> ServerKey {
    ServerKey(SERVER.into())
}

fn account() -> AccountKey {
    AccountKey(ACCOUNT.into())
}

/// Desktop and SteamOS: every action, Quit included.
fn desktop() -> ConnectionCapabilities {
    ConnectionCapabilities {
        can_quit: true,
        can_change_server: true,
        can_reset_connection: true,
        can_export_diagnostics: true,
        can_clear_cache: true,
    }
}

/// Phone and TV: every action but Quit.
fn phone() -> ConnectionCapabilities {
    ConnectionCapabilities {
        can_quit: false,
        ..desktop()
    }
}

/// `unix_ms` as RFC 3339 with milliseconds, as the server writes it.
fn rfc3339(unix_ms: i64) -> String {
    let days = unix_ms.div_euclid(DAY_MS);
    let ms_of_day = unix_ms.rem_euclid(DAY_MS);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        ms_of_day / 3_600_000,
        ms_of_day / 60_000 % 60,
        ms_of_day / 1000 % 60,
        ms_of_day % 1000
    )
}

/// What the fake server's content-access endpoint answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lease {
    /// A v2 lease echoing the nonce.
    V2,
    /// No `lease` key: a server older than the v2 lease.
    Absent,
    /// A lease echoing another nonce.
    WrongNonce,
    /// A lease whose `server_now` precedes `verified_at`.
    ServerNowBefore,
    /// A lease of another version.
    Version3,
}

#[derive(Debug, Clone)]
struct FakeServer {
    account: String,
    server_id: String,
    policy: i64,
    corpus: i64,
    libraries: Vec<String>,
    validity_ms: i64,
    lease: Lease,
}

impl Default for FakeServer {
    fn default() -> Self {
        Self {
            account: ACCOUNT.into(),
            server_id: SERVER_ID.into(),
            policy: 3,
            corpus: 7,
            libraries: vec!["0195f1c2-7a00-7000-8000-0000000000b1".into()],
            validity_ms: DAY_MS,
            lease: Lease::V2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Read,
    Probe,
    Validate,
    Refresh,
    Verify,
    Clear,
    Picker,
    Diagnostics,
    ClearCache,
    Quit,
    Persist,
    Changed,
    Restored,
    Foregrounded,
}

fn kind_of(effect: &ConnectionEffect) -> (Kind, Option<OpId>) {
    use ConnectionEffect as E;
    match effect {
        E::ReadStoredSession { op } => (Kind::Read, Some(*op)),
        E::ProbeServer { op, .. } => (Kind::Probe, Some(*op)),
        E::ValidateSession { op, .. } => (Kind::Validate, Some(*op)),
        E::Refresh { op, .. } => (Kind::Refresh, Some(*op)),
        E::VerifyAccess { op, .. } => (Kind::Verify, Some(*op)),
        E::ClearSession { op, .. } => (Kind::Clear, Some(*op)),
        E::OpenServerPicker { op, .. } => (Kind::Picker, Some(*op)),
        E::OpenDiagnostics => (Kind::Diagnostics, None),
        E::ClearCache { .. } => (Kind::ClearCache, None),
        E::QuitApp => (Kind::Quit, None),
        E::Persist { .. } => (Kind::Persist, None),
        E::AuthorityChanged { .. } => (Kind::Changed, None),
        E::AuthorityRestored { .. } => (Kind::Restored, None),
        E::Foregrounded { .. } => (Kind::Foregrounded, None),
    }
}

fn failed(failure: ConnectionFailure) -> ConnectionResult {
    ConnectionResult::Failed { failure }
}

fn http(status: u16) -> ConnectionResult {
    failed(ConnectionFailure::Http { status })
}

fn network() -> ConnectionResult {
    failed(ConnectionFailure::Network)
}

#[test]
fn a_replacement_during_verification_is_consumed_once_on_transport_failure() {
    let mut t = Trace::new(
        "direct replacement",
        "the bridge beats the old verification",
    );
    t.ready();
    let authority = t.authority();
    let epoch = authority.epoch;
    t.send(ConnectionEvent::Resumed { slept_us: SECOND });
    let old = t.op(Kind::Verify);
    let old_answer = t.verified();
    assert!(t.life.awaits_read(old));
    for _ in 0..3 {
        t.send(ConnectionEvent::DirectPathRestored { epoch });
        t.assert_quiet("the old check can still succeed");
    }
    t.answer(Kind::Verify, network());
    assert_eq!(t.kinds(), [Kind::Verify]);
    assert!(!t.life.awaits_read(old));
    assert!(t.life.awaits_read(t.op(Kind::Verify)));
    let nonce = |t: &Trace| match t.newest(Kind::Verify) {
        ConnectionEffect::VerifyAccess { nonce, .. } => nonce.clone(),
        _ => unreachable!(),
    };
    let current = nonce(&t);
    assert!(t.steps.iter().flat_map(|step| &step.effects).any(|effect|
        matches!(effect, ConnectionEffect::VerifyAccess {op, nonce, ..} if *op == old && *nonce != current)));
    t.send(ConnectionEvent::Effect {
        op: old,
        result: old_answer,
    });
    t.assert_quiet("a late verification cannot restore access");
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    assert_eq!(t.authority(), authority);
}

#[test]
fn a_replacement_wakes_only_current_transport_backoff_and_cannot_spin() {
    let mut t = Trace::new(
        "direct transport backoff",
        "a warm replacement ends a long wait",
    );
    t.ready();
    let epoch = t.authority().epoch;
    t.send(ConnectionEvent::Unreachable { epoch });
    for _ in 0..6 {
        t.answer(Kind::Probe, network());
        t.at(t.next_retry());
        t.send(ConnectionEvent::Tick);
    }
    t.answer(Kind::Probe, network());
    let due = t.next_retry();
    t.send(ConnectionEvent::DirectPathRestored { epoch: epoch + 1 });
    t.assert_quiet("another session's route");
    assert_eq!(t.next_retry(), due);
    t.send(ConnectionEvent::DirectPathRestored { epoch });
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.send(ConnectionEvent::DirectPathRestored { epoch });
    t.assert_quiet("already used a replacement");
    t.answer(Kind::Probe, network());
    let retry = t.next_retry();
    t.send(ConnectionEvent::DirectPathRestored { epoch });
    t.assert_quiet("a sequence of failing routes must back off");
    t.at(retry);
    t.send(ConnectionEvent::Tick);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
}

#[test]
fn replacement_does_not_override_http_answers_or_credential_refusal() {
    for status in [429, 502, 503, 403] {
        let mut t =
            Trace::new("real response", "a new transport conveys no access");
        t.ready();
        let epoch = t.authority().epoch;
        t.send(ConnectionEvent::Resumed { slept_us: SECOND });
        t.send(ConnectionEvent::DirectPathRestored { epoch });
        t.answer(Kind::Verify, http(status));
        let wake = t.wake();
        t.send(ConnectionEvent::DirectPathRestored { epoch });
        t.assert_quiet("a real response keeps its policy");
        assert_eq!(t.wake(), wake);
        if status == 429 {
            t.send(ConnectionEvent::NetworkAvailable);
            t.assert_quiet("still throttled");
            t.send(ConnectionEvent::Resumed { slept_us: SECOND });
            t.assert_quiet("wake cannot bypass a throttle");
            assert_eq!(t.wake(), wake);
        }
    }
}

#[test]
fn restored_connectivity_wakes_a_held_report_once_without_retiring_the_authority()
 {
    for event in [
        ConnectionEvent::NetworkAvailable,
        ConnectionEvent::Resumed { slept_us: 0 },
        ConnectionEvent::Resumed { slept_us: SECOND },
    ] {
        let mut t = Trace::new(
            "held report",
            "connectivity returns before backoff ends",
        );
        t.ready();
        let authority = t.authority();
        t.send(ConnectionEvent::Unreachable {
            epoch: authority.epoch,
        });
        t.answer(Kind::Probe, ConnectionResult::Reachable);
        t.verify();
        t.send(ConnectionEvent::Unreachable {
            epoch: authority.epoch,
        });
        assert!(t.last().effects.is_empty());
        let due = t.wake().unwrap();
        t.advance(RTT);
        t.send(event);
        assert_eq!(t.kinds(), [Kind::Probe]);
        assert!(t.is_ready());
        t.send(ConnectionEvent::NetworkAvailable);
        t.assert_quiet("no parallel probe");
        t.answer(Kind::Probe, ConnectionResult::Reachable);
        t.verify();
        assert_eq!(t.kinds(), [Kind::Restored]);
        assert_eq!(t.authority(), authority);
        t.at(due);
        t.send(ConnectionEvent::Tick);
        t.assert_quiet("old retry was consumed");
    }
}

#[test]
fn only_one_fast_transport_miss_on_a_routine_lease_check_can_be_quiet() {
    for retry in [
        "success",
        "offline",
        "forbidden",
        "intervening report",
        "slow",
        "resume",
    ] {
        let mut t = Trace::new("routine check", retry);
        t.ready();
        let authority = t.authority();
        let due = t.wake().unwrap();
        t.at(due);
        t.send(ConnectionEvent::Tick);
        if retry == "intervening report" {
            t.send(ConnectionEvent::AccessStale {
                epoch: authority.epoch,
            });
        }
        if retry == "slow" {
            t.advance(2 * BACKOFF_BASE_US);
        }
        t.answer(Kind::Verify, network());
        if matches!(retry, "slow" | "intervening report") {
            assert!(matches!(t.state(), ConnectionState::Unavailable { .. }));
            continue;
        }
        assert!(t.is_ready());
        assert!(t.last().effects.is_empty());
        assert_eq!(t.authority(), authority);
        let at = t.wake().unwrap();
        assert!(
            (MIN_RETRY_DELAY_US..=BACKOFF_BASE_US).contains(&(at - t.mono))
        );
        if retry == "resume" {
            t.send(ConnectionEvent::Resumed { slept_us: SECOND });
        } else {
            t.at(at);
            t.send(ConnectionEvent::Tick);
        }
        assert_eq!(t.kinds(), [Kind::Verify]);
        t.send(ConnectionEvent::NetworkAvailable);
        t.assert_quiet("no additional verification");
        match retry {
            "success" | "resume" => {
                t.verify();
                assert_eq!(t.authority(), authority);
                if retry == "resume" {
                    assert_eq!(t.kinds(), [Kind::Restored]);
                } else {
                    assert!(t.signals().is_empty());
                }
            }
            "forbidden" => {
                t.answer(Kind::Verify, http(403));
                assert!(matches!(
                    t.state(),
                    ConnectionState::AccessRejected { .. }
                ));
                assert!(t.life.grant().is_none());
            }
            _ => {
                t.answer(Kind::Verify, network());
                assert!(matches!(
                    t.state(),
                    ConnectionState::Unavailable { .. }
                ));
                assert!(!t.view().network_actions);
            }
        }
    }
}

#[test]
fn an_existing_grant_alone_never_silences_recovery_failures() {
    for cause in [
        "legacy",
        "stale account",
        "token rotation",
        "short lease",
        "http",
    ] {
        let mut t = Trace::new("no quiet retry", cause);
        if cause == "legacy" {
            t.server.lease = Lease::Absent;
        } else if cause == "short lease" {
            t.server.validity_ms = 15_000;
        }
        t.ready();
        t.at(t.wake().unwrap());
        t.send(ConnectionEvent::Tick);
        assert_eq!(t.kinds(), [Kind::Verify]);
        if cause == "stale account" {
            t.server.account = OTHER_ACCOUNT.into();
            t.verify();
            assert_eq!(t.kinds(), [Kind::Validate]);
            t.answer(Kind::Validate, validated(ACCOUNT));
            assert_eq!(t.kinds(), [Kind::Verify]);
        } else if cause == "token rotation" {
            t.answer(Kind::Verify, http(401));
            t.answer(Kind::Refresh, ConnectionResult::Refreshed);
            assert_eq!(t.kinds(), [Kind::Verify]);
        }
        t.answer(
            Kind::Verify,
            if cause == "http" {
                http(503)
            } else {
                network()
            },
        );
        assert!(
            matches!(t.state(), ConnectionState::Unavailable { .. }),
            "{cause}"
        );
        assert!(!t.view().network_actions);
    }
}

fn stored(server: Option<&str>, account: Option<&str>) -> ConnectionResult {
    ConnectionResult::StoredSession {
        server: server.map(|s| ServerKey(s.into())),
        account: account.map(|a| AccountKey(a.into())),
    }
}

fn validated(account: &str) -> ConnectionResult {
    ConnectionResult::Validated {
        account: AccountKey(account.into()),
    }
}

struct Trace {
    name: String,
    description: String,
    capabilities: ConnectionCapabilities,
    life: ConnectionLifecycle,
    mono: u64,
    /// The client's wall clock minus the server's, in milliseconds.
    skew_ms: i64,
    server: FakeServer,
    events: Vec<Value>,
    steps: Vec<LifeStep>,
    view: Option<ConnectionView>,
    /// When each operation was asked for.
    asked: BTreeMap<OpId, u64>,
}

impl Trace {
    fn new(name: &str, description: &str) -> Self {
        Self::with(name, description, desktop(), SEED)
    }

    fn with(
        name: &str,
        description: &str,
        capabilities: ConnectionCapabilities,
        seed: u64,
    ) -> Self {
        let mut trace = Self {
            name: name.into(),
            description: description.into(),
            capabilities,
            life: ConnectionLifecycle::new(),
            mono: MONO0,
            skew_ms: 0,
            server: FakeServer::default(),
            events: Vec::new(),
            steps: Vec::new(),
            view: None,
            asked: BTreeMap::new(),
        };
        trace.send(ConnectionEvent::Start { seed, capabilities });
        trace
    }

    fn now(&self) -> Now {
        Now {
            mono_us: self.mono,
            unix_ms: self.server_ms(self.mono) + self.skew_ms,
        }
    }

    /// The server's wall clock at host time `mono`.
    fn server_ms(&self, mono: u64) -> i64 {
        WALL0 + i64::try_from((mono - MONO0) / 1000).unwrap()
    }

    fn advance(&mut self, us: u64) {
        self.mono += us;
    }

    fn at(&mut self, mono: u64) {
        assert!(mono >= self.mono, "{}: time runs forward", self.name);
        self.mono = mono;
    }

    fn send(&mut self, event: ConnectionEvent) -> &LifeStep {
        let now = self.now();
        let step = self.life.step(event.clone(), now);
        if let Some(view) = &step.view {
            self.view = Some(view.clone());
        }
        for effect in &step.effects {
            if let (_, Some(op)) = kind_of(effect) {
                self.asked.insert(op, now.mono_us);
            }
        }
        self.events.push(json!({ "now": now, "event": event }));
        self.steps.push(step);
        self.steps.last().unwrap()
    }

    fn last(&self) -> &LifeStep {
        self.steps.last().unwrap()
    }

    fn kinds(&self) -> Vec<Kind> {
        self.last().effects.iter().map(|e| kind_of(e).0).collect()
    }

    /// The newest effect of `kind`.
    fn newest(&self, kind: Kind) -> &ConnectionEffect {
        self.steps
            .iter()
            .rev()
            .flat_map(|step| step.effects.iter().rev())
            .find(|effect| kind_of(effect).0 == kind)
            .unwrap_or_else(|| panic!("{}: no {kind:?} effect", self.name))
    }

    fn op(&self, kind: Kind) -> OpId {
        kind_of(self.newest(kind)).1.unwrap()
    }

    fn count(&self, kind: Kind) -> usize {
        self.steps
            .iter()
            .flat_map(|step| &step.effects)
            .filter(|effect| kind_of(effect).0 == kind)
            .count()
    }

    /// Answer the newest `kind` request a round trip after it was asked.
    fn answer(&mut self, kind: Kind, result: ConnectionResult) -> &LifeStep {
        let op = self.op(kind);
        let asked = self.asked[&op];
        if self.mono < asked + RTT {
            self.at(asked + RTT);
        }
        self.send(ConnectionEvent::Effect { op, result })
    }

    /// The fake server's answer to the newest `VerifyAccess`.
    fn verified(&self) -> ConnectionResult {
        let ConnectionEffect::VerifyAccess { op, nonce, .. } =
            self.newest(Kind::Verify)
        else {
            unreachable!()
        };
        let started = self.asked[op];
        let s = &self.server;
        let verified_ms = self.server_ms(started) + 5;
        let snapshot = AccessSnapshot {
            account_id: s.account.clone(),
            server_id: s.server_id.clone(),
            policy_revision: s.policy,
            corpus_revision: s.corpus,
            permitted_library_ids: s.libraries.clone(),
            verified_at: rfc3339(verified_ms),
            expires_at: rfc3339(verified_ms + s.validity_ms),
        };
        let lease = |nonce: &str, server_now: i64| LeaseReply::Lease {
            version: 2,
            request_nonce: nonce.into(),
            server_now: rfc3339(server_now),
        };
        let lease = match s.lease {
            Lease::V2 => lease(nonce, verified_ms + 15),
            Lease::Absent => LeaseReply::Absent,
            Lease::WrongNonce => {
                lease("ffffffffffffffffffffffffffffffff", verified_ms + 15)
            }
            Lease::ServerNowBefore => lease(nonce, verified_ms - 1000),
            Lease::Version3 => LeaseReply::Lease {
                version: 3,
                request_nonce: nonce.clone(),
                server_now: rfc3339(verified_ms + 15),
            },
        };
        ConnectionResult::Verified {
            snapshot,
            lease,
            started_mono_us: started,
        }
    }

    fn verify(&mut self) -> &LifeStep {
        let result = self.verified();
        self.answer(Kind::Verify, result)
    }

    /// The stored session's account, probe, validation and verification.
    fn ready(&mut self) {
        self.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
        self.answer(Kind::Probe, ConnectionResult::Reachable);
        self.answer(Kind::Validate, validated(ACCOUNT));
        self.verify();
        assert!(self.is_ready(), "{}: ready", self.name);
    }

    fn view(&self) -> &ConnectionView {
        self.view.as_ref().unwrap()
    }

    fn state(&self) -> &ConnectionState {
        &self.view().state
    }

    fn is_ready(&self) -> bool {
        matches!(self.state(), ConnectionState::Ready { .. })
    }

    fn authority(&self) -> Authority {
        match self.state() {
            ConnectionState::Ready { authority, .. } => authority.clone(),
            other => panic!("{}: not ready: {other:?}", self.name),
        }
    }

    fn actions(&self) -> Vec<ConnectionActionKind> {
        self.view().actions.iter().map(|a| a.kind).collect()
    }

    fn enabled(&self, kind: ConnectionActionKind) -> bool {
        self.view()
            .actions
            .iter()
            .any(|a| a.kind == kind && a.availability == Availability::Enabled)
    }

    fn activate(&mut self, action: ConnectionActionKind) -> &LifeStep {
        self.send(ConnectionEvent::Activate { action })
    }

    /// The retry the current view schedules.
    fn next_retry(&self) -> u64 {
        match self.state() {
            ConnectionState::Unavailable {
                next_retry_at_us: Some(at),
                ..
            } => *at,
            other => panic!("{}: no retry scheduled: {other:?}", self.name),
        }
    }

    /// Unavailable with cached content still shown.
    fn cached(&self) -> bool {
        matches!(
            self.state(),
            ConnectionState::Unavailable { cached: true, .. }
        )
    }

    fn wake(&self) -> Option<u64> {
        self.last().wake_at_us
    }

    /// An empty step: no view, no effects.
    fn assert_quiet(&self, what: &str) {
        let step = self.last();
        assert!(
            step.view.is_none() && step.effects.is_empty(),
            "{}: {what} changed something: {step:?}",
            self.name
        );
    }

    fn signals(&self) -> Vec<&ConnectionEffect> {
        self.last()
            .effects
            .iter()
            .filter(|e| {
                matches!(
                    kind_of(e).0,
                    Kind::Changed | Kind::Restored | Kind::Foregrounded
                )
            })
            .collect()
    }

    fn finish(self, f: &mut Fixtures) {
        let mut previous_op = 0;
        let mut nonces = Vec::new();
        let mut refreshing: Vec<(u64, OpId)> = Vec::new();
        for (event, step) in self.events.iter().zip(&self.steps) {
            if let Some(op) = event["event"]["effect"]["op"].as_u64() {
                refreshing.retain(|(_, r)| r.0 != op);
            }
            for effect in &step.effects {
                if let (_, Some(op)) = kind_of(effect) {
                    assert!(
                        op.0 > previous_op,
                        "{}: op ids increase",
                        self.name
                    );
                    previous_op = op.0;
                }
                match effect {
                    ConnectionEffect::VerifyAccess { nonce, .. } => {
                        assert!(
                            nonce.len() == 32
                                && nonce.bytes().all(|b| {
                                    b.is_ascii_digit()
                                        || (b'a'..=b'f').contains(&b)
                                }),
                            "{}: nonce {nonce}",
                            self.name
                        );
                        assert!(
                            !nonces.contains(nonce),
                            "{}: nonce reused",
                            self.name
                        );
                        nonces.push(nonce.clone());
                    }
                    // C2: one refresh in flight per epoch, whatever the trace.
                    ConnectionEffect::Refresh { op, epoch, .. } => {
                        assert!(
                            !refreshing.iter().any(|(e, _)| e == epoch),
                            "{}: a second refresh in flight in epoch {epoch}",
                            self.name
                        );
                        refreshing.push((*epoch, *op));
                    }
                    _ => {}
                }
            }
            if let Some(view) = &step.view {
                let bytes = serde_json::to_vec(view).unwrap().len();
                assert!(
                    bytes <= 16 * 1024,
                    "{}: view of {bytes} bytes",
                    self.name
                );
                let ready = matches!(view.state, ConnectionState::Ready { .. });
                assert_eq!(view.network_actions, ready, "{}", self.name);
                assert_eq!(
                    view.network_message.is_none(),
                    ready,
                    "{}",
                    self.name
                );
                // Quit is listed exactly when the host can quit.
                let quit = view
                    .actions
                    .iter()
                    .any(|a| a.kind == ConnectionActionKind::Quit);
                assert_eq!(
                    quit, self.capabilities.can_quit,
                    "{}: Quit",
                    self.name
                );
                for action in &view.actions {
                    assert!(
                        !action.label.en.is_empty()
                            && !action.detail.en.is_empty()
                    );
                    if let Availability::Disabled { reason } =
                        &action.availability
                    {
                        assert!(
                            !reason.en.is_empty(),
                            "{}: a reason",
                            self.name
                        );
                    }
                }
            }
        }
        f.insert(
            &self.name,
            json!({
                "version": 1, "kind": "trace", "description": self.description,
                "events": self.events, "steps": self.steps,
            }),
        );
    }
}

struct Fixtures(BTreeMap<String, Value>);

impl Fixtures {
    fn insert(&mut self, name: &str, value: Value) {
        assert!(
            self.0.insert(format!("{name}.json"), value).is_none(),
            "duplicate fixture {name}"
        );
    }
}

fn changed(effect: &ConnectionEffect) -> Option<Option<Authority>> {
    match effect {
        ConnectionEffect::AuthorityChanged { authority } => {
            Some(authority.clone())
        }
        _ => None,
    }
}

fn build() -> BTreeMap<String, Value> {
    let mut f = Fixtures(BTreeMap::new());
    minting(&mut f);
    signed_out(&mut f);
    epochs(&mut f);
    c1_c4_backoff(&mut f);
    c2_refresh(&mut f);
    c3_fences(&mut f);
    c5_resume(&mut f);
    access_stale(&mut f);
    c6_clocks(&mut f);
    c7_views(&mut f);
    c8_network(&mut f);
    mapping(&mut f);
    lease_floor(&mut f);
    recovery_actions(&mut f);
    composition(&mut f);
    f.0
}

/// Pin 4: the order Authority is minted in, and what each startup ends in.
fn minting(f: &mut Fixtures) {
    let mut t = Trace::new(
        "mint_order_read_probe_validate_verify_ready",
        "Authority is minted only after the stored session, a probe, session validation and a verified v2 lease, in that order; Ready carries it with epoch 1 and the snapshot's corpus revision, announced by AuthorityChanged, and the lease requirement persists.",
    );
    assert_eq!(t.kinds(), [Kind::Read]);
    assert!(matches!(
        t.state(),
        ConnectionState::Connecting { server: None }
    ));
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    assert_eq!(t.kinds(), [Kind::Validate]);
    t.answer(Kind::Validate, validated(ACCOUNT));
    assert_eq!(t.kinds(), [Kind::Verify]);
    assert!(!t.view().network_actions);
    t.verify();
    assert_eq!(t.kinds(), [Kind::Persist, Kind::Changed]);
    let authority = Authority {
        account: account(),
        server: server(),
        epoch: 1,
        corpus_revision: 7,
    };
    assert_eq!(t.authority(), authority);
    assert_eq!(changed(&t.last().effects[1]), Some(Some(authority)));
    assert!(t.view().network_actions);
    // The next verification is due 30 s after the grant.
    assert_eq!(t.wake(), Some(t.mono + REVERIFY_INTERVAL_US));
    t.finish(f);

    let mut t = Trace::with(
        "mint_no_server_first_run",
        "With no stored server the view is NoServer, offering Choose server (not Retry); choosing one probes it and, once it answers, leads to sign-in, and the login flow's SignedIn verifies access directly, under a new epoch.",
        phone(),
        SEED,
    );
    t.answer(Kind::Read, stored(None, None));
    assert!(matches!(
        t.state(),
        ConnectionState::NoServer {
            reason: NoServerReason::FirstRun
        }
    ));
    assert!(!t.actions().contains(&ConnectionActionKind::Retry));
    assert_eq!(t.view().actions[0].label.en, "Choose server");
    t.activate(ConnectionActionKind::ChangeServer);
    assert_eq!(t.kinds(), [Kind::Picker]);
    assert!(!t.enabled(ConnectionActionKind::ChangeServer));
    t.answer(
        Kind::Picker,
        ConnectionResult::ServerChosen { server: server() },
    );
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    assert!(matches!(
        t.state(),
        ConnectionState::SignedOut {
            reason: SignedOutReason::NoSession,
            ..
        }
    ));
    assert!(t.last().effects.is_empty());
    t.send(ConnectionEvent::SignedIn {
        server: server(),
        account: account(),
    });
    assert_eq!(t.kinds(), [Kind::Verify]);
    t.verify();
    // Choosing the server and the new login each began a session.
    assert_eq!(t.authority().epoch, 3);
    t.finish(f);

    let mut t = Trace::new(
        "mint_signed_out_without_stored_session",
        "A stored server without a session probes the server first (Connecting, Retry disabled); once it answers, SignedOut with no further request: the host's login flow runs, and Retry is not offered.",
    );
    t.answer(Kind::Read, stored(Some(SERVER), None));
    assert_eq!(t.kinds(), [Kind::Probe]);
    assert!(matches!(
        t.state(),
        ConnectionState::Connecting { server: Some(_) }
    ));
    assert!(!t.enabled(ConnectionActionKind::Retry));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    assert!(matches!(
        t.state(),
        ConnectionState::SignedOut {
            reason: SignedOutReason::NoSession,
            ..
        }
    ));
    assert!(t.last().effects.is_empty() && t.wake().is_none());
    t.activate(ConnectionActionKind::Retry);
    t.assert_quiet("an unlisted Retry");
    t.finish(f);
}

/// The signed-out probe: SignedOut follows a probe the server answered, an
/// unreachable server takes the outage path with no authority, and a login
/// that reached the server is accepted meanwhile.
fn signed_out(f: &mut Fixtures) {
    use ConnectionActionKind as K;
    let mut t = Trace::new(
        "signed_out_probe_outage_backs_off_then_signs_out",
        "With no stored session the probe gets no answer: Unavailable with no authority and no cached content, offering Retry, Change server, Reset connection, Export diagnostics and Quit (no Sign out or Clear cache), retried after a jittered delay; the retry gets 404 (Unexpected, no automatic retry); Retry probes again, and once the server answers, SignedOut(NoSession).",
    );
    t.answer(Kind::Read, stored(Some(SERVER), None));
    t.answer(Kind::Probe, network());
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable {
            authority: None,
            cached: false,
            cause: OutageCause::Unreachable,
            checking: false,
            next_retry_at_us: Some(_),
            ..
        }
    ));
    assert_eq!(
        t.actions(),
        [
            K::Retry,
            K::ChangeServer,
            K::ResetConnection,
            K::Diagnostics,
            K::Quit
        ]
    );
    assert!(t.enabled(K::Retry) && t.enabled(K::ChangeServer));
    let first = t.next_retry() - t.mono;
    assert!((MIN_RETRY_DELAY_US..=BACKOFF_BASE_US).contains(&first));
    t.at(t.next_retry());
    t.send(ConnectionEvent::Tick);
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.answer(Kind::Probe, http(404));
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable {
            authority: None,
            cause: OutageCause::Unexpected,
            next_retry_at_us: None,
            ..
        }
    ));
    assert_eq!(t.wake(), None);
    t.activate(K::Retry);
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    assert!(matches!(
        t.state(),
        ConnectionState::SignedOut {
            reason: SignedOutReason::NoSession,
            ..
        }
    ));
    assert!(t.last().effects.is_empty() && t.wake().is_none());
    t.finish(f);

    let mut t = Trace::new(
        "signed_out_changed_server_reason_survives_a_probe_outage",
        "Another server is chosen while Ready and its probe gets no answer: Unavailable with no authority; NetworkAvailable probes again at once, and once the server answers the view is SignedOut(ChangedServer), the reason kept across the outage.",
    );
    t.ready();
    t.activate(K::ChangeServer);
    t.answer(
        Kind::Picker,
        ConnectionResult::ServerChosen {
            server: ServerKey(OTHER_SERVER.into()),
        },
    );
    t.answer(Kind::Probe, network());
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable { authority: None, server, .. }
            if server.0 == OTHER_SERVER
    ));
    t.send(ConnectionEvent::NetworkAvailable);
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    assert!(matches!(
        t.state(),
        ConnectionState::SignedOut {
            reason: SignedOutReason::ChangedServer,
            server
        } if server.0 == OTHER_SERVER
    ));
    t.finish(f);

    let mut t = Trace::new(
        "signed_out_sign_in_while_probing_verifies",
        "The host's login reaches the server while the signed-out probe is in flight: SignedIn is accepted, the probe is forgotten (its late answer changes nothing), and access is verified under a new epoch.",
    );
    t.answer(Kind::Read, stored(Some(SERVER), None));
    let probe = t.op(Kind::Probe);
    t.send(ConnectionEvent::SignedIn {
        server: server(),
        account: account(),
    });
    assert_eq!(t.kinds(), [Kind::Verify]);
    t.advance(RTT);
    t.send(ConnectionEvent::Effect {
        op: probe,
        result: ConnectionResult::Reachable,
    });
    t.assert_quiet("the forgotten probe");
    t.verify();
    assert_eq!(t.authority().epoch, 2);
    t.finish(f);

    let mut t = Trace::new(
        "signed_out_sign_in_while_unreachable_verifies",
        "The host's login reaches the server while the signed-out probe's outage backs off (Unavailable with no authority): SignedIn is accepted and verifies access under a new epoch, and the cancelled retry never fires.",
    );
    t.answer(Kind::Read, stored(Some(SERVER), None));
    t.answer(Kind::Probe, network());
    let retry = t.next_retry();
    t.send(ConnectionEvent::SignedIn {
        server: server(),
        account: account(),
    });
    assert_eq!(t.kinds(), [Kind::Verify]);
    t.verify();
    assert_eq!(t.authority().epoch, 2);
    t.at(retry);
    t.send(ConnectionEvent::Tick);
    t.assert_quiet("the cancelled retry");
    t.finish(f);

    let mut t = Trace::new(
        "signed_out_credentials_cleared_ends_the_session_and_probes",
        "The host clears the stored credentials itself while Ready (a local reset): the authority is withdrawn and the lease requirement cleared under a new epoch, nothing is asked to clear (no ClearSession), and the server is probed before SignedOut(NoSession), so the login flow reads its setup again.",
    );
    t.ready();
    t.send(ConnectionEvent::CredentialsCleared);
    assert_eq!(t.kinds(), [Kind::Changed, Kind::Persist, Kind::Probe]);
    assert_eq!(changed(&t.last().effects[0]), Some(None));
    assert_eq!(t.life.epoch(), 2);
    assert!(matches!(
        t.state(),
        ConnectionState::Connecting { server: Some(s) } if s.0 == SERVER
    ));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    assert!(matches!(
        t.state(),
        ConnectionState::SignedOut {
            reason: SignedOutReason::NoSession,
            ..
        }
    ));
    assert_eq!(t.count(Kind::Clear), 0);
    t.finish(f);

    let mut t = Trace::new(
        "signed_out_credentials_cleared_after_sign_out_probes_again",
        "After a sign-out, the host clears the stored credentials (a local reset from the login screen): no authority to withdraw, a new epoch, and the server is probed again before SignedOut(NoSession).",
    );
    t.ready();
    t.activate(K::SignOut);
    t.answer(Kind::Clear, ConnectionResult::Done);
    t.send(ConnectionEvent::CredentialsCleared);
    assert_eq!(t.kinds(), [Kind::Probe]);
    assert_eq!(t.life.epoch(), 3);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    assert!(matches!(
        t.state(),
        ConnectionState::SignedOut {
            reason: SignedOutReason::NoSession,
            ..
        }
    ));
    t.finish(f);

    let mut t = Trace::new(
        "signed_out_credentials_cleared_without_a_server_is_ignored",
        "With no server chosen (first run), the host clearing the stored credentials changes nothing: no epoch, no probe.",
    );
    t.answer(Kind::Read, stored(None, None));
    t.send(ConnectionEvent::CredentialsCleared);
    t.assert_quiet("credentials cleared with no server");
    assert_eq!(t.life.epoch(), 1);
    t.finish(f);
}

/// Pin 4: what bumps the epoch, and the corpus revision under one epoch.
fn epochs(f: &mut Fixtures) {
    let mut t = Trace::new(
        "epoch_server_change_bumps",
        "Choosing another server ends the session: AuthorityChanged(none), its stored tokens cleared, and a new epoch; the new server is probed before SignedOut(ChangedServer) shows.",
    );
    t.ready();
    t.activate(ConnectionActionKind::ChangeServer);
    t.answer(
        Kind::Picker,
        ConnectionResult::ServerChosen {
            server: ServerKey(OTHER_SERVER.into()),
        },
    );
    assert_eq!(
        t.kinds(),
        [Kind::Changed, Kind::Persist, Kind::Clear, Kind::Probe]
    );
    assert_eq!(changed(&t.last().effects[0]), Some(None));
    let ConnectionEffect::ClearSession {
        server: cleared,
        scope,
        ..
    } = &t.last().effects[2]
    else {
        unreachable!()
    };
    assert_eq!((cleared, *scope), (&server(), ClearScope::Session));
    assert!(matches!(
        t.newest(Kind::Probe),
        ConnectionEffect::ProbeServer { server, epoch: 2, .. }
            if server.0 == OTHER_SERVER
    ));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    assert!(matches!(
        t.state(),
        ConnectionState::SignedOut {
            reason: SignedOutReason::ChangedServer,
            server
        } if server.0 == OTHER_SERVER
    ));
    assert_eq!(t.life.epoch(), 2);
    t.finish(f);

    let mut t = Trace::new(
        "epoch_same_server_chosen_restarts_the_session",
        "ServerChosen naming the current server means the host replaced its server services: the session starts over under a new epoch from what is stored (AuthorityChanged(none), the stored session, probe, validation, verification, Ready), and no tokens are cleared. The lease requirement stays stored: Ready adopts it without persisting it again, and a later lease-less answer is refused (MissingV2).",
    );
    t.ready();
    t.activate(ConnectionActionKind::ChangeServer);
    t.answer(
        Kind::Picker,
        ConnectionResult::ServerChosen { server: server() },
    );
    assert_eq!(t.kinds(), [Kind::Changed, Kind::Read]);
    assert_eq!(changed(&t.last().effects[0]), Some(None));
    assert_eq!(t.life.epoch(), 2);
    // The restart names its server and still offers another one.
    assert!(matches!(
        t.state(),
        ConnectionState::Connecting { server: Some(s) } if s.0 == SERVER
    ));
    assert!(t.enabled(ConnectionActionKind::ChangeServer));
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert_eq!(t.kinds(), [Kind::Changed]);
    assert_eq!(t.authority().epoch, 2);
    assert_eq!((t.count(Kind::Persist), t.count(Kind::Clear)), (1, 0));
    t.server.lease = Lease::Absent;
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    t.verify();
    assert!(matches!(
        t.state(),
        ConnectionState::AccessRejected {
            refusal: AccessRefusal::Lease {
                failure: VerificationFailure::MissingV2
            },
            ..
        }
    ));
    t.finish(f);

    let mut t = Trace::new(
        "epoch_same_server_chosen_while_signed_out_reads_again",
        "ServerChosen naming the current server while signed out reads the stored session again under a new epoch, with no authority to withdraw and nothing cleared, probes the server and lands signed out again.",
    );
    t.answer(Kind::Read, stored(Some(SERVER), None));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.activate(ConnectionActionKind::ChangeServer);
    t.answer(
        Kind::Picker,
        ConnectionResult::ServerChosen { server: server() },
    );
    assert_eq!(t.kinds(), [Kind::Read]);
    assert_eq!(t.life.epoch(), 2);
    t.answer(Kind::Read, stored(Some(SERVER), None));
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    assert!(matches!(
        t.state(),
        ConnectionState::SignedOut {
            reason: SignedOutReason::NoSession,
            ..
        }
    ));
    t.finish(f);

    let mut t = Trace::new(
        "epoch_login_replacement_bumps",
        "A new login (SignedIn) while Ready, even of another account on the same server, withdraws the authority, verifies the new session under a new epoch and announces it with AuthorityChanged.",
    );
    t.ready();
    t.send(ConnectionEvent::SignedIn {
        server: server(),
        account: AccountKey(OTHER_ACCOUNT.into()),
    });
    assert_eq!(t.kinds(), [Kind::Changed, Kind::Persist, Kind::Verify]);
    assert_eq!(changed(&t.last().effects[0]), Some(None));
    t.server.account = OTHER_ACCOUNT.into();
    t.verify();
    let authority = t.authority();
    assert_eq!(
        (authority.account.0.as_str(), authority.epoch),
        (OTHER_ACCOUNT, 2)
    );
    assert!(matches!(changed(&t.last().effects[1]), Some(Some(_))));
    t.finish(f);

    let mut t = Trace::new(
        "epoch_sign_out_bumps",
        "Sign out withdraws the authority, clears the lease requirement and the stored tokens, and shows SignedOut under a new epoch.",
    );
    t.ready();
    t.activate(ConnectionActionKind::SignOut);
    assert_eq!(t.kinds(), [Kind::Changed, Kind::Persist, Kind::Clear]);
    let ConnectionEffect::Persist { bytes, .. } = &t.last().effects[1] else {
        unreachable!()
    };
    assert!(bytes.is_empty());
    assert!(matches!(
        t.state(),
        ConnectionState::SignedOut {
            reason: SignedOutReason::SignedOut,
            ..
        }
    ));
    assert_eq!((t.life.epoch(), t.wake()), (2, None));
    t.answer(Kind::Clear, ConnectionResult::Done);
    t.assert_quiet("the clear's result");
    t.finish(f);

    let mut t = Trace::new(
        "epoch_token_refresh_keeps",
        "A token refresh keeps the epoch: after it, the next verification finds the same session and announces nothing.",
    );
    t.ready();
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    assert_eq!(t.kinds(), [Kind::Refresh]);
    t.answer(Kind::Refresh, ConnectionResult::Refreshed);
    assert!(t.last().effects.is_empty() && t.is_ready());
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    assert_eq!(t.kinds(), [Kind::Verify]);
    t.verify();
    assert!(t.signals().is_empty());
    assert_eq!(t.authority().epoch, 1);
    t.finish(f);

    let mut t = Trace::new(
        "epoch_policy_change_bumps",
        "A verification whose access policy differs from the session's bumps the epoch: AuthorityChanged with the new authority fences results computed under the old access.",
    );
    t.ready();
    t.server.policy = 4;
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    t.verify();
    assert_eq!(t.kinds(), [Kind::Changed]);
    assert_eq!(t.authority().epoch, 2);
    assert_eq!(
        changed(&t.last().effects[0]).flatten().map(|a| a.epoch),
        Some(2)
    );
    t.finish(f);

    let mut t = Trace::new(
        "epoch_permitted_libraries_change_bumps",
        "A verification that permits other libraries is an access change: a new epoch.",
    );
    t.ready();
    t.server
        .libraries
        .push("0195f1c2-7a00-7000-8000-0000000000b2".into());
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    t.verify();
    assert_eq!(t.kinds(), [Kind::Changed]);
    assert_eq!(t.authority().epoch, 2);
    t.finish(f);

    let mut t = Trace::new(
        "corpus_revision_same_epoch_restored",
        "A later verification with a new corpus revision is the same session: the epoch stays, Ready carries corpus 8, and AuthorityRestored (never AuthorityChanged) reports it, so uncertain writes are reconciled, not dropped.",
    );
    t.ready();
    t.server.corpus = 8;
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    let ConnectionEffect::AuthorityRestored { authority } =
        &t.last().effects[0]
    else {
        unreachable!()
    };
    assert_eq!((authority.epoch, authority.corpus_revision), (1, 8));
    assert_eq!(t.authority(), *authority);
    t.finish(f);

    let mut t = Trace::new(
        "routine_reverification_announces_nothing",
        "A routine verification with nothing changed renews the access snapshot in the view and announces neither signal.",
    );
    t.ready();
    for _ in 0..2 {
        let due = t.wake().unwrap();
        t.at(due);
        t.send(ConnectionEvent::Tick);
        t.verify();
        assert!(t.signals().is_empty() && t.is_ready());
        assert!(t.last().view.is_some(), "the snapshot renews");
    }
    t.finish(f);
}

/// C1 and C4: jittered, capped backoff, and recovery of the same session.
fn c1_c4_backoff(f: &mut Fixtures) {
    let mut t = Trace::new(
        "c1_connection_drops_mid_request_jittered_retry",
        "C1: the probe gets no answer; Unavailable schedules a retry jittered within [0.5 s, 1 s], then within [0.5 s, 2 s]; an early tick does nothing; the retry probes.",
    );
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, network());
    let first = t.next_retry() - t.mono;
    assert!(
        (MIN_RETRY_DELAY_US..=BACKOFF_BASE_US).contains(&first),
        "{first}"
    );
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable {
            authority: None,
            cached: false,
            cause: OutageCause::Unreachable,
            checking: false,
            ..
        }
    ));
    assert_eq!(t.wake(), Some(t.next_retry()));
    t.advance(first - 1);
    t.send(ConnectionEvent::Tick);
    t.assert_quiet("an early tick");
    t.advance(1);
    t.send(ConnectionEvent::Tick);
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.answer(Kind::Probe, network());
    let second = t.next_retry() - t.mono;
    assert!((MIN_RETRY_DELAY_US..=2 * BACKOFF_BASE_US).contains(&second));
    t.at(t.next_retry());
    t.send(ConnectionEvent::Tick);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert!(t.is_ready());
    t.finish(f);

    let mut t = Trace::new(
        "c1_reported_outage_probes_then_recovers",
        "C1: while Ready, a request of another controller gets no answer (Unreachable); the lifecycle probes at once and, when the probe fails, shows Unavailable keeping the bound authority and the cached content; recovery ends in AuthorityRestored.",
    );
    t.ready();
    let authority = t.authority();
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    assert_eq!(t.kinds(), [Kind::Probe]);
    assert!(t.is_ready());
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    t.assert_quiet("a second outage report while probing");
    t.answer(Kind::Probe, network());
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable { authority: Some(a), cached: true, .. } if *a == authority
    ));
    assert!(!t.view().network_actions);
    t.at(t.next_retry());
    t.send(ConnectionEvent::Tick);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    assert_eq!(t.authority(), authority);
    t.finish(f);

    let mut t = Trace::new(
        "c1_false_alarms_back_off_the_reported_checks",
        "C1: while Ready, a read fails on every attempt and is read again on each AuthorityRestored. The first report probes at once. Each check a report started that finds the same session is a false alarm, and it holds the next report's check back, drawn as a failure's retry from the false alarms in a row and counted from the last one: within [0.5 s, 1 s], then up to 2, 4, 8, 16 and 30 s. A held-back check probes first, AccessStale's too, and a report while one is held back joins it. A report 30 s after the last false alarm probes at once again.",
    );
    t.ready();
    let authority = t.authority();
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    let mut checked = t.mono;
    for alarm in 0..7u32 {
        t.advance(RTT);
        t.send(if alarm == 3 {
            ConnectionEvent::AccessStale { epoch: 1 }
        } else {
            ConnectionEvent::Unreachable { epoch: 1 }
        });
        assert!(t.last().effects.is_empty(), "alarm {alarm}: sent at once");
        assert!(t.is_ready());
        let due = t.wake().unwrap();
        let ceiling = (BACKOFF_BASE_US << alarm).min(BACKOFF_CAP_US);
        assert!(
            (MIN_RETRY_DELAY_US..=ceiling).contains(&(due - checked)),
            "alarm {alarm}: {}",
            due - checked
        );
        t.send(ConnectionEvent::Unreachable { epoch: 1 });
        t.assert_quiet("a report while one is held back");
        t.at(due - 1);
        t.send(ConnectionEvent::Tick);
        t.assert_quiet("an early tick");
        t.advance(1);
        t.send(ConnectionEvent::Tick);
        assert_eq!(t.kinds(), [Kind::Probe]);
        t.answer(Kind::Probe, ConnectionResult::Reachable);
        t.verify();
        assert_eq!(t.kinds(), [Kind::Restored]);
        checked = t.mono;
    }
    assert_eq!(t.authority(), authority);
    t.advance(BACKOFF_CAP_US);
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.finish(f);

    let mut t = Trace::new(
        "c1_reported_outage_joins_the_verification_in_flight",
        "C1: while Ready, a request of another controller gets no answer while the routine verification is in flight: the report sends nothing more, and that verification's success reports AuthorityRestored, so the host reads again.",
    );
    t.ready();
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    assert_eq!(t.kinds(), [Kind::Verify]);
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    t.assert_quiet("a report while verifying");
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    assert_eq!(t.authority().epoch, 1);
    t.finish(f);

    let mut t = Trace::new(
        "c1_refused_access_withdraws_the_grant",
        "C1: a check an Unreachable report started is refused (403: AccessRejected), which withdraws the grant. Retry then gets no answer: Unavailable keeps the authority but shows no cached content. Recovery to the same access restores the session (AuthorityRestored, same epoch), and Retry started the false-alarm count again, so the next report probes at once.",
    );
    t.ready();
    let authority = t.authority();
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Verify, http(403));
    assert!(matches!(
        t.state(),
        ConnectionState::AccessRejected {
            refusal: AccessRefusal::Forbidden,
            ..
        }
    ));
    assert!(t.life.grant().is_none());
    t.activate(ConnectionActionKind::Retry);
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.answer(Kind::Probe, network());
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable { authority: Some(a), cached: false, .. } if *a == authority
    ));
    t.at(t.next_retry());
    t.send(ConnectionEvent::Tick);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    assert_eq!(t.authority(), authority);
    assert!(t.life.grant().is_some());
    t.advance(RTT);
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.finish(f);

    let mut t = Trace::new(
        "c4_server_restart_same_session_restored",
        "C4: the server restarts: the routine verification gets 503, probes fail with growing jittered delays capped at 30 s, then succeed; Ready returns with the same authority and AuthorityRestored, so uncertain writes are reconciled by read-back.",
    );
    t.ready();
    let authority = t.authority();
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    t.answer(Kind::Verify, http(503));
    let mut ceilings = Vec::new();
    for attempt in 0..7u32 {
        let delay = t.next_retry() - t.mono;
        let ceiling = (BACKOFF_BASE_US << attempt).min(BACKOFF_CAP_US);
        assert!(
            (MIN_RETRY_DELAY_US..=ceiling).contains(&delay),
            "attempt {attempt}: {delay}"
        );
        ceilings.push(ceiling);
        t.at(t.next_retry());
        t.send(ConnectionEvent::Tick);
        assert_eq!(t.kinds(), [Kind::Probe]);
        assert!(matches!(
            t.state(),
            ConnectionState::Unavailable { checking: true, .. }
        ));
        assert!(!t.enabled(ConnectionActionKind::Retry));
        t.answer(Kind::Probe, http(502));
    }
    assert_eq!(*ceilings.last().unwrap(), BACKOFF_CAP_US);
    t.at(t.next_retry());
    t.send(ConnectionEvent::Tick);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    assert_eq!(t.authority(), authority);
    t.finish(f);
}

/// C2: one refresh per epoch.
fn c2_refresh(f: &mut Fixtures) {
    let mut t = Trace::new(
        "c2_two_401s_one_refresh",
        "C2: a content request and the lifecycle's own verification get 401 together; one Refresh is issued and the second 401 joins it; once refreshed, the verification is sent again with the new token and Ready continues under the same epoch.",
    );
    t.ready();
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    let first = t.op(Kind::Verify);
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    assert_eq!(t.kinds(), [Kind::Refresh]);
    t.answer(Kind::Verify, http(401));
    assert!(t.last().effects.is_empty(), "joins the refresh in flight");
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    t.assert_quiet("a third 401");
    t.answer(Kind::Refresh, ConnectionResult::Refreshed);
    assert_eq!(t.kinds(), [Kind::Verify]);
    assert_ne!(t.op(Kind::Verify), first);
    t.verify();
    assert!(t.is_ready() && t.signals().is_empty());
    assert_eq!((t.count(Kind::Refresh), t.authority().epoch), (1, 1));
    t.finish(f);

    let mut t = Trace::new(
        "c2_validation_401_refreshes_once_then_login_expired",
        "C2: session validation gets 401, one refresh succeeds, the validation is sent again and gets 401 again: a 401 a refresh cannot fix shows LoginExpired and clears the stored tokens.",
    );
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, http(401));
    assert_eq!(t.kinds(), [Kind::Refresh]);
    t.answer(Kind::Refresh, ConnectionResult::Refreshed);
    assert_eq!(t.kinds(), [Kind::Validate]);
    t.answer(Kind::Validate, http(401));
    assert_eq!(t.kinds(), [Kind::Clear]);
    assert!(matches!(t.state(), ConnectionState::LoginExpired { .. }));
    assert_eq!(t.count(Kind::Refresh), 1);
    t.finish(f);

    let mut t = Trace::new(
        "c2_refused_refresh_login_expired",
        "C2: a refresh the server refuses (401) shows LoginExpired; when the session had been Ready, its authority is withdrawn first.",
    );
    t.ready();
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    t.answer(Kind::Refresh, http(401));
    assert_eq!(t.kinds(), [Kind::Changed, Kind::Persist, Kind::Clear]);
    assert!(matches!(t.state(), ConnectionState::LoginExpired { .. }));
    assert!(!t.actions().contains(&ConnectionActionKind::Retry));
    t.finish(f);

    let mut t = Trace::new(
        "c2_unproven_token_is_checked_not_refreshed_again",
        "C2: a 401 reported after a refresh, before anything succeeded on the new token, checks the session (ValidateSession) instead of refreshing again; the check succeeds and Ready continues.",
    );
    t.ready();
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    t.answer(Kind::Refresh, ConnectionResult::Refreshed);
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    assert_eq!(t.kinds(), [Kind::Validate]);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert!(t.is_ready());
    assert_eq!(t.count(Kind::Refresh), 1);
    t.finish(f);

    let mut t = Trace::new(
        "c2_transient_refresh_failure_backs_off",
        "C2: a refresh that gets no answer is transient: Unavailable with the authority still bound, and a retry jittered within [0.5 s, 1 s].",
    );
    t.ready();
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    t.answer(Kind::Refresh, network());
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable {
            authority: Some(_),
            cause: OutageCause::Unreachable,
            ..
        }
    ));
    let delay = t.next_retry() - t.mono;
    assert!((MIN_RETRY_DELAY_US..=BACKOFF_BASE_US).contains(&delay));
    t.finish(f);
}

/// C3: late results after an authority change are dropped.
fn c3_fences(f: &mut Fixtures) {
    for (name, description, action) in [
        (
            "c3_late_refresh_after_sign_out_dropped",
            "C3: a refresh races sign-out: the late Refreshed result is dropped, with no view change and no request.",
            ConnectionActionKind::SignOut,
        ),
        (
            "c3_late_refresh_after_reset_dropped",
            "C3: a refresh races a connection reset: the late result is dropped.",
            ConnectionActionKind::ResetConnection,
        ),
    ] {
        let mut t = Trace::new(name, description);
        t.ready();
        t.send(ConnectionEvent::Unauthorized { epoch: 1 });
        t.activate(action);
        t.answer(Kind::Refresh, ConnectionResult::Refreshed);
        t.assert_quiet("the late refresh");
        t.finish(f);
    }

    let mut t = Trace::new(
        "c3_late_refresh_after_server_change_dropped",
        "C3: a refresh races a server change: the late result is dropped and a late 401 from the old epoch starts nothing.",
    );
    t.ready();
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    t.activate(ConnectionActionKind::ChangeServer);
    t.answer(
        Kind::Picker,
        ConnectionResult::ServerChosen {
            server: ServerKey(OTHER_SERVER.into()),
        },
    );
    t.answer(Kind::Refresh, ConnectionResult::Refreshed);
    t.assert_quiet("the late refresh");
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    t.assert_quiet("a 401 from the old epoch");
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    t.assert_quiet("an outage from the old epoch");
    t.finish(f);

    let mut t = Trace::new(
        "c3_late_verification_after_login_replacement_dropped",
        "C3: a verification in flight when a new login replaces the session is dropped when it lands; only the new login's verification mints the authority.",
    );
    t.ready();
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    let stale = t.verified();
    let stale_op = t.op(Kind::Verify);
    t.send(ConnectionEvent::SignedIn {
        server: server(),
        account: AccountKey(OTHER_ACCOUNT.into()),
    });
    t.advance(RTT);
    t.send(ConnectionEvent::Effect {
        op: stale_op,
        result: stale,
    });
    t.assert_quiet("the late verification");
    t.server.account = OTHER_ACCOUNT.into();
    t.verify();
    assert_eq!(t.authority().account.0, OTHER_ACCOUNT);
    t.finish(f);

    let mut t = Trace::new(
        "c3_sign_out_cancels_scheduled_retry",
        "C3: sign-out cancels the scheduled retry: no wake is asked for, and a tick at the old retry time sends nothing.",
    );
    t.ready();
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    t.answer(Kind::Probe, network());
    let retry = t.next_retry();
    t.activate(ConnectionActionKind::SignOut);
    assert_eq!(t.wake(), None);
    t.at(retry);
    t.send(ConnectionEvent::Tick);
    t.assert_quiet("the cancelled retry");
    t.finish(f);
    let mut t = Trace::new(
        "c3_reports_from_a_replaced_login_dropped",
        "C3: after a new login is Ready under epoch 2, a late 401 and a late outage report from epoch 1 start no refresh and no probe; the same reports for epoch 2 do.",
    );
    t.ready();
    t.send(ConnectionEvent::SignedIn {
        server: server(),
        account: account(),
    });
    t.verify();
    assert_eq!(t.authority().epoch, 2);
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    t.assert_quiet("a 401 from the replaced login");
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    t.assert_quiet("an outage from the replaced login");
    t.send(ConnectionEvent::Unauthorized { epoch: 2 });
    assert_eq!(t.kinds(), [Kind::Refresh]);
    t.answer(Kind::Refresh, ConnectionResult::Refreshed);
    t.send(ConnectionEvent::Unreachable { epoch: 2 });
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.finish(f);
}

/// C5: suspend-inclusive time decides currency; Resumed checks at once.
fn c5_resume(f: &mut Fixtures) {
    let mut t = Trace::new(
        "c5_suspend_an_hour_rechecks_lapsed_lease",
        "C5: a 30-minute lease, then an hour's suspend with no tick: Resumed leaves Ready at once (the lease lapsed by suspend-inclusive time, so cached content hides), verifies access immediately and returns to Ready with AuthorityRestored.",
    );
    t.server.validity_ms = 30 * 60_000;
    t.ready();
    let authority = t.authority();
    t.advance(HOUR);
    t.send(ConnectionEvent::Resumed { slept_us: HOUR });
    assert_eq!(t.kinds(), [Kind::Verify]);
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable {
            cached: false,
            checking: true,
            cause: OutageCause::AccessLapsed,
            ..
        }
    ));
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    assert_eq!(t.authority(), authority);
    t.finish(f);

    let mut t = Trace::new(
        "c5_resume_with_current_lease_verifies_then_restores",
        "C5: Resumed after a short suspend with the lease still current stays Ready, verifies access at once, and reports AuthorityRestored only after the verification succeeds.",
    );
    t.ready();
    t.advance(10 * SECOND);
    t.send(ConnectionEvent::Resumed {
        slept_us: 5 * SECOND,
    });
    assert_eq!(t.kinds(), [Kind::Verify]);
    assert!(t.is_ready() && t.signals().is_empty());
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    t.finish(f);

    let mut t = Trace::new(
        "resume_foreground_on_a_fresh_grant_verifies_nothing",
        "A foreground with no suspend on a grant verified 10 s ago (a window focus, an app switch) verifies nothing and reports only Foregrounded, which hosts route to collection save's Resumed and nothing else. Past the 30 s re-check, the same foreground verifies at once and reports AuthorityRestored.",
    );
    t.ready();
    t.advance(10 * SECOND);
    t.send(ConnectionEvent::Resumed { slept_us: 0 });
    assert_eq!(t.kinds(), [Kind::Foregrounded]);
    assert!(t.is_ready());
    t.advance(25 * SECOND);
    t.send(ConnectionEvent::Resumed { slept_us: 0 });
    assert_eq!(t.kinds(), [Kind::Verify]);
    assert!(t.is_ready() && t.signals().is_empty());
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    t.finish(f);

    let mut t = Trace::new(
        "c5_resume_offline_restores_only_after_reconnect",
        "C5: Resumed while the server is unreachable: the verification fails, Unavailable backs off, and AuthorityRestored waits for the reconnect.",
    );
    t.ready();
    t.send(ConnectionEvent::Resumed {
        slept_us: 5 * SECOND,
    });
    t.answer(Kind::Verify, network());
    assert!(t.signals().is_empty());
    t.at(t.next_retry());
    t.send(ConnectionEvent::Tick);
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    t.finish(f);

    let mut t = Trace::new(
        "c5_offline_past_the_deadline_hides_cached_content",
        "C5: a 20-second lease is verified again a round-trip budget (10 s) before its deadline; from then on the server is unreachable and no Resumed arrives. Unavailable keeps cached content while the grant is current, the wakes include the deadline, and the first step past it hides cached content.",
    );
    t.server.validity_ms = 20_000;
    t.ready();
    let granted = t.mono;
    let due = t.wake().unwrap();
    assert!(
        due > granted + 9 * SECOND && due < granted + 10 * SECOND,
        "{due}"
    );
    t.at(due);
    t.send(ConnectionEvent::Tick);
    t.answer(Kind::Verify, network());
    assert!(t.cached());
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    t.assert_quiet("an outage report while already unavailable");
    let mut lapsed = None;
    for _ in 0..100 {
        let wake = t.wake().unwrap();
        t.at(wake);
        t.send(ConnectionEvent::Tick);
        if t.kinds() == [Kind::Probe] && t.cached() {
            t.answer(Kind::Probe, network());
        }
        if !t.cached() {
            lapsed = Some(t.mono);
            break;
        }
    }
    let lapsed = lapsed.expect("the grant lapses");
    assert!(
        lapsed > granted + 19 * SECOND && lapsed <= granted + 20 * SECOND + RTT,
        "{}",
        lapsed - granted
    );
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable {
            authority: Some(_),
            cached: false,
            ..
        }
    ));
    t.finish(f);

    let mut t = Trace::new(
        "c5_resume_while_unavailable_probes_at_once",
        "C5: Unavailable after a routine verification gets 503 and three failed retries: Resumed probes at once, cancels the scheduled retry, and the next failure backs off from the first ceiling again.",
    );
    t.ready();
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    t.answer(Kind::Verify, http(503));
    for _ in 0..3 {
        t.at(t.next_retry());
        t.send(ConnectionEvent::Tick);
        t.answer(Kind::Probe, network());
    }
    let scheduled = t.next_retry();
    t.advance(HOUR);
    t.send(ConnectionEvent::Resumed { slept_us: HOUR });
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.answer(Kind::Probe, network());
    let delay = t.next_retry() - t.mono;
    assert!(
        (MIN_RETRY_DELAY_US..=BACKOFF_BASE_US).contains(&delay),
        "{delay}"
    );
    assert_ne!(t.next_retry(), scheduled);
    t.finish(f);
}

/// A request reports that access changed: verified early, as after a wake.
fn access_stale(f: &mut Fixtures) {
    let mut t = Trace::new(
        "access_stale_while_ready_verifies_at_once",
        "A request reports that access changed (AccessStale) while Ready: a report stamped with another epoch changes nothing; one from the current epoch verifies access at once, a second joins that verification, and its new policy revision bumps the epoch (AuthorityChanged); a late report from the replaced epoch changes nothing.",
    );
    t.ready();
    t.advance(SECOND);
    t.send(ConnectionEvent::AccessStale { epoch: 0 });
    t.assert_quiet("a report from another epoch");
    t.send(ConnectionEvent::AccessStale { epoch: 1 });
    assert_eq!(t.kinds(), [Kind::Verify]);
    assert!(t.is_ready());
    t.send(ConnectionEvent::AccessStale { epoch: 1 });
    t.assert_quiet("a report while verifying");
    t.server.policy = 4;
    t.verify();
    assert_eq!(t.kinds(), [Kind::Changed]);
    assert_eq!(t.authority().epoch, 2);
    t.send(ConnectionEvent::AccessStale { epoch: 1 });
    t.assert_quiet("a report from the replaced epoch");
    t.finish(f);

    let mut t = Trace::new(
        "access_stale_joins_the_verification_in_flight",
        "AccessStale while a routine verification is in flight sends nothing more: that verification still resolves, and finding access unchanged it reports the session restored (AuthorityRestored), as after a wake from suspend. Outside Ready (Unavailable after an outage) AccessStale is ignored.",
    );
    t.ready();
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    assert_eq!(t.kinds(), [Kind::Verify]);
    t.send(ConnectionEvent::AccessStale { epoch: 1 });
    t.assert_quiet("a report while verifying");
    t.verify();
    assert_eq!(t.kinds(), [Kind::Restored]);
    assert_eq!(t.authority().epoch, 1);
    t.send(ConnectionEvent::Unreachable { epoch: 1 });
    t.answer(Kind::Probe, network());
    assert!(matches!(t.state(), ConnectionState::Unavailable { .. }));
    t.send(ConnectionEvent::AccessStale { epoch: 1 });
    t.assert_quiet("a report while unavailable");
    t.finish(f);
}

/// C6: the client's wall clock never enters a lease.
fn c6_clocks(f: &mut Fixtures) {
    for (name, skew_ms, lease, ready, description) in [
        (
            "c6_lease_client_2s_ahead_ready",
            2_000,
            Lease::V2,
            true,
            "C6: the client's wall clock is 2 s ahead of the server's; the v2 lease is accepted.",
        ),
        (
            "c6_lease_client_5min_ahead_ready",
            300_000,
            Lease::V2,
            true,
            "C6: the client's wall clock is 5 min ahead; the v2 lease is accepted.",
        ),
        (
            "c6_lease_client_5min_behind_ready",
            -300_000,
            Lease::V2,
            true,
            "C6: the client's wall clock is 5 min behind; the v2 lease is accepted.",
        ),
        (
            "c6_legacy_client_2s_ahead_ready",
            2_000,
            Lease::Absent,
            true,
            "C6: a lease-less server with the client 2 s ahead: the wall clock places now inside the interval, so it is accepted.",
        ),
        (
            "c6_legacy_client_5min_behind_clock_mismatch",
            -300_000,
            Lease::Absent,
            false,
            "C6: a lease-less server with the client 5 min behind: only this legacy answer shows ClockMismatch, offering Retry.",
        ),
    ] {
        let mut t = Trace::new(name, description);
        t.skew_ms = skew_ms;
        t.server.lease = lease;
        t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
        t.answer(Kind::Probe, ConnectionResult::Reachable);
        t.answer(Kind::Validate, validated(ACCOUNT));
        t.verify();
        if ready {
            assert!(t.is_ready(), "{name}");
            // Only a lease establishes the requirement.
            assert_eq!(t.count(Kind::Persist), usize::from(lease == Lease::V2));
        } else {
            assert!(matches!(t.state(), ConnectionState::ClockMismatch { .. }));
            assert!(t.enabled(ConnectionActionKind::Retry));
            assert!(!t.view().network_actions);
        }
        t.finish(f);
    }

    let mut t = Trace::new(
        "c6_lease_server_now_outside_interval_clock_mismatch",
        "C6: a lease whose server_now lies outside its own verification interval (ServerTime) shows ClockMismatch.",
    );
    t.server.lease = Lease::ServerNowBefore;
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert!(matches!(t.state(), ConnectionState::ClockMismatch { .. }));
    t.finish(f);
}

/// C7 (trace half): the three failure views are distinct and each offers its
/// recovery actions; Quit only where the host can quit.
fn c7_views(f: &mut Fixtures) {
    use ConnectionActionKind as K;
    for (form, capabilities) in [("desktop", desktop()), ("phone", phone())] {
        let mut t = Trace::with(
            &format!("c7_distinct_failure_views_{form}"),
            &format!(
                "C7 on {form}: an unreachable server, an expired login and refused access reach three distinct views; Retry, Change server and Sign out are offered where they apply, and Quit {}.",
                if capabilities.can_quit {
                    "in every view"
                } else {
                    "nowhere"
                }
            ),
            capabilities,
            SEED,
        );
        t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
        t.answer(Kind::Probe, network());
        let unavailable = t.state().clone();
        assert!(matches!(unavailable, ConnectionState::Unavailable { .. }));
        for kind in [K::Retry, K::SignOut, K::ChangeServer] {
            assert!(t.enabled(kind), "{form}: {kind:?} while unavailable");
        }
        t.activate(K::Retry);
        assert_eq!(t.kinds(), [Kind::Probe]);
        t.answer(Kind::Probe, ConnectionResult::Reachable);
        t.answer(Kind::Validate, validated(ACCOUNT));
        t.answer(Kind::Verify, http(403));
        let rejected = t.state().clone();
        assert!(matches!(
            rejected,
            ConnectionState::AccessRejected {
                refusal: AccessRefusal::Forbidden,
                ..
            }
        ));
        for kind in [K::Retry, K::SignOut, K::ChangeServer] {
            assert!(t.enabled(kind), "{form}: {kind:?} while rejected");
        }
        t.activate(K::Retry);
        assert_eq!(t.kinds(), [Kind::Probe]);
        t.answer(Kind::Probe, ConnectionResult::Reachable);
        t.answer(Kind::Validate, http(403));
        t.answer(Kind::Refresh, http(401));
        let expired = t.state().clone();
        assert!(matches!(expired, ConnectionState::LoginExpired { .. }));
        assert!(t.enabled(K::ChangeServer));
        assert_ne!(unavailable, rejected);
        assert_ne!(rejected, expired);
        assert_eq!(
            t.view().actions.iter().any(|a| a.kind == K::Quit),
            capabilities.can_quit
        );
        t.activate(K::Quit);
        if capabilities.can_quit {
            assert_eq!(t.kinds(), [Kind::Quit]);
        } else {
            t.assert_quiet("Quit without the capability");
        }
        t.finish(f);
    }

    let mut t = Trace::with(
        "c7_without_change_server_capability",
        "C7: a host without a server picker is not offered Change server, and activating it does nothing.",
        ConnectionCapabilities::default(),
        SEED,
    );
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, network());
    assert_eq!(t.actions(), [K::Retry, K::SignOut]);
    t.activate(K::ChangeServer);
    t.assert_quiet("an unlisted Change server");
    t.finish(f);
}

/// C8: the network returns during backoff.
fn c8_network(f: &mut Fixtures) {
    let mut t = Trace::new(
        "c8_network_returns_during_backoff",
        "C8: after three failures the next delay is drawn up to 4 s; NetworkAvailable probes at once, cancels the scheduled retry, and the next failure backs off from the first ceiling again.",
    );
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, network());
    for _ in 0..2 {
        t.at(t.next_retry());
        t.send(ConnectionEvent::Tick);
        t.answer(Kind::Probe, network());
    }
    let scheduled = t.next_retry();
    assert!(
        (MIN_RETRY_DELAY_US..=4 * BACKOFF_BASE_US)
            .contains(&(scheduled - t.mono))
    );
    t.advance(100_000);
    t.send(ConnectionEvent::NetworkAvailable);
    assert_eq!(t.kinds(), [Kind::Probe]);
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable {
            checking: true,
            next_retry_at_us: None,
            ..
        }
    ));
    t.answer(Kind::Probe, network());
    let delay = t.next_retry() - t.mono;
    assert!(
        (MIN_RETRY_DELAY_US..=BACKOFF_BASE_US).contains(&delay),
        "{delay}"
    );
    assert_ne!(t.next_retry(), scheduled);
    t.finish(f);

    let mut t = Trace::new(
        "c8_network_available_while_probing_only_resets",
        "C8: NetworkAvailable while a probe is already in flight sends no second probe; the probe's failure backs off from the first ceiling.",
    );
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, network());
    for _ in 0..3 {
        t.at(t.next_retry());
        t.send(ConnectionEvent::Tick);
        if t.count(Kind::Probe) < 4 {
            t.answer(Kind::Probe, network());
        }
    }
    assert_eq!(t.kinds(), [Kind::Probe]);
    t.send(ConnectionEvent::NetworkAvailable);
    t.assert_quiet("NetworkAvailable while probing");
    t.answer(Kind::Probe, network());
    let delay = t.next_retry() - t.mono;
    assert!((MIN_RETRY_DELAY_US..=BACKOFF_BASE_US).contains(&delay));
    t.finish(f);

    let mut t = Trace::new(
        "c8_network_available_while_ready_does_nothing",
        "NetworkAvailable while Ready sends nothing: there is nothing to recover.",
    );
    t.ready();
    t.send(ConnectionEvent::NetworkAvailable);
    t.assert_quiet("NetworkAvailable while ready");
    t.finish(f);

    let mut t = Trace::new(
        "retry_resets_backoff_and_probes_at_once",
        "Retry after several failures probes at once and resets the backoff; while that probe is in flight Retry is disabled with a reason and activating it sends nothing.",
    );
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, network());
    for _ in 0..3 {
        t.at(t.next_retry());
        t.send(ConnectionEvent::Tick);
        t.answer(Kind::Probe, network());
    }
    t.activate(ConnectionActionKind::Retry);
    assert_eq!(t.kinds(), [Kind::Probe]);
    assert!(!t.enabled(ConnectionActionKind::Retry));
    t.activate(ConnectionActionKind::Retry);
    t.assert_quiet("a disabled Retry");
    t.answer(Kind::Probe, network());
    let delay = t.next_retry() - t.mono;
    assert!((MIN_RETRY_DELAY_US..=BACKOFF_BASE_US).contains(&delay));
    t.finish(f);
}

/// Pin 7: the failure mapping, one trace per row.
fn mapping(f: &mut Fixtures) {
    #[derive(Clone, Copy, Debug)]
    enum At {
        Probe,
        Validate,
        Verify,
        Refresh,
    }
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Shows {
        Backoff,
        Manual(OutageCause),
        Rejected(AccessRefusal),
        Refresh,
        Expired,
    }
    let rows: &[(At, &str, ConnectionResult, Shows)] = &[
        (At::Probe, "network", network(), Shows::Backoff),
        (At::Probe, "http_408", http(408), Shows::Backoff),
        (At::Probe, "http_429", http(429), Shows::Backoff),
        (At::Probe, "http_500", http(500), Shows::Backoff),
        (
            At::Probe,
            "http_404",
            http(404),
            Shows::Manual(OutageCause::Unexpected),
        ),
        (
            At::Probe,
            "http_401",
            http(401),
            Shows::Manual(OutageCause::Unexpected),
        ),
        (
            At::Probe,
            "invalid",
            failed(ConnectionFailure::Invalid),
            Shows::Manual(OutageCause::Unreadable),
        ),
        (
            At::Probe,
            "wrong_result",
            ConnectionResult::Refreshed,
            Shows::Manual(OutageCause::Unreadable),
        ),
        (At::Validate, "network", network(), Shows::Backoff),
        (At::Validate, "http_503", http(503), Shows::Backoff),
        (At::Validate, "http_401", http(401), Shows::Refresh),
        (At::Validate, "http_403", http(403), Shows::Refresh),
        (
            At::Validate,
            "http_400",
            http(400),
            Shows::Manual(OutageCause::Unexpected),
        ),
        (
            At::Validate,
            "invalid",
            failed(ConnectionFailure::Invalid),
            Shows::Manual(OutageCause::Unreadable),
        ),
        (
            At::Validate,
            "other_account",
            validated(OTHER_ACCOUNT),
            Shows::Expired,
        ),
        (At::Verify, "network", network(), Shows::Backoff),
        (At::Verify, "http_502", http(502), Shows::Backoff),
        (At::Verify, "http_401", http(401), Shows::Refresh),
        (
            At::Verify,
            "http_403",
            http(403),
            Shows::Rejected(AccessRefusal::Forbidden),
        ),
        (
            At::Verify,
            "http_400",
            http(400),
            Shows::Rejected(AccessRefusal::Refused),
        ),
        (
            At::Verify,
            "http_404",
            http(404),
            Shows::Rejected(AccessRefusal::Refused),
        ),
        (
            At::Verify,
            "invalid",
            failed(ConnectionFailure::Invalid),
            Shows::Rejected(AccessRefusal::Unreadable),
        ),
        (At::Refresh, "network", network(), Shows::Backoff),
        (At::Refresh, "http_503", http(503), Shows::Backoff),
        (At::Refresh, "http_401", http(401), Shows::Expired),
        (At::Refresh, "http_403", http(403), Shows::Expired),
        (
            At::Refresh,
            "http_400",
            http(400),
            Shows::Manual(OutageCause::Unexpected),
        ),
        (
            At::Refresh,
            "invalid",
            failed(ConnectionFailure::Invalid),
            Shows::Manual(OutageCause::Unreadable),
        ),
    ];
    for (at, what, result, shows) in rows {
        let stage = format!("{at:?}").to_lowercase();
        let name = format!("map_{stage}_{what}");
        let mut t = Trace::new(
            &name,
            &format!("Failure mapping: {what} on {stage} shows {shows:?}."),
        );
        t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
        let kind = match at {
            At::Probe => Kind::Probe,
            At::Validate => {
                t.answer(Kind::Probe, ConnectionResult::Reachable);
                Kind::Validate
            }
            At::Verify => {
                t.answer(Kind::Probe, ConnectionResult::Reachable);
                t.answer(Kind::Validate, validated(ACCOUNT));
                Kind::Verify
            }
            At::Refresh => {
                t.answer(Kind::Probe, ConnectionResult::Reachable);
                t.answer(Kind::Validate, http(401));
                Kind::Refresh
            }
        };
        t.answer(kind, result.clone());
        match (shows, t.state()) {
            (
                Shows::Backoff,
                ConnectionState::Unavailable {
                    cause: OutageCause::Unreachable,
                    next_retry_at_us: Some(_),
                    ..
                },
            )
            | (Shows::Expired, ConnectionState::LoginExpired { .. }) => {}
            (
                Shows::Manual(cause),
                ConnectionState::Unavailable {
                    cause: shown,
                    next_retry_at_us: None,
                    ..
                },
            ) if shown == cause => {
                assert!(t.enabled(ConnectionActionKind::Retry));
                assert_eq!(t.wake(), None, "{name}: no automatic retry");
            }
            (
                Shows::Rejected(refusal),
                ConnectionState::AccessRejected { refusal: shown, .. },
            ) if shown == refusal => {}
            (Shows::Refresh, _) => {
                assert_eq!(t.kinds(), [Kind::Refresh], "{name}")
            }
            (_, state) => panic!("{name}: {state:?}"),
        }
        t.finish(f);
    }

    use VerificationFailure as V;
    for (name, lease, account, expect, description) in [
        (
            "map_lease_nonce",
            Lease::WrongNonce,
            ACCOUNT,
            Some(V::Nonce),
            "A lease echoing another nonce (Nonce) shows AccessRejected.",
        ),
        (
            "map_lease_protocol",
            Lease::Version3,
            ACCOUNT,
            Some(V::Protocol),
            "A lease of another version (Protocol) shows AccessRejected.",
        ),
        (
            "map_lease_stale_twice",
            Lease::V2,
            OTHER_ACCOUNT,
            Some(V::Stale),
            "A snapshot naming another account (Stale) validates the session again once; the same answer again shows AccessRejected.",
        ),
    ] {
        let mut t = Trace::new(name, description);
        t.server.lease = lease;
        t.server.account = account.into();
        t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
        t.answer(Kind::Probe, ConnectionResult::Reachable);
        t.answer(Kind::Validate, validated(ACCOUNT));
        t.verify();
        if expect == Some(V::Stale) {
            assert_eq!(t.kinds(), [Kind::Validate]);
            t.answer(Kind::Validate, validated(ACCOUNT));
            t.verify();
        }
        assert!(
            matches!(
                t.state(),
                ConnectionState::AccessRejected {
                    refusal: AccessRefusal::Lease { failure },
                    ..
                } if Some(*failure) == expect
            ),
            "{name}: {:?}",
            t.state()
        );
        t.finish(f);
    }

    let mut t = Trace::new(
        "map_lease_interval",
        "A snapshot with an invalid verification interval (Interval) shows AccessRejected.",
    );
    t.server.validity_ms = 0;
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert!(matches!(
        t.state(),
        ConnectionState::AccessRejected {
            refusal: AccessRefusal::Lease {
                failure: V::Interval
            },
            ..
        }
    ));
    t.finish(f);

    let mut t = Trace::new(
        "map_lease_round_trip_backs_off",
        "A verification answered after more than 10 s (RoundTrip) is transient: Unavailable with a retry.",
    );
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    let result = t.verified();
    t.advance(11 * SECOND);
    t.answer(Kind::Verify, result);
    t.next_retry();
    t.finish(f);

    let mut t = Trace::new(
        "map_lease_expired_on_arrival_backs_off",
        "A lease already past its deadline when read (Expired) is transient: Unavailable with a retry.",
    );
    t.server.validity_ms = 5_000;
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    let result = t.verified();
    t.advance(6 * SECOND);
    t.answer(Kind::Verify, result);
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable {
            cause: OutageCause::Unreachable,
            ..
        }
    ));
    t.next_retry();
    t.finish(f);

    let mut t = Trace::new(
        "map_storage_failure_reads_again_on_retry",
        "A stored session that cannot be read shows Unavailable (Storage) with no automatic retry; Retry reads it again.",
    );
    t.answer(Kind::Read, failed(ConnectionFailure::Invalid));
    assert!(matches!(
        t.state(),
        ConnectionState::Unavailable {
            cause: OutageCause::Storage,
            next_retry_at_us: None,
            ..
        }
    ));
    t.activate(ConnectionActionKind::Retry);
    assert_eq!(t.kinds(), [Kind::Read]);
    t.ready();
    t.finish(f);
}

/// Pin 3: the v2 lease requirement lives in the lifecycle, per login.
fn lease_floor(f: &mut Fixtures) {
    let floor_bytes = |t: &Trace| -> Vec<u8> {
        t.steps
            .iter()
            .flat_map(|s| &s.effects)
            .find_map(|e| match e {
                ConnectionEffect::Persist { bytes, .. }
                    if !bytes.is_empty() =>
                {
                    Some(bytes.clone())
                }
                _ => None,
            })
            .unwrap()
    };

    let mut t = Trace::new(
        "v2_required_after_lease_refuses_lease_less",
        "Once a v2 lease is seen in a login, a later lease-less answer is a downgrade: MissingV2 shows AccessRejected.",
    );
    t.ready();
    t.server.lease = Lease::Absent;
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    t.verify();
    assert!(matches!(
        t.state(),
        ConnectionState::AccessRejected {
            refusal: AccessRefusal::Lease {
                failure: VerificationFailure::MissingV2
            },
            ..
        }
    ));
    t.finish(f);

    let mut t = Trace::new(
        "v2_required_survives_token_refresh",
        "The v2 requirement survives a token refresh: a lease-less answer after the refresh is still refused.",
    );
    t.ready();
    t.send(ConnectionEvent::Unauthorized { epoch: 1 });
    t.answer(Kind::Refresh, ConnectionResult::Refreshed);
    t.server.lease = Lease::Absent;
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    t.verify();
    assert!(matches!(t.state(), ConnectionState::AccessRejected { .. }));
    t.finish(f);

    let mut t = Trace::new(
        "v2_required_resets_on_new_login",
        "A new login clears the v2 requirement (Persist with empty bytes): a lease-less server is then judged by the wall clock and accepted.",
    );
    t.ready();
    t.server.lease = Lease::Absent;
    t.send(ConnectionEvent::SignedIn {
        server: server(),
        account: account(),
    });
    t.verify();
    assert!(t.is_ready());
    assert_eq!(t.authority().epoch, 2);
    t.finish(f);

    let mut first = Trace::new("scratch", "");
    first.ready();
    let bytes = floor_bytes(&first);
    let mut t = Trace::new(
        "v2_required_restored_after_restart",
        "After a restart the stored requirement applies to the same server and account: a lease-less answer is refused (MissingV2).",
    );
    t.send(ConnectionEvent::Restored {
        slot: ferrex_presentation::connection_lifecycle::PERSIST_SLOT.into(),
        bytes: bytes.clone(),
    });
    t.server.lease = Lease::Absent;
    t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(ACCOUNT));
    t.verify();
    assert!(matches!(
        t.state(),
        ConnectionState::AccessRejected {
            refusal: AccessRefusal::Lease {
                failure: VerificationFailure::MissingV2
            },
            ..
        }
    ));
    t.finish(f);

    let mut t = Trace::new(
        "v2_required_not_adopted_for_another_account",
        "A stored requirement for another account does not apply: that login's lease-less answer is accepted.",
    );
    t.send(ConnectionEvent::Restored {
        slot: ferrex_presentation::connection_lifecycle::PERSIST_SLOT.into(),
        bytes,
    });
    t.server.lease = Lease::Absent;
    t.server.account = OTHER_ACCOUNT.into();
    t.answer(Kind::Read, stored(Some(SERVER), Some(OTHER_ACCOUNT)));
    t.answer(Kind::Probe, ConnectionResult::Reachable);
    t.answer(Kind::Validate, validated(OTHER_ACCOUNT));
    t.verify();
    assert!(t.is_ready());
    t.finish(f);
}

/// The remaining recovery actions and their effects.
fn recovery_actions(f: &mut Fixtures) {
    let mut t = Trace::new(
        "reset_connection_forgets_server",
        "Reset connection withdraws the authority, clears the connection (tokens, server and scoped caches) and shows NoServer.",
    );
    t.ready();
    t.activate(ConnectionActionKind::ResetConnection);
    assert_eq!(t.kinds(), [Kind::Changed, Kind::Persist, Kind::Clear]);
    let ConnectionEffect::ClearSession { scope, .. } = &t.last().effects[2]
    else {
        unreachable!()
    };
    assert_eq!(*scope, ClearScope::Connection);
    assert!(matches!(
        t.state(),
        ConnectionState::NoServer {
            reason: NoServerReason::ResetConnection
        }
    ));
    t.finish(f);

    let mut t = Trace::new(
        "diagnostics_and_clear_cache_change_no_state",
        "Export diagnostics and Clear cache only ask the host to act: no view change and no new epoch.",
    );
    t.ready();
    t.activate(ConnectionActionKind::Diagnostics);
    assert_eq!(t.kinds(), [Kind::Diagnostics]);
    assert!(t.last().view.is_none());
    t.activate(ConnectionActionKind::ClearCache);
    assert_eq!(t.kinds(), [Kind::ClearCache]);
    assert_eq!(t.life.epoch(), 1);
    t.activate(ConnectionActionKind::ChangeServer);
    t.answer(Kind::Picker, ConnectionResult::Cancelled);
    assert!(t.last().effects.is_empty() && t.is_ready());
    t.finish(f);

    let mut t = Trace::new(
        "early_and_repeated_ticks_change_nothing",
        "A tick before anything is due, and a second tick for an action already taken, send nothing.",
    );
    t.ready();
    t.advance(SECOND);
    t.send(ConnectionEvent::Tick);
    t.assert_quiet("an early tick");
    let due = t.wake().unwrap();
    t.at(due);
    t.send(ConnectionEvent::Tick);
    assert_eq!(t.kinds(), [Kind::Verify]);
    t.send(ConnectionEvent::Tick);
    t.assert_quiet("a repeated tick");
    t.finish(f);
}

// ----------------------------------------------------------------------------
// Composition with collection save (pin 9).

fn media() -> SaveMedia {
    SaveMedia {
        kind: SaveMediaKind::Movie,
        id: MediaKey(Uuid::from_u128(
            0x636f_6c6c_7361_7000_8000_0000_0000_0001,
        )),
    }
}

fn keep() -> Destination {
    Destination {
        key: CollectionKey(Uuid::from_u128(
            0x636f_6c6c_7361_7000_8000_0000_0000_1001,
        )),
        title: "Keep".into(),
        kind_manual: true,
        source_manual: true,
        archived: false,
        owner_user: Some(ACCOUNT.into()),
        private: true,
        user_scope: true,
        media_scope: MediaScope::All,
        revision: 1,
    }
}

/// The lifecycle and collection save, with the hosts' routing.
struct Composite {
    life: Trace,
    save: CollectionSave,
    save_steps: Vec<Step<CollectionSaveView, CollectionSaveEffect>>,
    save_view: CollectionSaveView,
    /// Every event, in delivery order, with the controller it went to.
    log: Vec<Value>,
    steps: Vec<Value>,
}

impl Composite {
    fn new(name: &str, description: &str) -> Self {
        let life = Trace::new(name, description);
        // The trace has already sent Start; the log begins with it.
        let log = vec![json!({
            "target": "lifecycle", "now": life.events[0]["now"], "event": life.events[0]["event"],
        })];
        let steps =
            vec![json!({ "target": "lifecycle", "step": life.steps[0] })];
        Self {
            life,
            save: CollectionSave::new(MAX_PAGE),
            save_steps: Vec::new(),
            save_view: CollectionSaveView::default(),
            log,
            steps,
        }
    }

    /// The hosts' routing: a new session binds collection save; the same
    /// session restored makes it check its unknown outcomes.
    fn route(effect: &ConnectionEffect) -> Option<CollectionSaveEvent> {
        match effect {
            ConnectionEffect::AuthorityChanged { authority } => {
                Some(CollectionSaveEvent::Bind {
                    binding: authority.clone().map(|authority| SaveBinding {
                        authority,
                        admin: false,
                    }),
                })
            }
            ConnectionEffect::AuthorityRestored { .. }
            | ConnectionEffect::Foregrounded { .. } => {
                Some(CollectionSaveEvent::Resumed)
            }
            _ => None,
        }
    }

    fn life(&mut self, event: ConnectionEvent) {
        let step = self.life.send(event).clone();
        self.log.push(json!({ "target": "lifecycle", "now": self.life.now(), "event": self.life.events.last().unwrap()["event"] }));
        self.steps
            .push(json!({ "target": "lifecycle", "step": step }));
        for effect in &step.effects {
            if let Some(event) = Self::route(effect) {
                self.save(event);
            }
        }
    }

    fn save(
        &mut self,
        event: CollectionSaveEvent,
    ) -> Step<CollectionSaveView, CollectionSaveEffect> {
        let now = self.life.now();
        let step = self.save.step(event.clone(), now);
        if let Some(view) = &step.view {
            self.save_view = view.clone();
        }
        self.log
            .push(json!({ "target": "save", "now": now, "event": event }));
        self.steps.push(json!({ "target": "save", "step": step }));
        self.save_steps.push(step.clone());
        step
    }

    fn answer(&mut self, kind: Kind, result: ConnectionResult) {
        let op = self.life.op(kind);
        let asked = self.life.asked[&op];
        if self.life.mono < asked + RTT {
            self.life.at(asked + RTT);
        }
        self.life(ConnectionEvent::Effect { op, result });
    }

    fn verify(&mut self) {
        let result = self.life.verified();
        self.answer(Kind::Verify, result);
    }

    fn ready(&mut self) {
        self.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
        self.answer(Kind::Probe, ConnectionResult::Reachable);
        self.answer(Kind::Validate, validated(ACCOUNT));
        self.verify();
    }

    fn save_op(
        &self,
        pick: impl Fn(&CollectionSaveEffect) -> Option<OpId>,
    ) -> OpId {
        self.save_steps
            .iter()
            .rev()
            .flat_map(|s| s.effects.iter().rev())
            .find_map(pick)
            .expect("a save effect")
    }

    fn writes(&self) -> usize {
        self.save_steps
            .iter()
            .flat_map(|s| &s.effects)
            .filter(|e| matches!(e, CollectionSaveEffect::Add { .. }))
            .count()
    }

    fn reads(&self) -> usize {
        self.save_steps
            .iter()
            .flat_map(|s| &s.effects)
            .filter(|e| {
                matches!(e, CollectionSaveEffect::ReadMembership { .. })
            })
            .count()
    }

    /// Save the title to Keep and lose the add's answer: the outcome is
    /// unknown. Returns the add's operation.
    fn unknown_save(&mut self) -> OpId {
        self.save(CollectionSaveEvent::Open {
            media: media(),
            title: Some("Work 1".into()),
            library: None,
        });
        let list = self.save_op(|e| match e {
            CollectionSaveEffect::ListDestinations { op, .. } => Some(*op),
            _ => None,
        });
        let step = self.save(CollectionSaveEvent::Effect {
            op: list,
            result: SaveResult::Destinations {
                destinations: vec![keep()],
                more: false,
            },
        });
        let layer = step.view.unwrap().layer.unwrap().id;
        self.save(CollectionSaveEvent::Choose {
            layer,
            destination: keep().key,
        });
        self.save(CollectionSaveEvent::Activate {
            layer,
            action: SaveActionKind::Submit,
        });
        let read = self.read_op();
        self.save(CollectionSaveEvent::Effect {
            op: read,
            result: SaveResult::Membership {
                collection: keep().key,
                revision: 1,
                present: false,
            },
        });
        let add = self.save_op(|e| match e {
            CollectionSaveEffect::Add { op, .. } => Some(*op),
            _ => None,
        });
        self.save(CollectionSaveEvent::Effect {
            op: add,
            result: SaveResult::Failed {
                failure: SaveFailure::Network,
            },
        });
        // D18: the failed add is read back, and the read fails offline too.
        let read = self.read_op();
        self.save(CollectionSaveEvent::Effect {
            op: read,
            result: SaveResult::Failed {
                failure: SaveFailure::Network,
            },
        });
        assert_eq!(
            self.save_view.layer.as_ref().and_then(|l| l.phase),
            Some(SavePhase::Failed),
            "the outcome is unknown"
        );
        add
    }

    fn read_op(&self) -> OpId {
        self.save_op(|e| match e {
            CollectionSaveEffect::ReadMembership { op, .. } => Some(*op),
            _ => None,
        })
    }

    fn added(
        &mut self,
        add: OpId,
    ) -> Step<CollectionSaveView, CollectionSaveEffect> {
        self.save(CollectionSaveEvent::Effect {
            op: add,
            result: SaveResult::Added {
                receipt: AddReceipt {
                    collection: keep().key,
                    items: vec![AddedItem {
                        item_key: media().item_key(),
                        status: AddStatus::Added,
                    }],
                    revision: 2,
                },
            },
        })
    }

    fn finish(self, f: &mut Fixtures) {
        let name = self.life.name.clone();
        let description = self.life.description.clone();
        f.insert(
            &name,
            json!({
                "version": 1, "kind": "composition", "description": description,
                "page_size": MAX_PAGE, "events": self.log, "steps": self.steps,
            }),
        );
    }
}

fn composition(f: &mut Fixtures) {
    for (name, corpus, description) in [
        (
            "compose_restored_save_checks_not_rewrites",
            7,
            "C1/C4 with collection save: an add whose answer is lost is unknown; the connection drops and returns with the same session; AuthorityRestored routed to Resumed makes the save read membership (its check step), never resend the add, and settle as saved.",
        ),
        (
            "compose_restored_new_corpus_keeps_save",
            8,
            "A reconnect whose verification carries a new corpus revision is the same session: AuthorityRestored routed to Resumed keeps the unknown save (it is not bound again) and checks it; the lost add's late receipt is still fenced by its operation.",
        ),
    ] {
        let mut c = Composite::new(name, description);
        c.ready();
        let authority = c.life.authority();
        assert_eq!(
            c.save_steps.len(),
            1,
            "AuthorityChanged bound collection save"
        );
        let add = c.unknown_save();
        let reads = c.reads();
        c.life(ConnectionEvent::Unreachable { epoch: 1 });
        c.answer(Kind::Probe, network());
        let retry = c.life.next_retry();
        c.life.at(retry);
        c.life(ConnectionEvent::Tick);
        c.answer(Kind::Probe, ConnectionResult::Reachable);
        c.answer(Kind::Validate, validated(ACCOUNT));
        c.life.server.corpus = corpus;
        c.verify();
        let restored = c.life.last().effects.clone();
        assert!(matches!(
            restored.as_slice(),
            [ConnectionEffect::AuthorityRestored { authority: a }]
                if same_session(a, &authority) && a.corpus_revision == corpus as u64
        ));
        // The save took its check step: one more read, no second write.
        assert_eq!((c.reads(), c.writes()), (reads + 1, 1));
        if corpus != 7 {
            let late = c.added(add);
            assert!(
                late.view.is_none() && late.effects.is_empty(),
                "late receipt fenced"
            );
        }
        let read = c.read_op();
        c.save(CollectionSaveEvent::Effect {
            op: read,
            result: SaveResult::Membership {
                collection: keep().key,
                revision: 2,
                present: true,
            },
        });
        assert_eq!(c.writes(), 1);
        let recent = &c.save_view.recent;
        assert!(
            recent.iter().any(|r| r.phase == SavePhase::Done),
            "{name}: saved after the check: {recent:?}"
        );
        c.finish(f);
    }

    let mut c = Composite::new(
        "compose_changed_drops_unknown_save",
        "S9 with the lifecycle: a new login while a save's outcome is unknown routes AuthorityChanged to Bind; the save is dropped, its late receipt is ignored, and nothing is read or written for it under the new session.",
    );
    c.ready();
    let add = c.unknown_save();
    let (reads, writes) = (c.reads(), c.writes());
    c.life(ConnectionEvent::SignedIn {
        server: server(),
        account: account(),
    });
    assert!(c.save_view.recent.is_empty() && c.save_view.layer.is_none());
    c.verify();
    assert!(c.life.last().effects.iter().any(|e| matches!(
        e,
        ConnectionEffect::AuthorityChanged { authority: Some(a) } if a.epoch == 2
    )));
    let late = c.added(add);
    assert!(late.view.is_none() && late.effects.is_empty());
    assert_eq!((c.reads(), c.writes()), (reads, writes));
    c.finish(f);
}

// ----------------------------------------------------------------------------

#[test]
fn connection_lifecycle_fixtures_are_current() {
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

/// Every C row and pin has its fixture.
#[test]
fn every_row_and_pin_has_a_fixture() {
    let fixtures = build();
    for prefix in [
        "c1_", "c2_", "c3_", "c4_", "c5_", "c6_", "c7_", "c8_", "mint_",
        "epoch_", "corpus_", "map_", "v2_", "compose_",
    ] {
        assert!(
            fixtures.keys().any(|name| name.starts_with(prefix)),
            "no {prefix} fixture"
        );
    }
}

/// Fixtures replay through serde exactly as the bindings read them.
#[test]
fn traces_replay_from_their_json() {
    for (name, value) in build() {
        if value["kind"] != "trace" {
            continue;
        }
        let mut life = ConnectionLifecycle::new();
        for (timed, golden) in value["events"]
            .as_array()
            .unwrap()
            .iter()
            .zip(value["steps"].as_array().unwrap())
        {
            let event: ConnectionEvent =
                serde_json::from_value(timed["event"].clone()).unwrap();
            let now: Now =
                serde_json::from_value(timed["now"].clone()).unwrap();
            let step = life.step(event, now);
            assert_eq!(serde_json::to_value(&step).unwrap(), *golden, "{name}");
        }
    }
}

/// Composition fixtures replay from their JSON alone: every event, routed
/// ones included, reaches its controller in the recorded order.
#[test]
fn compositions_replay_from_their_json() {
    let mut replayed = 0;
    for (name, value) in build() {
        if value["kind"] != "composition" {
            continue;
        }
        let mut life = ConnectionLifecycle::new();
        let mut save = CollectionSave::new(MAX_PAGE);
        for (timed, golden) in value["events"]
            .as_array()
            .unwrap()
            .iter()
            .zip(value["steps"].as_array().unwrap())
        {
            let now: Now =
                serde_json::from_value(timed["now"].clone()).unwrap();
            let event = timed["event"].clone();
            let step = match timed["target"].as_str().unwrap() {
                "lifecycle" => serde_json::to_value(
                    life.step(serde_json::from_value(event).unwrap(), now),
                ),
                "save" => serde_json::to_value(
                    save.step(serde_json::from_value(event).unwrap(), now),
                ),
                other => panic!("{name}: target {other}"),
            }
            .unwrap();
            assert_eq!(golden["target"], timed["target"], "{name}");
            assert_eq!(step, golden["step"], "{name}");
        }
        replayed += 1;
    }
    assert_eq!(replayed, 3);
}

/// One seed and one event sequence give byte-identical steps; another seed
/// changes both the jitter and the nonces.
#[test]
fn the_seed_alone_decides_jitter_and_nonces() {
    let run = |seed: u64| {
        let mut t = Trace::with("seeded", "", desktop(), seed);
        t.answer(Kind::Read, stored(Some(SERVER), Some(ACCOUNT)));
        for _ in 0..3 {
            if t.kinds() != [Kind::Probe] {
                t.at(t.next_retry());
                t.send(ConnectionEvent::Tick);
            }
            t.answer(Kind::Probe, network());
        }
        let retry = t.next_retry();
        t.send(ConnectionEvent::NetworkAvailable);
        t.answer(Kind::Probe, ConnectionResult::Reachable);
        t.answer(Kind::Validate, validated(ACCOUNT));
        let ConnectionEffect::VerifyAccess { nonce, .. } =
            t.newest(Kind::Verify).clone()
        else {
            unreachable!()
        };
        t.verify();
        (serde_json::to_string(&t.steps).unwrap(), retry, nonce)
    };
    let (a, retry_a, nonce_a) = run(SEED);
    let (b, _, _) = run(SEED);
    assert_eq!(a, b, "same seed, same bytes");
    let (c, retry_c, nonce_c) = run(SEED ^ 0x5a5a);
    assert_ne!(a, c);
    assert_ne!(retry_a, retry_c, "jitter depends on the seed");
    assert_ne!(nonce_a, nonce_c, "nonces depend on the seed");
}
