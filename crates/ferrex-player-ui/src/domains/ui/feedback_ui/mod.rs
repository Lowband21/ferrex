pub(crate) mod alerts;
pub mod update;

use std::time::Instant;

use crate::domains::ui::messages::UiMessage;

pub use update::update_feedback_ui;

/// Unique identifier for a toast
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ToastId(u64);

impl ToastId {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        Self(COUNTER.fetch_add(1, Ordering::Relaxed))
    }
}

/// Toast notification levels
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastLevel {
    Info,
    Success,
    Warning,
    Error,
}

impl ToastLevel {
    /// Only a failed action waits for an answer. Warnings expire like
    /// other short notices without interrupting the current task.
    pub(crate) fn needs_answer(self) -> bool {
        self == Self::Error
    }
}

/// A toast notification to display
#[derive(Clone, Debug)]
pub struct ToastNotification {
    pub message: String,
    pub level: ToastLevel,
    /// Selecting the toast sends this and closes it.
    pub action: Option<Box<UiMessage>>,
    /// Shows over a film, also if its controls have a window of their own.
    pub where_it_plays: bool,
}

impl ToastNotification {
    pub fn info(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            level: ToastLevel::Info,
            action: None,
            where_it_plays: false,
        }
    }

    pub fn success(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            level: ToastLevel::Success,
            action: None,
            where_it_plays: false,
        }
    }

    #[allow(dead_code)]
    pub fn warning(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            level: ToastLevel::Warning,
            action: None,
            where_it_plays: false,
        }
    }

    /// Concerns somebody who watches as much as somebody who browses.
    pub fn where_it_plays(mut self) -> Self {
        self.where_it_plays = true;
        self
    }

    /// Make the toast selectable: selecting it sends `action`.
    pub fn on_press(mut self, action: UiMessage) -> Self {
        self.action = Some(Box::new(action));
        self
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            level: ToastLevel::Error,
            action: None,
            where_it_plays: false,
        }
    }
}

/// Active toast with expiry tracking
#[derive(Clone, Debug)]
pub struct ActiveToast {
    pub id: ToastId,
    pub message: String,
    pub level: ToastLevel,
    pub action: Option<UiMessage>,
    pub where_it_plays: bool,
    pub expires_at: Instant,
}

/// Container for managing toast notifications
#[derive(Debug, Default)]
pub struct ToastManager {
    pub toasts: Vec<ActiveToast>,
    // Keep retry available as a small control after the toast times out.
    playback: Option<ToastId>,
    history: alerts::History,
}

impl ToastManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Brief, nonblocking confirmation of a completed action.
    pub(crate) fn success(&mut self, words: impl Into<String>) {
        self.push(
            ToastNotification::success(words),
            std::time::Duration::from_secs(4),
        );
    }

    fn playback_retry(&mut self, available: bool) {
        if !available {
            if let Some(id) = self.playback.take() {
                self.dismiss(id);
            }
        } else if self.playback.is_none() {
            use super::playback_ui::{PlaybackMessage, ordinary};
            let retry = PlaybackMessage::Ordinary(ordinary::Message::Retry);
            let notice = ToastNotification::info("Playback was not confirmed. Your place may not be saved. Try again.")
                .on_press(retry.into());
            self.playback =
                Some(self.push(notice, std::time::Duration::from_secs(8)));
        }
    }

    /// Push a new toast with the specified duration
    pub fn push(
        &mut self,
        notification: ToastNotification,
        duration: std::time::Duration,
    ) -> ToastId {
        // A burst of identical reports should never build up a stack of
        // dialogs. Distinct actions remain separate, even for equal text.
        let expires_at = Instant::now() + duration;
        if notification.action.is_none()
            && let Some(same) = self.toasts.iter_mut().find(|t| {
                t.level == notification.level
                    && t.message == notification.message
                    && t.action.is_none()
            })
        {
            same.expires_at = expires_at;
            return same.id;
        }
        if !notification.level.needs_answer() {
            let mut brief = self
                .toasts
                .iter()
                .enumerate()
                .filter(|(_, t)| !t.level.needs_answer());
            if let Some((first, _)) = brief.next()
                && brief.count() >= 2
            {
                self.toasts.remove(first);
            }
        }
        let id = ToastId::new();
        let toast = ActiveToast {
            id,
            message: notification.message,
            level: notification.level,
            action: notification.action.map(|action| *action),
            where_it_plays: notification.where_it_plays,
            expires_at,
        };
        self.toasts.push(toast);
        id
    }

    /// Dismiss a specific toast
    pub fn dismiss(&mut self, id: ToastId) {
        self.toasts.retain(|t| t.id != id);
    }

    /// Remove expired toasts, returns true if any were removed
    pub fn cleanup_expired(&mut self) -> bool {
        let now = Instant::now();
        let before = self.toasts.len();
        self.toasts
            .retain(|t| t.level.needs_answer() || t.expires_at > now);
        self.toasts.len() != before
    }

    pub(crate) fn needs_timer(&self) -> bool {
        self.history.timed()
            || self.toasts.iter().any(|t| !t.level.needs_answer())
    }

    /// Check if there are any active toasts
    pub fn has_toasts(&self) -> bool {
        !self.toasts.is_empty()
    }
}

#[derive(Clone)]
pub enum FeedbackMessage {
    ClearError,
    DismissAlert(alerts::Key),
    ReviewAlert(alerts::Key),
    /// Show a toast notification
    ShowToast(ToastNotification),
    /// Dismiss a specific toast by ID
    DismissToast(ToastId),
    /// Select a toast: it closes and sends its action
    ActivateToast(ToastId),
    /// Tick to check for expired toasts
    ToastTick,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn repeated_routine_news_is_bounded_and_never_evicts_a_failure() {
        let mut manager = ToastManager::new();
        let first =
            manager.push(ToastNotification::error("Failed"), Duration::ZERO);
        for n in 0..10 {
            manager.push(
                ToastNotification::success(n.to_string()),
                Duration::ZERO,
            );
        }
        let same =
            manager.push(ToastNotification::error("Failed"), Duration::ZERO);
        assert_eq!(first, same);
        manager.push(ToastNotification::warning("Out of date"), Duration::ZERO);
        assert_eq!(manager.toasts.len(), 4);
        assert!(manager.needs_timer());
        manager.cleanup_expired();
        assert_eq!(manager.toasts.len(), 1);
        assert!(!manager.needs_timer());
        manager.dismiss(first);
        assert!(!manager.has_toasts());
    }

    #[test]
    fn dismissing_a_progress_toast_leaves_retry_until_recovery() {
        let mut manager = ToastManager::new();
        manager.playback_retry(true);
        let id = manager.playback.unwrap();
        manager.dismiss(id);
        manager.playback_retry(true);
        assert!(!manager.has_toasts());
        assert_eq!(manager.playback, Some(id));
        manager.playback_retry(false);
        assert!(manager.playback.is_none());
        manager.playback_retry(true);
        assert!(manager.has_toasts());
        assert_ne!(manager.playback, Some(id));
    }
}

impl From<FeedbackMessage> for UiMessage {
    fn from(msg: FeedbackMessage) -> Self {
        UiMessage::Feedback(msg)
    }
}

impl FeedbackMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::ClearError => "UI::ClearError",
            Self::DismissAlert(_) => "UI::DismissAlert",
            Self::ReviewAlert(_) => "UI::ReviewAlert",
            Self::ShowToast(_) => "UI::ShowToast",
            Self::DismissToast(_) => "UI::DismissToast",
            Self::ActivateToast(_) => "UI::ActivateToast",
            Self::ToastTick => "UI::ToastTick",
        }
    }
}

impl std::fmt::Debug for FeedbackMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ClearError => write!(f, "UI::ClearError"),
            Self::DismissAlert(_) | Self::ReviewAlert(_) => {
                f.write_str(self.name())
            }
            Self::ShowToast(toast) => write!(f, "UI::ShowToast({:?})", toast),
            Self::DismissToast(id) => write!(f, "UI::DismissToast({:?})", id),
            Self::ActivateToast(id) => {
                write!(f, "UI::ActivateToast({:?})", id)
            }
            Self::ToastTick => write!(f, "UI::ToastTick"),
        }
    }
}
