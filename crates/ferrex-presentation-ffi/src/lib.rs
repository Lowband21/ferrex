//! Foreign-language bindings for `ferrex-presentation`.
//!
//! The cdylib carries both crates' scaffolding: `uniffi-bindgen` in library
//! mode reads it from the unstripped host build and emits one Kotlin (or
//! Swift) file per crate. Nothing async crosses the boundary; hosts run
//! effects themselves and feed results back through `step`.

// Linking the core crate keeps its exported scaffolding symbols in the cdylib.
pub use ferrex_presentation;

use ferrex_presentation::play_intent::{
    self, EpisodeRow, LaunchGate, MediaKey, PlayIntent, PlayIntentEffect,
    PlayIntentEvent, PlayIntentView, ProgressFact, ProgressRow, Readiness,
    StartChoice,
};
use ferrex_presentation::{Controller, Now};
use std::sync::Mutex;

/// One play-intent step, as the host receives it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlayIntentStep {
    /// Bumps whenever the view changed.
    pub revision: u64,
    /// Present only when the view changed.
    pub view: Option<PlayIntentView>,
    /// Work for the host.
    pub effects: Vec<PlayIntentEffect>,
    /// Deliver a tick at this monotonic time; always absent for play intent.
    pub wake_at_us: Option<u64>,
}

/// A play-intent controller owned by one host surface. Hosts call `step` on
/// their main thread; the lock only makes the handle safe to share.
#[derive(Debug, Default, uniffi::Object)]
pub struct PlayIntentHandle(Mutex<PlayIntent>);

#[uniffi::export]
impl PlayIntentHandle {
    /// A controller with nothing pending.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply one event at host time `now`.
    pub fn step(&self, event: PlayIntentEvent, now: Now) -> PlayIntentStep {
        let step = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .step(event, now);
        PlayIntentStep {
            revision: step.revision,
            view: step.view,
            effects: step.effects,
            wake_at_us: step.wake_at_us,
        }
    }
}

/// The shared resume rule (D2): see `play_intent::start_choice`.
#[uniffi::export]
pub fn start_choice(fact: ProgressFact) -> StartChoice {
    play_intent::start_choice(&fact)
}

/// Host progress in seconds as a `ProgressRow` (round half up to milliseconds).
#[uniffi::export]
pub fn progress_row_from_seconds(
    position_seconds: f64,
    duration_seconds: f64,
    completed: bool,
    pending_mutation: bool,
) -> ProgressRow {
    ProgressRow::from_seconds(
        position_seconds,
        duration_seconds,
        completed,
        pending_mutation,
    )
}

/// Whether a launch may proceed, with Rust-owned copy when it may not.
#[uniffi::export]
pub fn launch_gate(readiness: Readiness) -> LaunchGate {
    play_intent::launch_gate(&readiness)
}

/// The episode a series or season Play starts.
#[uniffi::export]
pub fn next_episode(
    rows: Vec<EpisodeRow>,
    server_playable: Option<MediaKey>,
) -> Option<MediaKey> {
    play_intent::next_episode(&rows, server_playable)
}

uniffi::setup_scaffolding!();
