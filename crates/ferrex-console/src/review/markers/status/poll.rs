//! Only the visible marker page asks. A status read is never an editor
//! request. A stopped refresh cannot grey out the controls or drop a draft.
use super::super::*;

#[derive(Default, Debug)]
pub(in super::super) struct Poll {
    number: u64,
    flight: Option<(u64, i64)>,
    now: i64,
    last_ok: Option<i64>,
    last_page: Option<i64>,
    due: i64,
    failed: bool,
    needs_page: bool,
}

impl Poll {
    pub(in super::super) fn reset(&self) -> Self {
        Self {
            number: self.number.wrapping_add(1),
            now: self.now,
            ..Self::default()
        }
    }

    pub(in super::super) fn cancel(&mut self) {
        self.flight = None;
    }

    pub(in super::super) fn received_page(&mut self) {
        *self = self.reset();
    }

    fn accept(&mut self, number: u64, now: i64) -> bool {
        if self.flight.is_none_or(|(n, _)| n != number) {
            return false;
        }
        self.flight = None;
        self.now = now;
        true
    }

    fn interval(status: &MarkerStatus) -> i64 {
        if status.pending() == 0 {
            20_000
        } else if status.policy.paused || status.opens_in_secs.is_some() {
            10_000
        } else if status.waiting + status.leased == 0 {
            8_000
        } else {
            3_000
        }
    }

    fn schedule(&mut self, status: &MarkerStatus) {
        self.last_ok = Some(self.now);
        self.failed = false;
        self.due = self.now.saturating_add(Self::interval(status));
    }

    fn error(&mut self) {
        self.failed = true;
        self.due = self.now.saturating_add(10_000);
    }

    pub(super) fn stale(&self) -> bool {
        self.failed
            || self
                .last_ok
                .is_some_and(|t| self.now.saturating_sub(t) > 40_000)
    }

    pub(super) fn freshness(&self) -> String {
        let seconds = self
            .last_ok
            .map_or(0, |t| self.now.saturating_sub(t).max(0) / 1000);
        if self.stale() {
            format!(
                "Live update unavailable · last checked {seconds}s ago · retrying"
            )
        } else if seconds < 2 {
            "Updated just now · auto-refresh on".into()
        } else {
            format!("Updated {seconds}s ago · auto-refresh on")
        }
    }
}

impl Editor {
    pub(crate) fn poll(&mut self, now: i64) -> Option<Request> {
        let library = self.library?;
        let page = self.page.as_ref()?;
        // An older server has no status route. Keep manual refresh usable.
        let status = page.status.as_ref()?;
        let clean = self.confirm.is_none()
            && !self.modified
            && self.preview.is_none()
            && self.edge.is_none();
        let busy = self.busy();
        let poll = &mut self.poll;
        if now < poll.now {
            poll.received_page();
        }
        poll.now = now;
        if poll.last_page.is_none() {
            poll.last_page = Some(now);
            poll.schedule(status);
        }
        if busy {
            return None;
        }
        if let Some((_, deadline)) = poll.flight {
            if now < deadline {
                return None;
            }
            poll.cancel();
            poll.error();
            return None;
        }
        // Reprice the library only on completion, on a selected file change,
        // or occasionally during a long scan. Do not disturb unsaved work.
        let scanning = status.waiting + status.leased > 0
            && !status.policy.paused
            && status.opens_in_secs.is_none();
        // Automatic work can also arrive and leave between polls. Bound
        // staleness without repeatedly pricing an idle or paused library.
        let refresh_after = if scanning { 60_000 } else { 300_000 };
        let coverage = clean
            && (poll.needs_page
                || poll
                    .last_page
                    .is_some_and(|t| now.saturating_sub(t) >= refresh_after));
        if now < poll.due && (!coverage || poll.failed) {
            return None;
        }
        let (about, path) = if coverage && !poll.failed {
            (About::MarkerCoverage, self.current.path(library))
        } else {
            let files = page
                .files
                .iter()
                .map(|f| f.file_id.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let base = STATUS.replace("{library_id}", &library.to_string());
            (
                About::MarkerStatus,
                if files.is_empty() {
                    base
                } else {
                    format!("{base}?files={files}")
                },
            )
        };
        poll.number = poll.number.wrapping_add(1);
        poll.flight = Some((poll.number, now.saturating_add(25_000)));
        Some(Request {
            ask: Ask::Review(poll.number, about),
            method: Method::Get,
            path,
            body: None,
        })
    }

    fn poll_error(&mut self, error: Option<Trouble>) {
        if error
            .as_ref()
            .is_some_and(|e| e.is_denied() || e.status == Some(404))
        {
            self.suspend();
        } else {
            self.poll.error();
        }
    }

    pub(crate) fn hear_status(
        &mut self,
        number: u64,
        answer: Result<MarkerStatus, Trouble>,
        now: i64,
    ) {
        if !self.poll.accept(number, now) {
            return;
        }
        let next = match answer {
            Ok(next) if Some(next.library_id) == self.library => next,
            other => return self.poll_error(other.err()),
        };
        let Some(page) = &mut self.page else {
            return;
        };
        self.poll.schedule(&next);
        if let Some(old) = page.status.as_ref() {
            // A manual check from a second console may start and finish
            // between polls, including with exactly the same file counts.
            let finished = next.runs.iter().any(|r| {
                r.pending == 0
                    && !old.runs.iter().any(|o| {
                        o.scope == r.scope
                            && o.requested_at_us == r.requested_at_us
                            && o.completed == r.completed
                            && o.failed == r.failed
                            && o.pending == 0
                    })
            });
            self.poll.needs_page |= finished
                || (old.pending() != 0 && next.pending() == 0)
                || (self.current.failed && old.failed != next.failed)
                || old.policy != next.policy;
        }
        if !self.modified {
            page.policy = next.policy.clone();
            if self.selected.is_none() {
                self.settings = page.policy.clone().into();
            }
        }
        // During a confirmation the frozen season and file must keep
        // referring to exactly what was shown when the question opened.
        for row in &mut page.files {
            let job = next.jobs.iter().find(|j| j.file_id == row.file_id);
            let selected = self
                .selected
                .as_ref()
                .is_some_and(|f| f.file_id == row.file_id);
            if row.queued
                && job.is_none()
                && (selected || row.revision.is_none())
            {
                self.poll.needs_page = true;
            }
            if self.confirm.is_none() {
                row.queued =
                    job.is_some_and(|j| j.state != MarkerJobState::Failed);
                row.failed =
                    job.is_some_and(|j| j.state == MarkerJobState::Failed);
                if selected {
                    self.selected = Some(row.clone());
                }
            }
        }
        page.failed = next.failed;
        page.queued = next.pending();
        page.status = Some(next);
    }

    pub(crate) fn hear_coverage(
        &mut self,
        number: u64,
        answer: Result<MarkerLibrary, Trouble>,
        now: i64,
    ) -> Vec<Request> {
        if !self.poll.accept(number, now) {
            return vec![];
        }
        let page = match answer {
            Ok(page)
                if Some(page.library_id) == self.library
                    && page
                        .status
                        .as_ref()
                        .is_some_and(|s| s.library_id == page.library_id) =>
            {
                page
            }
            other => {
                self.poll_error(other.err());
                return vec![];
            }
        };
        if self.confirm.is_some()
            || self.modified
            || self.preview.is_some()
            || self.edge.is_some()
        {
            self.poll.needs_page = true;
            return vec![];
        }
        let selected = self.selected.as_ref().map(|f| f.file_id);
        let fresh = selected.and_then(|id| {
            page.files.iter().find(|f| f.file_id == id).cloned()
        });
        self.poll.received_page();
        self.settings = page.policy.clone().into();
        self.page = Some(page);
        if let Some(file) = fresh {
            if self.review.as_ref().map(|r| r.revision) != file.revision {
                return self.select(file).into_iter().collect();
            }
            self.selected = Some(file);
        } else if selected.is_some() {
            self.clear_form();
            self.notice =
                Some("This file is no longer in the current results.".into());
        }
        vec![]
    }
}
