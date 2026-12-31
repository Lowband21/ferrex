//! Play intent: where playback starts, which episode plays next, and whether a
//! launch may proceed (user plan, Phase 0 step 5 and Phase 1).
//!
//! One rule, [`start_choice`], decides both the Resume/Play choice and the
//! start position on every host, under the server's [`ResumePolicy`] (D2, D9,
//! D16). Positions cross the boundary in whole milliseconds; hosts convert once
//! with [`ms_from_seconds`] (round half up).

use crate::core::{
    Authority, Controller, CopyText, MAX_WINDOW, Now, OpId, Step,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Milliseconds: the one position unit at the boundary.
pub type Ms = u64;

/// A movie, episode or series.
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
    /// The server kept this item pending on the selected cut. No guessed
    /// percentage or minimum remaining time can override that decision.
    #[serde(default, skip_serializing_if = "core::ops::Not::not")]
    #[cfg_attr(feature = "uniffi", uniffi(default = false))]
    pub protected_ending: bool,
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
            protected_ending: false,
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

/// The server's resume thresholds (D9), as data.
///
/// Hosts can use the policy supplied with watch state. Older servers and
/// hosts without a watch cache use [`ResumePolicy::SERVER_DEFAULT`].
/// Ratios are basis points (1/100 of a percent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ResumePolicy {
    /// At or past this share of a known duration the item counts as watched.
    pub completion_bp: u32,
    /// Resume needs at least this position.
    pub min_position_ms: Ms,
    /// With a known duration, resume needs at least this share of it.
    pub min_progress_bp: u32,
    /// With a known duration, resume needs at least this much left.
    pub min_remaining_ms: Ms,
}

impl ResumePolicy {
    /// The server's defaults: complete at 95 %; resume from 30 s, 2 % and with
    /// 60 s remaining.
    pub const SERVER_DEFAULT: Self = Self {
        completion_bp: 9_500,
        min_position_ms: 30_000,
        min_progress_bp: 200,
        min_remaining_ms: 60_000,
    };
}

impl Default for ResumePolicy {
    fn default() -> Self {
        Self::SERVER_DEFAULT
    }
}

const WHOLE_BP: u128 = 10_000;

/// `part / whole >= bp / 10_000`, exactly.
fn share_at_least(part: Ms, whole: Ms, bp: u32) -> bool {
    u128::from(part) * WHOLE_BP >= u128::from(whole) * u128::from(bp)
}

/// Whether the actual playhead is below the shared starting-progress lower bounds.
/// Completion, pending writes and remaining runtime do not describe the beginning.
pub fn at_beginning(
    position_ms: Ms,
    duration_ms: Option<Ms>,
    policy: &ResumePolicy,
) -> bool {
    position_ms < policy.min_position_ms
        || duration_ms.filter(|duration| *duration > 0).is_some_and(
            |duration| {
                !share_at_least(position_ms, duration, policy.min_progress_bp)
            },
        )
}

/// The row counts as watched: recorded so, or at or past the policy's
/// completion share or the end of a known duration (D16).
pub fn counts_as_watched(row: &ProgressRow, policy: &ResumePolicy) -> bool {
    row.completed
        || row.duration_ms.is_some_and(|duration| {
            row.position_ms >= duration
                || !row.protected_ending
                    && share_at_least(
                        row.position_ms,
                        duration,
                        policy.completion_bp,
                    )
        })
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

/// The shared resume rule (D2, D9, D16).
///
/// Respect the starting bounds and pending writes on every cut. A direct
/// completion clears that cut's bookmark. A reviewed link can still supply
/// a watched badge while a confirmed return on this cut remains pending.
/// Otherwise require an unwatched position with enough time remaining.
/// Never resume at or past the duration (D16). A normal bookmark without a
/// known duration uses the minimum position alone (D2).
pub fn start_choice(fact: &ProgressFact, policy: &ResumePolicy) -> StartChoice {
    let ProgressFact::Recorded { row } = fact else {
        return StartChoice::Beginning;
    };
    let resumable = row.position_ms > 0
        && !at_beginning(row.position_ms, row.duration_ms, policy)
        && !row.pending_mutation
        && if row.protected_ending {
            row.duration_ms
                .is_some_and(|duration| row.position_ms < duration)
        } else {
            !counts_as_watched(row, policy)
                && row.duration_ms.is_none_or(|duration| {
                    duration - row.position_ms >= policy.min_remaining_ms
                })
        };
    if resumable {
        StartChoice::Resume {
            position_ms: row.position_ms,
        }
    } else {
        StartChoice::Beginning
    }
}

/// Copy owned by this area (D5).
pub mod copy {
    /// Shown while the saved position is read.
    pub const RESOLVING: (&str, &str) =
        ("play_intent.resolving", "Checking resume position…");
    /// Shown while the next episode of a series is looked up.
    pub const RESOLVING_NEXT: (&str, &str) =
        ("play_intent.resolving_next", "Finding the next episode…");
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
    /// Nothing in the series can play.
    pub const NO_PLAYABLE_EPISODE: (&str, &str) = (
        "play_intent.unavailable.no_playable_episode",
        "This item is not available to play. Return to its details and choose another episode.",
    );
    /// Progress label key for a resumable item with a known duration.
    pub const RESUME_AT_SHARE: &str = "play_intent.progress.resume_at_share";
    /// Progress label key for a resumable item with an unknown duration.
    pub const RESUME_AT: &str = "play_intent.progress.resume_at";
    /// Progress label for an item that counts as watched.
    pub const WATCHED: (&str, &str) =
        ("play_intent.progress.watched", "Watched");
}

fn text((key, en): (&str, &str)) -> CopyText {
    CopyText::new(key, en)
}

/// The copy shown while a saved position is read (D5).
pub fn resolving_copy() -> CopyText {
    text(copy::RESOLVING)
}

/// The copy shown when nothing can play (D5).
pub fn not_playable_copy() -> CopyText {
    text(copy::NO_PLAYABLE_EPISODE)
}

/// A position as whole hours and minutes, `1h 05m` or `8m`, or as seconds,
/// `45s`, under a minute; rounded to the nearest second first.
pub fn position_label(ms: Ms) -> String {
    let seconds = (ms + 500) / 1000;
    let (hours, minutes) = (seconds / 3600, (seconds % 3600) / 60);
    if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{seconds}s")
    }
}

/// The state-dependent progress label for one item (D5): where Play resumes,
/// with the watched share when the duration is known; `Watched` when the item
/// counts as watched; nothing otherwise.
pub fn progress_label(
    fact: &ProgressFact,
    policy: &ResumePolicy,
) -> Option<CopyText> {
    let ProgressFact::Recorded { row } = fact else {
        return None;
    };
    match start_choice(fact, policy) {
        StartChoice::Resume { position_ms } => Some(match row.duration_ms {
            Some(duration)
                if row.protected_ending
                    && (duration - position_ms < policy.min_remaining_ms
                        || share_at_least(
                            position_ms,
                            duration,
                            policy.completion_bp,
                        )) =>
            {
                // Seconds matter when a scene is in the last minute. Truncate
                // the share so a pending bookmark can never read as 100%.
                let seconds = position_ms / 1_000;
                let tenths =
                    u128::from(position_ms) * 1_000 / u128::from(duration);
                CopyText::new(
                    copy::RESUME_AT_SHARE,
                    format!(
                        "Resume at {}:{:02}:{:02} • {}.{}% watched",
                        seconds / 3_600,
                        seconds / 60 % 60,
                        seconds % 60,
                        tenths / 10,
                        tenths % 10,
                    ),
                )
            }
            Some(duration) => CopyText::new(
                copy::RESUME_AT_SHARE,
                format!(
                    "Resume at {} • {}% watched",
                    position_label(position_ms),
                    (u128::from(position_ms) * 100 / u128::from(duration))
                        .min(100)
                ),
            ),
            None => CopyText::new(
                copy::RESUME_AT,
                format!("Resume at {}", position_label(position_ms)),
            ),
        }),
        StartChoice::Beginning => {
            counts_as_watched(row, policy).then(|| text(copy::WATCHED))
        }
    }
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

/// Whether a launch may proceed (D8: every host asks before any request).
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
    /// Not started, or started but not resumable under the policy.
    Unwatched,
    /// Resumable under the policy.
    InProgress,
    /// Counts as watched.
    Completed,
}

/// An episode's watch state from its progress, under the shared rule: the
/// same classification the server's series next-up uses (D7, D9). A row not
/// read yet counts as unwatched.
pub fn episode_watch(
    fact: &ProgressFact,
    policy: &ResumePolicy,
) -> EpisodeWatch {
    match (fact, start_choice(fact, policy)) {
        (_, StartChoice::Resume { .. }) => EpisodeWatch::InProgress,
        (ProgressFact::Recorded { row }, _)
            if counts_as_watched(row, policy) =>
        {
            EpisodeWatch::Completed
        }
        _ => EpisodeWatch::Unwatched,
    }
}

/// One episode in canonical (season, episode) order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct EpisodeRow {
    /// Season number. Zero is an explicitly browsable Special, never ordinary next-up.
    #[serde(default = "regular_season")]
    pub season_number: u32,
    /// Episode coordinate; hosts sort by (season, episode) before windowed scans.
    #[serde(default)]
    pub episode_number: u32,
    /// The episode.
    pub media: MediaKey,
    /// Its watch state, from [`episode_watch`] or the server's own status.
    pub watch: EpisodeWatch,
}

fn regular_season() -> u32 {
    1
}

/// A next-episode scan carried across windows of rows (I3).
///
/// A host folds its rows in canonical order, at most [`MAX_WINDOW`] per call,
/// until the scan is settled or the rows run out; [`EpisodeScan::pick`] is
/// then [`next_episode`] over all of them.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct EpisodeScan {
    /// The server's playable next-up; it wins over every row.
    pub server: Option<EpisodeRow>,
    /// The first resumable row so far.
    pub in_progress: Option<MediaKey>,
    /// The first unwatched row so far.
    pub unwatched: Option<MediaKey>,
    /// The first row.
    pub first: Option<MediaKey>,
    /// How many rows have been folded in.
    pub read: u32,
}

impl EpisodeScan {
    /// A scan that has read no rows yet.
    pub fn new(server_playable: Option<EpisodeRow>) -> Self {
        Self {
            server: server_playable,
            ..Self::default()
        }
    }

    /// No later row can change the pick.
    pub fn settled(&self) -> bool {
        self.server.is_some_and(|row| row.season_number != 0)
            || self.in_progress.is_some()
    }

    /// The episode the rows read so far pick: the server's next-up, else the
    /// first resumable row, else the first unwatched one (D7), else the first.
    pub fn pick(&self) -> Option<MediaKey> {
        self.server
            .filter(|row| row.season_number != 0)
            .map(|row| row.media)
            .or(self.in_progress)
            .or(self.unwatched)
            .or(self.first)
    }

    /// The scan with the next rows folded in. It reads at most
    /// [`MAX_WINDOW`] of them, and none once settled; `read` counts them.
    pub fn fold(mut self, rows: &[EpisodeRow]) -> Self {
        for row in rows.iter().take(MAX_WINDOW) {
            if self.settled() {
                break;
            }
            self.read = self.read.saturating_add(1);
            if row.season_number == 0 {
                continue;
            }
            self.first.get_or_insert(row.media);
            match row.watch {
                EpisodeWatch::InProgress => self.in_progress = Some(row.media),
                EpisodeWatch::Unwatched => {
                    self.unwatched.get_or_insert(row.media);
                }
                EpisodeWatch::Completed => {}
            }
        }
        self
    }
}

/// The episode a series or season Play starts.
///
/// A server UUID resolving to a known regular row wins. Unknown UUIDs fall
/// back; callers with actual server coordinates use `next_episode_with_candidate`.
/// Otherwise, over `rows` in canonical order: the first resumable episode, else the first unwatched one (D7),
/// else the first. In-process hosts pass every row; a bridged host folds
/// windows through [`EpisodeScan`].
pub fn next_episode(
    rows: &[EpisodeRow],
    server_playable: Option<MediaKey>,
) -> Option<MediaKey> {
    let candidate = server_playable
        .and_then(|media| rows.iter().find(|row| row.media == media).copied());
    next_episode_with_candidate(rows, candidate)
}

/// Coordinate-bearing server next-up, including a known regular candidate not
/// present in the local rows. Unknown UUIDs must use `next_episode` and fall back.
pub fn next_episode_with_candidate(
    rows: &[EpisodeRow],
    server: Option<EpisodeRow>,
) -> Option<MediaKey> {
    let mut scan = EpisodeScan::new(server);
    let mut ordered = rows.to_vec();
    ordered.sort_by_key(|row| (row.season_number, row.episode_number));
    for window in ordered.chunks(MAX_WINDOW) {
        if scan.settled() {
            break;
        }
        scan = scan.fold(window);
    }
    scan.pick()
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

/// One candidate episode and what the host knows of its progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct EpisodeChoice {
    /// The episode.
    pub media: MediaKey,
    /// Its saved progress, if the host has it.
    pub progress: ProgressFact,
}

/// What an activation plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PlayTarget {
    /// One movie or episode.
    Media {
        /// What to play.
        media: MediaKey,
        /// Its saved progress, if the host already has it.
        progress: ProgressFact,
    },
    /// The series' next episode: the server's next-up is read first.
    SeriesNext {
        /// The series.
        series: MediaKey,
        /// The host's own pick from [`next_episode`] over its local rows, used
        /// when the server has no playable next-up.
        fallback: Option<EpisodeChoice>,
    },
}

/// One Play activation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Activation {
    /// Authority the activation was made under; it becomes current.
    pub authority: Authority,
    /// What to play.
    pub target: PlayTarget,
    /// How to start.
    pub start: StartRequest,
    /// Launch gate inputs.
    pub readiness: Readiness,
    /// Resume thresholds (D9).
    pub policy: ResumePolicy,
}

/// Why a read failed.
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
    /// The series next-up read completed.
    NextUp {
        /// The server's playable next episode, if it named one.
        playable: Option<MediaKey>,
        /// Server candidate season. Specials never enter ordinary playback.
        #[serde(default = "regular_season")]
        season_number: u32,
        /// Server candidate episode coordinate.
        #[serde(default)]
        episode_number: u32,
    },
    /// The series next-up read failed; the host's own pick plays.
    NextUpFailed,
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

/// Where playback of `media` starts for `start`, given its progress: the one
/// start decision every host applies, with or without the controller.
pub fn decide_start(
    media: MediaKey,
    start: StartRequest,
    fact: &ProgressFact,
    policy: &ResumePolicy,
) -> Result<LaunchDecision, CopyText> {
    decide(start, fact, policy).map(|(start_ms, intent, source)| {
        LaunchDecision {
            media,
            start_ms,
            intent,
            source,
        }
    })
}

/// The start position alone, for a host that already holds its launch: see
/// [`decide_start`].
pub fn start_position(
    start: StartRequest,
    fact: &ProgressFact,
    policy: &ResumePolicy,
) -> Result<Ms, CopyText> {
    decide(start, fact, policy).map(|(start_ms, _, _)| start_ms)
}

fn decide(
    start: StartRequest,
    fact: &ProgressFact,
    policy: &ResumePolicy,
) -> Result<(Ms, ServerIntent, StartSource), CopyText> {
    Ok(match start {
        StartRequest::FromBeginning => {
            (0, ServerIntent::ReplayFromBeginning, StartSource::Beginning)
        }
        StartRequest::At { seconds } => (
            explicit_start(seconds)?,
            ServerIntent::Resume,
            StartSource::Explicit,
        ),
        StartRequest::Saved => match start_choice(fact, policy) {
            StartChoice::Resume { position_ms } => {
                (position_ms, ServerIntent::Resume, StartSource::Saved)
            }
            StartChoice::Beginning => {
                (0, ServerIntent::Resume, StartSource::Beginning)
            }
        },
    })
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
    /// Read the series' next-up and report `EffectResult::NextUp*`.
    ReadNextUp {
        /// Operation to report back.
        op: OpId,
        /// Authority to read under.
        authority: Authority,
        /// Series to read.
        series: MediaKey,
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
    /// Neither the server nor the host found an episode to play.
    NoPlayableEpisode,
}

/// What the host shows for the intent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PlayIntentView {
    /// Nothing pending.
    #[default]
    Idle,
    /// Reading the saved position or the next episode.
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

#[derive(Debug, Clone, Copy)]
enum Awaiting {
    Progress { media: MediaKey },
    NextUp { fallback: Option<EpisodeChoice> },
}

#[derive(Debug, Clone)]
struct Pending {
    op: OpId,
    authority: Authority,
    start: StartRequest,
    policy: ResumePolicy,
    awaiting: Awaiting,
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

    fn launch(
        &mut self,
        effects: &mut Vec<PlayIntentEffect>,
        authority: Authority,
        media: MediaKey,
        start: StartRequest,
        fact: &ProgressFact,
        policy: &ResumePolicy,
    ) -> PlayIntentView {
        match decide_start(media, start, fact, policy) {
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

    /// Launch `media`, reading its progress first when the start needs it.
    fn resolve(
        &mut self,
        effects: &mut Vec<PlayIntentEffect>,
        authority: Authority,
        choice: EpisodeChoice,
        start: StartRequest,
        policy: ResumePolicy,
    ) -> PlayIntentView {
        if start == StartRequest::Saved
            && choice.progress == ProgressFact::Unread
        {
            let op = self.mint();
            effects.push(PlayIntentEffect::ReadProgress {
                op,
                authority: authority.clone(),
                media: choice.media,
            });
            self.pending = Some(Pending {
                op,
                authority,
                start,
                policy,
                awaiting: Awaiting::Progress {
                    media: choice.media,
                },
            });
            return PlayIntentView::Resolving {
                copy: text(copy::RESOLVING),
            };
        }
        self.launch(
            effects,
            authority,
            choice.media,
            start,
            &choice.progress,
            &policy,
        )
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
        match request.target {
            PlayTarget::Media { media, progress } => self.resolve(
                effects,
                request.authority,
                EpisodeChoice { media, progress },
                request.start,
                request.policy,
            ),
            PlayTarget::SeriesNext { series, fallback } => {
                let op = self.mint();
                effects.push(PlayIntentEffect::ReadNextUp {
                    op,
                    authority: request.authority.clone(),
                    series,
                });
                self.pending = Some(Pending {
                    op,
                    authority: request.authority,
                    start: request.start,
                    policy: request.policy,
                    awaiting: Awaiting::NextUp { fallback },
                });
                PlayIntentView::Resolving {
                    copy: text(copy::RESOLVING_NEXT),
                }
            }
        }
    }

    /// Apply a result for the pending operation; `None` when the result does
    /// not answer what is awaited, which leaves the operation pending.
    fn complete(
        &mut self,
        pending: &Pending,
        result: EffectResult,
        effects: &mut Vec<PlayIntentEffect>,
    ) -> Option<PlayIntentView> {
        let authority = pending.authority.clone();
        let (start, policy) = (pending.start, pending.policy);
        Some(match (pending.awaiting, result) {
            (Awaiting::Progress { media }, EffectResult::Progress { fact }) => {
                self.launch(effects, authority, media, start, &fact, &policy)
            }
            (
                Awaiting::Progress { .. },
                EffectResult::ProgressFailed {
                    failure: ReadFailure::Unauthorized,
                },
            ) => {
                effects.push(PlayIntentEffect::InvalidateSession { authority });
                PlayIntentView::Idle
            }
            (
                Awaiting::Progress { media },
                EffectResult::ProgressFailed {
                    failure: ReadFailure::Unavailable,
                },
            ) => self.launch(
                effects,
                authority,
                media,
                start,
                &ProgressFact::Absent,
                &policy,
            ),
            (
                Awaiting::NextUp { fallback },
                EffectResult::NextUp {
                    playable,
                    season_number,
                    ..
                },
            ) => self.next_up(
                effects,
                authority,
                fallback,
                playable.filter(|_| season_number != 0),
                start,
                policy,
            ),
            (Awaiting::NextUp { fallback }, EffectResult::NextUpFailed) => {
                self.next_up(effects, authority, fallback, None, start, policy)
            }
            _ => return None,
        })
    }

    fn next_up(
        &mut self,
        effects: &mut Vec<PlayIntentEffect>,
        authority: Authority,
        fallback: Option<EpisodeChoice>,
        playable: Option<MediaKey>,
        start: StartRequest,
        policy: ResumePolicy,
    ) -> PlayIntentView {
        let choice = match (playable, fallback) {
            (Some(media), Some(local)) if local.media == media => local,
            (Some(media), _) => EpisodeChoice {
                media,
                progress: ProgressFact::Unread,
            },
            (None, Some(local)) => local,
            (None, None) => {
                return PlayIntentView::Unavailable {
                    reason: UnavailableReason::NoPlayableEpisode,
                    copy: not_playable_copy(),
                };
            }
        };
        self.resolve(effects, authority, choice, start, policy)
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
                // I2: only the pending operation, under the authority it was issued for.
                let current = self.pending.clone().filter(|pending| {
                    pending.op == op
                        && self.authority.as_ref() == Some(&pending.authority)
                });
                current.and_then(|pending| {
                    let saved = self.pending.take();
                    let view = self.complete(&pending, result, &mut effects);
                    if view.is_none() {
                        self.pending = saved;
                    }
                    view
                })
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

/// Canonical ordinary series play-order key. Specials and missing files have no
/// key; explicit Specials playback uses an item start, outside ordinary next-up.
/// Hosts sort these scalar keys before windowing large series across FFI.
pub fn series_episode_order_key(
    season_number: u32,
    episode_number: u32,
    playable: bool,
) -> Option<u64> {
    (playable && season_number != 0)
        .then_some((u64::from(season_number) << 32) | u64::from(episode_number))
}
