//! Labels and summaries in the same vocabulary on both consoles.
use super::*;
use crate::{
    clock::{count, many},
    libraries::size,
};

/// File status under the title in the picker.
pub fn describe_file(file: &MarkerFile) -> String {
    file_words(file, None)
}

pub(super) fn file_words(file: &MarkerFile, live: Option<String>) -> String {
    let mut words = Vec::new();
    if file.reported {
        words.push("Timing reported".into());
    }
    if let Some(ms) = file.duration_ms {
        words.push(time(ms));
    }
    if let Some(text) = live {
        words.insert(0, text);
    } else if file.failed {
        words.push("Scan failed".into());
    } else if file.queued {
        words.push("Queued".into());
    } else if file.revision.is_none() {
        words.push("Needs inspection".into());
    } else if file.analyzed {
        words.push("Analyzed".into());
    } else {
        words.push("Checked".into());
    }
    if file.edited {
        words.push("Edited".into());
    }
    if file.suggestions != 0 {
        words.push(many(
            u64::from(file.suggestions),
            "suggestion",
            "suggestions",
        ));
    } else if file.revision.is_some() {
        words.push(many(
            u64::from(file.recognized),
            "recognized chapter",
            "recognized chapters",
        ));
    }
    words.join(" · ")
}

/// Only the reported action, issue and times are shown, never viewing data.
pub fn describe_report(report: &ReportedTiming) -> (String, String) {
    let kind = match report.kind {
        CueKind::Opening => "Opening",
        CueKind::Recap => "Recap",
        CueKind::Ending => "Ending",
        CueKind::Credits => "Credits",
    };
    let issue = match report.issue {
        TimingIssue::TooEarly => "Too early",
        TimingIssue::TooLate => "Too late",
        TimingIssue::MissedScene => "Missed scene",
    };
    let source = if !report.generated {
        "Reported skip"
    } else if matches!(report.issue, TimingIssue::MissedScene) {
        "Generated skip on hold"
    } else {
        "Generated skip"
    };
    (
        format!("{kind} · {issue}"),
        format!(
            "{} → {} · {source}",
            time(report.from_ms),
            time(report.to_ms)
        ),
    )
}

/// One authored or observed range.
pub fn segment_label(segment: &Segment) -> String {
    format!(
        "{} · {} – {}",
        name(segment.kind),
        time(segment.start_ms),
        time(segment.end_ms)
    )
}

/// Evidence stays distinct from any suggested skip. Unknown material only
/// enters the draft as a protected interval.
pub fn describe_suggestion(s: &Suggestion) -> String {
    let source = match s.evidence {
        Evidence::Recurrence => "Repeated across episodes",
        Evidence::Template => "Approved opening match",
        Evidence::Image => "Credit imagery",
        Evidence::Interruption => "Possible extra scene",
        Evidence::Uncertain => "Uncertain, keep playing",
    };
    let streams = match s.audio {
        Some(index) => format!("video {} · audio {index}", s.video),
        None => format!("video {} · no soundtrack", s.video),
    };
    let route = match s.safe {
        Some([from, to]) => {
            format!("Guarded jump {} → {}", time(from), time(to))
        }
        None => "No verified jump".to_owned(),
    };
    format!("{source} · {streams} · {route}")
}

/// What the player will offer under the server's current policy.
pub fn playback_lines(playback: &PlaybackCues) -> Vec<String> {
    let mut lines = vec![match playback.finish_at_ms {
        Some(ms) => format!("Continue Watching finishes at {}", time(ms)),
        None => "Continue Watching uses the configured percentage".into(),
    }];
    for offer in &playback.offers {
        let kind = match offer.kind {
            CueKind::Opening => "Skip opening",
            CueKind::Recap => "Skip recap",
            CueKind::Ending if !offer.scene => "Skip ending",
            CueKind::Credits | CueKind::Ending if offer.scene => {
                "Jump to scene"
            }
            _ => "Skip credits",
        };
        lines.push(format!(
            "{kind} · {} → {}",
            time(offer.from_ms),
            time(offer.to_ms)
        ));
    }
    for (i, scene) in playback.scenes.iter().enumerate() {
        let end = scene
            .end_ms
            .map(|ms| format!(" – {}", time(ms)))
            .unwrap_or_default();
        lines.push(format!(
            "Extra scene {} · {}{end}",
            i + 1,
            time(scene.onset_ms)
        ));
    }
    if playback.scene_hint {
        lines.push("A possible extra scene has no confirmed location.".into());
    }
    if playback.offers.is_empty() {
        lines.push("No skip buttons for this cut.".into());
    }
    lines
}

impl Editor {
    /// Do not invite someone to restart an inspection that is already running.
    pub fn inspection_help(&self) -> &'static str {
        match self.selected.as_ref() {
            Some(file) if file.queued => {
                "A new request replaces the pending scan for this file."
            }
            Some(file) if file.failed => {
                "A new request retries just this file."
            }
            _ => {
                "No published timings yet. Check chapters or analyze the file."
            }
        }
    }

    /// Counts always describe the library as a whole, even while filtering.
    pub fn coverage(&self) -> Vec<(&'static str, String)> {
        let Some(p) = &self.page else { return vec![] };
        let mut counts = vec![
            ("Files", count(p.total)),
            ("Files with reports", count(p.reported)),
            ("With chapters", count(p.with_chapters)),
            ("Recognized", count(p.recognized)),
            ("With suggestions", count(p.with_suggestions)),
            ("Cache used", size(p.cache_bytes)),
            ("Estimated analysis reads", size(p.estimated_read_bytes)),
        ];
        if p.status.is_some() {
            counts.insert(1, ("Inspected", count(p.checked)));
            counts.insert(2, ("Analyzed", count(p.analyzed)));
        }
        counts
    }

    /// Affected timings on this cut. Identical reports are grouped by the server.
    pub fn report_title(&self) -> Option<String> {
        let reports = &self.review.as_ref()?.reports;
        (!reports.is_empty()).then(|| {
            many(reports.len() as u64, "timing report", "timing reports")
        })
    }

    /// Explain how this file's reports can be resolved without losing work.
    pub fn report_help(&self) -> &'static str {
        if self.unsaved() {
            "Saving your draft clears all reports for this file. To keep the current timings, discard the draft before dismissing reports."
        } else if !self.busy() && !self.can_dismiss_reports() {
            "Refresh the file to check its latest reports."
        } else {
            "Check both ends of each reported skip. Edit and save to correct the timings, or dismiss the reports if the current timings are right."
        }
    }

    /// Each switch changes one independent policy choice.
    pub fn flags(&self) -> impl Iterator<Item = (Flag, &'static str, bool)> {
        [
            (Flag::Offers, "Show skip buttons and extra scenes"),
            (
                Flag::Completion,
                "Use verified endings for Continue Watching",
            ),
            (Flag::Analyze, "Analyze newly added files"),
            (Flag::Templates, "Use verified matches of approved openings"),
            (Flag::Paused, "Pause all scans"),
        ]
        .into_iter()
        .filter(|(flag, _)| self.series || *flag != Flag::Templates)
        .filter(|(flag, _)| {
            *flag != Flag::Paused
                || self.page.as_ref().is_some_and(|p| p.status.is_none())
        })
        .map(|(flag, label)| (flag, label, flag.get(&self.settings.policy)))
    }

    /// Values are kept as text while an operator is entering a number.
    pub fn schedule(&self) -> [(Field, &'static str, &str); 3] {
        [
            (Field::From, "From hour (UTC)", &self.settings.from),
            (Field::Until, "Until hour (UTC)", &self.settings.until),
            (Field::Cache, "Cache limit (MiB)", &self.settings.cache),
        ]
    }

    fn report_effect(&self) -> &'static str {
        if self.report_title().is_some() {
            " This clears the timing reports for this file."
        } else {
            ""
        }
    }

    /// Season counts include episodes outside the current search and page.
    pub fn season_summary(&self) -> Option<String> {
        let season = self.episode()?.season?;
        Some(format!(
            "Season {} · {} · {} estimated reads",
            season.number,
            many(season.files, "file", "files"),
            size(season.estimated_read_bytes),
        ))
    }

    /// Exact scope and cost before a maintenance request or a saved change.
    pub fn confirmation(&self) -> Option<(String, &'static str)> {
        let paused = if self.page.as_ref().is_some_and(|p| {
            p.status
                .as_ref()
                .map_or(p.policy.paused, |s| s.policy.paused)
        }) {
            " This library is paused. Choose Resume scans on the overview to start."
        } else {
            ""
        };
        Some(match self.confirm.as_ref()? {
            Confirmation::RetryFailed => {
                let failed = many(
                    self.page.as_ref()?.failed,
                    "failed file",
                    "failed files",
                );
                (
                    format!(
                        "Retry {failed} in this library? Only failed scans restart. Running and completed work stays in place.{paused}"
                    ),
                    "Retry failed",
                )
            }
            Confirmation::Library(mode) => {
                let page = self.page.as_ref()?;
                let all = many(page.total, "file", "files");
                match mode {
                    ScanMarkers::Analyze => (format!(
                        "Analyze this entire library of {all}? Estimated reads are {}. This replaces pending scans for these files. Saved edits stay in place.{paused}",
                        size(page.estimated_read_bytes)), "Analyze library"),
                    ScanMarkers::Chapters => (format!(
                        "Check chapter tables across this library of {all}? This replaces pending scans for these files. Saved edits stay in place.{paused}"), "Check library"),
                    ScanMarkers::Cancel => ("Cancel marker scans throughout this library? Existing results stay in place.".into(), "Cancel scans"),
                }
            }
            Confirmation::Season { file, mode, .. } => {
                let season = file.season?;
                let name = &file.name;
                let number = season.number;
                let files = many(season.files, "file", "files");
                let reads = size(season.estimated_read_bytes);
                match mode {
                    ScanMarkers::Analyze => (
                        format!(
                            "Analyze season {number} for “{name}”? This covers {files}, including files outside your search. Estimated reads are {reads}. This replaces pending scans for these files. Saved edits stay in place.{paused}"
                        ),
                        "Start season analysis",
                    ),
                    ScanMarkers::Cancel => (
                        format!(
                            "Cancel scans for season {number} of “{name}”? This covers {files}, including files outside your search. A full analysis would read an estimated {reads}. Existing results stay in place."
                        ),
                        "Confirm cancellation",
                    ),
                    ScanMarkers::Chapters => return None,
                }
            }
            Confirmation::DismissReports { .. } => {
                let count = self.report_title()?;
                let name = &self.selected.as_ref()?.name;
                let held = self.review.as_ref()?.reports.iter().any(|r| {
                    r.generated && matches!(r.issue, TimingIssue::MissedScene)
                });
                let release = if held {
                    " A held skip may become available again."
                } else {
                    ""
                };
                (
                    format!(
                        "Keep the current timings for “{name}” and dismiss {count}? Confirm only after checking every reported skip.{release}"
                    ),
                    "Keep timings and dismiss",
                )
            }
            Confirmation::Change(MarkerChange::ApproveTheme {
                start_ms,
                end_ms,
            }) => (
                format!(
                    "Use the opening at {} – {} as a reference for this series? Each episode must match independently.",
                    time(*start_ms),
                    time(*end_ms)
                ),
                "Approve opening",
            ),
            Confirmation::Change(MarkerChange::Reset) => (
                format!(
                    "Discard the file override and restore inherited markers? Unsaved changes will be lost.{}",
                    self.report_effect()
                ),
                "Restore inherited markers",
            ),
            Confirmation::Change(MarkerChange::Undo) => (
                format!(
                    "Undo the last saved edit on this file? Unsaved changes will be lost.{}",
                    self.report_effect()
                ),
                "Undo saved edit",
            ),
            _ => return None,
        })
    }
}
