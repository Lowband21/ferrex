//! State-dependent bulk/watch copy shared by native hosts.
use serde::{Deserialize, Serialize};
/// The group affected by a change to watch history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum WatchScopeKind {
    /// Episodes in one series.
    Series,
    /// Episodes in one season.
    Season,
    /// Individual items the viewer selected.
    Items,
}

/// Text for confirming a bulk change before clearing progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct WatchConfirmation {
    /// Question naming the item count and requested status.
    pub title: String,
    /// Consequences of the change, including skipped items.
    pub message: String,
    /// Label for applying the change.
    pub confirm_label: String,
    /// Label for keeping the current watch history.
    pub cancel_label: String,
}

/// Describe the requested watch status for a menu or button.
pub fn action_label(scope: WatchScopeKind, watched: bool) -> String {
    let target = match scope {
        WatchScopeKind::Series => "series",
        WatchScopeKind::Season => "season",
        WatchScopeKind::Items => "selected items",
    };
    format!(
        "Mark {target} {}",
        if watched { "watched" } else { "unwatched" }
    )
}

/// Explain how many items were resolved and how many would change.
pub fn confirmation(
    scope: WatchScopeKind,
    watched: bool,
    resolved: u32,
    changed: u32,
) -> WatchConfirmation {
    let noun = if scope == WatchScopeKind::Items {
        if resolved == 1 { "item" } else { "items" }
    } else if resolved == 1 {
        "episode"
    } else {
        "episodes"
    };
    let status = if watched { "watched" } else { "unwatched" };
    let unchanged = resolved.saturating_sub(changed);
    let mut message = if watched {
        "Saved partial progress will be cleared.".to_string()
    } else {
        "This clears saved progress and completion for these items.".to_string()
    };
    if unchanged > 0 {
        message.push_str(&format!(
            " {unchanged} already {status} will be skipped."
        ));
    }
    message.push_str(" This cannot be undone.");
    WatchConfirmation {
        title: format!("Mark {resolved} {noun} {status}?"),
        message,
        confirm_label: format!("Mark {status}"),
        cancel_label: "Cancel".into(),
    }
}

/// Summarize a completed operation, counting items already in that state.
pub fn result_copy(watched: bool, changed: u32, unchanged: u32) -> String {
    let status = if watched { "watched" } else { "unwatched" };
    if unchanged == 0 {
        format!("{changed} marked {status}")
    } else {
        format!("{changed} marked {status}, {unchanged} already {status}")
    }
}
/// Season/series progress is a count, distinct from a binary watched flag.
pub fn watch_badge(
    watched: u32,
    total: u32,
    in_progress: u32,
) -> Option<String> {
    if total == 0 {
        None
    } else if watched == total {
        Some("Watched".into())
    } else if watched > 0 {
        Some(format!("{watched} of {total} watched"))
    } else if in_progress > 0 {
        Some("In progress".into())
    } else {
        None
    }
}
