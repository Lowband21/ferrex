//! Playback marker review for regular Films and Series. A preview is bound
//! to a file revision and the exact map that the server evaluated.
mod edge;
mod form;
mod shown;
mod status;
pub use status::ScanStatus;

pub use edge::{Edge, Frame};
pub use form::{Draft, Field, Flag, KINDS, Row, Settings, name, time};
pub use shown::{
    describe_file, describe_report, describe_suggestion, playback_lines,
    segment_label,
};

use super::{About, Ask, Method, Request, Trouble};
use ferrex_api_types::api::routes::v1::admin::playback_markers::{
    FILE, LIBRARY, STATUS,
};
pub use ferrex_api_types::api::types::playback::markers::{
    CueKind, EditMarkers, Evidence, MarkerActive, MarkerChange, MarkerFailure,
    MarkerFile, MarkerJobInfo, MarkerJobState, MarkerKind, MarkerLibrary,
    MarkerMaintenance, MarkerMap, MarkerPolicy, MarkerReview, MarkerRun,
    MarkerScope, MarkerSeason, MarkerStage, MarkerStatus, MarkerWorker,
    ReportedTiming, ScanMarkers, Segment, SegmentKind, Suggestion, TimingIssue,
};
use ferrex_model::playback::cues::{MAX_CUES, PlaybackCues};
use uuid::Uuid;

#[cfg(test)]
mod tests;

/// Commands from the web and desktop consoles.
#[derive(Debug, Clone)]
#[allow(missing_docs)]
pub enum Action {
    Open(Uuid),
    Overview,
    Query(String),
    Find,
    Next,
    Select(Uuid),
    Refresh,
    Pause(bool),
    Failures(bool),
    RetryFailed,
    Toggle(Flag, bool),
    Type(Field, String),
    Audition(Field),
    UseFrame(usize),
    Listen,
    StopListening,
    SaveSettings,
    Scan(ScanMarkers),
    Season(ScanMarkers),
    ConfirmSeason(u64),
    Add(SegmentKind),
    ChangeKind(usize, SegmentKind),
    Remove(usize),
    Split(usize),
    Suggestion(usize),
    Chapter(usize),
    Clear,
    Preview,
    Save,
    Approve,
    DismissReports,
    Undo,
    Reset,
    Confirm,
    Cancel,
}

impl Action {
    /// Leaving a modified draft uses the console's regular discard question.
    pub(crate) fn navigates(&self) -> bool {
        matches!(
            self,
            Self::Open(_)
                | Self::Overview
                | Self::Find
                | Self::Next
                | Self::Select(_)
                | Self::Refresh
                | Self::Failures(_)
        )
    }
}

/// The filter and cursor that produced a page. The search box can contain
/// a different, unsubmitted query while an administrator works on a file.
#[derive(Debug, Clone, Default)]
struct Page {
    query: String,
    after: Option<Uuid>,
    failed: bool,
}

impl Page {
    fn path(&self, library: Uuid) -> String {
        let mut path = LIBRARY.replace("{library_id}", &library.to_string());
        let mut params = Vec::new();
        if !self.query.is_empty() {
            params.push(format!("q={}", crate::escape(&self.query)));
        }
        if let Some(after) = self.after {
            params.push(format!("after={after}"));
        }
        if self.failed {
            params.push("failed=true".to_owned());
        }
        if !params.is_empty() {
            path.push('?');
            path.push_str(&params.join("&"));
        }
        path
    }
}

#[derive(Debug)]
enum Pending {
    List(Page),
    Maintenance(MarkerMaintenance),
    Read(Uuid),
    Write(Uuid, EditMarkers),
    Edge {
        id: Uuid,
        revision: Uuid,
        at_ms: u64,
        field: Field,
    },
}

#[derive(Debug)]
enum Confirmation {
    Library(ScanMarkers),
    RetryFailed,
    Season {
        ticket: u64,
        file: MarkerFile,
        mode: ScanMarkers,
    },
    Change(MarkerChange),
    DismissReports {
        file: Uuid,
        revision: Uuid,
    },
}

#[derive(Debug)]
struct Preview {
    revision: Uuid,
    map: MarkerMap,
    playback: PlaybackCues,
}

/// One library or one file at a time. Switching invalidates all outstanding
/// answers. Typed times and maintenance controls stay local until submitted.
#[derive(Default, Debug)]
pub struct Editor {
    serial: u64,
    poll: status::Poll,
    library: Option<Uuid>,
    suspended: bool,
    series: bool,
    pending: Option<Pending>,
    confirm: Option<Confirmation>,
    preview: Option<Preview>,
    edge: Option<Edge>,
    current: Page,
    modified: bool,
    // A 409 may mean another report has arrived since the operator read this file.
    file_conflict: bool,
    /// Text in the search box.
    pub query: String,
    /// Counts and the current page of files.
    pub page: Option<MarkerLibrary>,
    /// Selection remains visible even if this file still needs a scan.
    pub selected: Option<MarkerFile>,
    /// Current cut as last confirmed by the server.
    pub review: Option<MarkerReview>,
    /// Editable, whole-file replacement.
    pub draft: Draft,
    /// Library controls.
    pub settings: Settings,
    /// Latest result or local validation error.
    pub notice: Option<String>,
}

impl Editor {
    pub(crate) fn close(&mut self) {
        *self = Self {
            poll: self.poll.reset(),
            serial: self.serial.wrapping_add(1),
            ..Self::default()
        };
    }

    /// Losing a library retires its requests immediately. Keep any unsaved
    /// edits subject to the normal discard question before switching.
    pub(crate) fn suspend(&mut self) {
        if !self.modified {
            self.close();
        } else {
            self.serial = self.serial.wrapping_add(1);
            self.poll.cancel();
            self.pending = None;
            self.confirm = None;
            self.edge = None;
            self.preview = None;
        }
        self.suspended = true;
    }

    /// A later directory refresh must not silently select another library.
    pub(crate) fn suspended(&self) -> bool {
        self.suspended
    }

    pub(super) fn open(&mut self, library: Uuid, series: bool) -> Vec<Request> {
        self.close();
        self.library = Some(library);
        self.series = series;
        self.act(Action::Find)
    }

    /// Selected library, including while its first page is on the way.
    pub fn library(&self) -> Option<Uuid> {
        self.library
    }

    /// One request may be outstanding at a time in this editor.
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// The form holds unpublished changes.
    pub fn unsaved(&self) -> bool {
        self.modified
    }

    /// The current preview result. No preview is itself a saved edit.
    pub fn preview(&self) -> Option<&PlaybackCues> {
        self.preview.as_ref().map(|p| &p.playback)
    }

    /// The complete map that would be saved, including protected material.
    pub fn preview_map(&self) -> Option<&MarkerMap> {
        self.preview.as_ref().map(|p| &p.map)
    }

    // An episode can be queued before its first inspection. The library
    // page supplies its scope, even when there is no marker review yet.
    fn episode(&self) -> Option<&MarkerFile> {
        let page = self.page.as_ref()?;
        let file = self.selected.as_ref()?;
        let season = file.season?;
        (self.series
            && !self.file_conflict
            && Some(page.library_id) == self.library
            && page.files.contains(file)
            && !season.series_id.is_nil()
            && season.number > 0
            && season.files > 0
            && self.review.as_ref().is_none_or(|r| {
                r.file_id == file.file_id && Some(r.revision) == file.revision
            }))
        .then_some(file)
    }

    /// Bind a season confirmation to this prompt, even if an older button
    /// event is delivered after cancelling and opening a different prompt.
    pub fn confirmation_action(&self) -> Action {
        match &self.confirm {
            Some(Confirmation::Season { ticket, .. }) => {
                Action::ConfirmSeason(*ticket)
            }
            _ => Action::Confirm,
        }
    }

    /// A dismissal keeps the published markers. Never drop a draft, dismiss
    /// unseen reports after a scan, or transfer the decision to another file.
    pub fn can_dismiss_reports(&self) -> bool {
        !self.busy()
            && !self.modified
            && !self.file_conflict
            && self.preview.is_none()
            && self.edge.is_none()
            && self.review.as_ref().is_some_and(|r| {
                !r.reports.is_empty()
                    && self.selected.as_ref().is_some_and(|s| {
                        s.file_id == r.file_id
                            && s.revision == Some(r.revision)
                            && s.reported
                    })
            })
    }

    /// Only a saved opening on this exact cut is eligible as a reference.
    pub fn reference(&self) -> Option<Segment> {
        let review = self.review.as_ref()?;
        if !self.series || self.modified || review.changed_cut {
            return None;
        }
        let mut openings = review
            .saved
            .as_ref()?
            .segments
            .iter()
            .copied()
            .filter(|s| s.kind == SegmentKind::Opening);
        let first = openings.next()?;
        openings.next().is_none().then_some(first)
    }

    fn clear_form(&mut self) {
        self.edge = None;
        self.confirm = None;
        self.preview = None;
        self.selected = None;
        self.review = None;
        self.file_conflict = false;
        self.draft = Draft::default();
        self.modified = false;
        if let Some(page) = &self.page {
            self.settings = page.policy.clone().into();
        }
    }

    fn request(
        &mut self,
        about: About,
        path: String,
        body: Option<String>,
        pending: Pending,
    ) -> Request {
        self.serial = self.serial.wrapping_add(1);
        self.poll.cancel();
        self.pending = Some(pending);
        Request {
            ask: Ask::Review(self.serial, about),
            method: if body.is_some() {
                Method::Post
            } else {
                Method::Get
            },
            path,
            body,
        }
    }

    fn maintain(
        &mut self,
        change: MarkerMaintenance,
    ) -> Result<Request, String> {
        let library = self.library.ok_or("Choose a library.")?;
        let body = serde_json::to_string(&change)
            .map_err(|_| "Could not send this change.")?;
        Ok(self.request(
            About::MarkerLibrary,
            self.current.path(library),
            Some(body),
            Pending::Maintenance(change),
        ))
    }

    fn submit(&mut self, change: MarkerChange) -> Result<Request, String> {
        let review = self.review.as_ref().ok_or("Read this file first.")?;
        let id = review.file_id;
        let edit = EditMarkers {
            revision: review.revision,
            change,
        };
        let body = serde_json::to_string(&edit)
            .map_err(|_| "Could not send this change.")?;
        Ok(self.request(
            About::MarkerFile,
            FILE.replace("{file_id}", &id.to_string()),
            Some(body),
            Pending::Write(id, edit),
        ))
    }

    fn select(&mut self, file: MarkerFile) -> Option<Request> {
        self.clear_form();
        let id = file.file_id;
        let revision = file.revision;
        self.selected = Some(file);
        // A newly queued file has no published review yet. Keep the scan
        // controls visible without probing a file endpoint that returns 404.
        revision?;
        Some(self.request(
            About::MarkerFile,
            FILE.replace("{file_id}", &id.to_string()),
            None,
            Pending::Read(id),
        ))
    }

    /// Process exactly one host event. Never allow a stale save or a second
    /// outstanding edit, even if a host delivers an old button event.
    pub fn act(&mut self, action: Action) -> Vec<Request> {
        if self.busy()
            || self.library.is_none()
            || matches!(action, Action::DismissReports)
                && !self.can_dismiss_reports()
        {
            return vec![];
        }
        self.notice = None;
        match self.handle(action) {
            Ok(Some(request)) => vec![request],
            Ok(None) => vec![],
            Err(message) => {
                self.notice = Some(message);
                vec![]
            }
        }
    }

    fn handle(&mut self, action: Action) -> Result<Option<Request>, String> {
        let library = self.library.ok_or("Choose a library.")?;
        match action {
            Action::ConfirmSeason(ticket) => {
                let Some(Confirmation::Season {
                    ticket: expected,
                    file,
                    mode,
                }) = &self.confirm
                else {
                    return Ok(None);
                };
                if ticket != *expected || ticket != self.serial {
                    return Ok(None);
                }
                let Some(season) =
                    file.season.filter(|_| self.episode() == Some(file))
                else {
                    self.confirm = None;
                    return Err("Refresh this file to check its season.".into());
                };
                let change = MarkerMaintenance::Season {
                    file_id: file.file_id,
                    series_id: season.series_id,
                    number: season.number,
                    mode: *mode,
                };
                self.confirm = None;
                return self.maintain(change).map(Some);
            }
            Action::Listen | Action::StopListening => return Ok(None),
            Action::UseFrame(index) => {
                return self.choose_frame(index).map(|()| None);
            }
            _ => self.edge = None,
        }
        if !matches!(action, Action::Confirm) {
            self.confirm = None;
        }
        if !matches!(action, Action::Save) {
            self.preview = None;
        }
        match action {
            Action::Open(_) => {} // handled by the library picker
            Action::Audition(field) => return self.audition(field).map(Some),
            Action::Cancel => {}
            Action::Overview => self.clear_form(),
            Action::Query(text) => self.query = text,
            Action::Refresh => {
                // Scan state lives on the library row. Refresh those counts
                // before reading the selected file's current revision.
                if self.selected.is_none() {
                    self.clear_form();
                }
                return Ok(Some(self.request(
                    About::MarkerLibrary,
                    self.current.path(library),
                    None,
                    Pending::List(self.current.clone()),
                )));
            }
            Action::Pause(paused) => {
                let Some(status) =
                    self.page.as_ref().and_then(|p| p.status.as_ref())
                else {
                    return Ok(None);
                };
                if self.modified
                    || self.selected.is_some()
                    || status.policy.paused == paused
                {
                    return Ok(None);
                }
                return self
                    .maintain(MarkerMaintenance::Pause { paused })
                    .map(Some);
            }
            Action::RetryFailed => {
                if !self.modified
                    && self.selected.is_none()
                    && self
                        .page
                        .as_ref()
                        .is_some_and(|p| p.failed > 0 && p.status.is_some())
                {
                    self.confirm = Some(Confirmation::RetryFailed);
                }
            }
            Action::Failures(enabled) => {
                if enabled && !self.can_filter_failures() {
                    return Ok(None);
                }
                // A failed file may be outside the current search or page.
                let page = Page {
                    failed: enabled,
                    ..Default::default()
                };
                self.query.clear();
                self.clear_form();
                return Ok(Some(self.request(
                    About::MarkerLibrary,
                    page.path(library),
                    None,
                    Pending::List(page),
                )));
            }
            Action::Find | Action::Next => {
                let more = matches!(action, Action::Next);
                let query = self.query.trim().to_owned();
                if query.len() > 256 || query.contains('\0') {
                    return Err(
                        "Use a shorter file name for the search.".into()
                    );
                }
                let after = if more && query == self.current.query {
                    Some(
                        self.page
                            .as_ref()
                            .and_then(|p| p.next)
                            .ok_or("There are no more files.")?,
                    )
                } else {
                    None
                };
                let page = Page {
                    query,
                    after,
                    failed: self.current.failed,
                };
                self.clear_form();
                return Ok(Some(self.request(
                    About::MarkerLibrary,
                    page.path(library),
                    None,
                    Pending::List(page),
                )));
            }
            Action::Select(id) => {
                let file = self
                    .page
                    .as_ref()
                    .and_then(|p| p.files.iter().find(|f| f.file_id == id))
                    .cloned()
                    .ok_or("Refresh the file list.")?;
                return Ok(self.select(file));
            }
            Action::Toggle(flag, on) if self.selected.is_none() => {
                flag.set(&mut self.settings.policy, on);
                self.changed_settings();
            }
            Action::Type(
                field @ (Field::From | Field::Until | Field::Cache),
                value,
            ) if self.selected.is_none() => {
                match field {
                    Field::From => self.settings.from = value,
                    Field::Until => self.settings.until = value,
                    _ => self.settings.cache = value,
                }
                self.changed_settings();
            }
            Action::SaveSettings
                if self.selected.is_none() && self.page.is_some() =>
            {
                let policy = self.settings.read()?;
                let change =
                    if self.page.as_ref().is_some_and(|p| p.status.is_some()) {
                        MarkerMaintenance::Configure { policy }
                    } else {
                        MarkerMaintenance::Settings { policy }
                    };
                return self.maintain(change).map(Some);
            }
            Action::Season(
                mode @ (ScanMarkers::Analyze | ScanMarkers::Cancel),
            ) => {
                let file = self
                    .episode()
                    .ok_or("Choose an episode with a known season.")?
                    .clone();
                self.serial = self.serial.wrapping_add(1);
                self.confirm = Some(Confirmation::Season {
                    ticket: self.serial,
                    file,
                    mode,
                });
            }
            Action::Scan(mode) if self.page.is_some() => {
                if let Some(file) = &self.selected {
                    let file_id = Some(file.file_id);
                    return self
                        .maintain(MarkerMaintenance::Scan { file_id, mode })
                        .map(Some);
                }
                if self.modified {
                    return Err(
                        "Save the library settings before scheduling work."
                            .into(),
                    );
                }
                self.confirm = Some(Confirmation::Library(mode));
            }
            Action::Confirm => match self.confirm.take() {
                Some(Confirmation::RetryFailed) => {
                    return self
                        .maintain(MarkerMaintenance::RetryFailed)
                        .map(Some);
                }
                Some(Confirmation::Library(mode)) => {
                    return self
                        .maintain(MarkerMaintenance::Scan {
                            file_id: None,
                            mode,
                        })
                        .map(Some);
                }
                Some(Confirmation::Change(change)) => {
                    return self.submit(change).map(Some);
                }
                Some(Confirmation::DismissReports { file, revision }) => {
                    if !self.can_dismiss_reports()
                        || !self.review.as_ref().is_some_and(|r| {
                            r.file_id == file && r.revision == revision
                        })
                    {
                        return Err(
                            "Refresh this file and check the current reports."
                                .into(),
                        );
                    }
                    return self.submit(MarkerChange::DismissReports).map(Some);
                }
                Some(Confirmation::Season { .. }) | None => {}
            },
            Action::Preview => {
                let review = self.review.as_ref().ok_or("Choose a file.")?;
                let map = self.draft.read(review.duration_ms)?;
                return self.submit(MarkerChange::Preview { map }).map(Some);
            }
            Action::Save => {
                let Some(preview) = self.preview.take() else {
                    return Ok(None);
                };
                let review = self.review.as_ref().ok_or("Choose a file.")?;
                if preview.revision != review.revision
                    || self.draft.read(review.duration_ms)? != preview.map
                {
                    return Err("Preview this version before saving.".into());
                }
                return self
                    .submit(MarkerChange::Save { map: preview.map })
                    .map(Some);
            }
            Action::Approve => {
                let s = self
                    .reference()
                    .ok_or("Save a single opening on this cut first.")?;
                self.confirm =
                    Some(Confirmation::Change(MarkerChange::ApproveTheme {
                        start_ms: s.start_ms,
                        end_ms: s.end_ms,
                    }));
            }
            Action::DismissReports => {
                if let Some(r) = &self.review {
                    self.confirm = Some(Confirmation::DismissReports {
                        file: r.file_id,
                        revision: r.revision,
                    });
                }
            }
            Action::Undo
                if self.review.as_ref().is_some_and(|r| r.can_undo) =>
            {
                self.confirm = Some(Confirmation::Change(MarkerChange::Undo));
            }
            Action::Reset
                if self.review.as_ref().is_some_and(|r| r.saved.is_some()) =>
            {
                self.confirm = Some(Confirmation::Change(MarkerChange::Reset));
            }
            edit if self.review.is_some() => self.edit(edit)?,
            _ => {}
        }
        Ok(None)
    }

    fn changed_settings(&mut self) {
        self.modified = self.page.as_ref().is_some_and(|page| {
            self.settings != Settings::from(page.policy.clone())
        });
    }

    fn edit(&mut self, action: Action) -> Result<(), String> {
        let Some(review) = self.review.as_ref() else {
            return Ok(());
        };
        let rows = &mut self.draft.rows;
        match action {
            Action::Type(Field::Start(i), value) => {
                rows.get_mut(i).ok_or("Check the row.")?.start = value
            }
            Action::Type(Field::End(i), value) => {
                rows.get_mut(i).ok_or("Check the row.")?.end = value
            }
            Action::Type(Field::Finish, value) => self.draft.finish = value,
            Action::ChangeKind(i, kind) => {
                rows.get_mut(i).ok_or("Check the row.")?.kind = kind
            }
            Action::Remove(i) if i < rows.len() => {
                rows.remove(i);
            }
            Action::Clear => self.draft = Draft::default(),
            Action::Add(kind) if rows.len() < MAX_CUES => {
                rows.push(Row {
                    kind,
                    start: String::new(),
                    end: String::new(),
                });
            }
            Action::Split(i) if rows.len() < MAX_CUES => self.draft.split(i)?,
            Action::Suggestion(i) => {
                let s =
                    review.suggestions.get(i).ok_or("Check the suggestion.")?;
                let mut segment = s.segment;
                if s.evidence == Evidence::Uncertain {
                    segment.kind = SegmentKind::Protected;
                }
                self.draft.add(segment);
            }
            Action::Chapter(i) => self
                .draft
                .add(*review.chapters.get(i).ok_or("Check the chapter.")?),
            _ => return Ok(()),
        }
        self.modified = true;
        Ok(())
    }

    fn failure(&mut self, error: Trouble) {
        if error.is_denied() {
            self.suspend();
        } else if error.status == Some(409) {
            self.file_conflict = self.review.is_some();
            self.preview = None;
            self.notice = Some("This file changed. Refresh it and check the current timings before trying again.".into());
        } else {
            self.notice =
                Some(format!("{}.", error.message.trim_end_matches('.')));
        }
    }

    pub(crate) fn hear_library(
        &mut self,
        serial: u64,
        result: Result<MarkerLibrary, Trouble>,
    ) -> Vec<Request> {
        if self.serial != serial
            || !matches!(
                self.pending,
                Some(Pending::Maintenance(_) | Pending::List(_))
            )
        {
            return vec![];
        }
        let pending = self.pending.take();
        let page = match result {
            Ok(page) if Some(page.library_id) == self.library => page,
            Ok(_) => {
                self.notice =
                    Some("The library changed. Refresh the list.".into());
                return vec![];
            }
            Err(e)
                if e.status == Some(409)
                    && matches!(
                        pending,
                        Some(Pending::Maintenance(
                            MarkerMaintenance::Season { .. }
                        ))
                    ) =>
            {
                // The selected episode no longer identifies the same season.
                // Invalidate the old scope for all its rows on this page.
                if let Some(file) = &mut self.selected {
                    let old = file.season.take();
                    for row in self.page.iter_mut().flat_map(|p| &mut p.files) {
                        if row.season == old {
                            row.season = None;
                        }
                    }
                }
                self.notice = Some("This season changed. Refresh to check the files it includes.".into());
                return vec![];
            }
            Err(e) => {
                self.failure(e);
                return vec![];
            }
        };
        let refresh = matches!(pending, Some(Pending::List(_)));
        if let Some(Pending::List(cursor)) = pending {
            self.current = cursor;
        } else if let Some(Pending::Maintenance(change)) = pending {
            self.notice = Some(
                match change {
                    MarkerMaintenance::Pause{..} => "Scan setting saved. Your queue is preserved.",
                    MarkerMaintenance::RetryFailed => "Retry requested for failed files. Other work stays in place.",
                    MarkerMaintenance::Settings { .. } | MarkerMaintenance::Configure { .. } => {
                        self.modified = false;
                        "Settings saved for this library."
                    }
                    MarkerMaintenance::Scan {
                        mode: ScanMarkers::Cancel,
                        ..
                    } => "Cancellation requested.",
                    MarkerMaintenance::Scan { .. } => {
                        "Scan requested."
                    }
                    MarkerMaintenance::Season { mode: ScanMarkers::Cancel, .. } => {
                        "Season cancellation requested. Existing results stay in place."
                    }
                    MarkerMaintenance::Season { .. } => {
                        "Season analysis requested."
                    }
                }
                .into(),
            );
        }
        self.poll.received_page();
        self.settings = page.policy.clone().into();
        self.page = Some(page);
        let Some(selected) = &self.selected else {
            return vec![];
        };
        let fresh = self.page.as_ref().and_then(|page| {
            page.files.iter().find(|f| f.file_id == selected.file_id)
        });
        let Some(fresh) = fresh.cloned() else {
            // A rename or a concurrent insertion can move this file out of
            // the results. Never silently replace an unsaved draft on scan.
            if refresh || !self.modified {
                self.clear_form();
            }
            self.notice = Some("This file left the current results. Find it again to refresh its status.".into());
            return vec![];
        };
        let changed =
            self.review.as_ref().map(|r| r.revision) != fresh.revision;
        if refresh || (changed && !self.modified) {
            return self.select(fresh).into_iter().collect();
        }
        if changed {
            self.notice = Some("The file changed during the scan. Your draft is still here. Refresh before saving.".into());
        }
        self.selected = Some(fresh);
        vec![]
    }

    pub(crate) fn hear_file(
        &mut self,
        serial: u64,
        result: Result<MarkerReview, Trouble>,
    ) {
        if self.serial != serial
            || !matches!(
                self.pending,
                Some(Pending::Read(_) | Pending::Write(..))
            )
        {
            return;
        }
        let pending = self.pending.take();
        let (id, edit) = match pending {
            Some(Pending::Read(id)) => (id, None),
            Some(Pending::Write(id, edit)) => (id, Some(edit)),
            _ => return,
        };
        let file = match result {
            Ok(file)
                if file.file_id == id
                    && self
                        .selected
                        .as_ref()
                        .is_some_and(|f| f.file_id == id)
                    && file.duration_ms > 0
                    && !file.revision.is_nil()
                    && file.playback.revision == file.revision
                    && file.playback.duration_ms == file.duration_ms
                    && file.reports.iter().all(|r| {
                        r.from_ms < r.to_ms && r.to_ms <= file.duration_ms
                    })
                    && file.playback.valid_for(id, None) =>
            {
                file
            }
            Ok(_) => {
                self.notice =
                    Some("The file response changed. Refresh it.".into());
                return;
            }
            Err(e) => {
                self.failure(e);
                return;
            }
        };
        if let Some(EditMarkers {
            revision,
            change: MarkerChange::Preview { map },
        }) = edit
        {
            if revision == file.revision
                && self.review.as_ref().is_some_and(|r| {
                    r.revision == revision && r.duration_ms == file.duration_ms
                })
                && self.draft.read(file.duration_ms).as_ref() == Ok(&map)
            {
                self.preview = Some(Preview {
                    revision,
                    map,
                    playback: file.playback,
                });
            } else {
                self.notice = Some(
                    "The preview expired. Refresh this cut and try again."
                        .into(),
                );
            }
            return;
        }
        if let Some(edit) = edit {
            self.notice = Some(match edit.change {
                MarkerChange::DismissReports if file.reports.is_empty() => {
                    "Reports dismissed. The marker times are unchanged."
                }
                MarkerChange::DismissReports => "New timing reports need review.",
                MarkerChange::Reset => "Inherited markers restored.",
                MarkerChange::Undo => "Last marker edit undone.",
                MarkerChange::ApproveTheme { .. } => "Opening approved for matching.",
                _ => "Markers saved for this cut. The media file is unchanged.",
            }.into());
        }
        let inherited = MarkerMap {
            segments: file.chapters.clone(),
            finish_at_ms: None,
        };
        let saved = file.saved.as_ref().filter(|_| !file.changed_cut);
        self.draft = Draft::from_map(saved.unwrap_or(&inherited));
        self.modified = false;
        if let Some(selected) = &mut self.selected {
            selected.revision = Some(file.revision);
            selected.edited = file.saved.is_some();
            selected.duration_ms = Some(file.duration_ms);
            selected.suggestions = file.suggestions.len() as u32;
            selected.reported = !file.reports.is_empty();
            if let Some(page) = &mut self.page
                && let Some(row) =
                    page.files.iter_mut().find(|f| f.file_id == id)
            {
                // Library coverage counts affected files, including those on
                // other pages. A single cut can have several distinct reports.
                match (row.reported, selected.reported) {
                    (true, false) => {
                        page.reported = page.reported.saturating_sub(1)
                    }
                    (false, true) => {
                        page.reported =
                            page.reported.saturating_add(1).min(page.total)
                    }
                    _ => {}
                }
                *row = selected.clone();
            }
        }
        self.file_conflict = false;
        self.review = Some(file);
    }
}
