//! Detail page: the ordered actions and sections of a movie, series, season or
//! episode detail (user plan, Phase 1; D10, D11, D12, D13).
//!
//! Hosts describe what they know as [`DetailFacts`]: no rail items, titles or
//! artwork cross the boundary (I3), only kinds, counts and progress. Rust
//! orders the actions and sections, decides their [`Availability`] with Rust
//! copy (I4, D5), and names the effect each action has. The effects hand off
//! to the play-intent controller (a [`StartRequest`] for one of the page's
//! subjects) and to collection save; the host keeps the widgets, the targets'
//! identities and where watch actions sit (a menu or the top level).

use crate::core::{Availability, Controller, CopyText, Now, Step};
use crate::play_intent::{
    self, LaunchGate, ProgressFact, Readiness, ResumePolicy, StartChoice,
    StartRequest,
};
use serde::{Deserialize, Serialize};

/// What the page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum DetailKind {
    /// A movie.
    Movie,
    /// A series.
    Series,
    /// One season of a series.
    Season,
    /// One episode.
    Episode,
    /// The detail record is missing; only recovery is offered.
    Missing,
}

/// Whether the episodes' watch progress is known (D12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum EpisodeProgress {
    /// Read and usable.
    Ready,
    /// Still being read.
    Loading,
    /// The read failed or returned nothing usable.
    Unavailable {
        /// The host's explanation, shown as the status note.
        message: Option<String>,
    },
}

/// What the page can play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PlaybackFacts {
    /// Nothing on this page plays.
    NoPlayback,
    /// A movie or an episode: the page's own item.
    Item {
        /// Its saved progress.
        progress: ProgressFact,
        /// The host has a playable file for it.
        playable: bool,
    },
    /// A series or season: its next episode and its first.
    Episodes {
        /// The next episode's progress, when there is one (the server's
        /// next-up, or `play_intent::next_episode` over the host's rows).
        next: Option<ProgressFact>,
        /// The next episode is the first one.
        next_is_first: bool,
        /// A first playable episode exists, for Start over and Play again.
        has_first: bool,
        /// The server's next-up says the next episode resumes, though the
        /// host has no position for it yet; the start reads it at launch.
        server_resume: bool,
        /// Every episode counts as watched.
        completed: bool,
        /// Whether the episodes' progress is known yet.
        progress: EpisodeProgress,
    },
}

/// What the host knows about the page's watch state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum WatchKnowledge {
    /// Being read.
    Loading,
    /// The read failed or found no record.
    Unavailable,
    /// A season or series with a usable resolved count.
    Partial {
        /// Episodes already marked watched.
        watched: u32,
        /// Episodes included in the count for this account.
        total: u32,
        /// Episodes with a saved position and no completion.
        in_progress: u32,
    },
    /// Read.
    Known {
        /// The page's item counts as watched.
        watched: bool,
        /// The server holds progress that Clear progress would remove.
        server_progress: bool,
    },
}

/// The page's watch actions, as the host can carry them out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct WatchFacts {
    /// What the host knows.
    pub knowledge: WatchKnowledge,
    /// A watch write is in flight.
    pub pending: bool,
    /// The server accepts Mark watched and Mark unwatched here.
    pub manual: bool,
    /// The host can clear saved progress.
    pub clear: bool,
    /// The server supports Undo and the last write can be undone.
    pub undo: bool,
    /// The last write failed and can be retried.
    pub failed_write: bool,
}

/// Save to collection, when the page's title can be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SaveFacts {
    /// The host disables Save while network actions are off.
    pub network_gated: bool,
}

/// Recovery a host can carry out from a detail page.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum RecoveryKind {
    /// Leave the page.
    Back,
    /// Retry the cache sync, or the details on a missing page.
    RetryCache,
    /// Clear the page's library cache.
    ClearSelectedCache,
    /// Clear every cache.
    ClearAllCache,
    /// Pick another server.
    ChangeServer,
    /// Reset the connection.
    ResetConnection,
    /// Open diagnostics.
    Diagnostics,
    /// Go Home.
    Home,
}

/// A content section the host can render.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SectionKind {
    /// Synopsis.
    Overview,
    /// Release, genre and production facts.
    Facts,
    /// File and stream details.
    Technical,
    /// A series' seasons.
    Seasons,
    /// A series' or season's episodes.
    Episodes,
    /// The other episodes of an episode's season.
    SiblingEpisodes,
    /// Cast.
    Cast,
    /// Guest cast.
    GuestCast,
    /// Crew.
    Crew,
    /// Recommended titles.
    Recommendations,
    /// Similar titles.
    Similar,
}

/// What a section holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SectionState {
    /// Items to show; the host keeps them and renders a window (I3).
    Available {
        /// How many.
        count: u32,
    },
    /// Read, and empty.
    Empty,
    /// Could not be read.
    Unavailable,
}

/// One section the host has content for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SectionFact {
    /// Which section.
    pub kind: SectionKind,
    /// What it holds.
    pub state: SectionState,
}

/// Everything the page needs, from the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DetailFacts {
    /// What the page shows.
    pub kind: DetailKind,
    /// What it can play.
    pub playback: PlaybackFacts,
    /// Its watch state, when the host offers watch actions here.
    pub watch: Option<WatchFacts>,
    /// Save to collection, when the title can be saved.
    pub save: Option<SaveFacts>,
    /// Launch gate inputs (D8), also used for network-gated actions.
    pub readiness: Readiness,
    /// Resume thresholds (D9).
    pub policy: ResumePolicy,
    /// Reserved for compatibility with earlier hosts. Playback uses the host’s single player.
    pub mpv: bool,
    /// The recovery the host can carry out, in any order.
    pub recovery: Vec<RecoveryKind>,
    /// The sections the host has content for, in any order.
    pub sections: Vec<SectionFact>,
}

/// Which of the page's subjects a playback action plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum PlaySubject {
    /// The page's movie or episode.
    Item,
    /// The series' or season's next episode.
    Next,
    /// The series' or season's first episode.
    First,
}

/// A watch command; the host targets its own watch record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum WatchCommand {
    /// Mark watched.
    MarkWatched,
    /// Mark unwatched.
    MarkUnwatched,
    /// Clear saved progress.
    ClearProgress,
    /// Undo the last watch write.
    Undo,
    /// Read the watch state again.
    Reload,
    /// Retry the failed watch write.
    RetryWrite,
}

/// What an action does; the host carries it out.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum DetailEffect {
    /// Hand this start to the play-intent controller.
    Play {
        /// What plays.
        subject: PlaySubject,
        /// How it starts.
        start: StartRequest,
        /// Reserved for existing bindings. Always false.
        mpv: bool,
    },
    /// Open collection save for the page's title.
    OpenSave,
    /// Carry out a watch command.
    Watch {
        /// Which.
        command: WatchCommand,
    },
    /// Carry out a recovery.
    Recover {
        /// Which.
        kind: RecoveryKind,
    },
}

/// An action's identity on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum DetailActionKind {
    /// Resume at the saved position.
    Resume,
    /// Start the resumable subject over.
    StartOver,
    /// Play.
    Play,
    /// Play a watched subject again from the beginning.
    PlayAgain,
    /// Play the next episode.
    PlayNext,
    /// Play from the beginning while progress is unavailable (D12).
    PlayFromBeginning,
    /// Retained for existing bindings. No longer offered.
    PlayInMpv,
    /// Save to collection.
    SaveToCollection,
    /// Mark watched.
    MarkWatched,
    /// Mark unwatched.
    MarkUnwatched,
    /// Clear saved progress.
    ClearProgress,
    /// Undo the last watch write.
    UndoWatch,
    /// Read the watch state again.
    RetryWatch,
    /// Retry the failed watch write.
    RetryWatchWrite,
    /// A recovery action.
    Recovery {
        /// Which.
        kind: RecoveryKind,
    },
}

/// How prominent an action is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ActionRole {
    /// The page's main action.
    Primary,
    /// A secondary action.
    Secondary,
    /// A retry.
    Retry,
    /// A cache action.
    Cache,
    /// A destructive reset.
    Destructive,
    /// Diagnostics.
    Diagnostics,
    /// Leaving the page.
    Back,
}

/// Which family an action belongs to; hosts place each family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ActionGroup {
    /// Playback.
    Playback,
    /// Save to collection.
    Save,
    /// Watch state.
    Watch,
    /// Recovery.
    Recovery,
}

/// One action, in Rust order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DetailAction {
    /// Identity.
    pub kind: DetailActionKind,
    /// Label (D5).
    pub label: CopyText,
    /// Prominence.
    pub role: ActionRole,
    /// Family.
    pub group: ActionGroup,
    /// Whether it can be taken, and why not (I4).
    pub availability: Availability,
    /// What it does when taken.
    pub effect: DetailEffect,
}

/// How a rail's items respond to activation (D13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum RailActivation {
    /// Not activatable.
    Inert,
    /// Opens the item's detail.
    OpenDetail,
}

/// One section, in Rust order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DetailSection {
    /// Which.
    pub kind: SectionKind,
    /// What it holds.
    pub state: SectionState,
    /// How its items respond.
    pub activation: RailActivation,
}

/// How the page's own movie or episode stands by the shared rule, for a host's
/// watch summary (D5, D9, D16): the same classification the actions follow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ItemNote {
    /// Resumable, counted as watched, or neither.
    pub watch: play_intent::EpisodeWatch,
    /// What to show.
    pub copy: CopyText,
}

/// What the host renders.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DetailPageView {
    /// Playback, save and watch actions, in order.
    pub actions: Vec<DetailAction>,
    /// Recovery actions, in order.
    pub recovery: Vec<DetailAction>,
    /// The playback subject's status note (D12, D5).
    pub status: Option<CopyText>,
    /// The page item's recorded progress, summarized (D5); `None` without a
    /// recorded row.
    pub item_note: Option<ItemNote>,
    /// Sections, in order.
    pub sections: Vec<DetailSection>,
}

impl DetailPageView {
    /// The action of `kind`, among actions and recovery.
    pub fn action(&self, kind: DetailActionKind) -> Option<&DetailAction> {
        self.actions
            .iter()
            .chain(&self.recovery)
            .find(|action| action.kind == kind)
    }
}

/// Copy owned by this area (D5): stable keys and English text.
pub mod copy {
    /// Resume label key; the text names the position.
    pub const RESUME: &str = "detail.action.resume";
    /// Resume where the server's next-up says, before its position is read.
    pub const RESUME_NEXT: (&str, &str) =
        ("detail.action.resume_next", "Resume");
    /// Start over.
    pub const START_OVER: (&str, &str) =
        ("detail.action.start_over", "Start over");
    /// Play a series again from its first episode.
    pub const START_SERIES_OVER: (&str, &str) =
        ("detail.action.start_series_over", "Start series over");
    /// Play a season again from its first episode.
    pub const START_SEASON_OVER: (&str, &str) =
        ("detail.action.start_season_over", "Start season over");
    /// Play.
    pub const PLAY: (&str, &str) = ("detail.action.play", "Play");
    /// Play again.
    pub const PLAY_AGAIN: (&str, &str) =
        ("detail.action.play_again", "Play again");
    /// Play next.
    pub const PLAY_NEXT: (&str, &str) =
        ("detail.action.play_next", "Play next");
    /// Play from beginning (D12).
    pub const PLAY_FROM_BEGINNING: (&str, &str) =
        ("detail.action.play_from_beginning", "Play from beginning");
    /// While season progress is read (D12).
    pub const CHECKING_PROGRESS: (&str, &str) = (
        "detail.action.checking_progress",
        "Checking watch progress…",
    );
    /// Why Play waits for season progress (D12).
    pub const PROGRESS_UNCONFIRMED: (&str, &str) = (
        "detail.reason.progress_unconfirmed",
        "Season progress has not been confirmed yet.",
    );
    /// Save to collection.
    pub const SAVE: (&str, &str) = ("detail.action.save", "Save to collection");
    /// Why Save is off.
    pub const SAVE_OFFLINE: (&str, &str) = (
        "detail.reason.save_offline",
        "Reconnect before saving to a collection.",
    );
    /// Mark watched.
    pub const MARK_WATCHED: (&str, &str) =
        ("detail.action.mark_watched", "Mark watched");
    /// Mark unwatched.
    pub const MARK_UNWATCHED: (&str, &str) =
        ("detail.action.mark_unwatched", "Mark unwatched");
    /// A watch write is in flight.
    pub const UPDATING: (&str, &str) = ("detail.action.updating", "Updating…");
    /// Clear progress.
    pub const CLEAR_PROGRESS: (&str, &str) =
        ("detail.action.clear_progress", "Clear progress");
    /// Undo the last watch write.
    pub const UNDO_WATCH: (&str, &str) =
        ("detail.action.undo_watch", "Undo last watch action");
    /// Read the watch state again.
    pub const RETRY_WATCH: (&str, &str) =
        ("detail.action.retry_watch", "Retry watch state");
    /// Retry the failed watch write.
    pub const RETRY_WATCH_WRITE: (&str, &str) =
        ("detail.action.retry_watch_write", "Retry watch action");
    /// Why watch writes are off.
    pub const WATCH_OFFLINE: (&str, &str) = (
        "detail.reason.watch_offline",
        "Reconnect before updating watch state.",
    );
    /// Why a retry read is off.
    pub const RETRY_OFFLINE: (&str, &str) = (
        "detail.reason.retry_offline",
        "Reconnect before retrying watch state.",
    );
    /// Why watch writes wait.
    pub const WATCH_PENDING: (&str, &str) = (
        "detail.reason.watch_pending",
        "Watch-state update is already in progress.",
    );
    /// Why the watched toggle waits.
    pub const WATCH_LOADING: (&str, &str) = (
        "detail.reason.watch_loading",
        "Checking whether this was watched.",
    );
    /// Nothing to play: a movie.
    pub const UNPLAYABLE_MOVIE: (&str, &str) = (
        "detail.reason.unplayable_movie",
        "Playback is unavailable because this movie does not have a playable file in the cache.",
    );
    /// Nothing to play: a series.
    pub const UNPLAYABLE_SERIES: (&str, &str) = (
        "detail.reason.unplayable_series",
        "Playback is unavailable because this series cache has no playable episode file.",
    );
    /// Nothing to play: a season.
    pub const UNPLAYABLE_SEASON: (&str, &str) = (
        "detail.reason.unplayable_season",
        "Playback is unavailable because this season cache has no playable episode file.",
    );
    /// Nothing to play: an episode.
    pub const UNPLAYABLE_EPISODE: (&str, &str) = (
        "detail.reason.unplayable_episode",
        "Playback is unavailable because this episode does not have a playable file in the cache.",
    );
    /// Status: the subject counts as watched.
    pub const STATUS_WATCHED: (&str, &str) =
        ("detail.status.watched", "Watched");
    /// Status: no saved position.
    pub const STATUS_NO_POSITION: (&str, &str) =
        ("detail.status.no_position", "No saved position");
    /// Status: a saved position exists but is not usable, or progress
    /// could not be read.
    pub const STATUS_POSITION_UNAVAILABLE: (&str, &str) = (
        "detail.status.position_unavailable",
        "Saved position unavailable",
    );
    /// Item note key for a resumable item; the text names the position.
    pub const NOTE_IN_PROGRESS: &str = "detail.note.in_progress";
    /// Item note for an item that counts as watched.
    pub const NOTE_WATCHED: (&str, &str) = (
        "detail.note.watched",
        "Completed. Start over or mark unwatched if this state is wrong.",
    );
    /// Item note for an item Play starts from the beginning.
    pub const NOTE_UNWATCHED: (&str, &str) = (
        "detail.note.unwatched",
        "Unwatched. Play starts from the beginning.",
    );
    /// Item note while a watch write is pending (D11).
    pub const NOTE_UPDATING: (&str, &str) =
        ("detail.note.updating", "Updating…");
    /// Back.
    pub const BACK: (&str, &str) = ("detail.recovery.back", "Back");
    /// Home.
    pub const HOME: (&str, &str) = ("detail.recovery.home", "Home");
    /// Retry the cache sync.
    pub const RETRY_CACHE: (&str, &str) =
        ("detail.recovery.retry_cache", "Retry cache sync");
    /// Retry the details of a missing page.
    pub const RETRY_DETAILS: (&str, &str) =
        ("detail.recovery.retry_details", "Retry details");
    /// Clear the selected library cache.
    pub const CLEAR_SELECTED_CACHE: (&str, &str) = (
        "detail.recovery.clear_selected_cache",
        "Clear selected cache",
    );
    /// Clear every cache.
    pub const CLEAR_ALL_CACHE: (&str, &str) =
        ("detail.recovery.clear_all_cache", "Clear all cache");
    /// Change server.
    pub const CHANGE_SERVER: (&str, &str) =
        ("detail.recovery.change_server", "Change server");
    /// Reset connection.
    pub const RESET_CONNECTION: (&str, &str) =
        ("detail.recovery.reset_connection", "Reset connection");
    /// Diagnostics.
    pub const DIAGNOSTICS: (&str, &str) = (
        "detail.recovery.diagnostics",
        "Diagnostics / Export diagnostics",
    );
}

fn text((key, en): (&str, &str)) -> CopyText {
    CopyText::new(key, en)
}

/// A position as a clock, `12:34` or `1:02:03`, truncated to whole seconds.
pub fn clock_label(ms: play_intent::Ms) -> String {
    let seconds = ms / 1000;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

/// The Resume label for a position (D10): `Resume · 12:34`.
pub fn resume_label(position_ms: play_intent::Ms) -> CopyText {
    CopyText::new(
        copy::RESUME,
        format!("Resume · {}", clock_label(position_ms)),
    )
}

/// The status note for a playback subject's progress (D5).
pub fn progress_status(
    fact: &ProgressFact,
    policy: &ResumePolicy,
) -> Option<CopyText> {
    match fact {
        ProgressFact::Unread => Some(text(copy::STATUS_POSITION_UNAVAILABLE)),
        ProgressFact::Absent => Some(text(copy::STATUS_NO_POSITION)),
        ProgressFact::Recorded { row } => {
            match play_intent::start_choice(fact, policy) {
                StartChoice::Resume { .. } => None,
                StartChoice::Beginning
                    if play_intent::counts_as_watched(row, policy) =>
                {
                    Some(text(copy::STATUS_WATCHED))
                }
                StartChoice::Beginning => {
                    Some(text(copy::STATUS_POSITION_UNAVAILABLE))
                }
            }
        }
    }
}

/// A position as minutes and seconds, `8:05` or `100:00`, truncated to whole
/// seconds.
fn minutes_label(ms: play_intent::Ms) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The page item's progress summarized under the shared rule (D5, D9, D16):
/// resumable exactly when Resume is offered, watched exactly when Play again
/// is, and otherwise a start from the beginning.
///
/// While a watch write is pending (`pending`, or the row's own pending
/// mutation) the note reads "Updating…" (D11), and `watch` keeps the recorded
/// row's classification, so the host's tone does not change before the write
/// settles.
pub fn item_note(
    fact: &ProgressFact,
    policy: &ResumePolicy,
    pending: bool,
) -> Option<ItemNote> {
    let ProgressFact::Recorded { row } = fact else {
        return None;
    };
    if pending || row.pending_mutation {
        let recorded = ProgressFact::Recorded {
            row: play_intent::ProgressRow {
                pending_mutation: false,
                ..*row
            },
        };
        let note = item_note(&recorded, policy, false)?;
        return Some(ItemNote {
            watch: note.watch,
            copy: text(copy::NOTE_UPDATING),
        });
    }
    Some(match play_intent::start_choice(fact, policy) {
        StartChoice::Resume { position_ms } => ItemNote {
            watch: play_intent::EpisodeWatch::InProgress,
            copy: CopyText::new(
                copy::NOTE_IN_PROGRESS,
                match row.duration_ms {
                    Some(duration) => format!(
                        "Resume from {} ({}% watched) or start over.",
                        minutes_label(position_ms),
                        (u128::from(position_ms) * 100 / u128::from(duration))
                            .min(100)
                    ),
                    None => format!(
                        "Resume from {} or start over.",
                        minutes_label(position_ms)
                    ),
                },
            ),
        },
        StartChoice::Beginning
            if play_intent::counts_as_watched(row, policy) =>
        {
            ItemNote {
                watch: play_intent::EpisodeWatch::Completed,
                copy: text(copy::NOTE_WATCHED),
            }
        }
        StartChoice::Beginning => ItemNote {
            watch: play_intent::EpisodeWatch::Unwatched,
            copy: text(copy::NOTE_UNWATCHED),
        },
    })
}

/// Resume starts exactly where its label says.
fn at(position_ms: play_intent::Ms) -> StartRequest {
    StartRequest::At {
        seconds: play_intent::seconds_from_ms(position_ms),
    }
}

fn unplayable(kind: DetailKind) -> CopyText {
    text(match kind {
        DetailKind::Movie | DetailKind::Missing => copy::UNPLAYABLE_MOVIE,
        DetailKind::Series => copy::UNPLAYABLE_SERIES,
        DetailKind::Season => copy::UNPLAYABLE_SEASON,
        DetailKind::Episode => copy::UNPLAYABLE_EPISODE,
    })
}

fn playback(
    kind: DetailActionKind,
    label: CopyText,
    role: ActionRole,
    subject: PlaySubject,
    start: StartRequest,
) -> DetailAction {
    DetailAction {
        kind,
        label,
        role,
        group: ActionGroup::Playback,
        availability: Availability::Enabled,
        effect: DetailEffect::Play {
            subject,
            start,
            mpv: false,
        },
    }
}

fn disabled(mut action: DetailAction, reason: CopyText) -> DetailAction {
    action.availability = Availability::Disabled { reason };
    action
}

/// The playback actions and the status note (D10, D12).
fn playback_actions(
    facts: &DetailFacts,
) -> (Vec<DetailAction>, Option<CopyText>) {
    use DetailActionKind as K;
    use PlaySubject as S;
    use StartRequest as R;
    let policy = &facts.policy;
    let primary = ActionRole::Primary;
    let secondary = ActionRole::Secondary;
    // Episodes' Start over goes back to the first of them; it says so, since
    // the Resume beside it names another.
    let start_over = match facts.kind {
        DetailKind::Season => copy::START_SEASON_OVER,
        _ => copy::START_SERIES_OVER,
    };
    let (mut actions, status) = match &facts.playback {
        PlaybackFacts::NoPlayback => return (Vec::new(), None),
        PlaybackFacts::Item {
            playable: false, ..
        } => (
            vec![disabled(
                playback(K::Play, text(copy::PLAY), primary, S::Item, R::Saved),
                unplayable(facts.kind),
            )],
            None,
        ),
        PlaybackFacts::Item { progress, .. } => {
            let status = progress_status(progress, policy);
            let actions =
                match (progress, play_intent::start_choice(progress, policy)) {
                    (_, StartChoice::Resume { position_ms }) => vec![
                        playback(
                            K::Resume,
                            resume_label(position_ms),
                            primary,
                            S::Item,
                            at(position_ms),
                        ),
                        playback(
                            K::StartOver,
                            text(copy::START_OVER),
                            secondary,
                            S::Item,
                            R::FromBeginning,
                        ),
                    ],
                    (ProgressFact::Recorded { row }, _)
                        if play_intent::counts_as_watched(row, policy) =>
                    {
                        vec![playback(
                            K::PlayAgain,
                            text(copy::PLAY_AGAIN),
                            primary,
                            S::Item,
                            R::FromBeginning,
                        )]
                    }
                    _ => vec![playback(
                        K::Play,
                        text(copy::PLAY),
                        primary,
                        S::Item,
                        R::Saved,
                    )],
                };
            (actions, status)
        }
        PlaybackFacts::Episodes {
            next: None,
            has_first: false,
            ..
        } => (
            vec![disabled(
                playback(K::Play, text(copy::PLAY), primary, S::Next, R::Saved),
                unplayable(facts.kind),
            )],
            None,
        ),
        PlaybackFacts::Episodes {
            progress: EpisodeProgress::Loading,
            ..
        } => (
            vec![disabled(
                playback(
                    K::Play,
                    text(copy::CHECKING_PROGRESS),
                    primary,
                    S::Next,
                    R::Saved,
                ),
                text(copy::PROGRESS_UNCONFIRMED),
            )],
            None,
        ),
        PlaybackFacts::Episodes {
            progress: EpisodeProgress::Unavailable { message },
            has_first,
            ..
        } => {
            let subject = if *has_first { S::First } else { S::Next };
            let note = match message.as_deref().map(str::trim) {
                Some(message) if !message.is_empty() => {
                    CopyText::new(copy::STATUS_POSITION_UNAVAILABLE.0, message)
                }
                _ => text(copy::STATUS_POSITION_UNAVAILABLE),
            };
            (
                vec![playback(
                    K::PlayFromBeginning,
                    text(copy::PLAY_FROM_BEGINNING),
                    primary,
                    subject,
                    R::FromBeginning,
                )],
                Some(note),
            )
        }
        PlaybackFacts::Episodes {
            next,
            next_is_first,
            has_first,
            server_resume,
            completed,
            progress: EpisodeProgress::Ready,
        } => {
            let resume =
                next.as_ref()
                    .and_then(|fact| {
                        match play_intent::start_choice(fact, policy) {
                            StartChoice::Resume { position_ms } => {
                                Some(position_ms)
                            }
                            StartChoice::Beginning => None,
                        }
                    });
            let status =
                next.as_ref().and_then(|fact| progress_status(fact, policy));
            // A server resume without a local position resumes at launch.
            let server_resume = *server_resume
                && resume.is_none()
                && next.is_some_and(|fact| fact == ProgressFact::Unread);
            let actions = match (resume, next) {
                (None, Some(_)) if server_resume => {
                    let mut actions = vec![playback(
                        K::Resume,
                        text(copy::RESUME_NEXT),
                        primary,
                        S::Next,
                        R::Saved,
                    )];
                    if *has_first {
                        actions.push(playback(
                            K::StartOver,
                            text(start_over),
                            secondary,
                            S::First,
                            R::FromBeginning,
                        ));
                    }
                    actions
                }
                (Some(position_ms), _) => {
                    let mut actions = vec![playback(
                        K::Resume,
                        resume_label(position_ms),
                        primary,
                        S::Next,
                        at(position_ms),
                    )];
                    if *has_first {
                        actions.push(playback(
                            K::StartOver,
                            text(start_over),
                            secondary,
                            S::First,
                            R::FromBeginning,
                        ));
                    }
                    actions
                }
                _ if *completed && *has_first => vec![playback(
                    K::PlayAgain,
                    text(copy::PLAY_AGAIN),
                    primary,
                    S::First,
                    R::FromBeginning,
                )],
                (None, Some(_)) if !next_is_first => vec![playback(
                    K::PlayNext,
                    text(copy::PLAY_NEXT),
                    primary,
                    S::Next,
                    R::Saved,
                )],
                (None, Some(_)) => vec![playback(
                    K::Play,
                    text(copy::PLAY),
                    primary,
                    S::Next,
                    R::Saved,
                )],
                (None, None) => vec![playback(
                    K::Play,
                    text(copy::PLAY),
                    primary,
                    S::First,
                    R::Saved,
                )],
            };
            (actions, status)
        }
    };
    // D8: every start passes the launch gate.
    if let LaunchGate::Blocked { copy, .. } =
        play_intent::launch_gate(&facts.readiness)
    {
        for action in &mut actions {
            if action.availability == Availability::Enabled {
                action.availability = Availability::Disabled {
                    reason: copy.clone(),
                };
            }
        }
    }
    (actions, status)
}

fn network_reason(readiness: &Readiness, fallback: (&str, &str)) -> CopyText {
    let mut reason = text(fallback);
    if let Some(message) = readiness
        .network_message
        .as_deref()
        .filter(|message| !message.trim().is_empty())
    {
        reason.en = message.to_owned();
    }
    reason
}

fn watch_action(
    kind: DetailActionKind,
    label: CopyText,
    role: ActionRole,
    command: WatchCommand,
) -> DetailAction {
    DetailAction {
        kind,
        label,
        role,
        group: ActionGroup::Watch,
        availability: Availability::Enabled,
        effect: DetailEffect::Watch { command },
    }
}

/// The watch actions (D11): the union of both hosts, each with Availability.
fn watch_actions(facts: &DetailFacts) -> Vec<DetailAction> {
    use DetailActionKind as K;
    let Some(watch) = facts.watch else {
        return Vec::new();
    };
    let online = facts.readiness.network_actions;
    // Writes wait for the network, for any write in flight, and for the record
    // that says which way the toggle goes; the toggle holds its place meanwhile.
    let write_gate = if !online {
        Some(network_reason(&facts.readiness, copy::WATCH_OFFLINE))
    } else if watch.pending {
        Some(text(copy::WATCH_PENDING))
    } else if watch.knowledge == WatchKnowledge::Loading {
        Some(text(copy::WATCH_LOADING))
    } else {
        None
    };
    let gated = |action: DetailAction| match &write_gate {
        Some(reason) => disabled(action, reason.clone()),
        None => action,
    };
    let mut actions = Vec::new();
    if watch.knowledge == WatchKnowledge::Unavailable {
        let retry = watch_action(
            K::RetryWatch,
            text(copy::RETRY_WATCH),
            ActionRole::Retry,
            WatchCommand::Reload,
        );
        actions.push(if online {
            retry
        } else {
            disabled(
                retry,
                network_reason(&facts.readiness, copy::RETRY_OFFLINE),
            )
        });
    }
    if watch.failed_write && !watch.pending {
        let retry = watch_action(
            K::RetryWatchWrite,
            text(copy::RETRY_WATCH_WRITE),
            ActionRole::Retry,
            WatchCommand::RetryWrite,
        );
        actions.push(if online {
            retry
        } else {
            disabled(
                retry,
                network_reason(&facts.readiness, copy::WATCH_OFFLINE),
            )
        });
    }
    if watch.clear
        && let WatchKnowledge::Known {
            server_progress: true,
            ..
        } = watch.knowledge
    {
        actions.push(gated(watch_action(
            K::ClearProgress,
            text(copy::CLEAR_PROGRESS),
            ActionRole::Cache,
            WatchCommand::ClearProgress,
        )));
    }
    if watch.manual {
        let (can_watched, can_unwatched) = match watch.knowledge {
            WatchKnowledge::Partial {
                watched,
                total,
                in_progress,
            } => (
                watched < total,
                watched > 0
                    || in_progress > 0
                    // Aggregate Resume counts exclude short saved positions.
                    // The confirmed bulk preview decides whether clearing this
                    // scope changes anything; it does not change Resume policy.
                    || total > 0
                        && matches!(facts.kind, DetailKind::Series | DetailKind::Season),
            ),
            WatchKnowledge::Known { watched, .. } => (!watched, watched),
            _ => (true, false),
        };
        let scope = match facts.kind {
            DetailKind::Series => {
                Some(crate::watch_actions::WatchScopeKind::Series)
            }
            DetailKind::Season => {
                Some(crate::watch_actions::WatchScopeKind::Season)
            }
            _ => None,
        };
        for (offered, watched) in [(can_watched, true), (can_unwatched, false)]
        {
            if !offered {
                continue;
            }
            let mut label = text(if watch.pending {
                copy::UPDATING
            } else if watched {
                copy::MARK_WATCHED
            } else {
                copy::MARK_UNWATCHED
            });
            if !watch.pending
                && let Some(scope) = scope
            {
                label.en = crate::watch_actions::action_label(scope, watched);
            }
            actions.push(gated(watch_action(
                if watched {
                    K::MarkWatched
                } else {
                    K::MarkUnwatched
                },
                label,
                ActionRole::Secondary,
                if watched {
                    WatchCommand::MarkWatched
                } else {
                    WatchCommand::MarkUnwatched
                },
            )));
        }
    }
    if watch.undo {
        actions.push(gated(watch_action(
            K::UndoWatch,
            text(copy::UNDO_WATCH),
            ActionRole::Secondary,
            WatchCommand::Undo,
        )));
    }
    actions
}

fn save_action(facts: &DetailFacts) -> Option<DetailAction> {
    let save = facts.save?;
    let action = DetailAction {
        kind: DetailActionKind::SaveToCollection,
        label: text(copy::SAVE),
        role: ActionRole::Secondary,
        group: ActionGroup::Save,
        availability: Availability::Enabled,
        effect: DetailEffect::OpenSave,
    };
    Some(if save.network_gated && !facts.readiness.network_actions {
        disabled(action, network_reason(&facts.readiness, copy::SAVE_OFFLINE))
    } else {
        action
    })
}

fn recovery_actions(facts: &DetailFacts) -> Vec<DetailAction> {
    let mut kinds = facts.recovery.clone();
    kinds.sort();
    kinds.dedup();
    kinds
        .into_iter()
        .map(|kind| {
            let (label, role) = match kind {
                RecoveryKind::Back => (copy::BACK, ActionRole::Back),
                RecoveryKind::Home => (copy::HOME, ActionRole::Back),
                RecoveryKind::RetryCache
                    if facts.kind == DetailKind::Missing =>
                {
                    (copy::RETRY_DETAILS, ActionRole::Retry)
                }
                RecoveryKind::RetryCache => {
                    (copy::RETRY_CACHE, ActionRole::Retry)
                }
                RecoveryKind::ClearSelectedCache => {
                    (copy::CLEAR_SELECTED_CACHE, ActionRole::Cache)
                }
                RecoveryKind::ClearAllCache => {
                    (copy::CLEAR_ALL_CACHE, ActionRole::Destructive)
                }
                RecoveryKind::ChangeServer => {
                    (copy::CHANGE_SERVER, ActionRole::Secondary)
                }
                RecoveryKind::ResetConnection => {
                    (copy::RESET_CONNECTION, ActionRole::Destructive)
                }
                RecoveryKind::Diagnostics => {
                    (copy::DIAGNOSTICS, ActionRole::Diagnostics)
                }
            };
            DetailAction {
                kind: DetailActionKind::Recovery { kind },
                label: text(label),
                role,
                group: ActionGroup::Recovery,
                availability: Availability::Enabled,
                effect: DetailEffect::Recover { kind },
            }
        })
        .filter(|action| {
            // A missing page offers only Back, Home and Retry details.
            facts.kind != DetailKind::Missing
                || matches!(
                    action.effect,
                    DetailEffect::Recover {
                        kind: RecoveryKind::Back
                            | RecoveryKind::Home
                            | RecoveryKind::RetryCache
                    }
                )
        })
        .collect()
}

/// D13: relationship rails open the item's detail on every host.
pub fn rail_activation(kind: SectionKind) -> RailActivation {
    match kind {
        SectionKind::Seasons
        | SectionKind::Episodes
        | SectionKind::SiblingEpisodes => RailActivation::OpenDetail,
        _ => RailActivation::Inert,
    }
}

fn sections(facts: &DetailFacts) -> Vec<DetailSection> {
    if facts.kind == DetailKind::Missing {
        return Vec::new();
    }
    let mut facts = facts.sections.clone();
    facts.sort_by_key(|section| section.kind);
    facts.dedup_by_key(|section| section.kind);
    facts
        .into_iter()
        .map(|section| DetailSection {
            kind: section.kind,
            state: section.state,
            activation: rail_activation(section.kind),
        })
        .collect()
}

/// Recovery actions alone, in Rust order with Rust labels, for a host
/// surface that adds recovery outside a page projection.
pub fn recovery(
    kind: DetailKind,
    kinds: Vec<RecoveryKind>,
) -> Vec<DetailAction> {
    recovery_actions(&DetailFacts {
        kind,
        playback: PlaybackFacts::NoPlayback,
        watch: None,
        save: None,
        readiness: Readiness {
            network_actions: true,
            network_message: None,
            substrate: true,
        },
        policy: ResumePolicy::SERVER_DEFAULT,
        mpv: false,
        recovery: kinds,
        sections: Vec::new(),
    })
}

/// The page for `facts`: the one projection every host renders.
pub fn project(facts: &DetailFacts) -> DetailPageView {
    let (mut actions, status) = if facts.kind == DetailKind::Missing {
        (Vec::new(), None)
    } else {
        playback_actions(facts)
    };
    actions.extend(save_action(facts));
    let watch = watch_actions(facts);
    // D12: an unavailable season read offers Retry watch state once.
    if matches!(
        facts.playback,
        PlaybackFacts::Episodes {
            progress: EpisodeProgress::Unavailable { .. },
            ..
        }
    ) && !watch
        .iter()
        .any(|action| action.kind == DetailActionKind::RetryWatch)
    {
        let retry = watch_action(
            DetailActionKind::RetryWatch,
            text(copy::RETRY_WATCH),
            ActionRole::Retry,
            WatchCommand::Reload,
        );
        actions.push(if facts.readiness.network_actions {
            retry
        } else {
            disabled(
                retry,
                network_reason(&facts.readiness, copy::RETRY_OFFLINE),
            )
        });
    }
    actions.extend(watch);
    let item_note = match &facts.playback {
        PlaybackFacts::Item { progress, .. } => item_note(
            progress,
            &facts.policy,
            facts.watch.is_some_and(|watch| watch.pending),
        ),
        _ => None,
    };
    DetailPageView {
        actions,
        recovery: recovery_actions(facts),
        status,
        item_note,
        sections: sections(facts),
    }
}

/// Events the detail page accepts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum DetailPageEvent {
    /// What the host knows changed: a new page, progress, watch or network.
    Show {
        /// The facts.
        facts: DetailFacts,
    },
    /// The user took an action shown in the view at `revision`.
    Activate {
        /// The view revision the action was shown in.
        revision: u64,
        /// The action.
        action: DetailActionKind,
    },
}

/// The detail-page controller: the projection, plus one rule for taps.
///
/// An activation yields its action's effect only when the action is enabled
/// in the current view and the tap was made on that view's revision; a tap on
/// an older view, a disabled action or an absent one does nothing (I4).
#[derive(Debug, Default)]
pub struct DetailPage {
    view: Option<DetailPageView>,
    revision: u64,
}

impl DetailPage {
    /// A page with nothing shown.
    pub fn new() -> Self {
        Self::default()
    }
}

impl Controller for DetailPage {
    type Event = DetailPageEvent;
    type Effect = DetailEffect;
    type View = DetailPageView;

    fn step(
        &mut self,
        event: DetailPageEvent,
        _now: Now,
    ) -> Step<DetailPageView, DetailEffect> {
        let mut effects = Vec::new();
        let mut changed = None;
        match event {
            DetailPageEvent::Show { facts } => {
                let view = project(&facts);
                if self.view.as_ref() != Some(&view) {
                    self.revision += 1;
                    self.view = Some(view.clone());
                    changed = Some(view);
                }
            }
            DetailPageEvent::Activate { revision, action } => {
                if revision == self.revision
                    && let Some(found) = self
                        .view
                        .as_ref()
                        .and_then(|view| view.action(action))
                        .filter(|found| {
                            found.availability == Availability::Enabled
                        })
                {
                    effects.push(found.effect);
                }
            }
        }
        Step {
            revision: self.revision,
            view: changed,
            effects,
            wake_at_us: None,
        }
    }
}

/// Season ordering for selectors: Specials come last.
pub fn season_order(number: u32) -> u32 {
    if number == 0 { u32::MAX } else { number }
}

/// Shared season title.
pub fn season_label(number: u32) -> String {
    if number == 0 {
        "Specials".into()
    } else {
        format!("Season {number}")
    }
}

/// Playback action identifies the episode and exact saved position on every host.
pub fn episode_play_label(
    resume: bool,
    season: u32,
    episode: u32,
    position_ms: Option<u64>,
) -> String {
    let verb = if resume { "Resume" } else { "Play" };
    let base = format!("{verb} S{season} E{episode}");
    match position_ms.filter(|_| resume) {
        Some(ms) => {
            let (minutes, seconds) = (ms / 60_000, ms / 1000 % 60);
            if minutes < 60 {
                format!("{base} · {minutes}:{seconds:02}")
            } else {
                let (hours, minutes) = (minutes / 60, minutes % 60);
                format!("{base} · {hours}:{minutes:02}:{seconds:02}")
            }
        }
        None => base,
    }
}

/// Shared parent facts for an episode. Hosts supply titles and actual catalogue
/// UUIDs; navigation owns the Parent pop/replace policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DetailParents {
    /// Parent series UUID.
    pub series: crate::play_intent::MediaKey,
    /// Parent series title.
    pub series_title: String,
    /// Actual season UUID, including explicit Specials.
    pub season: crate::play_intent::MediaKey,
    /// Season number.
    pub season_number: u32,
    /// Episode to highlight on the parent.
    pub episode: Option<crate::play_intent::MediaKey>,
}
/// A visible labelled parent control, carried out with SeriesNavigate Parent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DetailParentAction {
    /// Visible and accessible label.
    pub label: CopyText,
    /// Series destination.
    pub series: crate::play_intent::MediaKey,
    /// Selection on that series page.
    pub selection: crate::navigation::SeriesSelection,
}
/// Two bounded parent actions, with shared identities, selection and copy.
pub fn parent_actions(facts: &DetailParents) -> Vec<DetailParentAction> {
    let selection = crate::navigation::SeriesSelection {
        season: facts.season,
        episode: facts.episode,
    };
    vec![
        DetailParentAction {
            label: CopyText::new(
                "detail.parent.series",
                format!("Series: {}", facts.series_title),
            ),
            series: facts.series,
            selection,
        },
        DetailParentAction {
            label: CopyText::new(
                "detail.parent.season",
                season_label(facts.season_number),
            ),
            series: facts.series,
            selection,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A start names its episode, and the position a resume begins at, in
    /// hours once it has any.
    #[test]
    fn an_episodes_start_names_it_and_where_it_resumes() {
        let resume = |ms| episode_play_label(true, 2, 3, Some(ms));
        assert_eq!(resume(522_900), "Resume S2 E3 · 8:42");
        assert_eq!(resume(3_599_000), "Resume S2 E3 · 59:59");
        assert_eq!(resume(3_784_000), "Resume S2 E3 · 1:03:04");
        assert_eq!(
            episode_play_label(false, 1, 1, Some(522_900)),
            "Play S1 E1"
        );
    }

    /// While the record is read, the toggle holds its place and says why it
    /// waits; a page without manual marks still has none.
    #[test]
    fn the_watched_toggle_waits_for_its_record() {
        let toggle = |manual| {
            let view = project(&DetailFacts {
                kind: DetailKind::Movie,
                playback: PlaybackFacts::NoPlayback,
                watch: Some(WatchFacts {
                    knowledge: WatchKnowledge::Loading,
                    pending: false,
                    manual,
                    clear: true,
                    undo: false,
                    failed_write: false,
                }),
                save: None,
                readiness: Readiness {
                    network_actions: true,
                    network_message: None,
                    substrate: true,
                },
                policy: ResumePolicy::default(),
                mpv: false,
                recovery: Vec::new(),
                sections: Vec::new(),
            });
            view.actions
                .into_iter()
                .map(|action| (action.kind, action.availability))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            toggle(true),
            [(
                DetailActionKind::MarkWatched,
                Availability::Disabled {
                    reason: text(copy::WATCH_LOADING)
                }
            )]
        );
        assert_eq!(toggle(false), []);
    }
}
