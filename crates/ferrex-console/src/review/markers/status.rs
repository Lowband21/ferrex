//! The same label and the same decision about what can be done next on
//! both consoles. Track a request separately from all work in its library.
mod poll;
use super::*;
use crate::clock::{count, lasting};
pub(super) use poll::Poll;

/// Presentation for an overview or an individual file. The fraction counts
/// terminal outcomes for one request. A worker phase is never a percentage.
#[derive(Debug, Default)]
#[allow(missing_docs)]
pub struct ScanStatus {
    pub title: String,
    pub detail: String,
    pub progress: Option<(u64, u64)>,
    pub counts: String,
    pub working: Option<String>,
    pub issue: Option<String>,
    pub updated: String,
    pub paused: bool,
    pub can_retry: bool,
    pub can_pause: bool,
    pub recent: Vec<String>,
    pub warning: bool,
}

impl ScanStatus {
    /// Count terminal outcomes. Keep early progress visible on large
    /// queues and reserve 100% for the final published outcome.
    pub fn meter(&self) -> Option<(u64, u64, String)> {
        let (done, total) = self.progress.filter(|(d, t)| *t > 0 && d <= t)?;
        let tenths = u128::from(done) * 1_000 / u128::from(total);
        let percent = if done > 0 && tenths == 0 {
            "<0.1%".to_owned()
        } else if tenths.is_multiple_of(10) {
            format!("{}%", tenths / 10)
        } else {
            format!("{}.{}%", tenths / 10, tenths % 10)
        };
        Some((
            done,
            total,
            format!("{} of {} · {percent}", count(done), count(total)),
        ))
    }
}

fn short_time(seconds: u64) -> String {
    if (60..3600).contains(&seconds) {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        lasting(seconds)
    }
}

fn stage(phase: MarkerStage) -> &'static str {
    match phase {
        MarkerStage::Reading => "Opening media",
        MarkerStage::Chapters => "Reading chapters",
        MarkerStage::Opening => "Analyzing opening",
        MarkerStage::Credits => "Analyzing credits",
        MarkerStage::Matching => "Comparing episodes",
        MarkerStage::Saving => "Saving results",
    }
}

fn remedy(issue: MarkerFailure) -> &'static str {
    match issue {
        MarkerFailure::Source => {
            "Cannot read the source. Check the mount and file permissions."
        }
        MarkerFailure::Changed => {
            "The file changed. Refresh its library entry before retrying."
        }
        MarkerFailure::Header => {
            "Cannot read the media header or chapter table. Check the file with ffprobe."
        }
        MarkerFailure::Sidecar => {
            "Check the local .ferrex.json file and its marker times."
        }
        MarkerFailure::Decode => {
            "The decoder could not finish. Check the streams and FFmpeg on the server."
        }
        MarkerFailure::Opening => {
            "The opening could not be analyzed. The ending results were kept."
        }
        MarkerFailure::Credits => {
            "The credits could not be analyzed. The opening results were kept."
        }
        MarkerFailure::Timeout => {
            "The scan timed out. Check storage and decoder load before retrying."
        }
        MarkerFailure::Storage => {
            "The server could not read or save scan data. Check the database."
        }
        MarkerFailure::Unavailable => {
            "Check file access and decoding on the server."
        }
        MarkerFailure::Interrupted => {
            "The last attempt lost contact with the worker. Retry when the server is ready."
        }
        MarkerFailure::Unsupported => {
            "Local analysis needs a Linux server and a supported audio or video stream."
        }
    }
}

fn kind(work: MarkerKind) -> &'static str {
    match work {
        MarkerKind::Import => "Inspection",
        MarkerKind::Chapters => "Chapter check",
        MarkerKind::Analyze => "Analysis",
        MarkerKind::Match => "Theme matching",
    }
}

fn name(run: &MarkerRun) -> &'static str {
    match (run.scope, run.kind) {
        (MarkerScope::Library, MarkerKind::Analyze) => "Library analysis",
        (MarkerScope::Library, _) => "Library chapter check",
        (MarkerScope::Season, MarkerKind::Analyze) => "Season analysis",
        (MarkerScope::Season, _) => "Season chapter check",
        (MarkerScope::File, MarkerKind::Analyze) => "File analysis",
        (MarkerScope::File, _) => "File chapter check",
    }
}

fn summary(run: &MarkerRun) -> String {
    let mut result =
        format!("{} · {} succeeded", name(run), count(run.completed));
    if run.failed > 0 {
        result.push_str(&format!(" · {} failed", count(run.failed)));
    }
    if run.pending > 0 {
        result.push_str(&format!(" · {} remaining", count(run.pending)));
    }
    let removed = run
        .total
        .saturating_sub(run.completed + run.pending + run.failed);
    if removed > 0 {
        result
            .push_str(&format!(" · {} cancelled or replaced", count(removed)));
    }
    if run.carried_over {
        result.push_str(" · remaining work at upgrade");
    }
    result
}

fn hold(s: &MarkerStatus) -> Option<(&'static str, String)> {
    if s.policy.paused {
        return Some(("Scans paused","Resume scans in the library overview to continue without starting over.".into()));
    }
    if s.pending() == 0 {
        return None;
    }
    if let Some(seconds) = s.opens_in_secs {
        return Some((
            "Outside scan hours",
            format!(
                "The next window opens at {:02}:00 UTC, in about {}. Change the hours in Library settings to start sooner.",
                s.policy.from_hour,
                lasting(seconds.max(1))
            ),
        ));
    }
    Some(match s.worker {
        MarkerWorker::Playback=>("Waiting for playback","Scans resume automatically after playback and its buffer become idle. Allow up to two minutes.".into()),
        MarkerWorker::Converting=>("Waiting for conversion","Scans resume when the server finishes converting media.".into()),
        MarkerWorker::Testing=>("Waiting for a hardware test","Scans resume after the server finishes testing its video hardware.".into()),
        MarkerWorker::OtherWork=>("Working on another library","One worker handles scans across libraries. This queue is saved.".into()),
        MarkerWorker::Storage=>("Cannot read the queue","The server will retry automatically. Check its database connection if this continues.".into()),
        MarkerWorker::Offline=>("Scan worker unavailable","The server has no recent signal from the scan worker. Check the server logs.".into()),
        MarkerWorker::Ready=>return None,
    })
}

fn file_state(s: &MarkerStatus, job: &MarkerJobInfo, stale: bool) -> String {
    if stale {
        return "Status out of date".into();
    }
    if job.state == MarkerJobState::Failed {
        return "Scan failed".into();
    }
    if s.policy.paused {
        return "Paused".into();
    }
    if let Some(a) = s.active.as_ref().filter(|a| a.file_id == job.file_id) {
        return stage(a.stage).to_owned();
    }
    match job.state {
        MarkerJobState::Retrying => {
            format!("Retry in {}", short_time(job.delay_secs))
        }
        MarkerJobState::Indexing => "Waiting for indexing".into(),
        MarkerJobState::Leased => "Waiting for worker confirmation".into(),
        MarkerJobState::Waiting => hold(s).map_or_else(
            || format!("{} queued", kind(job.kind)),
            |(title, _)| title.into(),
        ),
        MarkerJobState::Failed => "Scan failed".into(),
    }
}

impl Editor {
    /// The filter persists through paging and edits, including an empty result.
    pub fn failed_only(&self) -> bool {
        self.current.failed
    }

    /// Filtering needs a server that understands the failed-only query.
    pub fn can_filter_failures(&self) -> bool {
        self.failed_only()
            || self
                .page
                .as_ref()
                .and_then(|p| p.status.as_ref())
                .is_some_and(|s| s.failed > 0)
    }

    /// A file's place in the scan along with its latest published results.
    pub fn file_label(&self, file: &MarkerFile) -> String {
        let state = self
            .page
            .as_ref()
            .and_then(|p| p.status.as_ref())
            .and_then(|s| {
                s.jobs
                    .iter()
                    .find(|j| j.file_id == file.file_id)
                    .map(|j| file_state(s, j, self.poll.stale()))
            });
        shown::file_words(file, state)
    }

    /// Show a reason to wait, the current operation or the outcome, never
    /// reporting how much of a fresh request ran from historical coverage.
    pub fn scan_status(&self) -> Option<ScanStatus> {
        let page = self.page.as_ref()?;
        let Some(s) = &page.status else {
            if self.selected.is_some() {
                return None;
            }
            return Some(ScanStatus{
                title:if page.policy.paused{"Scans paused"}else{"Scan queue"}.into(),
                detail:if page.policy.paused {
                    "Turn off Pause all scans in Library settings and save to resume the existing queue."
                }else{"This server reports combined counts. Refresh to check again."}.into(),
                counts:format!("{} pending · {} failed",count(page.queued),count(page.failed)),
                paused:page.policy.paused,..Default::default()
            });
        };
        let mut view = ScanStatus {
            paused: s.policy.paused,
            can_pause: true,
            can_retry: s.failed > 0,
            updated: self.poll.freshness(),
            ..Default::default()
        };
        if let Some(file) = &self.selected {
            let job = s.jobs.iter().find(|j| j.file_id == file.file_id)?;
            view.title = file_state(s, job, self.poll.stale());
            view.counts = kind(job.kind).to_owned();
            if job.attempts > 0 {
                view.counts
                    .push_str(&format!(" · Attempt {} of 4", job.attempts));
            }
            if job.state == MarkerJobState::Failed {
                view.warning = true;
                view.detail =
                    "Check the cause, then run the scan again for this file."
                        .into();
            } else if let Some((_, why)) = hold(s) {
                view.detail = why;
            } else if job.state == MarkerJobState::Indexing {
                view.detail =
                    "Ferrex needs an unambiguous catalog match for this cut."
                        .into();
            } else if let Some(a) =
                s.active.as_ref().filter(|a| a.file_id == file.file_id)
                && !self.poll.stale()
            {
                view.working =
                    Some(format!("Working for {}", short_time(a.elapsed_secs)));
            } else if job.state == MarkerJobState::Waiting {
                view.detail =
                    "Waiting for an available worker. You can leave this page."
                        .into();
            }
            view.issue = job.issue.map(|why| remedy(why).to_owned());
            return Some(view);
        }

        let mut pieces = Vec::new();
        if s.leased > 0 {
            let live = u64::from(
                s.active.is_some() && !self.poll.stale() && !s.policy.paused,
            );
            if live > 0 {
                pieces.push("1 running".to_owned());
            }
            if s.leased > live {
                pieces.push(format!(
                    "{} awaiting confirmation",
                    count(s.leased - live)
                ));
            }
        }
        if s.waiting > 0 {
            pieces.push(format!("{} waiting", count(s.waiting)));
        }
        if s.retrying > 0 {
            pieces.push(format!("{} retrying", count(s.retrying)));
        }
        if s.indexing > 0 {
            pieces.push(format!("{} waiting for indexing", count(s.indexing)));
        }
        if s.failed > 0 {
            pieces.push(format!("{} failed", count(s.failed)));
        }
        if !pieces.is_empty() {
            view.counts = format!("Library queue · {}", pieces.join(" · "));
        }
        if let Some(secs) = s.next_retry_secs {
            view.counts.push_str(&format!(
                " · next retry eligible in {}",
                short_time(secs.max(1))
            ));
        }
        if let Some(a) = s
            .active
            .as_ref()
            .filter(|_| !self.poll.stale() && !s.policy.paused)
        {
            view.working = Some(format!(
                "{} · {} · {}",
                stage(a.stage),
                a.name,
                short_time(a.elapsed_secs)
            ));
        }
        view.issue = s.example_issue.map(|why| {
            let source = if s.failed > 0 {
                "Example failure"
            } else {
                "Pending retry"
            };
            format!("{source} · {}", remedy(why))
        });
        // Keep the bulk meter while a smaller rescan goes first. A replaced
        // file is neither pending nor processed for the original request.
        let focus = s
            .runs
            .iter()
            .filter(|r| r.pending > 0)
            .min_by_key(|r| match r.scope {
                MarkerScope::Library => 0,
                MarkerScope::Season => 1,
                MarkerScope::File => 2,
            })
            .or_else(|| (s.pending() == 0).then(|| s.runs.first()).flatten());
        if let Some(run) = focus {
            let done = run.completed + run.failed;
            let total = done + run.pending;
            if total > 0 && total <= run.total {
                view.progress = Some((done, total));
            }
            view.detail = summary(run);
        }
        // Remember the latest library result even when the worker is busy
        // with imports, matching, or a different file.
        view.recent = s
            .runs
            .iter()
            .filter(|r| {
                Some(*r) != focus
                    && (r.pending > 0 || r.scope == MarkerScope::Library)
            })
            .map(summary)
            .collect();
        if let Some((title, why)) = hold(s) {
            view.title = title.to_owned();
            view.warning = matches!(
                s.worker,
                MarkerWorker::Offline | MarkerWorker::Storage
            ) && !view.paused
                && s.opens_in_secs.is_none();
            if !view.detail.is_empty() {
                view.recent.insert(0, std::mem::take(&mut view.detail));
            }
            view.detail = if view.paused {
                "Resume scans to continue the queue. This pause also applies to manual chapter checks and analysis.".into()
            } else {
                why
            };
        } else if s.pending() == 0 {
            view.title = if s.failed > 0 {
                "Scans need attention"
            } else if focus.is_some_and(|r| r.completed == r.total) {
                "Scan complete"
            } else if focus.is_some() {
                "Scan stopped"
            } else {
                "No scans waiting"
            }
            .into();
            view.warning = s.failed > 0;
            if view.detail.is_empty() && s.failed == 0 {
                view.detail="Check chapters for named timings or analyze the media to look for more.".into();
            }
        } else if s.waiting + s.leased == 0 {
            if s.retrying > 0 {
                view.title = "Waiting to retry".into();
            } else {
                view.title = "Waiting for indexing".into();
                if !view.detail.is_empty() {
                    view.recent.insert(0, std::mem::take(&mut view.detail));
                }
                view.detail="Files need a unique catalog match before scanning can begin.".into();
            }
        } else if let Some(active) = &s.active {
            // Do not borrow the mode of an unrelated request. A single-file
            // analysis may jump ahead of a library of chapter checks.
            view.title = match s
                .jobs
                .iter()
                .find(|j| j.file_id == active.file_id)
                .map(|j| j.kind)
            {
                Some(MarkerKind::Analyze) => "Analyzing media",
                Some(MarkerKind::Chapters) => "Checking chapters",
                Some(MarkerKind::Import) => "Inspecting media",
                Some(MarkerKind::Match) => "Matching themes",
                None => "Scan in progress",
            }
            .into();
        } else if s.leased > 0 && s.waiting == 0 {
            view.title = "Awaiting worker confirmation".into();
            if !view.detail.is_empty() {
                view.recent.insert(0, std::mem::take(&mut view.detail));
            }
            view.detail="An existing claim must finish or expire. Unconfirmed claims expire within two minutes.".into();
        } else {
            view.title = "Waiting for the scan worker".into();
            if let Some(age) = s.oldest_secs {
                if !view.detail.is_empty() {
                    view.detail.push_str(" · ");
                }
                view.detail
                    .push_str(&format!("Oldest request {} ago", lasting(age)));
            }
        }
        if self.poll.stale() {
            view.title = "Scan status out of date".into();
            view.warning = true;
            view.working = None;
            view.can_retry = false;
            view.can_pause = false;
        }
        Some(view)
    }
}
