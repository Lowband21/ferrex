//! One factual queue projection for native player and Now Playing surfaces.
//!
//! Playback remains owned by the host. This module formats a bounded window,
//! preserves occurrence identity, and derives controls from actual targets.

use crate::{core::MAX_WINDOW, play_intent::MediaKey};
use serde::{Deserialize, Serialize};

/// The owner supplying queue facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum QueueSource {
    /// Episodes in the shared series play order.
    Series,
    /// Server-issued channel occurrences; rows cannot be jumped to.
    Channel,
    /// A single movie or an item without a known series queue.
    OneOff,
}

/// One occurrence, supplied in canonical play order by its existing owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct QueueItem {
    /// Stable occurrence identity, distinct from media identity.
    pub key: String,
    /// Absent for an unresolved or redacted channel forecast occurrence.
    pub media_id: Option<MediaKey>,
    /// Media title, or the owner's explicit unavailable-item copy.
    pub title: String,
    /// Series / episode number or channel occurrence context.
    pub subtitle: String,
    /// Host-resolvable artwork locator; no artwork is invented.
    pub poster: Option<String>,
    /// Known positive duration.
    pub duration_ms: Option<u64>,
    /// Last observed or saved position, never inferred from row order.
    pub position_ms: u64,
    /// A watch/occurrence fact, not an inference from being before the cursor.
    pub played: bool,
    /// The owner has a concrete error or unavailable-item fact.
    pub needs_attention: bool,
    /// The owner can resolve this item through the ordinary start path.
    pub available: bool,
}

/// Status shared by every queue renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum QueueEntryStatus {
    /// The owner records the occurrence as played.
    Played,
    /// The exact current occurrence.
    Current,
    /// An unplayed queue occurrence.
    Upcoming,
    /// The occurrence needs the owner's recovery action.
    NeedsAttention,
}

/// A rendered row. `is_current` remains true even when its status is an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct QueueEntry {
    /// Factual row content.
    pub item: QueueItem,
    /// Status derived by this projection.
    pub status: QueueEntryStatus,
    /// Shared status copy.
    pub status_label: String,
    /// Exact occurrence match, never a media-ID comparison.
    pub is_current: bool,
    /// Progress in basis points when a duration is known.
    pub progress_bp: Option<u32>,
    /// This row cannot be activated in this pass.
    pub locked: bool,
}

/// Small queue-wide facts accompany every window; neighbors may be outside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct QueueFacts {
    /// Playback source, independent of the screen that is open.
    pub source: QueueSource,
    /// Series or channel name, or one-off title.
    pub title: String,
    /// Current occurrence, if one is installed.
    pub current_key: Option<String>,
    /// Complete number of known rows, including rows outside this window.
    pub total_entries: u32,
    /// Actual previous ordinary episode, from shared canonical ordering.
    pub previous: Option<QueueItem>,
    /// Actual next ordinary episode or next channel occurrence, if known.
    pub next: Option<QueueItem>,
    /// Channel owner's factual ability to submit Advance / SkipTurn.
    pub channel_can_next: bool,
    /// Natural next occurrence for Up next; explicit SkipTurn may target a later turn.
    #[serde(default)]
    pub up_next: Option<QueueItem>,
    /// The channel owner's explicit Next command skips the rest of the current turn.
    #[serde(default)]
    pub channel_next_turn: bool,
}

/// A bounded queue window and transport state used by every native host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Queue {
    /// Source facts, retaining true targets even outside the window.
    pub facts: QueueFacts,
    /// Window offset into the owner's canonical order.
    pub offset: u32,
    /// At most [`MAX_WINDOW`] rows.
    pub entries: Vec<QueueEntry>,
    /// Previous goes to a real episode; it does not silently restart this one.
    pub can_previous: bool,
    /// Next has a real series target or an admitted channel command.
    pub can_next: bool,
    /// Series queues permit direct ordinary starts; channels do not.
    pub can_jump: bool,
    /// Accessible transport labels, with target context where available.
    pub previous_label: String,
    /// Accessible transport label with the target context.
    pub next_label: String,
    /// Reason when Previous is disabled.
    pub previous_disabled_reason: Option<String>,
    /// Reason when Next is disabled.
    pub next_disabled_reason: Option<String>,
    /// Up next summary shared by player and Now Playing openers.
    pub up_next_label: String,
}

fn playable_neighbor(item: &Option<QueueItem>, current: Option<&str>) -> bool {
    item.as_ref().is_some_and(|item| {
        item.available
            && item.media_id.is_some()
            && Some(item.key.as_str()) != current
    })
}

fn target_label(action: &str, target: Option<&QueueItem>) -> String {
    match target {
        Some(target) if !target.subtitle.is_empty() => {
            format!("{action}: {} · {}", target.subtitle, target.title)
        }
        Some(target) => format!("{action}: {}", target.title),
        None => action.to_owned(),
    }
}

/// Apply the host's existing follower role without creating another role owner.
/// A follower may inspect the queue while its leader owns advancement.
pub fn queue_for_role(mut queue: Queue, follower: bool) -> Queue {
    if follower {
        queue.can_previous = false;
        queue.can_next = false;
        queue.can_jump = false;
        queue.previous_disabled_reason =
            Some("Waiting for playback to move here".into());
        queue.next_disabled_reason =
            Some("Waiting for playback to move here".into());
        for entry in &mut queue.entries {
            entry.locked = true;
        }
    }
    queue
}

/// Project an owner-supplied window. Inputs and outputs are capped at 256 rows;
/// hosts request another window instead of copying an entire series over FFI.
pub fn queue_window(
    facts: QueueFacts,
    offset: u32,
    items: &[QueueItem],
) -> Queue {
    let current = facts.current_key.as_deref();
    let can_previous =
        matches!(facts.source, QueueSource::Series | QueueSource::Channel)
            && current.is_some()
            && playable_neighbor(&facts.previous, current);
    let can_next = current.is_some()
        && match facts.source {
            QueueSource::Series => playable_neighbor(&facts.next, current),
            QueueSource::Channel => facts.channel_can_next,
            QueueSource::OneOff => false,
        };
    let can_jump = facts.source == QueueSource::Series;
    let remaining = facts.total_entries.saturating_sub(offset) as usize;
    let entries = items
        .iter()
        .take(MAX_WINDOW.min(remaining))
        .cloned()
        .map(|mut item| {
            item.duration_ms =
                item.duration_ms.filter(|duration| *duration > 0);
            if let Some(duration) = item.duration_ms {
                item.position_ms = item.position_ms.min(duration);
            }
            let is_current = current == Some(item.key.as_str());
            let status = if item.needs_attention {
                QueueEntryStatus::NeedsAttention
            } else if is_current {
                QueueEntryStatus::Current
            } else if item.played {
                QueueEntryStatus::Played
            } else {
                QueueEntryStatus::Upcoming
            };
            let status_label = match status {
                QueueEntryStatus::Played => "Played",
                QueueEntryStatus::Current => "Now",
                QueueEntryStatus::Upcoming => "Up next",
                QueueEntryStatus::NeedsAttention => "Needs attention",
            }
            .to_owned();
            let progress_bp = item.duration_ms.map(|duration| {
                ((u128::from(item.position_ms) * 10_000) / u128::from(duration))
                    as u32
            });
            let locked =
                !can_jump || !item.available || item.media_id.is_none();
            QueueEntry {
                item,
                status,
                status_label,
                is_current,
                progress_bp,
                locked,
            }
        })
        .collect();
    let previous_label = target_label("Previous", facts.previous.as_ref());
    let next_label = target_label(
        if facts.channel_next_turn {
            "Next turn"
        } else {
            "Next"
        },
        facts.next.as_ref(),
    );
    let up_next_label = facts
        .up_next
        .as_ref()
        .or(facts.next.as_ref())
        .map(|next| target_label("Up next", Some(next)))
        .unwrap_or_else(|| match facts.source {
            QueueSource::Channel => "Up next · Channel lineup".to_owned(),
            QueueSource::Series => "End of series".to_owned(),
            QueueSource::OneOff => "Play queue".to_owned(),
        });
    Queue {
        facts,
        offset,
        entries,
        can_previous,
        can_next,
        can_jump,
        previous_label,
        next_label,
        up_next_label,
        previous_disabled_reason: (!can_previous)
            .then(|| "No previous episode".to_owned()),
        next_disabled_reason: (!can_next)
            .then(|| "Nothing to play next".to_owned()),
    }
}

/// Initial page always contains the installed occurrence, including indices256/512.
pub fn queue_window_offset(current_index: u32) -> u32 {
    (current_index / MAX_WINDOW as u32) * MAX_WINDOW as u32
}
