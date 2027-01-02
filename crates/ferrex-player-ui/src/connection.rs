//! The desktop host of the shared connection lifecycle (D6, user plan 2.5).
//!
//! One [`ConnectionLifecycle`] decides the connection: it reads the stored
//! session, probes the server, validates the session, verifies content access
//! and only then mints the [`Authority`] every desktop controller runs under.
//! This host keeps the native half: it runs each effect on the existing
//! clients (the keychain, the setup-status read, the auth manager's
//! single-flight refresh, the lease request), reports each result, and does
//! what an authority change means natively (sign-in and sign-out cleanup, the
//! access-loss path, the content-access receipt the caches check).
//!
//! **Time.** One ticker reads `CLOCK_BOOTTIME` and `CLOCK_MONOTONIC`
//! together. It delivers `Tick` once the boot clock reaches the last step's
//! `wake_at_us`, and `Resumed` when the gap between the clocks grew by
//! [`RESUME_GAP_US`] or more since the last sample: the device was
//! suspended. Sample at least once per second to detect suspend, waking
//! earlier when the lifecycle schedules a nearer deadline.
//!
//! **Signals.** Requests outside the lifecycle report a 401 on the current
//! token and a request that got no answer through the API client's signal
//! channel, stamped with the epoch they were sent under. An artwork search
//! whose answer names a newer access policy reports `AccessStale` with the
//! epoch of the authority it was launched under. On Linux the session bus's
//! network monitor portal reports usable network changes, including
//! handoffs that never went offline (`NetworkAvailable`). Without the
//! portal the lifecycle still retries on its backoff.
//!
//! **Streams.** The server streams (the live control socket, media and image
//! events, the remote link, scan progress) never retry on their own timer:
//! each runs while network actions are allowed, ends on its first failure and
//! reports it here, under the epoch the root admitted it with (the one it ran
//! under). [`Run`] says when one runs again.

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use ferrex_connect::{BridgePath, NativeConnection};

use ferrex_core::{
    domain::content_access::ContentAccessSnapshot,
    player_prelude::{User, UserPermissions},
};
use ferrex_player_api::{
    api_client::{ConnectionSignal, StreamEnd},
    content_access::{ContentAccessReceipt, VerifyReply},
};
use ferrex_player_auth::{
    errors::SessionFailure, storage::StoredAuth, types::AuthenticationMode,
};
use ferrex_presentation::{
    AccountKey, Authority, Availability, Controller, Now, OpId, ServerKey,
    access_lease::AccessReceipt,
    connection_lifecycle::{
        ClearScope, ConnectionAction, ConnectionActionKind,
        ConnectionCapabilities, ConnectionEffect, ConnectionEvent,
        ConnectionFailure, ConnectionLifecycle, ConnectionResult,
        ConnectionState, ConnectionView, PERSIST_SLOT, SignedOutReason,
    },
};
use iced::{Subscription, Task};

use crate::{
    common::messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    domains::ui::collection_save::SaveStore,
    state::State,
};

/// The shared presentation core, for crates that host this one.
pub use ferrex_presentation as presentation;

/// How much the gap between the suspend-inclusive and the monotonic clock
/// must grow between two samples to count as a suspend.
pub const RESUME_GAP_US: u64 = 2_000_000;
/// The longest any lifecycle request may take; it then reports `Network`.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// The longest interval between samples while awake.
const TICK: Duration = Duration::from_secs(1);
/// While the setup is open, how often the server is asked whether somebody
/// finished it elsewhere.
const LOOK_AGAIN: Duration = Duration::from_secs(10);

/// A server stream outside the lifecycle (D6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stream {
    /// The live control socket (`live_target`).
    LiveTarget,
    /// Library media events.
    MediaEvents,
    /// Image readiness events.
    ImageEvents,
    /// The remote link (`remote::link`).
    Remote,
    /// One library scan's progress. Each active scan runs on its own, so
    /// one that ends (a finished scan's 404, a close) stops no other.
    ScanProgress(uuid::Uuid),
}

/// One stream's run. An outage removes every stream, and Ready starts them
/// fresh. A transient failure joins the lifecycle's reachability check and
/// runs again when the server answers. The lifecycle backs off repeated
/// checks. A stream the server keeps refusing still costs at most one
/// restart per periodic verification.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Run {
    /// The subscription's identity: a new token runs the stream again.
    token: u64,
    /// It reported its end and is not subscribed.
    ended: bool,
    /// It ran again on an answer since the last periodic verification.
    restarted: bool,
}

/// Said on the page for signing in, after the setup turned out to be over.
const HAS_ACCOUNT: &str =
    "This server already has an account. Sign in with it.";

/// What the login flow the next `SignedOut` starts shows first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LoginNotice {
    /// Shown on that flow.
    pub(crate) message: Option<String>,
    /// That flow is the password form, whatever accounts the server lists:
    /// a retired session needs a fresh password.
    pub(crate) password_form: bool,
    /// The password form suggests to remember this device.
    pub(crate) remember_device: bool,
}

/// An account the host signs in with instead of the first login flow the
/// lifecycle starts (demo mode). Base tried it once no stored session was
/// restored; tried then, its `SignedIn` names a server the lifecycle knows.
#[derive(Clone, Default)]
pub struct AutomaticLogin {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for AutomaticLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Credentials: name them only.
        f.write_str("AutomaticLogin")
    }
}

/// Only used for the initial wait. Recovery still shows the lifecycle's
/// own status and actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnectingStep {
    StoredSession,
    Server,
    Account,
    Renew,
    Access,
}

/// The desktop's connection lifecycle and the native facts it is fed from.
#[derive(Debug, Default)]
pub struct ConnectionHost {
    pub(crate) controller: ConnectionLifecycle,
    pub(crate) view: Option<ConnectionView>,
    pub(crate) connecting_step: Option<ConnectingStep>,
    pub(crate) wake_at_us: Option<u64>,
    /// `CLOCK_BOOTTIME - CLOCK_MONOTONIC` at the last ticker sample.
    pub(crate) gap_us: Option<u64>,
    /// Last observation for this bridge, retained across epoch changes.
    path: BridgePath,
    /// The stored session `ReadStoredSession` found, restored by the next
    /// `ValidateSession`.
    pub(crate) stored: Option<Box<StoredAuth>>,
    /// The identity the last validation or login confirmed, and how.
    pub(crate) identity: Option<(User, UserPermissions, AuthenticationMode)>,
    /// The setup status the last answered probe read. The lifecycle probes
    /// before every `SignedOut` that follows a stored-session read, a server
    /// change or a local reset, so it is the current server's when the login
    /// flow starts. After a sign-out or an expired login the host asks for
    /// it (`look_for_accounts`).
    pub(crate) setup: Option<Box<ferrex_player_api::SetupStatus>>,
    /// What the login flow the next `SignedOut` starts shows: a local reset
    /// that could not clear everything, a retired session, or a setup that
    /// was finished elsewhere.
    pub(crate) notice: Option<LoginNotice>,
    /// Signs in in place of the first login flow; dropped once a session
    /// is restored.
    pub automatic_login: Option<AutomaticLogin>,
    /// A local auth reset is clearing what the login flow reads (cached
    /// accounts, the device identity): the flow waits for it to finish.
    pub(crate) resetting: bool,
    /// The typed snapshot of the verification just reported.
    verified: Option<ContentAccessSnapshot>,
    /// The typed snapshot of the access the lifecycle accepted last.
    pub(crate) accepted: Option<ContentAccessSnapshot>,
    /// The open server picker's operation.
    pub(crate) picker: Option<OpId>,
    /// The authority every controller is bound to.
    pub(crate) authority: Option<Authority>,
    /// Where the lifecycle's persisted slot lives (I5); none in isolated runs.
    pub(crate) store: Option<SaveStore>,
    /// Test support standing in for the server (`crate::testing`); none in
    /// the app.
    pub(crate) fixture: Option<crate::testing::connection::Fixture>,
    /// The server streams but scan progress, by [`Stream`].
    pub(crate) streams: [Run; 4],
    /// Each scan's progress stream, by scan; one never ended has no entry.
    pub(crate) scans: std::collections::HashMap<uuid::Uuid, Run>,
    /// A `Tick` is being stepped: a verification it sends is periodic.
    ticking: bool,
    /// The periodic verification in flight.
    periodic: Option<OpId>,
    /// The token a 401 reported by the API client answered, while that
    /// report is stepped: the refresh it causes joins the one the 401 hook
    /// already ran for it (C2).
    reported: Option<u64>,
}

impl ConnectionHost {
    /// The lifecycle's latest view; none until it starts.
    pub fn view(&self) -> Option<&ConnectionView> {
        self.view.as_ref()
    }

    /// The lifecycle's state; none until it starts.
    pub fn state(&self) -> Option<&ConnectionState> {
        self.view.as_ref().map(|view| &view.state)
    }

    /// The authority every controller is bound to, if any.
    pub fn authority(&self) -> Option<&Authority> {
        self.authority.as_ref()
    }

    /// The current session epoch.
    pub fn epoch(&self) -> u64 {
        self.controller.epoch()
    }

    /// When the host must deliver the next `Tick`, on the boot clock.
    pub fn wake_at_us(&self) -> Option<u64> {
        self.wake_at_us
    }

    /// Network actions (playback, watch updates, saves) may start (D8).
    pub fn network_actions(&self) -> bool {
        self.view.as_ref().is_some_and(|view| view.network_actions)
    }

    /// The session holds, and only the server is out of reach for now.
    pub(crate) fn away(&self) -> bool {
        matches!(
            self.state(),
            Some(ConnectionState::Unavailable {
                authority: Some(_),
                cached: true,
                ..
            })
        )
    }

    /// The setup status the lifecycle's last answered probe read, for the
    /// login flow (D6: one reachability check, the lifecycle's).
    pub fn setup_status(&self) -> Option<&ferrex_player_api::SetupStatus> {
        self.setup.as_deref()
    }

    /// Only offer the browser handoff on the documented Ferrex endpoint.
    pub(crate) fn player_sign_in_url(&self) -> Option<&str> {
        let address = self.setup_status()?.oidc_player_url.as_deref()?;
        let url = url::Url::parse(address).ok()?;
        let local =
            matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        (url.as_str() == address
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/api/v1/auth/oidc/player"
            && (url.scheme() == "https" || local && url.scheme() == "http"))
            .then_some(address)
    }

    /// A server picker opened by the lifecycle is waiting for a choice.
    pub fn picker_open(&self) -> bool {
        self.picker.is_some()
    }

    /// Async discovery must still belong to this particular picker visit.
    pub fn picker_token(&self) -> Option<u64> {
        self.picker.map(|op| op.0)
    }

    /// The recovery actions the lifecycle's view lists, in display order.
    pub fn actions(&self) -> &[ConnectionAction] {
        self.view
            .as_ref()
            .map_or(&[], |view| view.actions.as_slice())
    }

    /// The token `stream`'s subscription runs under, while it may run:
    /// network actions are allowed and it has not ended (D6).
    pub fn stream(&self, stream: Stream) -> Option<u64> {
        let run = match stream {
            Stream::ScanProgress(scan) => {
                self.scans.get(&scan).copied().unwrap_or_default()
            }
            stream => self.streams[slot(stream)],
        };
        (self.network_actions() && !run.ended).then_some(run.token)
    }

    fn run_mut(&mut self, stream: Stream) -> &mut Run {
        match stream {
            Stream::ScanProgress(scan) => self.scans.entry(scan).or_default(),
            stream => &mut self.streams[slot(stream)],
        }
    }

    /// Every stream's run, each scan's included.
    fn runs(&mut self) -> impl Iterator<Item = &mut Run> {
        self.streams.iter_mut().chain(self.scans.values_mut())
    }

    /// The view lists `kind`, enabled.
    pub fn offers(&self, kind: ConnectionActionKind) -> bool {
        self.actions().iter().any(|action| {
            action.kind == kind && action.availability == Availability::Enabled
        })
    }

    /// Persist the lifecycle's slot in the player's state directory.
    pub fn use_default_store(&mut self) {
        self.store =
            SaveStore::default_location_for("connection", "lease-floor.bin");
    }
}

/// Host messages: the ticker, effect results and outside signals.
#[derive(Clone, Debug)]
pub enum Message {
    /// The 1 s ticker: both clocks, read together.
    Clock { boot_us: u64, mono_us: u64 },
    /// An effect finished.
    Done { op: OpId, outcome: Outcome },
    /// A request outside the lifecycle saw a 401 or no answer.
    Signal(ConnectionSignal),
    /// A request outside the lifecycle learned that access changed (a newer
    /// policy revision than its grant's), stamped with the epoch it was
    /// sent under.
    AccessStale { epoch: u64 },
    /// The user took a recovery action on a native screen.
    Activate(ConnectionActionKind),
    /// A server stream ended, reporting why (D6).
    StreamEnded { stream: Stream, end: StreamEnd },
    /// The platform reports the network available again.
    NetworkAvailable,
    /// Confirmed loss or replacement on this host's current bridge.
    DirectPath {
        owner: Weak<NativeConnection>,
        epoch: u64,
        path: BridgePath,
    },
    /// Whether the server has an account (`look_for_accounts`).
    Accounts { any: bool },
}

/// A native executor's result, before it is reported.
#[derive(Clone)]
pub enum Outcome {
    /// `ReadStoredSession`: the usable stored session, if any.
    Stored(Option<Box<StoredAuth>>),
    /// `ProbeServer`: the server answered its setup status.
    Reachable(Box<ferrex_player_api::SetupStatus>),
    /// `ValidateSession`: the server named this identity.
    Validated(Box<(User, UserPermissions)>),
    /// `VerifyAccess`: the decoded reply.
    Verified(Box<VerifyReply>),
    /// A result with nothing native to keep: `Refresh` and `ClearSession`
    /// done, or a failure.
    Reported(ConnectionResult),
}

impl std::fmt::Debug for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Native results carry tokens and identities: name them only.
        match self {
            Self::Stored(_) => f.write_str("Stored"),
            Self::Reachable(_) => f.write_str("Reachable"),
            Self::Validated(_) => f.write_str("Validated"),
            Self::Verified(_) => f.write_str("Verified"),
            Self::Reported(result) => write!(f, "{result:?}"),
        }
    }
}

fn message(message: Message) -> DomainMessage {
    DomainMessage::Connection(message)
}

/// A server stream's slot in [`ConnectionHost::streams`]; scans have none.
fn slot(stream: Stream) -> usize {
    match stream {
        Stream::LiveTarget => 0,
        Stream::MediaEvents => 1,
        Stream::ImageEvents => 2,
        Stream::Remote => 3,
        Stream::ScanProgress(_) => unreachable!("scans run by scan"),
    }
}

/// The message that takes a listed recovery action on a native screen: the
/// lifecycle's own, except Change server, which opens that screen's address
/// editor (`open_editor`); the editor asks the lifecycle for its picker.
pub fn action_message(
    kind: ConnectionActionKind,
    open_editor: DomainMessage,
) -> DomainMessage {
    match kind {
        ConnectionActionKind::ChangeServer => open_editor,
        kind => message(Message::Activate(kind)),
    }
}

/// What the desktop can execute (I4): Quit and the server editor. It has no
/// connection reset, diagnostics export or scoped cache clear.
pub fn capabilities() -> ConnectionCapabilities {
    ConnectionCapabilities {
        can_quit: true,
        can_change_server: true,
        can_reset_connection: false,
        can_export_diagnostics: false,
        can_clear_cache: false,
    }
}

/// Start the lifecycle: `Start` with the host's only randomness, then the
/// persisted slot, before the stored session's read can report.
pub fn start(state: &mut State) -> Task<DomainMessage> {
    // OS randomness (getrandom, through the v4 UUID generator).
    let seed = uuid::Uuid::new_v4().as_u64_pair().0;
    let started = step(
        state,
        ConnectionEvent::Start {
            seed,
            capabilities: capabilities(),
        },
    );
    let bytes = state
        .connection
        .store
        .as_ref()
        .map(SaveStore::load)
        .unwrap_or_default();
    let restored = step(
        state,
        ConnectionEvent::Restored {
            slot: PERSIST_SLOT.to_owned(),
            bytes,
        },
    );
    settle(state, join(started, restored))
}

/// Run a result's cross-domain events outside the root update.
pub fn settle(
    state: &mut State,
    result: DomainUpdateResult,
) -> Task<DomainMessage> {
    let mut tasks = vec![result.task];
    for event in result.events {
        tasks.push(crate::common::messages::cross_domain::handle_event(
            state, event,
        ));
    }
    Task::batch(tasks)
}

fn join(a: DomainUpdateResult, b: DomainUpdateResult) -> DomainUpdateResult {
    DomainUpdateResult::with_events(
        Task::batch([a.task, b.task]),
        a.events.into_iter().chain(b.events).collect(),
    )
}

/// Route a host message.
pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    match message {
        Message::Clock { boot_us, mono_us } => clock(state, boot_us, mono_us),
        Message::Done { op, outcome } => done(state, op, outcome),
        Message::Signal(ConnectionSignal::Unauthorized { epoch, token }) => {
            state.connection.reported = Some(token);
            let result = step(state, ConnectionEvent::Unauthorized { epoch });
            state.connection.reported = None;
            result
        }
        Message::Signal(ConnectionSignal::Unreachable { epoch }) => {
            step(state, ConnectionEvent::Unreachable { epoch })
        }
        Message::AccessStale { epoch } => {
            step(state, ConnectionEvent::AccessStale { epoch })
        }
        Message::Activate(action) => activate(state, action),
        Message::StreamEnded { stream, end } => {
            stream_ended(state, stream, end)
        }
        Message::DirectPath { owner, epoch, path } => {
            if state.connection.epoch() != epoch
                || !state.direct_connection.as_ref().is_some_and(|current| {
                    owner.ptr_eq(&Arc::downgrade(current))
                })
                || path == state.connection.path
            {
                return DomainUpdateResult::task(Task::none());
            }
            state.connection.path = path;
            if !path.available {
                step(state, ConnectionEvent::Unreachable { epoch })
            } else if path.generation > 1
                || matches!(
                    state.connection.state(),
                    Some(ConnectionState::Unavailable { .. })
                )
            {
                // Also wake a backoff if the very first dial failed.
                step(state, ConnectionEvent::DirectPathRestored { epoch })
            } else {
                DomainUpdateResult::task(Task::none())
            }
        }
        Message::NetworkAvailable => {
            if let Some(connection) = &state.direct_connection {
                connection.network_changed();
            }
            step(state, ConnectionEvent::NetworkAvailable)
        }
        Message::Accounts { any } => accounts_known(state, any),
    }
}

/// A server stream ended (D6): it stays off until this host runs it again,
/// and a failure the lifecycle can check is reported to it. The root
/// admitted the report under the epoch the stream ran under, the current one.
fn stream_ended(
    state: &mut State,
    stream: Stream,
    end: StreamEnd,
) -> DomainUpdateResult {
    state.connection.run_mut(stream).ended = true;
    let epoch = state.connection.epoch();
    match end {
        StreamEnd::Unreachable => {
            // Success on the next backed-off check is enough to recover.
            state.connection.run_mut(stream).restarted = false;
            step(state, ConnectionEvent::Unreachable { epoch })
        }
        StreamEnd::Unauthorized => {
            step(state, ConnectionEvent::Unauthorized { epoch })
        }
        StreamEnd::Refused => DomainUpdateResult::task(Task::none()),
    }
}

/// The server answered a lifecycle request. Reopen interrupted streams
/// together, keeping the periodic limit for refusals.
fn answered(host: &mut ConnectionHost, periodic: bool) {
    for run in host.runs() {
        run.restarted &= !periodic;
        if run.ended && !run.restarted {
            run.ended = false;
            run.restarted = true;
            run.token += 1;
        }
    }
}

/// One ticker sample: a grown clock gap is a suspend (`Resumed`), and a due
/// wake delivers `Tick`. The sample's boot clock is the step's `now`.
pub(crate) fn clock(
    state: &mut State,
    boot_us: u64,
    mono_us: u64,
) -> DomainUpdateResult {
    let now = Now {
        mono_us: boot_us,
        unix_ms: ferrex_player_foundation::host_clock::unix_ms(),
    };
    let gap = boot_us.saturating_sub(mono_us);
    let host = &mut state.connection;
    let slept = host
        .gap_us
        .filter(|last| gap >= last.saturating_add(RESUME_GAP_US))
        .map(|last| gap - last);
    host.gap_us = Some(gap);
    let mut result = DomainUpdateResult::task(Task::none());
    if let Some(slept_us) = slept {
        if let Some(connection) = &state.direct_connection {
            connection.network_changed();
        }
        result = join(
            result,
            step_at(state, ConnectionEvent::Resumed { slept_us }, now),
        );
    }
    if state
        .connection
        .wake_at_us
        .is_some_and(|wake| boot_us >= wake)
    {
        state.connection.ticking = true;
        let tick = step_at(state, ConnectionEvent::Tick, now);
        state.connection.ticking = false;
        result = join(result, tick);
    }
    result
}

/// Whether a ticker sample would act; the root skips the rest otherwise.
pub(crate) fn clock_acts(state: &State, boot_us: u64, mono_us: u64) -> bool {
    let host = &state.connection;
    let gap = boot_us.saturating_sub(mono_us);
    host.gap_us
        .is_none_or(|last| gap >= last.saturating_add(RESUME_GAP_US))
        || host.wake_at_us.is_some_and(|wake| boot_us >= wake)
}

fn done(state: &mut State, op: OpId, outcome: Outcome) -> DomainUpdateResult {
    let host = &mut state.connection;
    // Fence native writes before the lifecycle's own operation check.
    if !matches!(outcome, Outcome::Reported(_))
        && !host.controller.awaits_read(op)
    {
        return DomainUpdateResult::task(Task::none());
    }
    let result = match outcome {
        Outcome::Stored(stored) => {
            let server = server_key(&state.server_url);
            let account = stored
                .as_ref()
                .map(|stored| AccountKey(stored.user.id.to_string()));
            host.stored = stored;
            ConnectionResult::StoredSession { server, account }
        }
        Outcome::Reachable(status) => {
            let auth = &mut state.domains.auth.state;
            auth.pin_policy = status.pin_policy.clone();
            auth.device_trust_policy = status.device_trust_policy.clone();
            // The whole status, for the login flow the next SignedOut starts.
            host.setup = Some(status);
            ConnectionResult::Reachable
        }
        Outcome::Validated(identity) => {
            let account = AccountKey(identity.0.id.to_string());
            let restored = host.stored.take().is_some();
            let (user, permissions) = *identity;
            // A restored session signed in automatically; a later validation
            // keeps how the session began.
            let mode = match &host.identity {
                Some((_, _, mode)) if !restored => mode.clone(),
                _ if restored => AuthenticationMode::AutoLogin,
                _ => AuthenticationMode::Online,
            };
            host.identity = Some((user, permissions, mode));
            ConnectionResult::Validated { account }
        }
        Outcome::Verified(reply) => {
            let result = ConnectionResult::Verified {
                snapshot: reply.shared(),
                lease: reply.lease.clone(),
                started_mono_us: reply.started_mono_us,
            };
            host.verified = Some(reply.snapshot);
            result
        }
        Outcome::Reported(result) => result,
    };
    let answer = matches!(
        result,
        ConnectionResult::Reachable
            | ConnectionResult::Validated { .. }
            | ConnectionResult::Refreshed
            | ConnectionResult::Verified { .. }
    );
    let periodic = matches!(result, ConnectionResult::Verified { .. })
        && host.periodic.take_if(|periodic| *periodic == op).is_some();
    let stepped = step(state, ConnectionEvent::Effect { op, result });
    if answer && state.connection.network_actions() {
        answered(&mut state.connection, periodic);
    }
    if periodic && state.connection.network_actions() {
        // The active scans are read again with each periodic verification,
        // as the former 30 s check did: a scan scheduled on the server or
        // started on another device shows its progress.
        let scans =
            crate::domains::library::update_handlers::scan_monitor::fetch(
                state,
            )
            .map(DomainMessage::Library);
        return join(stepped, DomainUpdateResult::task(scans));
    }
    stepped
}

/// The server key the lifecycle names a server by: its normalized address.
pub fn server_key(url: &str) -> Option<ServerKey> {
    ferrex_player_api::ApiClient::normalize_scope(url)
        .ok()
        .map(ServerKey)
}

/// Step the lifecycle at host time and run its effects.
pub fn step(state: &mut State, event: ConnectionEvent) -> DomainUpdateResult {
    step_at(state, event, crate::host_now())
}

/// Something waits for a server that is away. Look for it now, instead of
/// after the pause between two checks.
pub(crate) fn hurry(state: &mut State) -> Task<DomainMessage> {
    if !state.connection.away() {
        return Task::none();
    }
    let result = step(state, ConnectionEvent::NetworkAvailable);
    let events = result
        .events
        .into_iter()
        .map(|event| Task::done(DomainMessage::Event(event)));
    Task::batch(std::iter::once(result.task).chain(events))
}

fn step_at(
    state: &mut State,
    event: ConnectionEvent,
    now: Now,
) -> DomainUpdateResult {
    let host = &mut state.connection;
    let before = host.state().cloned();
    let (epoch, streaming) = (host.epoch(), host.network_actions());
    let step = host.controller.step(event, now);
    if let Some(view) = step.view {
        host.view = Some(view);
    }
    if !matches!(host.state(), Some(ConnectionState::Connecting { .. })) {
        host.connecting_step = None;
    }
    host.wake_at_us = step.wake_at_us;
    state.image_service.pause_retries(matches!(
        host.state(),
        Some(ConnectionState::Unavailable { .. })
    ));
    // A verification the lifecycle accepted: keep its typed snapshot.
    if let (Some(ConnectionState::Ready { access, .. }), Some(verified)) =
        (host.state(), host.verified.as_ref())
        && *access == ferrex_player_api::content_access::shared(verified)
    {
        host.accepted = host.verified.take();
    }
    state
        .api_service
        .set_connection_epoch(state.connection.epoch());
    let host = &mut state.connection;
    let interrupted =
        (streaming && !host.network_actions()) || epoch != host.epoch();
    if interrupted {
        // Every stream stops with network actions, or restarts under the
        // new epoch: each runs fresh once allowed again.
        for run in host.runs() {
            *run = Run {
                token: run.token + 1,
                ..Run::default()
            };
        }
    }
    // Removing a subscription drops its socket without a Disconnected
    // message. Retire the old stream before a pending launch can complete.
    let mut result = DomainUpdateResult::task(if interrupted && streaming {
        // Retire Home when the connection actually stops. A successful
        // recheck can also emit AuthorityRestored without any interruption.
        crate::domains::ui::home_rows::runtime::layout::restart(state);
        crate::remote::stream_interrupted(state)
    } else {
        Task::none()
    });
    for effect in step.effects {
        result = join(result, execute(state, effect));
    }
    join(result, reflect(state, before.as_ref()))
}

fn timed<T: Send + 'static>(
    request: impl std::future::Future<Output = Result<T, ConnectionFailure>>
    + Send
    + 'static,
    op: OpId,
    outcome: impl Fn(T) -> Outcome + Send + 'static,
) -> Task<DomainMessage> {
    Task::perform(
        async move {
            let failure =
                match tokio::time::timeout(REQUEST_TIMEOUT, request).await {
                    Ok(Ok(value)) => return outcome(value),
                    Ok(Err(failure)) => failure,
                    Err(_) => ConnectionFailure::Network,
                };
            Outcome::Reported(ConnectionResult::Failed { failure })
        },
        move |outcome| message(Message::Done { op, outcome }),
    )
}

fn failure(failure: SessionFailure) -> ConnectionFailure {
    match failure {
        SessionFailure::Status(status) => ConnectionFailure::Http { status },
        SessionFailure::Network => ConnectionFailure::Network,
        SessionFailure::Invalid => ConnectionFailure::Invalid,
    }
}

fn execute(state: &mut State, effect: ConnectionEffect) -> DomainUpdateResult {
    // A verification a `Tick` sends is the periodic one (streams wait on it).
    if let ConnectionEffect::VerifyAccess { op, .. } = &effect
        && state.connection.ticking
    {
        state.connection.periodic = Some(*op);
    }
    if matches!(
        state.connection.state(),
        Some(ConnectionState::Connecting { .. })
    ) {
        state.connection.connecting_step = match &effect {
            ConnectionEffect::ReadStoredSession { .. } => {
                Some(ConnectingStep::StoredSession)
            }
            ConnectionEffect::ProbeServer { .. } => {
                Some(ConnectingStep::Server)
            }
            ConnectionEffect::ValidateSession { .. } => {
                Some(ConnectingStep::Account)
            }
            ConnectionEffect::Refresh { .. } => Some(ConnectingStep::Renew),
            ConnectionEffect::VerifyAccess { .. } => {
                Some(ConnectingStep::Access)
            }
            _ => state.connection.connecting_step,
        };
    }
    // Test support answers requests itself, and binds the sessions it set
    // up without their native consequences.
    let Some(effect) = crate::testing::connection::intercept(state, effect)
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let task = match effect {
        ConnectionEffect::ReadStoredSession { op } => {
            if std::mem::take(&mut state.skip_stored_session) {
                return DomainUpdateResult::task(Task::done(message(
                    Message::Done {
                        op,
                        outcome: Outcome::Stored(None),
                    },
                )));
            }
            let auth = state.domains.auth.state.auth_service.clone();
            let server = state.server_url.clone();
            timed(
                async move {
                    let stored = auth
                        .load_from_keychain()
                        .await
                        .map_err(|_| ConnectionFailure::Invalid)?;
                    let Some(stored) = stored else {
                        return Ok(None);
                    };
                    // Only a session stored for this server, with automatic
                    // sign-in allowed on this device and by the account.
                    let same_server =
                        ferrex_player_api::ApiClient::normalize_scope(
                            &stored.server_url,
                        )
                        .ok()
                            == ferrex_player_api::ApiClient::normalize_scope(
                                &server,
                            )
                            .ok();
                    let allowed = stored.user.preferences.auto_login_enabled
                        && auth
                            .is_auto_login_enabled(&stored.user.id)
                            .await
                            .unwrap_or(false);
                    Ok((same_server && allowed).then(|| Box::new(stored)))
                },
                op,
                Outcome::Stored,
            )
        }
        ConnectionEffect::ProbeServer { op, .. } => {
            let api = state.api_service.clone();
            timed(async move { api.probe_server().await }, op, |status| {
                Outcome::Reachable(Box::new(status))
            })
        }
        ConnectionEffect::ValidateSession { op, .. } => {
            let auth = state.domains.auth.state.auth_service.clone();
            let stored = state.connection.stored.clone();
            timed(
                async move {
                    match stored {
                        Some(stored) => auth.restore_session(*stored).await,
                        None => auth.check_session().await,
                    }
                    .map_err(failure)
                },
                op,
                |identity| Outcome::Validated(Box::new(identity)),
            )
        }
        ConnectionEffect::Refresh { op, .. } => {
            let auth = state.domains.auth.state.auth_service.clone();
            // A reported 401: the 401 hook refreshes that token itself, so
            // once it published another this refresh joins it (C2).
            let reported = state
                .connection
                .reported
                .map(|token| (state.api_service.clone(), token));
            timed(
                async move {
                    if let Some((api, token)) = reported
                        && api.token_replaced_since(token).await
                    {
                        return Ok(());
                    }
                    auth.refresh_session().await.map_err(failure)
                },
                op,
                |()| Outcome::Reported(ConnectionResult::Refreshed),
            )
        }
        ConnectionEffect::VerifyAccess { op, nonce, .. } => {
            let api = state.api_service.clone();
            let direct = state.direct_connection.clone();
            timed(
                async move {
                    if let Some(connection) = direct {
                        // Join the bounded dial before starting the nonce RTT.
                        connection
                            .connect()
                            .await
                            .map_err(|_| ConnectionFailure::Network)?;
                    }
                    api.verify_content_access(nonce).await
                },
                op,
                |reply| Outcome::Verified(Box::new(reply)),
            )
        }
        ConnectionEffect::ClearSession { op, server, scope } => {
            clear_session(state, op, &server, scope)
        }
        ConnectionEffect::OpenServerPicker { op, .. } => {
            // The editor that asked opens itself once this op is recorded.
            state.connection.picker = Some(op);
            Task::none()
        }
        // Not offered on the desktop (see `capabilities`).
        ConnectionEffect::OpenDiagnostics
        | ConnectionEffect::ClearCache { .. } => Task::none(),
        ConnectionEffect::QuitApp => state
            .windows
            .get(crate::domains::ui::windows::WindowKind::Main)
            .map_or_else(Task::none, |window| {
                Task::done(DomainMessage::QuitRequested { window })
            }),
        ConnectionEffect::Persist { slot, bytes } => {
            match (slot == PERSIST_SLOT, state.connection.store.as_ref()) {
                (true, Some(store)) => store.persist(bytes),
                _ => Task::none(),
            }
        }
        ConnectionEffect::AuthorityChanged { authority } => {
            return authority_changed(state, authority);
        }
        ConnectionEffect::AuthorityRestored { authority } => {
            return restored(state, authority);
        }
        // A foreground with nothing lost: only unresolved saves are checked
        // (D24), and nothing is read again.
        ConnectionEffect::Foregrounded { authority } => {
            state.connection.authority = Some(authority);
            resumed()
        }
    };
    DomainUpdateResult::task(task)
}

fn resumed() -> Task<DomainMessage> {
    Task::done(DomainMessage::Ui(
        crate::domains::ui::collection_save::CollectionSaveMessage::Resumed
            .into(),
    ))
}

/// The same session is usable again (D6 `AuthorityRestored`): unresolved
/// saves take their check step, Navigation is bound to the authority (an
/// equal one is a no-op that keeps the user's page; a new corpus revision is
/// read back), and the reads on screen are refreshed: the watch cache a
/// detail page's progress shows, the personal shelves and the library index.
/// Playback reports without an answer are sent again at once, and so is what a
/// page could not read meanwhile.
fn restored(state: &mut State, authority: Authority) -> DomainUpdateResult {
    state.connection.authority = Some(authority);
    // The reads below capture the receipt: the restored one, not the
    // outage's.
    publish_access(state);
    let bind = crate::domains::ui::shell_ui::navigation::bind(state);
    // This invalidates Home too. Let a same-authority read finish and
    // coalesce further refreshes while it is in flight.
    crate::domains::ui::library_ui::all_libraries::invalidate(state);
    crate::domains::ui::home_rows::runtime::images_restored(state);
    DomainUpdateResult::task(Task::batch([
        resumed(),
        bind,
        crate::domains::ui::feedback_ui::alerts::read_again(state),
        crate::domains::ui::playback_ui::ordinary::server_answers(state),
        crate::domains::ui::playback_ui::ordinary::read_after_invalidation(
            state,
        ),
        crate::domains::ui::channels::personal_root::invalidate(state),
    ]))
}

/// `ClearSession`: a sign-out runs the native sign-out (the server is told,
/// and its completion shows the login flow); an expired login is only
/// forgotten on this device. The lifecycle accepts any result.
fn clear_session(
    state: &mut State,
    op: OpId,
    server: &ServerKey,
    scope: ClearScope,
) -> Task<DomainMessage> {
    let cleared = Task::done(message(Message::Done {
        op,
        outcome: Outcome::Reported(ConnectionResult::Done),
    }));
    // Another server was chosen. By now the services are the ones for it, and
    // the login that is saved there has to stay.
    if server_key(&state.server_url).as_ref() != Some(server) {
        return cleared;
    }
    let signing_out = matches!(
        state.connection.state(),
        Some(ConnectionState::SignedOut {
            reason: SignedOutReason::SignedOut,
            ..
        })
    ) && scope == ClearScope::Session;
    let expired = matches!(
        state.connection.state(),
        Some(ConnectionState::LoginExpired { .. })
    );
    let next = if state.direct_connection.is_some() {
        // Opened anew, it probes the server.
        Task::done(DomainMessage::Endpoint(
            crate::endpoint::Message::RestartCurrent,
        ))
    } else if signing_out || expired {
        // These two show a login flow without a probe.
        look_for_accounts(state)
    } else {
        Task::none()
    };
    if signing_out {
        let logout =
            crate::domains::auth::update_handlers::handle_logout(state)
                .map(DomainMessage::Auth);
        return if state.direct_connection.is_some() {
            logout.chain(cleared).chain(next)
        } else {
            Task::batch([logout.chain(next), cleared])
        };
    }
    let auth = state.domains.auth.state.auth_service.clone();
    Task::future(async move {
        if let Err(error) = auth.forget_session().await {
            log::warn!("[Connection] Clearing the session failed: {error}");
        }
    })
    .discard()
    .chain(cleared)
    .chain(next)
}

/// Ask whether the server has an account, after it refused a sign-in or the
/// setup, or ended a session. Without any, no password is right. With one,
/// the setup is over.
pub(crate) fn look_for_accounts(state: &State) -> Task<DomainMessage> {
    let api = state.api_service.clone();
    Task::future(async move { api.probe_server().await }).then(|answer| {
        match answer {
            Ok(status) => {
                let any = !status.needs_setup;
                Task::done(message(Message::Accounts { any }))
            }
            Err(_) => Task::none(),
        }
    })
}

/// If the setup is open: whether it waits for an answer of its own.
fn setup_waits(state: &State) -> Option<bool> {
    use crate::domains::auth::types::AuthenticationFlow;
    match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::FirstRunSetup {
            loading,
            claim_loading,
            ..
        } => Some(*loading || *claim_loading),
        _ => None,
    }
}

/// With an account on the server its setup is over, wherever it was
/// finished, and without one there is nothing to sign in to. If the page for
/// the other case is open, the login flow starts anew from the server's
/// status. It was asked under the current epoch, so nobody signed in since.
fn accounts_known(state: &mut State, any: bool) -> DomainUpdateResult {
    let waits = setup_waits(state);
    // The account can be the one that the setup just made. The answer to
    // that request says how it goes on.
    if any != waits.is_some() || waits == Some(true) {
        return DomainUpdateResult::task(Task::none());
    }
    if any {
        state.connection.notice = Some(LoginNotice {
            message: Some(HAS_ACCOUNT.to_owned()),
            password_form: false,
            remember_device: false,
        });
    }
    credentials_cleared(state)
}

/// A new session, or none: bind it and do what it means natively.
fn authority_changed(
    state: &mut State,
    authority: Option<Authority>,
) -> DomainUpdateResult {
    use crate::common::messages::cross_domain;
    let previous =
        std::mem::replace(&mut state.connection.authority, authority.clone());
    publish_access(state);
    let same_login = |a: &Authority, b: &Authority| {
        a.account == b.account && a.server == b.server
    };
    match (previous, authority) {
        // Access changed within the login (policy, libraries or server id):
        // a new epoch fences every result computed under the old access.
        (Some(previous), Some(current)) if same_login(&previous, &current) => {
            let kept = cross_domain::clear_cached_content_keeping_frames(state);
            let scan =
                crate::domains::library::update_handlers::scan_monitor::fetch(
                    state,
                )
                .map(DomainMessage::Library);
            let startup = crate::domains::library::startup::update(
                state,
                crate::domains::library::startup::Message::AccessChanged,
            );
            DomainUpdateResult::task(Task::batch([
                kept,
                scan,
                Task::done(DomainMessage::Player(
                    crate::domains::player::messages::PlayerMessage::Stop,
                )),
                startup,
            ]))
        }
        (_, Some(_)) => signed_in(state),
        (Some(_), None) => DomainUpdateResult::with_events(
            Task::none(),
            vec![
                CrossDomainEvent::ClearMediaStore,
                CrossDomainEvent::ClearLibraries,
                CrossDomainEvent::ClearCurrentShowData,
                CrossDomainEvent::UserLoggedOut,
            ],
        ),
        (None, None) => DomainUpdateResult::task(Task::none()),
    }
}

/// The session is verified: show it signed in, as a login always did.
fn signed_in(state: &mut State) -> DomainUpdateResult {
    use crate::domains::auth::update_handlers::handle_login_success;
    // A notice for a login flow that did not run is stale once signed in.
    state.connection.notice = None;
    // So is a status from before the first account was made.
    if let Some(setup) = &mut state.connection.setup {
        setup.needs_setup = false;
    }
    let Some((user, permissions, mode)) = state.connection.identity.clone()
    else {
        return DomainUpdateResult::task(Task::none());
    };
    state.domains.auth.state.auto_login_enabled =
        user.preferences.auto_login_enabled;
    state.domains.settings.preferences.auto_login_enabled =
        user.preferences.auto_login_enabled;
    let watch =
        handle_login_success(state, user.clone(), permissions.clone(), mode);
    DomainUpdateResult::with_events(
        Task::batch([
            watch.map(DomainMessage::Auth),
            Task::done(DomainMessage::Focus(
                crate::common::focus::FocusMessage::Clear,
            )),
        ]),
        vec![
            CrossDomainEvent::UserAuthenticated(user, permissions),
            CrossDomainEvent::AuthenticationComplete,
        ],
    )
}

/// The lifecycle's verified receipt, while access may be used: Ready, or
/// Unavailable on a grant still current (browse only).
fn receipt(host: &ConnectionHost) -> Option<ContentAccessReceipt> {
    let usable = matches!(
        host.state(),
        Some(ConnectionState::Ready { .. })
            | Some(ConnectionState::Unavailable {
                authority: Some(_),
                cached: true,
                ..
            })
    );
    let grant = host.controller.grant()?;
    (usable && host.authority.is_some())
        .then(|| host.accepted.clone())
        .flatten()
        .map(|snapshot| AccessReceipt::new(snapshot, grant))
}

/// Keep the native receipt and the API client's copy on the lifecycle's.
pub(crate) fn publish_access(state: &mut State) {
    let receipt = receipt(&state.connection);
    state.api_service.publish_content_access(receipt.clone());
    state.content_access = receipt;
}

/// After every step: mirror access, take the access-loss path, and show the
/// native screen for the state the lifecycle entered.
fn reflect(
    state: &mut State,
    before: Option<&ConnectionState>,
) -> DomainUpdateResult {
    let had_access = state.content_access.is_some();
    let previous = state.content_access.clone();
    publish_access(state);
    let mut tasks = Vec::new();
    // Renewed within the session: the disk cache keeps its grant current.
    let same_access = |old: &ContentAccessReceipt,
                       new: &ContentAccessReceipt| {
        old.account_id == new.account_id
            && old.server_id == new.server_id
            && old.policy_revision == new.policy_revision
            && old.corpus_revision == new.corpus_revision
            && old.permitted_library_ids == new.permitted_library_ids
    };
    if let (Some(old), Some(current), Some(cache)) = (
        previous.as_ref(),
        state.content_access.as_ref(),
        state.disk_media_repo_cache.as_ref(),
    ) && same_access(old, current)
    {
        cache.renew(current.clone());
    } else if let (Some(current), Some(cache)) = (
        state.content_access.as_ref(),
        state.disk_media_repo_cache.as_ref(),
    ) {
        cache.observe(current);
    }
    // Access lost while the session stays bound (a lapse, a refusal, a clock
    // mismatch): leave what can no longer be drawn.
    if had_access
        && state.content_access.is_none()
        && state.connection.authority.is_some()
    {
        let home = crate::domains::ui::shell_ui::navigation::home(state);
        crate::common::messages::cross_domain::clear_cached_content(state);
        state.domains.ui.state.error_message = Some(
            "Content access could not be verified. Reconnect to refresh your libraries."
                .into(),
        );
        tasks.push(home);
        tasks.push(Task::done(DomainMessage::Player(
            crate::domains::player::messages::PlayerMessage::Stop,
        )));
    }
    let entered = state.connection.state().cloned();
    let kind = |s: Option<&ConnectionState>| s.map(std::mem::discriminant);
    if kind(before) != kind(entered.as_ref()) {
        tasks.push(entered_screen(state, entered.as_ref()));
    }
    DomainUpdateResult::task(Task::batch(tasks))
}

/// The native screen for a state the lifecycle just entered.
fn entered_screen(
    state: &mut State,
    entered: Option<&ConnectionState>,
) -> Task<DomainMessage> {
    use crate::domains::auth::{
        security::secure_credential::SecureCredential,
        types::AuthenticationFlow,
    };
    // The automatic login stands in for the first login flow the lifecycle
    // starts; a restored session or a sign-out leaves none for it.
    let automatic = match entered {
        Some(
            ConnectionState::SignedOut { .. }
            | ConnectionState::LoginExpired { .. }
            | ConnectionState::Ready { .. },
        ) => state.connection.automatic_login.take(),
        _ => None,
    };
    let login_flow = match entered {
        Some(ConnectionState::SignedOut { reason, .. }) => {
            *reason != SignedOutReason::SignedOut
        }
        Some(ConnectionState::LoginExpired { .. }) => true,
        _ => false,
    };
    if let Some(login) = automatic
        && login_flow
    {
        state.connection.identity = None;
        return automatic_login(state, login);
    }
    match entered {
        // A sign-out's own completion shows the login flow.
        Some(ConnectionState::SignedOut {
            reason: SignedOutReason::SignedOut,
            ..
        }) => {
            state.connection.identity = None;
            Task::none()
        }
        // A local reset still clearing: its end starts the login flow.
        Some(ConnectionState::SignedOut { .. })
            if state.connection.resetting =>
        {
            state.connection.identity = None;
            Task::none()
        }
        // No session, or another server, once the probe answered: start the
        // native login flow (D6: the lifecycle owns this start).
        Some(ConnectionState::SignedOut { .. }) => {
            state.connection.identity = None;
            crate::domains::auth::update_handlers::handle_load_users(state)
                .map(DomainMessage::Auth)
        }
        Some(ConnectionState::LoginExpired { .. }) => {
            state.connection.identity = None;
            let message = "Your session has ended. Sign in again to continue.";
            // Nobody chose to be forgotten. Only a device that remembers
            // somebody has a stored session.
            let remember_device = state.domains.auth.state.auto_login_enabled
                || state.connection.stored.is_some();
            if state.direct_connection.is_some() {
                // The link is opened anew now, and the login flow after that
                // comes in place of this form.
                state.connection.notice = Some(LoginNotice {
                    message: Some(message.into()),
                    password_form: true,
                    remember_device,
                });
            }
            state.domains.auth.state.auth_flow =
                AuthenticationFlow::PreAuthLogin {
                    username: String::new(),
                    password: SecureCredential::new(String::new()),
                    show_password: false,
                    remember_device,
                    error: Some(message.into()),
                    loading: false,
                };
            crate::domains::auth::update::focus_task_for_current_auth_flow(
                state,
            )
        }
        // The desktop's recovery card or access-error screen: its actions
        // take the keyboard focus.
        _ if !state.interface_mode.is_tenfoot()
            && crate::domains::auth::update::lifecycle_screen(state) =>
        {
            crate::domains::auth::update::focus_task_for_current_auth_flow(
                state,
            )
        }
        _ => Task::none(),
    }
}

/// Sign the automatic login's account in, as the login flow would; its
/// result reaches the lifecycle as `SignedIn`. Refused, the login flow runs.
fn automatic_login(
    state: &mut State,
    login: AutomaticLogin,
) -> Task<DomainMessage> {
    use crate::domains::auth::{
        messages::AuthMessage, types::AuthenticationFlow,
    };
    state.domains.auth.state.auth_flow = AuthenticationFlow::LoadingUsers;
    let auth = state.domains.auth.state.auth_service.clone();
    Task::perform(
        async move {
            auth.authenticate_device(login.username, login.password, true)
                .await
        },
        |result| {
            DomainMessage::Auth(match result {
                Ok(result) => AuthMessage::AuthResult(Ok(result)),
                Err(error) => {
                    log::warn!(
                        "[Connection] The automatic sign-in failed: {error}"
                    );
                    AuthMessage::LoadUsers
                }
            })
        },
    )
}

/// The host's login flow signed `user` in (D6 `SignedIn`): the lifecycle
/// verifies access before the session counts as signed in.
pub fn login_succeeded(
    state: &mut State,
    user: User,
    permissions: UserPermissions,
) -> DomainUpdateResult {
    let Some(server) = server_key(&state.server_url) else {
        return DomainUpdateResult::task(Task::none());
    };
    let account = AccountKey(user.id.to_string());
    state.connection.stored = None;
    state.connection.identity =
        Some((user, permissions, AuthenticationMode::Online));
    let epoch = state.connection.epoch();
    let result = step(state, ConnectionEvent::SignedIn { server, account });
    if state.connection.epoch() != epoch {
        // The lifecycle took the login, which closes its server picker: an
        // editor still open can no longer choose a server.
        state.connection.picker = None;
    }
    result
}

/// The host cleared the stored credentials itself, in a local auth reset or
/// a session retirement (D6 `CredentialsCleared`): the session ends, its
/// `AuthorityChanged(none)` runs the sign-out cleanup, and the lifecycle
/// probes the server, so its `SignedOut` starts the login flow from the
/// server's current setup status.
pub fn credentials_cleared(state: &mut State) -> DomainUpdateResult {
    step(state, ConnectionEvent::CredentialsCleared)
}

/// Take a recovery action; anything not listed and enabled is ignored.
pub fn activate(
    state: &mut State,
    action: ConnectionActionKind,
) -> DomainUpdateResult {
    step(state, ConnectionEvent::Activate { action })
}

/// Ask the lifecycle for the server picker (`Change server`). True when it
/// opened one: the caller's editor is that picker.
pub fn open_picker(state: &mut State) -> (bool, DomainUpdateResult) {
    if state.connection.picker.is_some() {
        return (true, DomainUpdateResult::task(Task::none()));
    }
    let result = activate(state, ConnectionActionKind::ChangeServer);
    (state.connection.picker.is_some(), result)
}

/// The picker closed without a choice.
pub fn picker_cancelled(state: &mut State) -> DomainUpdateResult {
    let Some(op) = state.connection.picker.take() else {
        return DomainUpdateResult::task(Task::none());
    };
    step(
        state,
        ConnectionEvent::Effect {
            op,
            result: ConnectionResult::Cancelled,
        },
    )
}

/// The picker's server is stored and new services are in place for it, even
/// for the address they replace: report it. The lifecycle starts a new epoch,
/// which fences every output of the replaced services.
pub fn server_chosen(state: &mut State) -> DomainUpdateResult {
    let (Some(op), Some(server)) = (
        state.connection.picker.take(),
        server_key(&state.server_url),
    ) else {
        return DomainUpdateResult::task(Task::none());
    };
    // The next login flow is the chosen server's: a notice from the last
    // one's session is stale, and a local reset's end, fenced by the epoch
    // this choice ends, never arrives to release it.
    if !state.skip_stored_session {
        state.connection.notice = None;
    }
    state.connection.resetting = false;
    step(
        state,
        ConnectionEvent::Effect {
            op,
            result: ConnectionResult::ServerChosen { server },
        },
    )
}

fn clock_samples(
    wake: Option<u64>,
) -> impl futures::Stream<Item = DomainMessage> {
    use ferrex_player_foundation::host_clock::{
        monotonic_us, suspend_inclusive_us,
    };

    futures::stream::unfold(wake, |wake| async move {
        let wait = wake.map_or(TICK, |at| {
            TICK.min(Duration::from_micros(
                at.saturating_sub(suspend_inclusive_us()),
            ))
        });
        tokio::time::sleep(wait).await;
        let boot_us = suspend_inclusive_us();
        let sample = message(Message::Clock {
            boot_us,
            mono_us: monotonic_us(),
        });
        // Deliver a due deadline once. The next lifecycle deadline changes
        // the subscription key, even if the last timer is still sleeping.
        Some((sample, wake.filter(|at| *at > boot_us)))
    })
}

/// The ticker, the outside signals and what the setup waits for, one
/// subscription each.
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    Subscription::batch([
        Subscription::run_with(state.connection.wake_at_us, |wake| {
            clock_samples(*wake)
        }),
        signals(state),
        direct_paths(state),
        setup_elsewhere(state),
        Subscription::run(network),
    ])
}

/// Somebody can finish the setup elsewhere, such as in a browser, while it
/// is open here. The app would only hear of it from a step that the server
/// refuses, and the remote of a television cannot take one.
fn setup_elsewhere(state: &State) -> Subscription<DomainMessage> {
    if setup_waits(state) != Some(false) {
        return Subscription::none();
    }
    let data = Signals {
        api: state.api_service.clone(),
    };
    Subscription::run_with(data, |data| {
        first_account(data.api.clone(), LOOK_AGAIN)
    })
}

/// Asks the server after every `pause` and tells when it has an account.
fn first_account(
    api: std::sync::Arc<dyn ferrex_player_api::services::api::ApiService>,
    pause: Duration,
) -> impl futures::Stream<Item = DomainMessage> {
    futures::stream::unfold(api, move |api| async move {
        loop {
            tokio::time::sleep(pause).await;
            let answer = api.probe_server().await;
            if answer.is_ok_and(|status| !status.needs_setup) {
                return Some((message(Message::Accounts { any: true }), api));
            }
        }
    })
}

/// A Wi-Fi to Ethernet handoff can keep the portal's availability flag
/// true throughout. Pass on each usable change so a waiting retry and
/// the direct endpoint can react without waiting for an offline sample.
#[cfg(all(target_os = "linux", feature = "desktop-integration"))]
fn network() -> impl futures::Stream<Item = DomainMessage> {
    use ashpd::desktop::network_monitor::NetworkMonitor;
    use futures::{SinkExt, StreamExt};
    iced::stream::channel(4, async |mut output| {
        let monitor = match NetworkMonitor::new().await {
            Ok(monitor) => monitor,
            Err(error) => {
                log::info!(
                    "[Connection] No network monitor portal ({error}); reconnecting on the backoff alone"
                );
                return;
            }
        };
        let mut changes = match monitor.receive_changed().await {
            Ok(changes) => changes,
            Err(error) => {
                log::info!(
                    "[Connection] The network monitor portal cannot report availability ({error}); reconnecting on the backoff alone"
                );
                return;
            }
        };
        while changes.next().await.is_some() {
            if monitor.is_available().await.unwrap_or(false)
                && output
                    .send(message(Message::NetworkAvailable))
                    .await
                    .is_err()
            {
                return;
            }
        }
    })
}

#[cfg(not(all(target_os = "linux", feature = "desktop-integration")))]
fn network() -> impl futures::Stream<Item = DomainMessage> {
    futures::stream::empty()
}

#[derive(Clone)]
struct DirectPaths {
    owner: Arc<NativeConnection>,
    epoch: u64,
    after: BridgePath,
}

impl std::hash::Hash for DirectPaths {
    fn hash<H: std::hash::Hasher>(&self, hasher: &mut H) {
        Arc::as_ptr(&self.owner).hash(hasher);
        self.epoch.hash(hasher);
    }
}

fn direct_paths(state: &State) -> Subscription<DomainMessage> {
    let Some(owner) = &state.direct_connection else {
        return Subscription::none();
    };
    let data = DirectPaths {
        owner: owner.clone(),
        epoch: state.connection.epoch(),
        after: state.connection.path,
    };
    Subscription::run_with(data, |data| {
        futures::stream::unfold(data.clone(), |mut data| async move {
            let path = data.owner.path_changed(data.after).await;
            if path.closed {
                return None;
            }
            data.after = path;
            let event = Message::DirectPath {
                owner: Arc::downgrade(&data.owner),
                epoch: data.epoch,
                path,
            };
            Some((message(event), data))
        })
    })
}

#[derive(Clone)]
struct Signals {
    api: std::sync::Arc<dyn ferrex_player_api::services::api::ApiService>,
}
impl std::hash::Hash for Signals {
    fn hash<H: std::hash::Hasher>(&self, hasher: &mut H) {
        (std::sync::Arc::as_ptr(&self.api) as *const () as usize).hash(hasher);
    }
}

fn signals(state: &State) -> Subscription<DomainMessage> {
    let data = Signals {
        api: state.api_service.clone(),
    };
    Subscription::run_with(data, |data| {
        let receiver = data.api.connection_signals();
        futures::stream::unfold(receiver, |receiver| async move {
            let mut receiver = receiver?;
            loop {
                match receiver.recv().await {
                    Ok(signal) => {
                        return Some((
                            message(Message::Signal(signal)),
                            Some(receiver),
                        ));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(
                        _,
                    )) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        return None;
                    }
                }
            }
        })
    })
}

/// Fixture helpers that drive the real lifecycle (test support).
pub use crate::testing::connection as testing;

#[cfg(test)]
#[path = "connection/adapter_tests.rs"]
mod adapter_tests;

#[cfg(test)]
mod tests {
    //! The host wiring the lifecycle's fixtures cannot see: startup through
    //! the native executors' results, the epoch fence across a server
    //! change, and the boot-clock ticker. The lifecycle's own decisions are
    //! its fixtures' (C1-C8).
    use super::*;
    use crate::common::messages::ContentTaskAuthority;
    use ferrex_presentation::connection_lifecycle::OutageCause;

    fn user() -> User {
        let now = chrono::Utc::now();
        User {
            id: uuid::Uuid::from_u128(0xacc0),
            username: "viewer".into(),
            display_name: "Viewer".into(),
            avatar_url: None,
            created_at: now,
            updated_at: now,
            last_login: None,
            is_active: true,
            email: None,
            preferences: Default::default(),
        }
    }

    fn permissions(user: &User) -> UserPermissions {
        UserPermissions {
            user_id: user.id,
            roles: Vec::new(),
            permissions: std::collections::HashMap::new(),
            permission_details: None,
        }
    }

    fn deliver(state: &mut State, outcome: Outcome) {
        let op = testing::take_pending(state).expect("a request").op();
        let result = update(state, Message::Done { op, outcome });
        drop(settle(state, result));
    }

    #[tokio::test]
    async fn startup_reaches_ready_through_the_executors_and_mints_the_epoch() {
        let mut state = State::new("http://127.0.0.1:9".into());
        // Requests are answered here, in place of the server.
        testing::fixture(&mut state);
        drop(start(&mut state));
        assert!(matches!(
            state.connection.state(),
            Some(ConnectionState::Connecting { server: None })
        ));
        let user = user();
        let now = chrono::Utc::now();
        let server_url = state.server_url.clone();
        deliver(
            &mut state,
            Outcome::Stored(Some(Box::new(StoredAuth {
                token: ferrex_core::player_prelude::AuthToken {
                    access_token: "stored".into(),
                    refresh_token: "refresh".into(),
                    expires_in: 900,
                    session_id: None,
                    device_session_id: None,
                    user_id: Some(user.id),
                    scope: Default::default(),
                },
                user: user.clone(),
                server_url,
                permissions: None,
                stored_at: now,
                device_trust_expires_at: None,
                refresh_token: None,
            }))),
        );
        assert!(state.connection.stored.is_some());
        deliver(
            &mut state,
            Outcome::Reachable(Box::new(serde_json::from_str("{}").unwrap())),
        );
        // No authority exists before access is verified.
        assert!(ContentTaskAuthority::capture(&state).is_none());
        assert!(!state.is_authenticated);
        deliver(
            &mut state,
            Outcome::Validated(Box::new((user.clone(), permissions(&user)))),
        );
        let Some(testing::Pending::Verify(_, nonce)) =
            testing::pending(&state).cloned()
        else {
            panic!("access is verified next");
        };
        let snapshot = testing::snapshot_for(user.id);
        deliver(
            &mut state,
            Outcome::Verified(Box::new(VerifyReply {
                lease: ferrex_presentation::access_lease::LeaseReply::Lease {
                    version: 2,
                    request_nonce: nonce,
                    server_now: snapshot
                        .verified_at
                        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
                },
                snapshot: snapshot.clone(),
                started_mono_us: crate::host_now().mono_us,
            })),
        );
        let Some(ConnectionState::Ready { authority, .. }) =
            state.connection.state().cloned()
        else {
            panic!("Ready: {:?}", state.connection.state());
        };
        assert_eq!(authority.account, AccountKey(user.id.to_string()));
        assert_eq!(authority.epoch, state.connection.epoch());
        // Every reader takes the lifecycle's authority, and the session is
        // signed in natively, restored automatically.
        assert_eq!(state.connection.authority(), Some(&authority));
        assert_eq!(
            ContentTaskAuthority::capture(&state).unwrap().authority,
            authority
        );
        assert_eq!(
            crate::domains::ui::shell_ui::navigation::authority(&state),
            Some(authority)
        );
        assert_eq!(state.content_access.as_deref(), Some(&snapshot));
        assert!(state.is_authenticated && state.connection.network_actions());
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            crate::domains::auth::types::AuthenticationFlow::Authenticated {
                mode: AuthenticationMode::AutoLogin,
                ..
            }
        ));
    }

    /// A saved session that cannot be checked stays on screen as an outage,
    /// never the login flow, and Retry checks it again: an unreachable server
    /// is probed again, and an unreadable keychain is read again.
    #[tokio::test]
    async fn failed_restore_stays_visible_and_retry_rechecks_saved_session() {
        let retry = |state: &mut State| {
            let result = activate(state, ConnectionActionKind::Retry);
            drop(settle(state, result));
        };
        let mut state = State::new("http://127.0.0.1:9".into());
        testing::restore(&mut state, user().id);
        assert_eq!(testing::requested(&state), Some("probe"));
        testing::fail(&mut state, ConnectionFailure::Network);
        assert!(matches!(
            state.connection.state(),
            Some(ConnectionState::Unavailable {
                authority: None,
                cause: OutageCause::Unreachable,
                ..
            })
        ));
        assert!(!state.is_authenticated);
        retry(&mut state);
        assert_eq!(testing::requested(&state), Some("probe"));

        let mut state = State::new("http://127.0.0.1:9".into());
        testing::fixture(&mut state);
        drop(start(&mut state));
        // The executor reports a keychain error as an unusable answer.
        deliver(
            &mut state,
            Outcome::Reported(ConnectionResult::Failed {
                failure: ConnectionFailure::Invalid,
            }),
        );
        assert!(matches!(
            state.connection.state(),
            Some(ConnectionState::Unavailable {
                cause: OutageCause::Storage,
                ..
            })
        ));
        retry(&mut state);
        assert_eq!(testing::requested(&state), Some("read"));
    }

    #[tokio::test]
    async fn a_server_change_bumps_the_epoch_and_fences_a_late_result() {
        let mut state = State::new("http://127.0.0.1:9".into());
        testing::sign_in(&mut state);
        let before = state.connection.epoch();
        let captured = ContentTaskAuthority::capture(&state).unwrap();
        assert!(captured.is_current(&state));
        let late = testing::hold_verification(&mut state).unwrap();
        // The server editor is the lifecycle's picker; it stores the new
        // server (here: the replacement state's address) before reporting.
        let (opened, _) = open_picker(&mut state);
        assert!(opened);
        state.server_url = "http://127.0.0.1:10".into();
        let chosen = server_chosen(&mut state);
        drop(settle(&mut state, chosen));
        assert!(state.connection.epoch() > before);
        // The new server is probed before its login flow shows, and the
        // probe's setup status is kept for that flow.
        assert_eq!(testing::requested(&state), Some("probe"));
        assert!(matches!(
            state.connection.state(),
            Some(ConnectionState::Connecting { server: Some(_) })
        ));
        deliver(
            &mut state,
            Outcome::Reachable(Box::new(serde_json::from_str("{}").unwrap())),
        );
        assert!(state.connection.setup_status().is_some());
        assert!(matches!(
            state.connection.state(),
            Some(ConnectionState::SignedOut {
                reason: SignedOutReason::ChangedServer,
                ..
            })
        ));
        assert!(state.connection.authority().is_none());
        assert!(!captured.is_current(&state));
        // The old session's verification arrives late: dropped (I2).
        let snapshot = testing::snapshot_for(user().id);
        drop(testing::deliver(&mut state, late, Ok(snapshot)));
        assert!(state.connection.verified.is_none());
        assert!(matches!(
            state.connection.state(),
            Some(ConnectionState::SignedOut { .. })
        ));
        assert!(state.connection.authority().is_none());
        assert!(state.content_access.is_none());
    }

    /// D6: streams share the lifecycle's backoff. Repeated interruptions
    /// recover on the next probe even when verification is still far away.
    #[tokio::test]
    async fn interrupted_streams_recover_together_on_the_next_backed_off_probe()
    {
        let mut state = State::new("http://127.0.0.1:9".into());
        testing::sign_in(&mut state);
        // The session's access, on a grant checked again in 30 s.
        let base = state.content_access.as_deref().cloned().unwrap();
        let grant = || {
            let mut snapshot = base.clone();
            snapshot.verified_at = chrono::Utc::now();
            snapshot.expires_at =
                snapshot.verified_at + chrono::Duration::seconds(60);
            snapshot
        };
        let verified = |state: &State| {
            let Some(testing::Pending::Verify(_, nonce)) =
                testing::pending(state).cloned()
            else {
                panic!("a verification: {:?}", testing::requested(state));
            };
            let snapshot = grant();
            Outcome::Verified(Box::new(VerifyReply {
                lease: ferrex_presentation::access_lease::LeaseReply::Lease {
                    version: 2,
                    request_nonce: nonce,
                    server_now: snapshot
                        .verified_at
                        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
                },
                snapshot,
                started_mono_us: crate::host_now().mono_us,
            }))
        };
        let reachable = || {
            Outcome::Reachable(Box::new(serde_json::from_str("{}").unwrap()))
        };
        let ended = |state: &mut State| {
            let result = update(
                state,
                Message::StreamEnded {
                    stream: Stream::MediaEvents,
                    end: StreamEnd::Unreachable,
                },
            );
            drop(settle(state, result));
        };
        let first = state.connection.stream(Stream::MediaEvents).unwrap();

        // It fails alone: the lifecycle probes, and the answer runs it again.
        ended(&mut state);
        assert_eq!(state.connection.stream(Stream::MediaEvents), None);
        assert_eq!(testing::requested(&state), Some("probe"));
        deliver(&mut state, reachable());
        let second = state.connection.stream(Stream::MediaEvents).unwrap();
        assert_ne!(second, first);
        let outcome = verified(&state);
        deliver(&mut state, outcome);
        assert!(state.connection.network_actions());

        // It fails again at once. The check its first report caused found
        // the session as it was (a false alarm), so this report's check is
        // held back (D6 Backoff), and it stays off.
        ended(&mut state);
        assert_eq!(testing::requested(&state), None);
        assert_eq!(state.connection.stream(Stream::MediaEvents), None);
        assert!(state.connection.stream(Stream::ImageEvents).is_some());

        let wake = state.connection.wake_at_us().unwrap();
        assert!(wake <= crate::host_now().mono_us + 1_000_000);
        let image = state.connection.stream(Stream::ImageEvents).unwrap();
        drop(stream_ended(
            &mut state,
            Stream::ImageEvents,
            StreamEnd::Unreachable,
        ));
        assert_eq!(state.connection.wake_at_us(), Some(wake));
        assert_eq!(testing::requested(&state), None);
        // Drive the real ticker. A held report cannot wait for the regular
        // verification or run before the scheduled backoff.
        use futures::StreamExt;
        let mut samples = Box::pin(clock_samples(Some(wake)));
        let event =
            tokio::time::timeout(Duration::from_secs(2), samples.next())
                .await
                .unwrap()
                .unwrap();
        let DomainMessage::Connection(Message::Clock { boot_us, mono_us }) =
            event
        else {
            panic!("expected a clock sample");
        };
        assert!(boot_us >= wake);
        let sample = clock(&mut state, boot_us, mono_us);
        drop(settle(&mut state, sample));
        assert_eq!(testing::requested(&state), Some("probe"));
        deliver(&mut state, reachable());
        let third = state.connection.stream(Stream::MediaEvents).unwrap();
        assert_ne!(third, second);
        assert_ne!(
            state.connection.stream(Stream::ImageEvents).unwrap(),
            image
        );
        // A refusal on this run must not reopen on the same check's verify.
        drop(stream_ended(
            &mut state,
            Stream::ImageEvents,
            StreamEnd::Refused,
        ));
        let outcome = verified(&state);
        deliver(&mut state, outcome);
        assert_eq!(state.connection.stream(Stream::ImageEvents), None);
        assert_eq!(testing::requested(&state), None);
        assert_eq!(state.connection.stream(Stream::MediaEvents), Some(third));

        // An outage removes every stream; Ready starts them fresh.
        drop(testing::reverify(
            &mut state,
            Err(ConnectionFailure::Network),
        ));
        assert!(!state.connection.network_actions());
        for stream in
            [Stream::LiveTarget, Stream::MediaEvents, Stream::ImageEvents]
        {
            assert_eq!(state.connection.stream(stream), None);
        }
        drop(testing::reverify(&mut state, Ok(grant())));
        assert!(state.connection.network_actions());
        assert!(
            state
                .connection
                .stream(Stream::MediaEvents)
                .is_some_and(|token| token > third)
        );
        assert!(state.connection.stream(Stream::LiveTarget).is_some());
    }

    /// D6: the desktop address editor is the lifecycle's server picker.
    /// When it closes with the screen it served, without a choice (here
    /// Ready returns after access was refused), the picker is reported
    /// `Cancelled`, so Change server is offered again.
    #[tokio::test]
    async fn the_server_editor_closing_with_its_screen_cancels_the_picker() {
        use crate::domains::auth::server_recovery;
        use ferrex_player_auth::messages::{
            AuthMessage, ServerRecoveryMessage,
        };
        let mut state = State::new("http://127.0.0.1:9".into());
        testing::sign_in(&mut state);
        let mut snapshot = state.content_access.as_deref().cloned().unwrap();
        // Access is refused: the access-error screen offers the editor.
        drop(testing::reverify(
            &mut state,
            Err(ConnectionFailure::Http { status: 403 }),
        ));
        assert!(crate::domains::ui::views::auth::access_error_shown(&state));
        let epoch = state.connection.epoch();
        drop(crate::update::update(
            &mut state,
            DomainMessage::Auth(AuthMessage::ServerRecovery(
                ServerRecoveryMessage::Open { epoch },
            )),
        ));
        assert!(server_recovery::current(&state).is_some());
        assert!(state.connection.picker_open());
        // Retry: access is verified again, and the screen goes.
        let retried = activate(&mut state, ConnectionActionKind::Retry);
        drop(settle(&mut state, retried));
        snapshot.verified_at = chrono::Utc::now();
        snapshot.expires_at = snapshot.verified_at + chrono::Duration::hours(1);
        let server = server_key(&state.server_url).unwrap();
        let account = AccountKey(snapshot.account_id.to_string());
        drop(testing::answer_pending(
            &mut state,
            &server,
            &account,
            Ok(snapshot),
        ));
        assert!(matches!(
            state.connection.state(),
            Some(ConnectionState::Ready { .. })
        ));
        drop(crate::update::update(&mut state, DomainMessage::NoOp));
        assert!(server_recovery::current(&state).is_none());
        assert!(!state.connection.picker_open());
        assert!(state.connection.offers(ConnectionActionKind::ChangeServer));
    }

    /// Demo mode's account signs in in place of the first login flow, once
    /// the lifecycle found no stored session and the server answered, so
    /// the lifecycle knows the server its `SignedIn` names and takes it.
    #[tokio::test]
    async fn the_automatic_login_signs_in_once_no_stored_session_is_found() {
        use crate::domains::auth::{
            messages::AuthMessage, update::update_auth,
        };
        use futures::StreamExt;
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.auth.state.auth_service = std::sync::Arc::new(
            crate::infra::preset_stubs::StubAuthService::new(),
        );
        state.connection.automatic_login = Some(AutomaticLogin {
            username: "demo_admin".into(),
            password: "demodemo".into(),
        });
        testing::fixture(&mut state);
        drop(start(&mut state));
        deliver(&mut state, Outcome::Stored(None));
        // Not before the server answered.
        assert!(state.connection.automatic_login.is_some());
        let op = testing::take_pending(&mut state).expect("the probe").op();
        let outcome =
            Outcome::Reachable(Box::new(serde_json::from_str("{}").unwrap()));
        let result = update(&mut state, Message::Done { op, outcome });
        let login = settle(&mut state, result);
        assert!(state.connection.automatic_login.is_none());
        let mut outputs = iced_runtime::task::into_stream(login).unwrap();
        let Some(iced_runtime::Action::Output(DomainMessage::Auth(
            signed_in @ AuthMessage::AuthResult(Ok(_)),
        ))) = outputs.next().await
        else {
            panic!("the account signs in");
        };
        let result = update_auth(&mut state, signed_in);
        let mut outputs = iced_runtime::task::into_stream(result.task).unwrap();
        while let Some(action) = outputs.next().await {
            if let iced_runtime::Action::Output(DomainMessage::Auth(
                success @ AuthMessage::LoginSuccess(..),
            )) = action
            {
                drop(update_auth(&mut state, success));
            }
        }
        // The lifecycle took the login: access is verified next.
        assert_eq!(testing::requested(&state), Some("verify"));
    }

    /// A local auth reset ends the session at once (D6 `CredentialsCleared`),
    /// but the login flow its probe starts waits for the reset to finish:
    /// an account list read meanwhile could cache what the reset clears.
    #[tokio::test]
    async fn a_local_reset_holds_the_login_flow_until_the_reset_finishes() {
        use crate::domains::auth::{
            messages::AuthMessage, update::update_auth,
        };
        use futures::StreamExt;
        async fn reads_accounts(task: Task<DomainMessage>) -> bool {
            let Some(mut outputs) = iced_runtime::task::into_stream(task)
            else {
                return false;
            };
            while let Some(action) = outputs.next().await {
                if let iced_runtime::Action::Output(DomainMessage::Auth(
                    AuthMessage::UsersLoaded(_),
                )) = action
                {
                    return true;
                }
            }
            false
        }
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.auth.state.auth_service = std::sync::Arc::new(
            crate::infra::preset_stubs::StubAuthService::new(),
        );
        testing::sign_in(&mut state);
        drop(update_auth(&mut state, AuthMessage::ResetLocalAuthState));
        assert!(state.connection.authority().is_none());
        // The server answers the probe while the reset is still clearing.
        let probed = testing::answer_probe(&mut state, Default::default());
        assert!(matches!(
            state.connection.state(),
            Some(ConnectionState::SignedOut { .. })
        ));
        assert!(!reads_accounts(probed).await);
        // The reset finished: the login flow starts.
        let reset =
            update_auth(&mut state, AuthMessage::LocalAuthStateReset(Ok(())));
        assert!(reads_accounts(reset.task).await);
    }

    /// D6: each scan's progress runs on its own. A finished scan's 404 or
    /// another scan's closed stream stops that scan's alone; the rest keep
    /// showing progress.
    #[tokio::test]
    async fn one_scan_stream_ending_stops_no_other_scan() {
        let mut state = State::new("http://127.0.0.1:9".into());
        testing::sign_in(&mut state);
        let scan = |id| Stream::ScanProgress(uuid::Uuid::from_u128(id));
        let ended = |state: &mut State, stream, end| {
            let result = update(state, Message::StreamEnded { stream, end });
            drop(settle(state, result));
        };
        let running = state.connection.stream(scan(1)).unwrap();
        // A finished scan's stream is refused: nothing for the lifecycle.
        ended(&mut state, scan(2), StreamEnd::Refused);
        assert_eq!(state.connection.stream(scan(2)), None);
        assert_eq!(state.connection.stream(scan(1)), Some(running));
        assert_eq!(testing::requested(&state), None);
        // Another scan's stream closes: the server is checked.
        ended(&mut state, scan(3), StreamEnd::Unreachable);
        assert_eq!(state.connection.stream(scan(3)), None);
        assert_eq!(state.connection.stream(scan(1)), Some(running));
        assert_eq!(testing::requested(&state), Some("probe"));
    }

    #[tokio::test]
    async fn the_boot_clock_ticker_delivers_the_lapse_after_a_suspend() {
        let mut state = State::new("http://127.0.0.1:9".into());
        testing::sign_in(&mut state);
        assert!(state.content_access.is_some());
        let boot = crate::host_now().mono_us;
        let mono = ferrex_player_foundation::host_clock::monotonic_us();
        let first = clock(&mut state, boot, mono);
        drop(settle(&mut state, first));
        // A second later, nothing is due: the root skips the sample.
        assert!(!clock_acts(&state, boot + 1_000_000, mono + 1_000_000));
        // Two hours suspended: the monotonic clock stood still while the
        // boot clock counted, so the hour-long grant lapsed meanwhile.
        let slept = 2 * 3_600 * 1_000_000;
        assert!(clock_acts(&state, boot + slept, mono + 1_000_000));
        let woke = clock(&mut state, boot + slept, mono + 1_000_000);
        drop(settle(&mut state, woke));
        assert!(matches!(
            state.connection.state(),
            Some(ConnectionState::Unavailable {
                cause: OutageCause::AccessLapsed,
                cached: false,
                ..
            })
        ));
        assert!(state.content_access.is_none());
        // The recheck went out at once (C5), not after a sleep.
        assert_eq!(testing::requested(&state), Some("verify"));
    }
}
