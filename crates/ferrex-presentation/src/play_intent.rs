//! Play intent: where playback starts, which episode plays next, and whether a
//! launch may proceed (user plan, Phase 0 step 5).
//!
//! One rule, [`start_choice`], decides both the Resume/Play choice and the
//! start position on every host (D2). Positions cross the boundary in whole
//! milliseconds; hosts convert once with [`ms_from_seconds`] (round half up).

use crate::core::{Authority, Controller, CopyText, Now, OpId, Step};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Milliseconds: the one position unit at the boundary.
pub type Ms = u64;

/// A playable movie or episode.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct MediaKey(pub Uuid);

#[cfg(feature = "uniffi")]
uniffi::custom_type!(MediaKey, String, {
    lower: |key| key.0.to_string(),
    try_lift: |text| Ok(MediaKey(Uuid::parse_str(&text)?)),
});

/// Host seconds to milliseconds, rounding half up. `None` for a negative or
/// non-finite value.
pub fn ms_from_seconds(seconds: f64) -> Option<Ms> {
    (seconds.is_finite() && seconds >= 0.0)
        .then(|| (seconds * 1000.0 + 0.5).floor() as Ms)
}

/// Milliseconds back to host seconds.
pub fn seconds_from_ms(ms: Ms) -> f64 {
    ms as f64 / 1000.0
}

/// Saved watch progress for one item, as a value (never a host type).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ProgressRow {
    /// Recorded position.
    pub position_ms: Ms,
    /// Known duration; `None` when the host has no positive, finite duration.
    pub duration_ms: Option<Ms>,
    /// The item is recorded as watched.
    pub completed: bool,
    /// A watched/unwatched write is in flight.
    pub pending_mutation: bool,
}

impl ProgressRow {
    /// Host progress in seconds. A negative or non-finite position records no
    /// position; a non-positive or non-finite duration is unknown.
    pub fn from_seconds(
        position_seconds: f64,
        duration_seconds: f64,
        completed: bool,
        pending_mutation: bool,
    ) -> Self {
        Self {
            position_ms: ms_from_seconds(position_seconds).unwrap_or(0),
            duration_ms: ms_from_seconds(duration_seconds).filter(|ms| *ms > 0),
            completed,
            pending_mutation,
        }
    }
}

/// What the host knows about an item's progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ProgressFact {
    /// Not read yet; the controller reads it before launching.
    Unread,
    /// Read: the item has no saved progress.
    Absent,
    /// Read: the item's saved progress.
    Recorded {
        /// The saved progress.
        row: ProgressRow,
    },
}

/// Resume or start from the beginning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum StartChoice {
    /// Resume at this position.
    Resume {
        /// Start position.
        position_ms: Ms,
    },
    /// Start at zero.
    Beginning,
}

/// The shared resume rule (D2).
///
/// Resume iff a position above zero is recorded, the item is not completed and
/// no watch write is pending. A known duration clamps the position; an unknown
/// duration resumes at the recorded position.
pub fn start_choice(fact: &ProgressFact) -> StartChoice {
    match fact {
        ProgressFact::Recorded { row }
            if row.position_ms > 0
                && !row.completed
                && !row.pending_mutation =>
        {
            StartChoice::Resume {
                position_ms: row
                    .duration_ms
                    .map_or(row.position_ms, |duration| {
                        row.position_ms.min(duration)
                    }),
            }
        }
        _ => StartChoice::Beginning,
    }
}

/// Copy owned by this area (D5).
pub mod copy {
    /// Shown while the saved position is read.
    pub const RESOLVING: (&str, &str) =
        ("play_intent.resolving", "Checking resume position…");
    /// Network actions are off and the host gave no connection message.
    pub const OFFLINE: (&str, &str) = (
        "play_intent.blocked.offline",
        "Reconnect before starting playback.",
    );
    /// The playback transport is not configured.
    pub const SUBSTRATE_MISSING: (&str, &str) = (
        "play_intent.blocked.substrate_missing",
        "Playback is unavailable because the ticketed Media3 substrate is not configured.",
    );
    /// An explicit start position is negative or not a number.
    pub const INVALID_POSITION: (&str, &str) = (
        "play_intent.unavailable.invalid_position",
        "Saved position is invalid. Play from beginning instead.",
    );
}

fn text((key, en): (&str, &str)) -> CopyText {
    CopyText::new(key, en)
}

/// An explicit start position in host seconds: the position in milliseconds, or
/// the refusal copy for a negative or non-finite value.
pub fn explicit_start(seconds: f64) -> Result<Ms, CopyText> {
    ms_from_seconds(seconds).ok_or_else(|| text(copy::INVALID_POSITION))
}

/// Host facts the launch gate needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Readiness {
    /// The connection allows network actions.
    pub network_actions: bool,
    /// The host's connection message, shown in place of the default offline copy.
    /// Connection-recovery copy stays with the host until that area moves here.
    pub network_message: Option<String>,
    /// The playback transport (tickets, stream URLs, HTTP client) is configured.
    pub substrate: bool,
}

/// Why a launch is blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BlockReason {
    /// Network actions are disabled.
    Offline,
    /// The playback transport is missing.
    SubstrateMissing,
}

/// The launch gate's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum LaunchGate {
    /// Launch may proceed.
    Open,
    /// Launch is blocked, with copy that always explains why.
    Blocked {
        /// Why.
        reason: BlockReason,
        /// What to show.
        copy: CopyText,
    },
}

/// Whether a launch may proceed.
pub fn launch_gate(readiness: &Readiness) -> LaunchGate {
    if !readiness.network_actions {
        let mut copy = text(copy::OFFLINE);
        if let Some(message) = readiness
            .network_message
            .as_ref()
            .filter(|m| !m.trim().is_empty())
        {
            copy.en = message.clone();
        }
        return LaunchGate::Blocked {
            reason: BlockReason::Offline,
            copy,
        };
    }
    if !readiness.substrate {
        return LaunchGate::Blocked {
            reason: BlockReason::SubstrateMissing,
            copy: text(copy::SUBSTRATE_MISSING),
        };
    }
    LaunchGate::Open
}

/// An episode's watch state, for next-episode selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum EpisodeWatch {
    /// No watch record.
    Unwatched,
    /// Has a progress record.
    InProgress,
    /// Recorded as watched.
    Completed,
}

/// One episode in canonical (season, episode) order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct EpisodeRow {
    /// The episode.
    pub media: MediaKey,
    /// Its watch state.
    pub watch: EpisodeWatch,
}

/// The episode a series or season Play starts.
///
/// The server's playable next-up wins. Otherwise, over `rows` in canonical
/// order: the first in-progress episode, else the first unwatched one, else
/// the first.
pub fn next_episode(
    rows: &[EpisodeRow],
    server_playable: Option<MediaKey>,
) -> Option<MediaKey> {
    server_playable
        .or_else(|| {
            rows.iter()
                .find(|row| row.watch == EpisodeWatch::InProgress)
                .map(|row| row.media)
        })
        .or_else(|| {
            rows.iter()
                .find(|row| row.watch == EpisodeWatch::Unwatched)
                .map(|row| row.media)
        })
        .or_else(|| rows.first().map(|row| row.media))
}

/// How the user asked playback to start.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum StartRequest {
    /// Resume or Play: the saved position decides.
    Saved,
    /// Start over, Play from beginning, Play again.
    FromBeginning,
    /// An explicit position in host seconds (remote From::At, a server hint).
    At {
        /// Requested position; negative or non-finite values are refused.
        seconds: f64,
    },
}

/// One Play activation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Activation {
    /// Authority the activation was made under; it becomes current.
    pub authority: Authority,
    /// What to play.
    pub media: MediaKey,
    /// How to start.
    pub start: StartRequest,
    /// Launch gate inputs.
    pub readiness: Readiness,
    /// Saved progress, if the host already has it.
    pub progress: ProgressFact,
}

/// Why a progress read failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ReadFailure {
    /// The session is no longer valid.
    Unauthorized,
    /// Any other failure; playback starts from the beginning.
    Unavailable,
}

/// A host effect's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum EffectResult {
    /// The progress read completed.
    Progress {
        /// What the read found.
        fact: ProgressFact,
    },
    /// The progress read failed.
    ProgressFailed {
        /// How.
        failure: ReadFailure,
    },
}

/// Events the play-intent controller accepts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PlayIntentEvent {
    /// The user pressed Play (or a remote asked to play). Supersedes any pending activation.
    Activate {
        /// The activation.
        request: Activation,
    },
    /// An effect finished. Dropped unless `op` is pending under the current authority (I2).
    Effect {
        /// The effect's operation.
        op: OpId,
        /// Its result.
        result: EffectResult,
    },
    /// The signed-in account, server or session changed.
    AuthorityChanged {
        /// The new authority.
        authority: Authority,
    },
    /// Back, Stop or Home before launch: abandons the pending activation.
    Back,
}

/// The server-side viewing intent for the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ServerIntent {
    /// Continue an open same-device viewing.
    Resume,
    /// Close any open viewing and start a new one.
    ReplayFromBeginning,
}

/// Where the start position came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum StartSource {
    /// The saved position.
    Saved,
    /// An explicit position.
    Explicit,
    /// Zero.
    Beginning,
}

/// A resolved launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LaunchDecision {
    /// What to play.
    pub media: MediaKey,
    /// Start position.
    pub start_ms: Ms,
    /// Server viewing intent: replay iff the user chose an explicit start-over action.
    pub intent: ServerIntent,
    /// Where `start_ms` came from.
    pub source: StartSource,
}

/// Work for the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PlayIntentEffect {
    /// Read the item's saved progress and report `EffectResult::Progress*`.
    ReadProgress {
        /// Operation to report back.
        op: OpId,
        /// Authority to read under.
        authority: Authority,
        /// Item to read.
        media: MediaKey,
    },
    /// Start playback.
    Launch {
        /// Operation identity.
        op: OpId,
        /// Authority to launch under.
        authority: Authority,
        /// The launch.
        decision: LaunchDecision,
    },
    /// The session expired during a read.
    InvalidateSession {
        /// The authority that expired.
        authority: Authority,
    },
}

/// Why playback cannot start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum UnavailableReason {
    /// The explicit start position is invalid.
    InvalidPosition,
}

/// What the host shows for the intent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PlayIntentView {
    /// Nothing pending.
    #[default]
    Idle,
    /// Reading the saved position.
    Resolving {
        /// What to show.
        copy: CopyText,
    },
    /// The launch gate refused.
    Blocked {
        /// Why.
        reason: BlockReason,
        /// What to show.
        copy: CopyText,
    },
    /// Nothing can play.
    Unavailable {
        /// Why.
        reason: UnavailableReason,
        /// What to show.
        copy: CopyText,
    },
    /// Launch handed to the host.
    Launching {
        /// The launch.
        decision: LaunchDecision,
    },
}

#[derive(Debug, Clone)]
struct Pending {
    op: OpId,
    authority: Authority,
    media: MediaKey,
    start: StartRequest,
}

/// The play-intent controller.
#[derive(Debug, Default)]
pub struct PlayIntent {
    authority: Option<Authority>,
    pending: Option<Pending>,
    view: PlayIntentView,
    next_op: u64,
    revision: u64,
}

impl PlayIntent {
    /// A controller with nothing pending.
    pub fn new() -> Self {
        Self::default()
    }

    fn mint(&mut self) -> OpId {
        self.next_op += 1;
        OpId(self.next_op)
    }

    fn decide(
        media: MediaKey,
        start: StartRequest,
        fact: &ProgressFact,
    ) -> Result<LaunchDecision, CopyText> {
        let (start_ms, intent, source) = match start {
            StartRequest::FromBeginning => {
                (0, ServerIntent::ReplayFromBeginning, StartSource::Beginning)
            }
            StartRequest::At { seconds } => (
                explicit_start(seconds)?,
                ServerIntent::Resume,
                StartSource::Explicit,
            ),
            StartRequest::Saved => match start_choice(fact) {
                StartChoice::Resume { position_ms } => {
                    (position_ms, ServerIntent::Resume, StartSource::Saved)
                }
                StartChoice::Beginning => {
                    (0, ServerIntent::Resume, StartSource::Beginning)
                }
            },
        };
        Ok(LaunchDecision {
            media,
            start_ms,
            intent,
            source,
        })
    }

    fn launch(
        &mut self,
        effects: &mut Vec<PlayIntentEffect>,
        authority: Authority,
        media: MediaKey,
        start: StartRequest,
        fact: &ProgressFact,
    ) -> PlayIntentView {
        match Self::decide(media, start, fact) {
            Ok(decision) => {
                let op = self.mint();
                effects.push(PlayIntentEffect::Launch {
                    op,
                    authority,
                    decision,
                });
                PlayIntentView::Launching { decision }
            }
            Err(copy) => PlayIntentView::Unavailable {
                reason: UnavailableReason::InvalidPosition,
                copy,
            },
        }
    }

    fn activate(
        &mut self,
        request: Activation,
        effects: &mut Vec<PlayIntentEffect>,
    ) -> PlayIntentView {
        self.authority = Some(request.authority.clone());
        self.pending = None;
        if let LaunchGate::Blocked { reason, copy } =
            launch_gate(&request.readiness)
        {
            return PlayIntentView::Blocked { reason, copy };
        }
        if request.start == StartRequest::Saved
            && request.progress == ProgressFact::Unread
        {
            let op = self.mint();
            effects.push(PlayIntentEffect::ReadProgress {
                op,
                authority: request.authority.clone(),
                media: request.media,
            });
            self.pending = Some(Pending {
                op,
                authority: request.authority,
                media: request.media,
                start: request.start,
            });
            return PlayIntentView::Resolving {
                copy: text(copy::RESOLVING),
            };
        }
        self.launch(
            effects,
            request.authority,
            request.media,
            request.start,
            &request.progress,
        )
    }
}

impl Controller for PlayIntent {
    type Event = PlayIntentEvent;
    type Effect = PlayIntentEffect;
    type View = PlayIntentView;

    fn step(
        &mut self,
        event: PlayIntentEvent,
        _now: Now,
    ) -> Step<PlayIntentView, PlayIntentEffect> {
        let mut effects = Vec::new();
        let view = match event {
            PlayIntentEvent::Activate { request } => {
                Some(self.activate(request, &mut effects))
            }
            PlayIntentEvent::Effect { op, result } => {
                let current = self.authority.clone();
                // I2: only the pending operation, under the authority it was issued for.
                match self.pending.take_if(|pending| {
                    pending.op == op
                        && current.as_ref() == Some(&pending.authority)
                }) {
                    None => None,
                    Some(pending) => Some(match result {
                        EffectResult::Progress { fact } => self.launch(
                            &mut effects,
                            pending.authority,
                            pending.media,
                            pending.start,
                            &fact,
                        ),
                        EffectResult::ProgressFailed {
                            failure: ReadFailure::Unauthorized,
                        } => {
                            effects.push(PlayIntentEffect::InvalidateSession {
                                authority: pending.authority,
                            });
                            PlayIntentView::Idle
                        }
                        EffectResult::ProgressFailed {
                            failure: ReadFailure::Unavailable,
                        } => self.launch(
                            &mut effects,
                            pending.authority,
                            pending.media,
                            pending.start,
                            &ProgressFact::Absent,
                        ),
                    }),
                }
            }
            PlayIntentEvent::AuthorityChanged { authority } => {
                if self.authority.as_ref() == Some(&authority) {
                    None
                } else {
                    self.authority = Some(authority);
                    self.pending.take().map(|_| PlayIntentView::Idle)
                }
            }
            PlayIntentEvent::Back => {
                self.pending = None;
                Some(PlayIntentView::Idle)
            }
        };
        let changed = view.filter(|view| *view != self.view);
        if let Some(view) = &changed {
            self.view = view.clone();
            self.revision += 1;
        }
        Step {
            revision: self.revision,
            view: changed,
            effects,
            wake_at_us: None,
        }
    }
}
