//! Connection lifecycle (D6, user plan section 2.5): one controller, on every
//! host, from the stored session to a verified, current [`Authority`].
//!
//! It mints `Authority` for every other controller. On start it asks for the
//! stored session, probes the server, validates the session and verifies
//! content access, in that order, and only then shows Ready with
//! `Authority { account, server, epoch, corpus_revision }`. With no stored
//! session, after choosing another server, or after the host cleared the
//! stored credentials itself, it probes the server and shows SignedOut once
//! it answers; an unreachable server shows Unavailable with no
//! authority and backs off, so hosts keep no second reachability check for
//! their login flow. The host runs each
//! request on its own HTTP stack and reports the result; nothing else here
//! touches the network, storage or a clock.
//!
//! **Epochs.** The epoch is the session fence. It bumps when the session
//! ends or is replaced: another server, the host's server services replaced
//! for the same server (`ServerChosen` naming the current one: the session
//! starts over from what is stored), a new login ([`ConnectionEvent::SignedIn`]),
//! sign-out, the host clearing the stored credentials
//! ([`ConnectionEvent::CredentialsCleared`]), an expired login, a connection
//! reset, and a verification whose
//! access policy, permitted libraries or server identity differ from the
//! session's (access changed, so results computed under the old access are
//! fenced). A token refresh never bumps it, and neither does a new corpus
//! revision: a library scan is the same session, so the next Ready carries
//! the new `corpus_revision` under the same epoch and [`AuthorityRestored`]
//! reports it.
//!
//! **Fences (I2).** Every request carries an [`OpId`] minted here and the
//! epoch it ran under. A result whose operation is not awaited is dropped, and
//! every epoch change forgets in-flight requests and scheduled retries.
//! Host-reported events that are not results ([`ConnectionEvent::Unauthorized`],
//! [`ConnectionEvent::Unreachable`], [`ConnectionEvent::AccessStale`]) name
//! the epoch their request was sent under and are dropped when it is not the
//! current one.
//!
//! **Time.** Rust owns no timers. Each step returns `wake_at_us`, the earliest
//! of the next retry, the next re-verification and the grant's lapse; hosts
//! keep one timer, re-armed to the newest step's `wake_at_us` (`None` cancels
//! it), and deliver [`ConnectionEvent::Tick`] then. A tick acts only on what
//! is due at its `now`, so an early or repeated tick changes nothing.
//!
//! **Randomness.** The host's only randomness is [`ConnectionEvent::Start`]'s
//! seed. A SplitMix64 generator seeded by it draws the backoff jitter and the
//! verification nonces, so one seed and one event sequence always give the
//! same steps. The nonce binds a fresh server sample to its request; like the
//! lease itself it authenticates nothing on a plaintext transport, and a
//! party that reads that transport can predict later nonces.
//!
//! **Backoff (C1, C4, C8).** A transient failure (no answer, 408, 429, 5xx, a
//! round trip over 10 s, a lease already lapsed on arrival) shows Unavailable
//! and retries after a capped exponential delay with full jitter, drawn
//! uniformly from `[MIN_RETRY_DELAY_US, min(BACKOFF_CAP_US, BACKOFF_BASE_US *
//! 2^n)]`: 0.5 s to 1 s first, then up to 2, 4, 8, 16 and 30 s. The floor of
//! 0.5 s means no retry ever follows at once from a failure, so a failing
//! server sees at most two attempts a second from one client. A host report
//! while Ready ([`ConnectionEvent::Unreachable`],
//! [`ConnectionEvent::AccessStale`]) checks the session at once, but a check
//! a report started that finds the same session is a false alarm, and the
//! next report's check waits a delay drawn the same way from the false alarms
//! in a row, counted from the last one. A read that fails on every attempt
//! and is read again on each `AuthorityRestored` therefore costs one check
//! per backoff, not one per round trip. A report reaching a check already in
//! flight or held back joins it. The count starts again with a report 30 s
//! after the last false alarm, a new epoch, a new authority, an outage,
//! `NetworkAvailable`, `Resumed` and Retry. At most one
//! stored-session read, probe, validation or verification is in flight at a
//! time, beside at most one refresh. Hosts time out every request and report
//! a timeout as `ConnectionFailure::Network`, so each one ends with a result.
//! [`ConnectionEvent::NetworkAvailable`],
//! [`ConnectionEvent::Resumed`] and Retry reset the backoff and probe at once
//! (unless a probe is already in flight, which then completes under the reset
//! backoff). A report waiting while Ready is woken too. An ordinary network
//! hint with no outstanding work leaves a healthy session alone. A 429
//! keeps its scheduled delay across host wakeups.
//!
//! A confirmed direct route replacement can shorten one transport wait.
//! If a check is already in flight its answer wins, and only a transport
//! failure consumes the replacement to send a fresh check. A second failed
//! route must respect backoff. Verification still supplies all authority.
//!
//! One fast transport miss on a periodic verification can be a stale pooled
//! socket. With a confirmed lease and time for another verification, retry
//! that read once on the first backoff without stopping unrelated streams.
//! This exception never covers an HTTP response, a host report, a token
//! change or a lapse. An answer the client cannot use (another 4xx, an unreadable
//! body, a storage failure) is not retried automatically: Unavailable offers
//! Retry, as Android's recoverable failure does.
//!
//! **Access.** [`ConnectionEffect::VerifyAccess`] carries a nonce from the
//! generator. The host sends it with `x-ferrex-content-lease: 2` and reports
//! the snapshot, the `lease` field and the request's start; this controller
//! builds the receipt and the session check and runs
//! [`access_lease::validate_verification`] itself. Once a v2 lease is seen in
//! a login, a lease-less answer is refused for the rest of that login,
//! including after a token refresh and a restart (the requirement persists
//! per server and account); a new login clears it. Access is verified again
//! [`REVERIFY_INTERVAL_US`] after each grant, and never later than
//! [`MAX_VERIFICATION_RTT_US`](access_lease::MAX_VERIFICATION_RTT_US) before
//! its deadline, which keeps revocations as prompt as the hosts' former
//! 30-second checks. A request that learns access changed (a newer policy
//! revision) reports [`ConnectionEvent::AccessStale`], and access is verified
//! at once. When the grant lapses, by the suspend-inclusive clock, Ready ends
//! at once.
//!
//! **Failures.** `ServerTime` and `LegacyClock` show ClockMismatch (with the
//! lease, the client's wall clock never enters the verdict). `RoundTrip`,
//! `Expired` and transient HTTP failures back off. `MissingV2`, `Protocol`,
//! `Nonce`, `Interval`, a 403 and any other refused or unreadable
//! verification show AccessRejected, which withdraws the grant: until a
//! verification succeeds, an outage shows no cached content and
//! [`ConnectionLifecycle::grant`] is `None`. `Stale` (the snapshot names another
//! account than the session) validates the session again once, then shows
//! AccessRejected. A 401 or 403 on session validation, or a 401 on
//! verification, refreshes the token once; a 401 a refresh cannot fix, or a
//! refused refresh, shows LoginExpired.
//!
//! **Refresh (C2).** The single-flight token refresh stays native, behind
//! the HTTP stack's 401 hook; the host executes [`ConnectionEffect::Refresh`]
//! through it. At most one `Refresh` is in flight per epoch: a 401 on this
//! controller's own request, or one the host reports with
//! [`ConnectionEvent::Unauthorized`], while a refresh is in flight waits for
//! it, and the waiting request is sent again once with the new token. A
//! second 401 before anything succeeded on a fresh token checks the session
//! instead of refreshing again, so a server that rejects every token cannot
//! cause a refresh storm.
//!
//! **No replay (S9, D24).** This controller writes nothing and never asks a
//! host to resend another controller's request. It reports the session to
//! them with three signals, in effect order:
//! - [`AuthorityChanged`]: a new session (or none). Hosts bind every
//!   controller to it: `CollectionSaveEvent::Bind`, `NavEvent::Bind`,
//!   `PlayIntentEvent::AuthorityChanged`. Collection save drops its
//!   operations, so a late write result cannot land (S9).
//! - [`AuthorityRestored`]: the same session (same account, server and
//!   epoch) is usable again after Unavailable, after `Resumed`, or after a
//!   host-reported outage, or it was verified with a new corpus revision.
//!   Hosts send `CollectionSaveEvent::Resumed`, so each save whose outcome is
//!   unknown takes its check step (a read, never a blind write), and
//!   `NavEvent::Bind` with the new authority, which reads a changed corpus
//!   back. Collection save is not bound again: it keeps its operations, and
//!   its binding keeps the corpus revision it was bound with until the next
//!   epoch. Hosts also refresh the reads on screen, for example a detail
//!   page's watch progress, so they recover by themselves when the connection
//!   returns.
//!
//! - [`Foregrounded`]: a foreground with no suspend on a grant verified
//!   within [`REVERIFY_INTERVAL_US`]. Nothing is verified or re-read; hosts
//!   send only `CollectionSaveEvent::Resumed`, so a window focus stays cheap.
//!
//! This controller is the only producer of collection save's `Resumed` for
//! reconnect, foreground and restore: hosts send their foreground and
//! wake-from-suspend signals here, as [`ConnectionEvent::Resumed`].
//!
//! **Actions.** Each view lists the recovery actions that apply, with their
//! availability (I4): the union of Android's no-wipe recovery actions (Retry,
//! Sign out, Change server, Reset connection, Diagnostics, Clear cache) and
//! desktop's server editor (Change server), plus Quit. The capabilities sent
//! with `Start` say which ones the host can execute; Quit is listed only when
//! the host can quit (desktop and SteamOS).
//!
//! [`AuthorityChanged`]: ConnectionEffect::AuthorityChanged
//! [`AuthorityRestored`]: ConnectionEffect::AuthorityRestored
//! [`Foregrounded`]: ConnectionEffect::Foregrounded

use crate::access_lease::{
    self, AccessGrant, AccessSnapshot, AccessVerdict, LeaseReply,
    RequestReceipt, SessionCheck, VerificationFailure,
};
use crate::core::{
    AccountKey, Authority, Availability, Controller, CopyText, Now, OpId,
    ServerKey, StatusText, Step,
};
use serde::{Deserialize, Serialize};

/// The first backoff ceiling: 1 second.
pub const BACKOFF_BASE_US: u64 = 1_000_000;
/// The largest backoff ceiling: 30 seconds.
pub const BACKOFF_CAP_US: u64 = 30_000_000;
/// The shortest retry delay: 0.5 seconds, so no retry follows a failure at
/// once.
pub const MIN_RETRY_DELAY_US: u64 = 500_000;
/// How long after a grant access is verified again: 30 seconds, the hosts'
/// former check interval, so a revoked policy is noticed as promptly.
pub const REVERIFY_INTERVAL_US: u64 = 30_000_000;
/// The slot the v2 lease requirement persists in (I5).
pub const PERSIST_SLOT: &str = "connection_lifecycle.lease_floor";

/// Which recovery actions the host can execute.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ConnectionCapabilities {
    /// The host can quit the app (desktop and SteamOS).
    pub can_quit: bool,
    /// The host has a server picker or address editor.
    pub can_change_server: bool,
    /// The host can reset the stored connection and its scoped caches.
    pub can_reset_connection: bool,
    /// The host can export redacted diagnostics.
    pub can_export_diagnostics: bool,
    /// The host can clear the scoped media and image caches.
    pub can_clear_cache: bool,
}

/// A recovery action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ConnectionActionKind {
    /// Try the connection again now.
    Retry,
    /// End the session on this device and return to sign-in.
    SignOut,
    /// Open the server picker.
    ChangeServer,
    /// Forget the server, the session and their scoped caches.
    ResetConnection,
    /// Export redacted diagnostics.
    Diagnostics,
    /// Clear the scoped media and image caches.
    ClearCache,
    /// Quit the app.
    Quit,
}

/// One listed action, with Rust-owned copy (I4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ConnectionAction {
    /// The action.
    pub kind: ConnectionActionKind,
    /// Its label.
    pub label: CopyText,
    /// One line on what it does.
    pub detail: CopyText,
    /// Whether it can be taken now.
    pub availability: Availability,
}

/// Why no server is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum NoServerReason {
    /// None was ever stored.
    FirstRun,
    /// The user reset the connection.
    ResetConnection,
}

/// Why a server is known but no session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SignedOutReason {
    /// No session was stored for the server.
    NoSession,
    /// The user signed out.
    SignedOut,
    /// The user chose another server.
    ChangedServer,
}

/// Why the connection is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum OutageCause {
    /// No answer, or a transient one (408, 429, 5xx, a slow round trip, a
    /// lease already lapsed on arrival). Retried automatically.
    Unreachable,
    /// The server answered with a status the client cannot act on.
    Unexpected,
    /// The server's answer could not be read.
    Unreadable,
    /// The stored session could not be read on this device.
    Storage,
    /// Content access lapsed before it could be verified again.
    AccessLapsed,
}

/// Why content access was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum AccessRefusal {
    /// The server answered 403.
    Forbidden,
    /// The server answered with another status the client cannot act on.
    Refused,
    /// The answer could not be read.
    Unreadable,
    /// The validator refused the answer.
    Lease {
        /// Why.
        failure: VerificationFailure,
    },
}

/// The connection's state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ConnectionState {
    /// No server is chosen; the host offers its picker (Change server).
    NoServer {
        /// Why.
        reason: NoServerReason,
    },
    /// Reading the stored session, bringing a session up for the first time
    /// in its epoch (or again after a refusal), or probing the server before
    /// showing `SignedOut`.
    Connecting {
        /// The server, once known.
        server: Option<ServerKey>,
    },
    /// The server is known but no session is: the host shows its own login
    /// flow and reports [`ConnectionEvent::SignedIn`]. With no stored
    /// session, and after choosing another server, it follows a probe the
    /// server answered; a sign-out shows it at once (the server just
    /// answered). Entering it (or `LoginExpired`) is the host's only
    /// trigger for its login flow.
    SignedOut {
        /// The server.
        server: ServerKey,
        /// Why.
        reason: SignedOutReason,
    },
    /// Verified and current: network actions are allowed.
    Ready {
        /// The authority every controller runs under.
        authority: Authority,
        /// The verified access snapshot, renewed by each verification.
        access: AccessSnapshot,
    },
    /// The server cannot be used right now.
    Unavailable {
        /// The server.
        server: ServerKey,
        /// The session's authority, when one is bound: controllers stay
        /// bound to it while the connection recovers.
        authority: Option<Authority>,
        /// The last grant is still current, so cached content may stay on
        /// screen (browse only; network actions wait).
        cached: bool,
        /// Why.
        cause: OutageCause,
        /// A check is in flight.
        checking: bool,
        /// When the next automatic attempt starts, if one is scheduled.
        next_retry_at_us: Option<u64>,
    },
    /// The login can no longer be refreshed: the host shows its login flow.
    LoginExpired {
        /// The server.
        server: ServerKey,
    },
    /// The server refused content access, or the answer could not be
    /// verified. Content is not shown.
    AccessRejected {
        /// The server.
        server: ServerKey,
        /// Why.
        refusal: AccessRefusal,
    },
    /// Only a lease-less server is judged by the client's wall clock, and it
    /// disagrees with the server's, or the server's own clock reading lies
    /// outside its verification interval. Content is not shown.
    ClockMismatch {
        /// The server.
        server: ServerKey,
    },
}

/// What hosts render.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ConnectionView {
    /// The state.
    pub state: ConnectionState,
    /// Status copy for the state (D5).
    pub status: StatusText,
    /// The recovery actions that apply, in display order.
    pub actions: Vec<ConnectionAction>,
    /// Network actions (playback, watch updates, saves) may start.
    pub network_actions: bool,
    /// Why network actions wait, when they do (I4).
    pub network_message: Option<CopyText>,
}

/// How a request failed, as the host saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ConnectionFailure {
    /// The server answered with this HTTP status.
    Http {
        /// The status.
        status: u16,
    },
    /// No answer arrived.
    Network,
    /// An answer arrived that could not be read, or local storage failed.
    Invalid,
}

/// An effect's result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ConnectionResult {
    /// `ReadStoredSession`: the stored server and the account of the stored
    /// session, if any.
    StoredSession {
        /// The stored server.
        server: Option<ServerKey>,
        /// The stored session's account, when tokens are stored.
        account: Option<AccountKey>,
    },
    /// `ProbeServer`: the server answered.
    Reachable,
    /// `ValidateSession`: the session's token is valid for this account.
    Validated {
        /// The account the server names.
        account: AccountKey,
    },
    /// `Refresh`: the token was refreshed (or a refresh already under way
    /// finished).
    Refreshed,
    /// `VerifyAccess`: a 2xx answer, decoded. The host reads `now` for the
    /// result event after decoding the body.
    Verified {
        /// The snapshot.
        snapshot: AccessSnapshot,
        /// The response's `lease` field.
        lease: LeaseReply,
        /// `Now::mono_us` read just before the request was sent.
        started_mono_us: u64,
    },
    /// `OpenServerPicker`: the host stored `server` and replaced its server
    /// services (its HTTP clients and every server-scoped service). Another
    /// server ends the session; the current one starts the session over
    /// under a new epoch from what is stored, since nothing still fences the
    /// requests of the replaced services.
    ServerChosen {
        /// The server.
        server: ServerKey,
    },
    /// `OpenServerPicker`: closed without a choice, or the host kept its
    /// server services (for example, the current address was entered
    /// again). Nothing changes.
    Cancelled,
    /// `ClearSession`: done.
    Done,
    /// The request failed. A `Refresh` without a stored refresh token reports
    /// `Http { status: 401 }`.
    Failed {
        /// How.
        failure: ConnectionFailure,
    },
}

/// What `ClearSession` removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ClearScope {
    /// The stored tokens only.
    Session,
    /// The stored tokens, the stored server and their scoped caches.
    Connection,
}

/// Events the controller accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ConnectionEvent {
    /// The host is up. Sent once, first; later ones are ignored.
    Start {
        /// The host's only randomness: seeds jitter and nonces.
        seed: u64,
        /// The recovery actions the host can execute.
        capabilities: ConnectionCapabilities,
    },
    /// Bytes the host stored for `slot` (empty when none), delivered once,
    /// after `Start` and before the stored session's result.
    Restored {
        /// The slot.
        slot: String,
        /// The stored bytes.
        bytes: Vec<u8>,
    },
    /// An effect finished. Dropped unless `op` is awaited (I2).
    Effect {
        /// The effect's operation.
        op: OpId,
        /// Its result.
        result: ConnectionResult,
    },
    /// The platform reports a usable network again.
    NetworkAvailable,
    /// The app returned to the foreground, or the device woke from suspend.
    /// `slept_us` is how long it was suspended, by the gap between the
    /// suspend-inclusive and the monotonic clock (0 for a foreground only).
    /// In Ready, a foreground with no suspend (`slept_us` 0) on a grant
    /// verified within [`REVERIFY_INTERVAL_US`] verifies nothing: it reports
    /// [`ConnectionEffect::Foregrounded`]. Otherwise access is verified again
    /// at once, and the suspend-inclusive `now` already says whether the
    /// grant lapsed.
    Resumed {
        /// Suspended time; any suspend verifies access again.
        slept_us: u64,
    },
    /// The host's timer fired.
    Tick,
    /// The user took a listed, enabled action; anything else is ignored.
    Activate {
        /// The action.
        action: ConnectionActionKind,
    },
    /// The host's login flow signed `account` in to `server` and stored the
    /// new tokens: a new login. Dropped unless `server` is the current one.
    /// Accepted in any state on that server, including while the signed-out
    /// probe is in flight or failed: the login reached the server, so the
    /// probe is forgotten and access is verified next.
    SignedIn {
        /// The server.
        server: ServerKey,
        /// The account.
        account: AccountKey,
    },
    /// The HTTP stack's 401 hook saw a 401 answered to the current token on
    /// a request sent under `epoch`. One refresh is issued, or the one in
    /// flight is joined; the hook replays its own requests once it finishes.
    Unauthorized {
        /// The epoch the request ran under.
        epoch: u64,
    },
    /// A request sent under `epoch` got no answer. While Ready the server is
    /// probed at once, so an outage seen by any request is noticed; after a
    /// false alarm the probe waits a backoff (module docs, Backoff). A report
    /// while a check is in flight joins it: its success reports
    /// `AuthorityRestored`.
    Unreachable {
        /// The epoch the request ran under.
        epoch: u64,
    },
    /// A request sent under `epoch` learned that access changed, for
    /// example an answer naming a newer access policy revision than the
    /// session's. While Ready access is verified again at once, as after a
    /// suspend ([`ConnectionEvent::Resumed`]), joining a verification already
    /// in flight; a change then bumps the epoch as any verification does.
    /// After a false alarm the check waits a backoff, and a held-back check
    /// probes first, as an `Unreachable` one does (module docs, Backoff).
    /// Ignored for another epoch, and in any other state.
    AccessStale {
        /// The epoch the request was sent under.
        epoch: u64,
    },
    /// The host is clearing this device's stored credentials itself,
    /// outside a sign-out (desktop: a local auth reset, as after Clear All
    /// Data). It is sent as the clear starts, once the native session has
    /// ended, so the old session's requests are fenced from then on. As on
    /// sign-out, the session, if any, ends under a new epoch, but nothing is
    /// left to clear: no `ClearSession` is sent. As on a start with nothing
    /// stored, the server is probed before `SignedOut { NoSession }`, so the
    /// login flow reads the server's setup again. Ignored with no server.
    CredentialsCleared,
    /// This epoch's direct bridge installed a verified replacement. This
    /// wakes transport recovery only. It conveys no access or login result.
    DirectPathRestored {
        /// The epoch of the host observing the route.
        epoch: u64,
    },
}

/// Work for the host. Requests carry their operation and the epoch they run
/// under; the authority itself exists only once access is verified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ConnectionEffect {
    /// Read the stored server and session (keychain or encrypted storage);
    /// report `StoredSession`.
    ReadStoredSession {
        /// Operation to report back.
        op: OpId,
    },
    /// A cheap unauthenticated request (the setup-status read); report
    /// `Reachable`. It also runs while signed out, before `SignedOut`: hosts
    /// keep what it read for their login flow rather than reading it again.
    ProbeServer {
        /// Operation to report back.
        op: OpId,
        /// The epoch it runs under.
        epoch: u64,
        /// The server.
        server: ServerKey,
    },
    /// Read the current user with the stored token; report `Validated`.
    ValidateSession {
        /// Operation to report back.
        op: OpId,
        /// The epoch it runs under.
        epoch: u64,
        /// The server.
        server: ServerKey,
        /// The account the session belongs to.
        account: AccountKey,
    },
    /// Refresh the token through the native single-flight; report
    /// `Refreshed`.
    Refresh {
        /// Operation to report back.
        op: OpId,
        /// The epoch it runs under.
        epoch: u64,
        /// The server.
        server: ServerKey,
        /// The account.
        account: AccountKey,
    },
    /// Read `/api/v1/users/me/content-access` with
    /// `x-ferrex-content-lease: 2` and `x-ferrex-verification-nonce: nonce`;
    /// report `Verified`.
    VerifyAccess {
        /// Operation to report back.
        op: OpId,
        /// The epoch it runs under.
        epoch: u64,
        /// The server.
        server: ServerKey,
        /// The account.
        account: AccountKey,
        /// 32 lowercase hexadecimal digits.
        nonce: String,
    },
    /// Remove stored credentials (and, for `Connection`, the stored server
    /// and its scoped caches); report `Done`. Any result is accepted.
    ClearSession {
        /// Operation to report back.
        op: OpId,
        /// The server whose session it was.
        server: ServerKey,
        /// What to remove.
        scope: ClearScope,
    },
    /// Open the server picker. Report `ServerChosen` once the chosen server
    /// is stored and the server services were replaced for it, even when it
    /// is the current server; report `Cancelled` when no choice was made or
    /// the services were kept.
    OpenServerPicker {
        /// Operation to report back.
        op: OpId,
        /// The current server, to preselect.
        current: Option<ServerKey>,
    },
    /// Export redacted diagnostics.
    OpenDiagnostics,
    /// Clear the scoped media and image caches.
    ClearCache {
        /// The server.
        server: ServerKey,
        /// The session's account, when one is signed in.
        account: Option<AccountKey>,
    },
    /// Quit the app.
    QuitApp,
    /// Store these bytes for `slot`, replacing what was stored. Empty bytes
    /// mean nothing is stored.
    Persist {
        /// The slot.
        slot: String,
        /// The bytes.
        bytes: Vec<u8>,
    },
    /// A new session, or none: bind every controller to it.
    AuthorityChanged {
        /// The authority, or none when no session is verified.
        authority: Option<Authority>,
    },
    /// The same session is usable again, or was verified with a new corpus
    /// revision: reconcile unknown outcomes by reading back and refresh the
    /// reads on screen.
    AuthorityRestored {
        /// The current authority.
        authority: Authority,
    },
    /// The app came back to the foreground on a fresh grant with no suspend:
    /// nothing was lost, so nothing is verified or re-read. Only operations
    /// whose outcome is unknown take their check step (D24).
    Foregrounded {
        /// The current authority.
        authority: Authority,
    },
}

/// Whether two authorities name the same session: account, server and
/// epoch. The corpus revision is data within a session, not a fence.
pub fn same_session(a: &Authority, b: &Authority) -> bool {
    a.account == b.account && a.server == b.server && a.epoch == b.epoch
}

/// A tiny deterministic generator (SplitMix64).
#[derive(Debug, Clone, Default)]
struct Seeded(u64);

impl Seeded {
    fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in `[low, high]` (Lemire's multiply-shift).
    fn between(&mut self, low: u64, high: u64) -> u64 {
        let span = u128::from(high.saturating_sub(low)) + 1;
        let offset = (u128::from(self.draw()) * span) >> 64;
        low + offset as u64
    }

    /// 32 lowercase hexadecimal digits, as the server requires.
    fn nonce(&mut self) -> String {
        let (high, low) = (self.draw(), self.draw());
        format!("{high:016x}{low:016x}")
    }
}

/// The backoff ceiling after `failures` consecutive failures.
fn backoff_ceiling(failures: u32) -> u64 {
    BACKOFF_BASE_US
        .checked_shl(failures.min(16))
        .unwrap_or(BACKOFF_CAP_US)
        .min(BACKOFF_CAP_US)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Read,
    Probe,
    Validate,
    Verify,
}

#[derive(Debug, Clone)]
struct Pending {
    op: OpId,
    stage: Stage,
    /// Sent for a scheduled lease check, not as part of recovery or login.
    periodic: bool,
    /// A replacement arrived while this read was awaiting an answer.
    replaced: bool,
    /// The token generation it was sent with.
    credential: u64,
    /// `Now::mono_us` when it was asked for.
    sent_mono_us: u64,
    /// The verification nonce.
    nonce: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Reading,
    NoServer(NoServerReason),
    SignedOut(SignedOutReason),
    Connecting,
    Ready,
    Unavailable(OutageCause),
    LoginExpired,
    AccessRejected(AccessRefusal),
    ClockMismatch,
}

/// The connection lifecycle controller.
#[derive(Debug, Clone)]
pub struct ConnectionLifecycle {
    started: bool,
    capabilities: ConnectionCapabilities,
    seeded: Seeded,
    next_op: u64,
    revision: u64,
    view: Option<ConnectionView>,
    phase: Phase,
    epoch: u64,
    server: Option<ServerKey>,
    /// The session's account; none when no session is known.
    account: Option<AccountKey>,
    /// The authority controllers are bound to.
    bound: Option<Authority>,
    /// The session's last verified access and its grant.
    access: Option<(AccessSnapshot, AccessGrant)>,
    requires_v2: bool,
    /// The stored lease requirement (restored, or persisted since): the
    /// login it belongs to.
    floor: Option<(ServerKey, AccountKey)>,
    restore_seen: bool,
    /// The slot holds a lease requirement.
    persisted: bool,
    pending: Option<Pending>,
    refresh: Option<OpId>,
    /// The request waiting on the refresh, sent again once it finishes.
    resend: Option<Stage>,
    credential: u64,
    /// A refresh finished and no request has succeeded on its token yet.
    unproven: bool,
    picker: Option<OpId>,
    failures: u32,
    retry_at: Option<u64>,
    /// Only transport failures can be shortened by a replacement route.
    transport_wait: bool,
    throttled: bool,
    /// Prevent a succession of short-lived paths from spinning on failure.
    replacement_used: bool,
    reverify_at: Option<u64>,
    /// The next Ready of this session reports `AuthorityRestored`.
    restore_pending: bool,
    /// The check in flight, or held back in `retry_at` while Ready, was
    /// started by a host report.
    report_check: bool,
    /// A verification refused the access `access` names: its grant no
    /// longer stands, and its snapshot stays only to compare the next one
    /// with (a change bumps the epoch).
    withdrawn: bool,
    /// Checks in a row that a host report started and that found the same
    /// session, and when the last one did.
    false_alarms: u32,
    false_alarm_at: u64,
    /// The session was validated again after a `Stale` answer.
    stale_checked: bool,
    /// Why no session is known, shown once the signed-out probe answers.
    signed_out: SignedOutReason,
}

impl Default for ConnectionLifecycle {
    fn default() -> Self {
        Self::new()
    }
}

impl ConnectionLifecycle {
    /// A controller waiting for `Start`.
    pub fn new() -> Self {
        Self {
            started: false,
            capabilities: ConnectionCapabilities::default(),
            seeded: Seeded::default(),
            next_op: 0,
            revision: 0,
            view: None,
            phase: Phase::Reading,
            epoch: 1,
            server: None,
            account: None,
            bound: None,
            access: None,
            requires_v2: false,
            floor: None,
            restore_seen: false,
            persisted: false,
            pending: None,
            refresh: None,
            resend: None,
            credential: 0,
            unproven: false,
            picker: None,
            failures: 0,
            retry_at: None,
            transport_wait: false,
            throttled: false,
            replacement_used: false,
            reverify_at: None,
            restore_pending: false,
            report_check: false,
            withdrawn: false,
            false_alarms: 0,
            false_alarm_at: 0,
            stale_checked: false,
            signed_out: SignedOutReason::NoSession,
        }
    }

    /// The current session epoch.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The authority controllers are bound to, if any.
    pub fn authority(&self) -> Option<&Authority> {
        self.bound.as_ref()
    }

    /// The grant of the session's last accepted verification, if any. Hosts
    /// pair it with their own typed copy of that snapshot for native caches
    /// that check currency themselves; it decides nothing here.
    pub fn grant(&self) -> Option<AccessGrant> {
        self.access
            .as_ref()
            .filter(|_| !self.withdrawn)
            .map(|(_, grant)| *grant)
    }

    /// Check before publishing the native value carried by a read. The
    /// event fence alone cannot undo a host's side effects.
    pub fn awaits_read(&self, op: OpId) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.op == op)
    }

    fn mint(&mut self) -> OpId {
        self.next_op += 1;
        OpId(self.next_op)
    }

    /// Send the request for `stage`, the only one in flight.
    fn send(&mut self, stage: Stage, now: Now, fx: &mut Vec<ConnectionEffect>) {
        let epoch = self.epoch;
        let server = self.server.clone();
        let account = self.account.clone();
        let mut nonce = String::new();
        let effect = match (stage, server, account) {
            (Stage::Read, _, _) => {
                ConnectionEffect::ReadStoredSession { op: self.mint() }
            }
            (Stage::Probe, Some(server), _) => ConnectionEffect::ProbeServer {
                op: self.mint(),
                epoch,
                server,
            },
            (Stage::Validate, Some(server), Some(account)) => {
                ConnectionEffect::ValidateSession {
                    op: self.mint(),
                    epoch,
                    server,
                    account,
                }
            }
            (Stage::Verify, Some(server), Some(account)) => {
                nonce = self.seeded.nonce();
                ConnectionEffect::VerifyAccess {
                    op: self.mint(),
                    epoch,
                    server,
                    account,
                    nonce: nonce.clone(),
                }
            }
            _ => return,
        };
        let op = OpId(self.next_op);
        self.reverify_at = None;
        self.transport_wait = false;
        self.throttled = false;
        self.pending = Some(Pending {
            op,
            stage,
            periodic: false,
            replaced: false,
            credential: self.credential,
            sent_mono_us: now.mono_us,
            nonce,
        });
        fx.push(effect);
    }

    fn start_refresh(&mut self, fx: &mut Vec<ConnectionEffect>) {
        let (Some(server), Some(account)) =
            (self.server.clone(), self.account.clone())
        else {
            return;
        };
        let op = self.mint();
        self.refresh = Some(op);
        fx.push(ConnectionEffect::Refresh {
            op,
            epoch: self.epoch,
            server,
            account,
        });
    }

    fn persist_floor(&mut self, fx: &mut Vec<ConnectionEffect>) {
        let (Some(server), Some(account)) = (&self.server, &self.account)
        else {
            return;
        };
        self.persisted = true;
        fx.push(ConnectionEffect::Persist {
            slot: PERSIST_SLOT.to_owned(),
            bytes: encode_floor(server, account),
        });
        // The stored requirement, as a restart would restore it.
        self.floor = Some((server.clone(), account.clone()));
    }

    fn clear_floor(&mut self, fx: &mut Vec<ConnectionEffect>) {
        self.requires_v2 = false;
        self.floor = None;
        if self.persisted {
            self.persisted = false;
            fx.push(ConnectionEffect::Persist {
                slot: PERSIST_SLOT.to_owned(),
                bytes: Vec::new(),
            });
        }
    }

    /// A new epoch: withdraw the bound authority and forget every request
    /// and schedule (I2).
    fn next_epoch(&mut self, fx: &mut Vec<ConnectionEffect>) {
        self.epoch += 1;
        self.transport_wait = false;
        self.throttled = false;
        self.replacement_used = false;
        self.pending = None;
        self.refresh = None;
        self.resend = None;
        self.unproven = false;
        self.retry_at = None;
        self.reverify_at = None;
        self.failures = 0;
        self.restore_pending = false;
        self.report_check = false;
        self.false_alarms = 0;
        self.stale_checked = false;
        self.access = None;
        self.withdrawn = false;
        if self.bound.take().is_some() {
            fx.push(ConnectionEffect::AuthorityChanged { authority: None });
        }
    }

    /// End the session: a new epoch, no account, no lease requirement, and
    /// the stored credentials cleared when `scope` says so.
    fn end_session(
        &mut self,
        scope: Option<ClearScope>,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        self.next_epoch(fx);
        self.account = None;
        self.clear_floor(fx);
        if let (Some(scope), Some(server)) = (scope, self.server.clone()) {
            let op = self.mint();
            fx.push(ConnectionEffect::ClearSession { op, server, scope });
        }
    }

    fn login_expired(&mut self, fx: &mut Vec<ConnectionEffect>) {
        self.end_session(Some(ClearScope::Session), fx);
        self.phase = Phase::LoginExpired;
    }

    /// The server refused the access the grant names: no outage after this
    /// shows cached content under it, and no request waiting on a refresh is
    /// sent again from here.
    fn access_rejected(&mut self, refusal: AccessRefusal) {
        self.pending = None;
        self.resend = None;
        self.retry_at = None;
        self.reverify_at = None;
        self.restore_pending = self.bound.is_some();
        self.report_check = false;
        self.withdrawn = true;
        self.phase = Phase::AccessRejected(refusal);
    }

    fn clock_mismatch(&mut self) {
        self.pending = None;
        self.retry_at = None;
        self.reverify_at = None;
        self.restore_pending = self.bound.is_some();
        self.report_check = false;
        self.phase = Phase::ClockMismatch;
    }

    /// Unavailable for `cause`; a transient one schedules the next attempt.
    fn outage(&mut self, cause: OutageCause, retry: bool, now: Now) {
        self.pending = None;
        self.reverify_at = None;
        self.restore_pending = self.bound.is_some();
        self.report_check = false;
        self.false_alarms = 0;
        self.phase = Phase::Unavailable(cause);
        self.transport_wait = false;
        self.throttled = false;
        self.retry_at = None;
        if retry {
            let delay = self
                .seeded
                .between(MIN_RETRY_DELAY_US, backoff_ceiling(self.failures));
            self.failures = self.failures.saturating_add(1);
            self.retry_at = Some(now.mono_us.saturating_add(delay));
        }
    }

    /// Probe at once (or read the stored session again after a storage
    /// failure), unless a request is already in flight.
    fn recover(&mut self, now: Now, fx: &mut Vec<ConnectionEffect>) {
        self.retry_at = None;
        if self.pending.is_some() {
            return;
        }
        let stage = if self.phase == Phase::Unavailable(OutageCause::Storage) {
            Stage::Read
        } else {
            Stage::Probe
        };
        self.send(stage, now, fx);
    }

    fn start(
        &mut self,
        seed: u64,
        capabilities: ConnectionCapabilities,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        if self.started {
            return;
        }
        self.started = true;
        self.seeded = Seeded(seed);
        self.capabilities = capabilities;
        self.phase = Phase::Reading;
        self.send(Stage::Read, now, fx);
    }

    fn restored(&mut self, slot: &str, bytes: &[u8]) {
        if slot != PERSIST_SLOT || self.restore_seen {
            return;
        }
        self.restore_seen = true;
        self.floor = decode_floor(bytes);
        self.persisted = self.floor.is_some();
        self.adopt_floor();
    }

    /// The restored requirement applies to the login it was stored for.
    fn adopt_floor(&mut self) {
        if let (Some((server, account)), Some(current), Some(signed_in)) =
            (&self.floor, &self.server, &self.account)
            && server == current
            && account == signed_in
        {
            self.requires_v2 = true;
        }
    }

    fn effect(
        &mut self,
        op: OpId,
        result: ConnectionResult,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        if self.refresh == Some(op) {
            self.refresh = None;
            return self.refreshed(result, now, fx);
        }
        if self.picker == Some(op) {
            self.picker = None;
            return self.picked(result, now, fx);
        }
        let Some(pending) = self.pending.take_if(|pending| pending.op == op)
        else {
            return;
        };
        match (pending.stage, result) {
            (_, ConnectionResult::Failed { failure }) => {
                self.failed(&pending, failure, now, fx)
            }
            (
                Stage::Read,
                ConnectionResult::StoredSession { server, account },
            ) => self.stored(server, account, now, fx),
            (Stage::Probe, ConnectionResult::Reachable)
                if self.account.is_none() =>
            {
                // Signed out and the server answered: the host's login flow
                // can run against it.
                self.failures = 0;
                self.phase = Phase::SignedOut(self.signed_out);
            }
            (Stage::Probe, ConnectionResult::Reachable) => {
                // While Ready, a probe answers a reported outage: access is
                // verified again before the session counts as restored.
                let next = if self.phase == Phase::Ready {
                    Stage::Verify
                } else {
                    Stage::Validate
                };
                self.send(next, now, fx);
            }
            (Stage::Validate, ConnectionResult::Validated { account }) => {
                if pending.credential == self.credential {
                    self.unproven = false;
                }
                if Some(&account) == self.account.as_ref() {
                    self.send(Stage::Verify, now, fx);
                } else {
                    // The stored token belongs to another account.
                    self.login_expired(fx);
                }
            }
            (
                Stage::Verify,
                ConnectionResult::Verified {
                    snapshot,
                    lease,
                    started_mono_us,
                },
            ) => {
                if pending.credential == self.credential {
                    self.unproven = false;
                }
                self.verified(
                    &pending,
                    snapshot,
                    lease,
                    started_mono_us,
                    now,
                    fx,
                )
            }
            // A result of the wrong kind is an answer the client cannot use.
            (stage, _) => self.failed(
                &Pending { stage, ..pending },
                ConnectionFailure::Invalid,
                now,
                fx,
            ),
        }
    }

    fn stored(
        &mut self,
        server: Option<ServerKey>,
        account: Option<AccountKey>,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        self.server = server;
        self.account = None;
        if self.server.is_none() {
            self.phase = Phase::NoServer(NoServerReason::FirstRun);
            return;
        }
        let Some(account) = account else {
            return self.probe_signed_out(SignedOutReason::NoSession, now, fx);
        };
        self.account = Some(account);
        self.adopt_floor();
        self.phase = Phase::Connecting;
        self.send(Stage::Probe, now, fx);
    }

    /// No session is known: probe the server before showing `SignedOut` for
    /// `reason`, so the login flow starts only against a server that
    /// answers. A failure takes the outage path with no authority, and Retry
    /// or the backoff probe again.
    fn probe_signed_out(
        &mut self,
        reason: SignedOutReason,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        self.signed_out = reason;
        self.phase = Phase::Connecting;
        self.send(Stage::Probe, now, fx);
    }

    fn failed(
        &mut self,
        pending: &Pending,
        failure: ConnectionFailure,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        use ConnectionFailure as F;
        let transient = match failure {
            F::Network => true,
            F::Http { status } => {
                status == 408 || status == 429 || status >= 500
            }
            F::Invalid => false,
        };
        match (pending.stage, failure) {
            (Stage::Read, _) => self.outage(OutageCause::Storage, false, now),
            (_, F::Network) if pending.replaced && !self.replacement_used => {
                // The old read did not answer. Start one fresh read on the
                // new route, including a fresh nonce for a verification.
                self.replacement_used = true;
                self.send(pending.stage, now, fx);
            }
            (Stage::Verify, F::Network) if self.can_recheck(pending, now) => {
                self.transport_wait = true;
                let delay =
                    self.seeded.between(MIN_RETRY_DELAY_US, BACKOFF_BASE_US);
                self.failures = 1;
                self.reverify_at = Some(now.mono_us.saturating_add(delay));
            }
            (_, _) if transient => {
                self.outage(OutageCause::Unreachable, true, now);
                self.transport_wait = failure == F::Network;
                self.throttled = matches!(failure, F::Http { status: 429 });
            }
            (Stage::Validate, F::Http { status: 401 | 403 })
            | (Stage::Verify, F::Http { status: 401 }) => {
                self.unauthorized_request(pending, now, fx)
            }
            (Stage::Verify, F::Http { status: 403 }) => {
                self.access_rejected(AccessRefusal::Forbidden)
            }
            (Stage::Verify, F::Http { .. }) => {
                self.access_rejected(AccessRefusal::Refused)
            }
            (Stage::Verify, _) => {
                self.access_rejected(AccessRefusal::Unreadable)
            }
            (_, F::Http { .. }) => {
                self.outage(OutageCause::Unexpected, false, now)
            }
            (_, _) => self.outage(OutageCause::Unreadable, false, now),
        }
    }

    /// Only a routine lease check can retry quietly. A failed recovery,
    /// a second sign of trouble, or any HTTP answer follows normal policy.
    fn can_recheck(&self, pending: &Pending, now: Now) -> bool {
        pending.periodic
            && self.phase == Phase::Ready
            && self.failures == 0
            && !self.restore_pending
            && !self.report_check
            && self.refresh.is_none()
            && !self.unproven
            && pending.credential == self.credential
            && now.mono_us.saturating_sub(pending.sent_mono_us)
                <= BACKOFF_BASE_US
            && self.grant().is_some_and(|grant| {
                grant.is_lease()
                    && lapse_at(&grant, now).saturating_sub(now.mono_us)
                        > BACKOFF_BASE_US
                            + access_lease::MAX_VERIFICATION_RTT_US
            })
    }

    /// One of this controller's requests got a 401 (or 403 on validation).
    fn unauthorized_request(
        &mut self,
        pending: &Pending,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        if pending.credential < self.credential {
            // Sent with a token since replaced: send it again.
            return self.send(pending.stage, now, fx);
        }
        if self.refresh.is_some() {
            self.resend = Some(pending.stage);
            return;
        }
        if self.unproven {
            // Rejected on a freshly refreshed token: a refresh cannot fix it.
            return self.login_expired(fx);
        }
        self.resend = Some(pending.stage);
        self.start_refresh(fx);
    }

    fn refreshed(
        &mut self,
        result: ConnectionResult,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        use ConnectionFailure as F;
        match result {
            ConnectionResult::Refreshed => {
                self.credential += 1;
                self.unproven = true;
                if let Some(stage) = self.resend.take()
                    && self.pending.is_none()
                {
                    self.send(stage, now, fx);
                }
            }
            ConnectionResult::Failed {
                failure: F::Http { status: 401 | 403 },
            } => self.login_expired(fx),
            ConnectionResult::Failed {
                failure: F::Network,
            } => {
                self.resend = None;
                self.outage(OutageCause::Unreachable, true, now);
            }
            ConnectionResult::Failed {
                failure: F::Http { status },
            } => {
                self.resend = None;
                let transient = status == 408 || status == 429 || status >= 500;
                let cause = if transient {
                    OutageCause::Unreachable
                } else {
                    OutageCause::Unexpected
                };
                self.outage(cause, transient, now);
                self.throttled = status == 429;
            }
            _ => {
                self.resend = None;
                self.outage(OutageCause::Unreadable, false, now);
            }
        }
    }

    fn picked(
        &mut self,
        result: ConnectionResult,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        let ConnectionResult::ServerChosen { server } = result else {
            return;
        };
        if self.server.as_ref() == Some(&server) {
            // The host replaced its services for the same server: start the
            // session over under a new epoch, from what is stored. The lease
            // requirement stays stored (this is not `end_session`), and the
            // stored session's read adopts it again for its login.
            self.next_epoch(fx);
            self.account = None;
            self.requires_v2 = false;
            self.phase = Phase::Reading;
            return self.send(Stage::Read, now, fx);
        }
        let had_server = self.server.is_some();
        let scope = self.account.is_some().then_some(ClearScope::Session);
        self.end_session(scope, fx);
        self.server = Some(server);
        let reason = if had_server {
            SignedOutReason::ChangedServer
        } else {
            SignedOutReason::NoSession
        };
        self.probe_signed_out(reason, now, fx);
    }

    fn verified(
        &mut self,
        pending: &Pending,
        snapshot: AccessSnapshot,
        lease: LeaseReply,
        started_mono_us: u64,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        use VerificationFailure as V;
        let Some(account) = self.account.clone() else {
            return;
        };
        // The request cannot have started before it was asked for.
        let receipt = RequestReceipt {
            nonce: pending.nonce.clone(),
            started_mono_us: started_mono_us.max(pending.sent_mono_us),
            requires_v2: self.requires_v2,
        };
        // Only an awaited result under the current epoch reaches here, so
        // this controller's own fences hold.
        let session = SessionCheck {
            account_id: account.0.clone(),
            current: true,
        };
        match access_lease::validate_verification(
            &snapshot, &lease, &receipt, &session, now,
        ) {
            AccessVerdict::Accepted { grant } => {
                self.accept(snapshot, grant, now, fx)
            }
            AccessVerdict::Rejected { reason } => match reason {
                V::ServerTime | V::LegacyClock => self.clock_mismatch(),
                V::RoundTrip | V::Expired => {
                    self.outage(OutageCause::Unreachable, true, now)
                }
                V::Stale if !self.stale_checked => {
                    self.stale_checked = true;
                    self.send(Stage::Validate, now, fx);
                }
                failure => {
                    self.access_rejected(AccessRefusal::Lease { failure })
                }
            },
        }
    }

    fn accept(
        &mut self,
        snapshot: AccessSnapshot,
        grant: AccessGrant,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        let (Some(server), Some(account)) =
            (self.server.clone(), self.account.clone())
        else {
            return;
        };
        if grant.is_lease() && !self.requires_v2 {
            self.requires_v2 = true;
            self.persist_floor(fx);
        }
        // Access changed within the login: a new epoch fences every result
        // computed under the old access.
        let access_changed = self.access.as_ref().is_some_and(|(old, _)| {
            old.policy_revision != snapshot.policy_revision
                || old.server_id != snapshot.server_id
                || old.permitted_library_ids != snapshot.permitted_library_ids
        });
        if access_changed {
            self.epoch += 1;
            self.refresh = None;
            self.resend = None;
            self.unproven = false;
        }
        let authority = Authority {
            account,
            server,
            epoch: self.epoch,
            corpus_revision: u64::try_from(snapshot.corpus_revision)
                .unwrap_or_default(),
        };
        match &self.bound {
            Some(bound) if same_session(bound, &authority) => {
                if self.restore_pending
                    || bound.corpus_revision != authority.corpus_revision
                {
                    fx.push(ConnectionEffect::AuthorityRestored {
                        authority: authority.clone(),
                    });
                }
                if self.report_check {
                    self.false_alarms = self.false_alarms.saturating_add(1);
                    self.false_alarm_at = now.mono_us;
                }
            }
            _ => {
                self.false_alarms = 0;
                fx.push(ConnectionEffect::AuthorityChanged {
                    authority: Some(authority.clone()),
                })
            }
        }
        self.bound = Some(authority);
        self.reverify_at = Some(reverify_at(&grant, now));
        self.access = Some((snapshot, grant));
        self.withdrawn = false;
        self.phase = Phase::Ready;
        self.replacement_used = false;
        self.failures = 0;
        self.retry_at = None;
        self.restore_pending = false;
        self.report_check = false;
        self.stale_checked = false;
    }

    fn tick(&mut self, now: Now, fx: &mut Vec<ConnectionEffect>) {
        if self.retry_at.is_some_and(|at| now.mono_us >= at) {
            self.replacement_used = false;
            self.recover(now, fx);
        }
        if self.phase == Phase::Ready
            && self.pending.is_none()
            && self.reverify_at.is_some_and(|at| now.mono_us >= at)
        {
            self.send(Stage::Verify, now, fx);
            if let Some(pending) = &mut self.pending {
                pending.periodic = true;
            }
        }
    }

    fn resumed(
        &mut self,
        slept_us: u64,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        if self.throttled && self.retry_at.is_some_and(|at| now.mono_us < at) {
            return;
        }
        if self.resume_waiting_check(now, fx) {
            self.restore_pending = true;
            return;
        }
        self.failures = 0;
        self.false_alarms = 0;
        self.report_check = false;
        match self.phase {
            // A window focus or an app switch must not cost a verification
            // and a refresh of every read on screen.
            Phase::Ready
                if slept_us == 0
                    && self.grant_current(now)
                    && self.reverify_at.is_some_and(|at| now.mono_us < at) =>
            {
                if let Some(authority) = self.bound.clone() {
                    fx.push(ConnectionEffect::Foregrounded { authority });
                }
            }
            Phase::Ready => self.verify_now(now, fx),
            Phase::Unavailable(_) => self.recover(now, fx),
            _ => {}
        }
    }

    /// From Ready: verify access again at once, or join the request in
    /// flight; the next Ready of this session reports `AuthorityRestored`.
    fn verify_now(&mut self, now: Now, fx: &mut Vec<ConnectionEffect>) {
        self.restore_pending = true;
        if self.pending.is_none() {
            self.send(Stage::Verify, now, fx);
        }
    }

    /// A request learned that access changed: verify early, exactly as a
    /// wake from suspend does from Ready.
    fn access_stale(
        &mut self,
        epoch: u64,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        if epoch != self.epoch || self.phase != Phase::Ready {
            return;
        }
        self.failures = 0;
        if self.pending.is_some() {
            self.restore_pending = true;
            return;
        }
        self.report(Stage::Verify, now, fx);
    }

    /// A host report from Ready with nothing in flight: send `stage` at
    /// once, unless the last check a report started was a false alarm; then
    /// hold it back in `retry_at` until a backoff after that one (module
    /// docs, Backoff). The tick that sends it probes first.
    fn report(
        &mut self,
        stage: Stage,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        self.restore_pending = true;
        if self.retry_at.is_some() {
            return;
        }
        if now.mono_us.saturating_sub(self.false_alarm_at) >= BACKOFF_CAP_US {
            self.false_alarms = 0;
        }
        self.report_check = true;
        if self.false_alarms > 0 {
            let at = self.false_alarm_at.saturating_add(self.seeded.between(
                MIN_RETRY_DELAY_US,
                backoff_ceiling(self.false_alarms - 1),
            ));
            if now.mono_us < at {
                self.retry_at = Some(at);
                return;
            }
        }
        self.send(stage, now, fx);
    }

    /// The host is clearing the stored credentials: end the session without
    /// clearing anything, and probe before showing the login flow.
    fn credentials_cleared(
        &mut self,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        if self.server.is_none() {
            return;
        }
        self.end_session(None, fx);
        self.probe_signed_out(SignedOutReason::NoSession, now, fx);
    }

    /// While Ready, a report can be held for up to 30 seconds even though
    /// the network has already returned. Wake the original check and let
    /// additional hints join it. A quiet verification retry retains its
    /// failure count so repeated hints cannot grant another quiet retry.
    fn resume_waiting_check(
        &mut self,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) -> bool {
        if self.phase != Phase::Ready {
            return false;
        }
        if self.retry_at.is_some() {
            self.false_alarms = 0;
            self.recover(now, fx);
            return true;
        }
        if self.failures != 0 {
            if self.pending.is_none() {
                self.send(Stage::Verify, now, fx);
            }
            return true;
        }
        false
    }

    fn direct_path_restored(
        &mut self,
        epoch: u64,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        if self.epoch != epoch
            || self.replacement_used
            || self.refresh.is_some()
        {
            return;
        }
        if let Some(pending) = &mut self.pending {
            if pending.stage != Stage::Read {
                pending.replaced = true;
                self.restore_pending |= self.bound.is_some();
            }
            return;
        }
        if self.transport_wait
            && self.phase == Phase::Unavailable(OutageCause::Unreachable)
            && self.retry_at.is_some()
        {
            self.replacement_used = true;
            self.recover(now, fx);
        } else if self.phase == Phase::Ready {
            // A loss and its replacement can be coalesced into this single
            // notification. Recheck before signalling restored authority.
            self.replacement_used = true;
            self.restore_pending = true;
            if self.transport_wait {
                self.send(Stage::Verify, now, fx);
            } else {
                self.recover(now, fx);
            }
        }
    }

    fn network_available(&mut self, now: Now, fx: &mut Vec<ConnectionEffect>) {
        if self.throttled && self.retry_at.is_some_and(|at| now.mono_us < at) {
            return;
        }
        if self.resume_waiting_check(now, fx) {
            return;
        }
        self.failures = 0;
        self.false_alarms = 0;
        self.report_check = false;
        if matches!(self.phase, Phase::Unavailable(_)) {
            self.recover(now, fx);
        }
    }

    fn unauthorized(
        &mut self,
        epoch: u64,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        if epoch != self.epoch
            || self.account.is_none()
            || self.refresh.is_some()
        {
            return;
        }
        if self.unproven {
            // A refreshed token is not yet proven: check it rather than
            // refreshing again. A request in flight checks it already.
            if self.pending.is_none() {
                self.send(Stage::Validate, now, fx);
            }
            return;
        }
        self.start_refresh(fx);
    }

    fn unreachable(
        &mut self,
        epoch: u64,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        if epoch != self.epoch || self.phase != Phase::Ready {
            return;
        }
        if self.pending.is_some() {
            // It joins the check in flight, whose success restores.
            self.restore_pending = true;
            return;
        }
        self.report(Stage::Probe, now, fx);
    }

    fn signed_in(
        &mut self,
        server: ServerKey,
        account: AccountKey,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        if self.server.as_ref() != Some(&server) {
            return;
        }
        self.next_epoch(fx);
        self.clear_floor(fx);
        self.account = Some(account);
        self.picker = None;
        self.phase = Phase::Connecting;
        // The login flow has just validated the session.
        self.send(Stage::Verify, now, fx);
    }

    fn activate(
        &mut self,
        action: ConnectionActionKind,
        now: Now,
        fx: &mut Vec<ConnectionEffect>,
    ) {
        let enabled = self.actions().iter().any(|listed| {
            listed.kind == action
                && listed.availability == Availability::Enabled
        });
        if !enabled {
            return;
        }
        match action {
            ConnectionActionKind::Retry => {
                self.failures = 0;
                self.false_alarms = 0;
                self.report_check = false;
                self.stale_checked = false;
                if !matches!(self.phase, Phase::Unavailable(_)) {
                    self.phase = Phase::Connecting;
                }
                self.recover(now, fx);
            }
            ConnectionActionKind::SignOut => {
                self.end_session(Some(ClearScope::Session), fx);
                self.phase = Phase::SignedOut(SignedOutReason::SignedOut);
            }
            ConnectionActionKind::ChangeServer => {
                let op = self.mint();
                self.picker = Some(op);
                fx.push(ConnectionEffect::OpenServerPicker {
                    op,
                    current: self.server.clone(),
                });
            }
            ConnectionActionKind::ResetConnection => {
                self.end_session(Some(ClearScope::Connection), fx);
                self.server = None;
                self.phase = Phase::NoServer(NoServerReason::ResetConnection);
            }
            ConnectionActionKind::Diagnostics => {
                fx.push(ConnectionEffect::OpenDiagnostics)
            }
            ConnectionActionKind::ClearCache => {
                if let Some(server) = self.server.clone() {
                    fx.push(ConnectionEffect::ClearCache {
                        server,
                        account: self.account.clone(),
                    });
                }
            }
            ConnectionActionKind::Quit => fx.push(ConnectionEffect::QuitApp),
        }
    }

    /// Ready ends when the grant lapses; access is checked again at once.
    fn check_lapse(&mut self, now: Now, fx: &mut Vec<ConnectionEffect>) {
        if self.phase != Phase::Ready || self.grant_current(now) {
            return;
        }
        self.phase = Phase::Unavailable(OutageCause::AccessLapsed);
        self.restore_pending = true;
        self.reverify_at = None;
        self.retry_at = None;
        if self.pending.is_none() {
            self.send(Stage::Verify, now, fx);
        }
    }

    fn grant_current(&self, now: Now) -> bool {
        self.grant().is_some_and(|grant| grant.is_current(now))
    }

    fn wake_at(&self, now: Now) -> Option<u64> {
        let mut wake = self.retry_at;
        let mut earliest = |at: u64| {
            wake = Some(wake.map_or(at, |current: u64| current.min(at)));
        };
        if self.phase == Phase::Ready
            && self.pending.is_none()
            && let Some(at) = self.reverify_at
        {
            earliest(at);
        }
        if matches!(self.phase, Phase::Ready | Phase::Unavailable(_))
            && let Some(grant) = self.grant()
            && grant.is_current(now)
        {
            earliest(lapse_at(&grant, now));
        }
        wake
    }

    fn checking(&self) -> bool {
        self.pending.is_some() || self.refresh.is_some()
    }

    fn actions(&self) -> Vec<ConnectionAction> {
        use ConnectionActionKind as K;
        let session = self.account.is_some();
        let retry = match self.phase {
            Phase::Unavailable(_) if self.checking() => Some(disabled(
                "connection.retry.checking",
                "Checking the connection…",
            )),
            Phase::Unavailable(_)
            | Phase::AccessRejected(_)
            | Phase::ClockMismatch => Some(Availability::Enabled),
            Phase::Connecting | Phase::Reading => {
                Some(disabled("connection.retry.connecting", "Connecting…"))
            }
            _ => None,
        };
        // A session's own actions: Sign out ends it, Clear cache empties
        // its scoped caches.
        let signed_in = session
            && matches!(
                self.phase,
                Phase::Ready
                    | Phase::Unavailable(_)
                    | Phase::AccessRejected(_)
                    | Phase::ClockMismatch
                    | Phase::Connecting
            );
        let caps = self.capabilities;
        let mut actions = Vec::new();
        if let Some(availability) = retry {
            actions.push(action(K::Retry, availability));
        }
        if signed_in {
            actions.push(action(K::SignOut, Availability::Enabled));
        }
        // Reading with a known server is a restart of the same server's
        // session (the host replaced its services): another server can
        // still be chosen while the stored session is read again.
        if caps.can_change_server
            && (self.phase != Phase::Reading || self.server.is_some())
        {
            let mut change = action(K::ChangeServer, Availability::Enabled);
            if self.server.is_none() {
                change.label = CopyText::new(
                    "connection.action.choose_server",
                    "Choose server",
                );
                change.detail = CopyText::new(
                    "connection.action.choose_server.detail",
                    "Choose the Ferrex server to connect to.",
                );
            }
            if self.picker.is_some() {
                change.availability = disabled(
                    "connection.change_server.open",
                    "The server picker is open.",
                );
            }
            actions.push(change);
        }
        // Android's live order (`FerrexRecoveryActionKind`): the lighter
        // clear comes before the reset.
        if caps.can_clear_cache && signed_in {
            actions.push(action(K::ClearCache, Availability::Enabled));
        }
        if caps.can_reset_connection
            && self.server.is_some()
            && self.phase != Phase::Reading
        {
            actions.push(action(K::ResetConnection, Availability::Enabled));
        }
        if caps.can_export_diagnostics {
            actions.push(action(K::Diagnostics, Availability::Enabled));
        }
        if caps.can_quit {
            actions.push(action(K::Quit, Availability::Enabled));
        }
        actions
    }

    fn project(&self, now: Now) -> ConnectionView {
        let server = self
            .server
            .clone()
            .unwrap_or_else(|| ServerKey(String::new()));
        let state = match self.phase {
            Phase::Reading | Phase::Connecting => ConnectionState::Connecting {
                server: self.server.clone(),
            },
            Phase::NoServer(reason) => ConnectionState::NoServer { reason },
            Phase::SignedOut(reason) => {
                ConnectionState::SignedOut { server, reason }
            }
            Phase::Ready => match (&self.bound, &self.access) {
                (Some(authority), Some((access, _))) => {
                    ConnectionState::Ready {
                        authority: authority.clone(),
                        access: access.clone(),
                    }
                }
                _ => ConnectionState::Connecting {
                    server: self.server.clone(),
                },
            },
            Phase::Unavailable(cause) => ConnectionState::Unavailable {
                server,
                authority: self.bound.clone(),
                cached: self.bound.is_some() && self.grant_current(now),
                cause,
                checking: self.checking(),
                next_retry_at_us: self.retry_at,
            },
            Phase::LoginExpired => ConnectionState::LoginExpired { server },
            Phase::AccessRejected(refusal) => {
                ConnectionState::AccessRejected { server, refusal }
            }
            Phase::ClockMismatch => ConnectionState::ClockMismatch { server },
        };
        let network_actions = matches!(state, ConnectionState::Ready { .. });
        ConnectionView {
            status: status_of(&state),
            actions: self.actions(),
            network_actions,
            network_message: (!network_actions)
                .then(|| network_message(&state)),
            state,
        }
    }
}

impl Controller for ConnectionLifecycle {
    type Event = ConnectionEvent;
    type Effect = ConnectionEffect;
    type View = ConnectionView;

    fn step(
        &mut self,
        event: ConnectionEvent,
        now: Now,
    ) -> Step<ConnectionView, ConnectionEffect> {
        let mut fx = Vec::new();
        match event {
            ConnectionEvent::Start { seed, capabilities } => {
                self.start(seed, capabilities, now, &mut fx)
            }
            ConnectionEvent::Restored { slot, bytes } => {
                self.restored(&slot, &bytes)
            }
            _ if !self.started => {}
            ConnectionEvent::Effect { op, result } => {
                self.effect(op, result, now, &mut fx)
            }
            ConnectionEvent::DirectPathRestored { epoch } => {
                self.direct_path_restored(epoch, now, &mut fx)
            }
            ConnectionEvent::NetworkAvailable => {
                self.network_available(now, &mut fx)
            }
            ConnectionEvent::Resumed { slept_us } => {
                self.resumed(slept_us, now, &mut fx)
            }
            ConnectionEvent::Tick => self.tick(now, &mut fx),
            ConnectionEvent::Activate { action } => {
                self.activate(action, now, &mut fx)
            }
            ConnectionEvent::SignedIn { server, account } => {
                self.signed_in(server, account, now, &mut fx)
            }
            ConnectionEvent::Unauthorized { epoch } => {
                self.unauthorized(epoch, now, &mut fx)
            }
            ConnectionEvent::Unreachable { epoch } => {
                self.unreachable(epoch, now, &mut fx)
            }
            ConnectionEvent::AccessStale { epoch } => {
                self.access_stale(epoch, now, &mut fx)
            }
            ConnectionEvent::CredentialsCleared => {
                self.credentials_cleared(now, &mut fx)
            }
        }
        let mut view = None;
        if self.started {
            self.check_lapse(now, &mut fx);
            let projected = self.project(now);
            if self.view.as_ref() != Some(&projected) {
                self.revision += 1;
                self.view = Some(projected.clone());
                view = Some(projected);
            }
        }
        Step {
            revision: self.revision,
            view,
            effects: fx,
            wake_at_us: if self.started {
                self.wake_at(now)
            } else {
                None
            },
        }
    }
}

/// When access is verified again after `grant` was read at `now`: after
/// [`REVERIFY_INTERVAL_US`], but at least one round-trip budget before the
/// grant lapses, and never sooner than [`MIN_RETRY_DELAY_US`].
fn reverify_at(grant: &AccessGrant, now: Now) -> u64 {
    let lapse = lapse_at(grant, now);
    let soonest = now.mono_us.saturating_add(MIN_RETRY_DELAY_US);
    now.mono_us
        .saturating_add(REVERIFY_INTERVAL_US)
        .min(lapse.saturating_sub(access_lease::MAX_VERIFICATION_RTT_US))
        .max(soonest)
}

/// The suspend-inclusive time at which `grant` lapses, as seen at `now`. A
/// lease-less grant ends by the wall clock, mapped onto the monotonic clock
/// from `now`.
fn lapse_at(grant: &AccessGrant, now: Now) -> u64 {
    match *grant {
        AccessGrant::Lease {
            deadline_mono_us, ..
        } => deadline_mono_us,
        AccessGrant::Legacy {
            expires_unix_ms, ..
        } => {
            let left_ms = expires_unix_ms.saturating_sub(now.unix_ms).max(0);
            now.mono_us.saturating_add(
                u64::try_from(left_ms).unwrap_or(0).saturating_mul(1000),
            )
        }
    }
}

fn disabled(key: &str, reason: &str) -> Availability {
    Availability::Disabled {
        reason: CopyText::new(key, reason),
    }
}

fn action(
    kind: ConnectionActionKind,
    availability: Availability,
) -> ConnectionAction {
    use ConnectionActionKind as K;
    let (key, label, detail) = match kind {
        K::Retry => ("retry", "Retry", "Try connecting again."),
        K::SignOut => ("sign_out", "Sign out", "Sign out on this device."),
        K::ChangeServer => (
            "change_server",
            "Change server",
            "Connect to a different server.",
        ),
        K::ResetConnection => (
            "reset_connection",
            "Reset connection",
            "Forget the saved server and its cached data.",
        ),
        K::Diagnostics => (
            "diagnostics",
            "Export diagnostics",
            "Save a report for support. It never includes passwords or tokens.",
        ),
        K::ClearCache => (
            "clear_cache",
            "Clear cache",
            "Remove cached images and media.",
        ),
        K::Quit => ("quit", "Quit", "Close Ferrex."),
    };
    ConnectionAction {
        kind,
        label: CopyText::new(&format!("connection.action.{key}"), label),
        detail: CopyText::new(
            &format!("connection.action.{key}.detail"),
            detail,
        ),
        availability,
    }
}

fn status_of(state: &ConnectionState) -> StatusText {
    use ConnectionState as S;
    let (key, short, detail) = match state {
        S::NoServer {
            reason: NoServerReason::FirstRun,
        } => (
            "connection.no_server",
            "No server",
            "Choose a Ferrex server to connect to.",
        ),
        S::NoServer {
            reason: NoServerReason::ResetConnection,
        } => (
            "connection.no_server.reset",
            "Connection reset",
            "The saved connection was reset. Choose a Ferrex server to connect to.",
        ),
        S::Connecting { .. } => (
            "connection.connecting",
            "Connecting…",
            "Connecting to the Ferrex server…",
        ),
        S::SignedOut {
            reason: SignedOutReason::NoSession,
            ..
        } => ("connection.signed_out", "Sign in", "Sign in to continue."),
        S::SignedOut {
            reason: SignedOutReason::SignedOut,
            ..
        } => (
            "connection.signed_out.by_user",
            "Signed out",
            "You signed out. Sign in to continue.",
        ),
        S::SignedOut {
            reason: SignedOutReason::ChangedServer,
            ..
        } => (
            "connection.signed_out.changed_server",
            "Sign in",
            "Sign in to the new server to continue.",
        ),
        S::Ready { .. } => ("connection.ready", "Online", "Connected."),
        S::Unavailable { checking: true, .. } => (
            "connection.unavailable.checking",
            "Reconnecting…",
            "Checking the connection…",
        ),
        S::Unavailable {
            cause: OutageCause::Unreachable,
            ..
        } => (
            "connection.unavailable.unreachable",
            "Offline",
            "The server can't be reached. Ferrex will try again automatically.",
        ),
        S::Unavailable {
            cause: OutageCause::AccessLapsed,
            ..
        } => (
            "connection.unavailable.access_lapsed",
            "Offline",
            "Ferrex needs to reach the server to continue. It will try again automatically.",
        ),
        S::Unavailable {
            cause: OutageCause::Unexpected,
            ..
        } => (
            "connection.unavailable.unexpected",
            "Connection problem",
            "The server answered unexpectedly. Retry, or choose another server.",
        ),
        S::Unavailable {
            cause: OutageCause::Unreadable,
            ..
        } => (
            "connection.unavailable.unreadable",
            "Connection problem",
            "The server's answer couldn't be read. Retry, or choose another server.",
        ),
        S::Unavailable {
            cause: OutageCause::Storage,
            ..
        } => (
            "connection.unavailable.storage",
            "Saved session unreadable",
            "The saved session on this device couldn't be read. Retry, or reset the connection.",
        ),
        S::LoginExpired { .. } => (
            "connection.login_expired",
            "Sign in again",
            "Your session has ended. Sign in again to continue.",
        ),
        S::AccessRejected {
            refusal: AccessRefusal::Forbidden,
            ..
        } => (
            "connection.access_rejected.forbidden",
            "Access refused",
            "This account isn't allowed to browse this server's libraries.",
        ),
        S::AccessRejected {
            refusal:
                AccessRefusal::Lease {
                    failure: VerificationFailure::MissingV2,
                },
            ..
        } => (
            "connection.access_rejected.missing_lease",
            "Access not verified",
            "The server stopped confirming access. Retry, or sign out and sign in again.",
        ),
        S::AccessRejected { .. } => (
            "connection.access_rejected",
            "Access not verified",
            "The server's access check couldn't be verified. Retry, or choose another server.",
        ),
        S::ClockMismatch { .. } => (
            "connection.clock_mismatch",
            "Clock mismatch",
            "This device's clock doesn't match the server's. Check the date and time, then retry.",
        ),
    };
    StatusText::new(key, short, detail)
}

fn network_message(state: &ConnectionState) -> CopyText {
    match state {
        ConnectionState::Unavailable { .. } => CopyText::new(
            "connection.network.reconnect",
            "Reconnect before starting playback or updating watch state.",
        ),
        ConnectionState::Connecting { .. } => CopyText::new(
            "connection.network.connecting",
            "Ferrex is connecting; playback and watch updates start once it is online.",
        ),
        _ => CopyText::new(
            "connection.network.unavailable",
            "Playback and watch updates need a verified connection.",
        ),
    }
}

const MAGIC: &[u8; 4] = b"FXCL";
const VERSION: u8 = 1;
/// The longest stored server or account text, in bytes.
const MAX_TEXT: usize = 4096;

fn encode_floor(server: &ServerKey, account: &AccountKey) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    for text in [&server.0, &account.0] {
        let bytes = &text.as_bytes()[..text.len().min(MAX_TEXT)];
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

fn decode_floor(bytes: &[u8]) -> Option<(ServerKey, AccountKey)> {
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    let (&version, mut rest) = rest.split_first()?;
    if version != VERSION {
        return None;
    }
    let mut text = || -> Option<String> {
        let (len, tail) = rest.split_first_chunk::<4>()?;
        let len = u32::from_le_bytes(*len) as usize;
        if len > MAX_TEXT || tail.len() < len {
            return None;
        }
        let (value, tail) = tail.split_at(len);
        rest = tail;
        String::from_utf8(value.to_vec()).ok()
    };
    let server = text()?;
    let account = text()?;
    (rest.is_empty() && !server.is_empty() && !account.is_empty())
        .then_some((ServerKey(server), AccountKey(account)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generator_draws_uniformly_within_bounds_and_formats_nonces() {
        let mut seeded = Seeded(7);
        for _ in 0..1000 {
            let value = seeded.between(MIN_RETRY_DELAY_US, BACKOFF_BASE_US);
            assert!((MIN_RETRY_DELAY_US..=BACKOFF_BASE_US).contains(&value));
        }
        assert_eq!(seeded.between(5, 5), 5);
        let nonce = Seeded(0).nonce();
        assert_eq!(nonce.len(), 32);
        assert!(
            nonce
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        // SplitMix64's published first output for seed 0.
        assert_eq!(Seeded(0).draw(), 0xe220_a839_7b1d_cdaf);
    }

    #[test]
    fn the_backoff_ceiling_doubles_from_one_second_to_thirty() {
        let ceilings: Vec<u64> = (0..8).map(backoff_ceiling).collect();
        assert_eq!(
            ceilings,
            [1, 2, 4, 8, 16, 30, 30, 30].map(|s| s * 1_000_000)
        );
        assert_eq!(backoff_ceiling(u32::MAX), BACKOFF_CAP_US);
    }

    #[test]
    fn the_stored_floor_round_trips_and_refuses_anything_else() {
        let server = ServerKey("https://ferrex.test".into());
        let account = AccountKey("acct".into());
        let bytes = encode_floor(&server, &account);
        assert_eq!(
            decode_floor(&bytes),
            Some((server.clone(), account.clone()))
        );
        assert_eq!(decode_floor(&[]), None);
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(decode_floor(&longer), None);
        let mut other = bytes.clone();
        other[4] = 2;
        assert_eq!(decode_floor(&other), None);
        assert_eq!(decode_floor(&bytes[..bytes.len() - 1]), None);
        assert_eq!(
            decode_floor(&encode_floor(&ServerKey(String::new()), &account)),
            None
        );
    }
}
