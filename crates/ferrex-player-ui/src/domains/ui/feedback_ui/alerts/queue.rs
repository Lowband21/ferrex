//! Which of the current screen’s reports the user has already seen.
//! Work from the live reports so reopening never repeats an outdated command.
use super::{Alert, Key, WindowKind};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(crate) struct History {
    seen: Vec<Key>,
    timers: Vec<(WindowKind, Key, Instant)>,
    pub(crate) review: Option<Key>,
    // Only the controller needs these between renders. It can select the
    // same recovery control as a mouse without taking focus from a shelf.
    pub(super) recall: Option<Key>,
    pub(super) scene: Option<Key>,
    pub(super) search_scene: Option<Key>,
    pub(super) count: usize,
    /// Until then, what could not be read while the server was away is read
    /// once more.
    pub(super) rereading: Option<Instant>,
}

impl History {
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.seen.is_empty()
            && self.timers.is_empty()
            && self.review.is_none()
            && self.recall.is_none()
            && self.scene.is_none()
            && self.search_scene.is_none()
            && self.count == 0
            && self.rereading.is_none()
    }

    pub(crate) fn timed(&self) -> bool {
        !self.timers.is_empty()
    }

    pub(crate) fn dismiss(&mut self, key: Key) {
        if self.review == Some(key) {
            self.review = None;
        }
        if !self.seen.contains(&key) {
            self.seen.push(key);
        }
    }

    pub(super) fn update(
        &mut self,
        main: Vec<Alert>,
        search: Vec<Alert>,
        now: Instant,
    ) {
        self.rereading = self.rereading.filter(|until| now < *until);
        // Only a toast which was actually visible gets an expiry time.
        for &(_, key, until) in &self.timers {
            if now >= until && !self.seen.contains(&key) {
                self.seen.push(key);
            }
        }
        self.seen
            .retain(|key| main.iter().chain(&search).any(|a| a.key == *key));

        let mut timers = Vec::new();
        let mut reviewing = false;
        for (window, reports) in
            [(WindowKind::Main, main), (WindowKind::Search, search)]
        {
            let shown = Presentation::new(reports, self, window);
            let dialog = shown.dialog.as_ref().map(|a| a.key);
            if window == WindowKind::Main {
                self.scene = dialog;
                self.recall = shown.recall;
                self.count = shown.count;
            } else {
                self.search_scene = dialog;
            }
            reviewing |= self.review.is_some() && self.review == dialog;
            if let Some(alert) = shown.quiet {
                let until = self
                    .timers
                    .iter()
                    .find(|&&(w, k, _)| w == window && k == alert.key)
                    .map_or_else(|| now + Duration::from_secs(8), |t| t.2);
                timers.push((window, alert.key, until));
            }
        }
        if !reviewing {
            self.review = None;
        }
        self.timers = timers;
    }
}

pub(super) struct Presentation {
    pub(super) dialog: Option<Alert>,
    pub(super) quiet: Option<Alert>,
    pub(super) count: usize,
    pub(super) recall: Option<Key>,
}

impl Presentation {
    pub(super) fn new(
        mut reports: Vec<Alert>,
        history: &History,
        window: WindowKind,
    ) -> Self {
        let mut shown = Self {
            dialog: None,
            quiet: None,
            recall: None,
            count: 0,
        };
        if reports.len() > 1 {
            let mut unique = std::collections::HashSet::new();
            reports.retain(|item| unique.insert(item.key));
        }
        let seen = |item: &Alert| history.seen.contains(&item.key);
        if let Some(index) =
            reports.iter().position(|item| !item.quiet && !seen(item))
        {
            shown.dialog = Some(reports.remove(index));
            return shown;
        }
        let recoverable: Vec<_> = reports
            .iter()
            .filter(|item| {
                (seen(item) || item.quiet)
                    && (!item.choices.is_empty()
                        || item.builder
                        || item.keep_for_review)
            })
            .collect();
        shown.count = recoverable.len();
        let mut chooser = None;
        shown.recall = match recoverable.as_slice() {
            [] => None,
            [only] => Some(only.key),
            _ => {
                let keys: Vec<_> = recoverable.iter().map(|a| a.key).collect();
                let menu =
                    Alert::new("Review warnings", "").about((window, keys));
                let key = menu.key;
                if history.review == Some(key) {
                    chooser = Some(menu);
                }
                Some(key)
            }
        };
        if let Some(mut menu) = chooser {
            menu.review = recoverable
                .into_iter()
                .map(|a| (a.key, a.title, a.detail.clone()))
                .collect();
            shown.dialog = Some(menu);
        } else if let Some(index) =
            reports.iter().position(|a| Some(a.key) == history.review)
        {
            shown.dialog = Some(reports.remove(index));
        } else {
            shown.quiet = reports.into_iter().find(|a| a.quiet && !seen(a));
        }
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::feedback_ui::FeedbackMessage;

    fn issue(name: &'static str) -> Alert {
        Alert::new(name, "No response").ui(
            "Retry",
            "try",
            FeedbackMessage::ClearError,
        )
    }

    #[test]
    fn a_quiet_retry_expires_without_stealing_input_and_can_be_reviewed() {
        let mut history = History::default();
        let now = Instant::now();
        let reports = || vec![issue("Find titles").quietly()];
        history.update(reports(), vec![], now);
        assert!(history.timed() && history.scene.is_none());
        history.update(reports(), vec![], now + Duration::from_secs(9));
        assert!(!history.timed() && history.scene.is_none());
        history.review = history.recall;
        history.update(reports(), vec![], now + Duration::from_secs(10));
        assert_eq!(history.scene, Some(issue("Find titles").quietly().key));
        history.update(vec![], vec![], now + Duration::from_secs(11));
        assert!(history.is_empty());
    }

    #[test]
    fn a_preview_collects_unique_warnings_and_keeps_them_available_until_it_changes()
     {
        let mut history = History::default();
        let lines = [
            "One".to_owned(),
            " One ".to_owned(),
            String::new(),
            "Two".to_owned(),
        ];
        let report = || Alert::warnings("Preview", &lines).unwrap().quietly();
        let key = report().key;
        assert_eq!(report().detail, "One\n\nTwo");
        let now = Instant::now();
        history.dismiss(key);
        history.update(vec![report()], vec![], now);
        assert_eq!(history.recall, Some(key));
        assert_eq!(history.count, 1);
        assert!(!history.timed());
        history.review = history.recall;
        history.update(vec![report()], vec![], now);
        assert_eq!(history.scene, Some(key));
        history.update(vec![report().about("other")], vec![], now);
        assert_eq!(history.scene, None);
        assert!(history.timed());
    }

    #[test]
    fn any_dismissed_recovery_can_be_chosen_without_performing_it() {
        let mut history = History::default();
        let reports = || vec![issue("One"), issue("Two")];
        let now = Instant::now();
        history.update(reports(), vec![], now);
        history.dismiss(history.scene.unwrap());
        history.update(reports(), vec![], now);
        history.dismiss(history.scene.unwrap());
        history.update(reports(), vec![], now);
        history.review = history.recall;
        let menu = Presentation::new(reports(), &history, WindowKind::Main)
            .dialog
            .unwrap();
        assert_eq!(menu.review.len(), 2);
        history.review = Some(menu.review[1].0);
        history.update(reports(), vec![], now);
        assert_eq!(history.scene, Some(issue("Two").key));
        history.dismiss(history.scene.unwrap());
        history.update(vec![], vec![], now);
        history.update(reports(), vec![], now);
        assert_eq!(history.scene, Some(issue("One").key));
    }
}
