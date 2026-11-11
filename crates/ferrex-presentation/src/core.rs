//! The controller shape every presentation area shares (user plan, section 2.1).

use serde::{Deserialize, Serialize};

/// Host-supplied time. Controllers never read a clock (I1).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Now {
    /// Microseconds from a clock that keeps counting through suspend: Android
    /// `SystemClock.elapsedRealtimeNanos`, Linux `CLOCK_BOOTTIME`, iOS
    /// `mach_continuous_time`. Linux `CLOCK_MONOTONIC`, which the Rust standard
    /// library's monotonic type reads, stops during suspend, so a deadline
    /// measured on it outlives a suspend (user plan, section 2.5).
    pub mono_us: u64,
    /// Wall-clock Unix milliseconds, for display and expiry only.
    pub unix_ms: i64,
}

/// Stable account identity, as the host knows it.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct AccountKey(pub String);

/// Stable server identity, as the host knows it.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct ServerKey(pub String);

/// Value-typed replacement for `Arc` pointer and closure identity checks.
///
/// The connection lifecycle (D6, `connection_lifecycle`) mints it once access
/// is verified, and reports it to every other controller. It bumps `epoch`
/// when the session ends or is replaced: another server or endpoint, a new
/// login, sign-out, an expired login, a connection reset, or a change of the
/// account's access policy. A token refresh does not bump it, and a new
/// `corpus_revision` arrives under the same epoch. A result whose authority
/// differs from the controller's current one is dropped inside `step` (I2);
/// hosts never filter results themselves.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Authority {
    /// Signed-in account.
    pub account: AccountKey,
    /// Server the account is signed in to.
    pub server: ServerKey,
    /// Session generation, minted by the connection lifecycle (D6).
    pub epoch: u64,
    /// Content corpus revision the session was verified against.
    pub corpus_revision: u64,
}

/// Operation identity, minted by the controller and never by the host.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Default,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct OpId(pub u64);

#[cfg(feature = "uniffi")]
uniffi::custom_newtype!(AccountKey, String);
#[cfg(feature = "uniffi")]
uniffi::custom_newtype!(ServerKey, String);
#[cfg(feature = "uniffi")]
uniffi::custom_newtype!(OpId, u64);

/// The most items one crossing of the boundary carries (I3): hosts send longer
/// collections as successive windows of at most this many.
pub const MAX_WINDOW: usize = 256;

/// Rust-owned, state-dependent copy (I4, D5): a stable key for later
/// localization and the English text hosts display today.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CopyText {
    /// Stable localization key.
    pub key: String,
    /// English text.
    pub en: String,
}

impl CopyText {
    /// Copy with a stable key and its English text.
    pub fn new(key: &str, en: impl Into<String>) -> Self {
        Self {
            key: key.to_owned(),
            en: en.into(),
        }
    }
}

/// Whether an action can be taken (I4): a disabled action always says why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum Availability {
    /// The action can be taken.
    Enabled,
    /// The action is shown but cannot be taken.
    Disabled {
        /// Why, in Rust-owned copy.
        reason: CopyText,
    },
}

/// State-dependent status copy in two lengths (D5): `short` for compact
/// surfaces (phone, TV) and `detail` for sentence-style surfaces (desktop).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StatusText {
    /// Stable localization key.
    pub key: String,
    /// Compact English text.
    pub short: String,
    /// Sentence-style English text.
    pub detail: String,
}

impl StatusText {
    /// Status copy with a stable key and both lengths.
    pub fn new(
        key: &str,
        short: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            key: key.to_owned(),
            short: short.into(),
            detail: detail.into(),
        }
    }
}

/// The result of one controller step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step<V, E> {
    /// Bumps whenever the view changed.
    pub revision: u64,
    /// Present only when the view changed.
    pub view: Option<V>,
    /// Work for the host, each tagged with its `OpId` and `Authority`.
    pub effects: Vec<E>,
    /// The host delivers a tick at this monotonic time; Rust owns no timers.
    pub wake_at_us: Option<u64>,
}

/// A deterministic presentation controller.
pub trait Controller {
    /// Completed host intents and effect results.
    type Event;
    /// Work the host executes and reports back.
    type Effect;
    /// The screen view the host renders.
    type View;
    /// Apply one event at host time `now`.
    fn step(
        &mut self,
        event: Self::Event,
        now: Now,
    ) -> Step<Self::View, Self::Effect>;
}
