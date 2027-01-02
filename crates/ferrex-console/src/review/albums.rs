//! Compare album editions and confirm one revision at a time on both consoles.
use super::{
    About,
    music::{self, Action, Album, Candidate, Decision, Page, Track},
};
use crate::ask::{Ask, Method, Request, Trouble};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

/// Duration is measured around the authorized server check. The existing
/// diagnostic stays at the top level for older versions of both consoles.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct ReferenceReport {
    /// Safe, fixed vocabulary. Never include the response body.
    #[serde(flatten)]
    pub status: music::Diagnostic,
    /// Total server time including any wait for a shared permit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
}

/// Every change carries the edition and revision shown when the control was drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// Review this library, optionally starting with completed decisions.
    Open(Uuid, bool),
    /// Edit the local search field without contacting a provider.
    Query(String),
    /// Search the server's existing comparisons in this library.
    Find,
    /// Return to the full list, beginning with the first page.
    Clear,
    /// Switch between undecided and decided albums.
    Decided(bool),
    /// Replace the active filters on the library's saved comparisons.
    Filter(music::Filters),
    /// Restore the previous page.
    Previous,
    /// Fetch the next page of albums.
    Next,
    /// Re-read the current page without replaying a change.
    Reload,
    /// Test the server using a fixed public release, without sending the filter.
    Probe,
    /// Compare an album's editions.
    Album(Uuid),
    /// Display the differences for a particular MusicBrainz release.
    Edition(Uuid, Uuid),
    /// Show the effect before applying anything.
    Propose(Decision),
    /// Submit only the proposal still being shown.
    Confirm(Decision),
    /// Dismiss the confirmation.
    Cancel,
}

/// The pending request owns the only serial number allowed to populate the page.
#[derive(Default, Debug)]
pub struct Editor {
    library: Option<Uuid>,
    serial: u64,
    pending: Option<music::Request>,
    probing: bool,
    offers_filters: bool,
    filters: music::Filters,
    decided: bool,
    after: Option<Uuid>,
    previous: Vec<Option<Uuid>>,
    page: Option<Page>,
    selected: Option<Uuid>,
    edition: Option<Uuid>,
    confirm: Option<Decision>,
    /// Draft album title or artist name. Only Find sends it to Ferrex.
    pub query: String,
    applied: Option<String>,
    /// Status specific to this comparison.
    pub notice: Option<String>,
}

impl Editor {
    /// Library currently open, including while waiting for a page.
    pub fn library(&self) -> Option<Uuid> {
        self.library
    }
    /// Awaiting a page or confirmation.
    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.probing
    }
    /// Viewing part of the list, across all its pages.
    pub fn filtered(&self) -> bool {
        self.applied.is_some()
    }
    /// Viewing previously matched or skipped cases.
    pub fn decided(&self) -> bool {
        self.decided
    }
    /// A disabled library retains the evidence and decisions from its last scan.
    pub fn lookup_disabled(&self) -> bool {
        self.page.as_ref().is_some_and(|p| p.lookup_disabled)
    }
    /// Explain why saved evidence can still be viewed but no match can be applied.
    pub fn lookup_notice(&self) -> Option<&'static str> {
        self.lookup_disabled().then_some("MusicBrainz matching is off for this library. You can review previous comparisons and undo decisions.")
    }
    /// The same controls and transitions on both consoles. Ready means
    /// someone can choose a release, never automatic approval.
    pub fn filters(&self) -> Vec<(&'static str, bool, Input)> {
        use music::ReviewStage::{Ready, Waiting};
        if !self.offers_filters {
            return Vec::new();
        }
        let filters = self.filters;
        let stage = |choice| {
            let active = filters.stage == Some(choice);
            (
                active,
                Input::Filter(music::Filters {
                    stage: (!active).then_some(choice),
                    ..filters
                }),
            )
        };
        let mut controls = Vec::new();
        if !self.decided {
            for (label, choice) in [("Ready", Ready), ("Waiting", Waiting)] {
                let (active, change) = stage(choice);
                if active || !self.lookup_disabled() {
                    controls.push((label, active, change));
                }
            }
        }
        controls.push((
            "No cover",
            filters.missing_cover,
            Input::Filter(music::Filters {
                missing_cover: !filters.missing_cover,
                ..filters
            }),
        ));
        controls
    }
    /// An active comparison or artwork filter, independent of the text search.
    pub fn restricted(&self) -> bool {
        self.filters != music::Filters::default()
    }
    /// Albums available for comparison.
    pub fn rows(&self) -> &[Album] {
        self.page.as_ref().map_or(&[], |p| &p.items)
    }
    /// The server returned a complete, empty page.
    pub fn empty(&self) -> bool {
        self.page.as_ref().is_some_and(|p| p.items.is_empty())
    }
    /// A continuation was issued by the server.
    pub fn more(&self) -> bool {
        self.page.as_ref().and_then(|p| p.next).is_some()
    }
    /// May return to a previous page.
    pub fn back(&self) -> bool {
        !self.previous.is_empty()
    }
    /// Local facts for the current album.
    pub fn album(&self) -> Option<&Album> {
        self.rows().iter().find(|a| Some(a.album) == self.selected)
    }
    /// Release proposed for comparison, including incomplete matches.
    pub fn candidate(&self) -> Option<&Candidate> {
        self.album()?
            .candidates
            .iter()
            .find(|c| Some(c.id) == self.edition)
    }
    /// Labels and exact changes offered for this selection.
    pub fn actions(&self) -> Vec<(&'static str, Decision)> {
        let Some(album) = self.album() else {
            return vec![];
        };
        let make = |action| Decision {
            album: album.album,
            revision: album.revision,
            action,
        };
        if self.decided {
            return vec![("Undo decision", make(Action::Undo))];
        }
        let mut choices = Vec::new();
        if !self.lookup_disabled()
            && let Some(candidate) = self.candidate().filter(|c| c.selectable)
        {
            choices
                .push(("Use this edition", make(Action::Choose(candidate.id))));
        }
        if !self.lookup_disabled()
            && album
                .diagnostic
                .as_ref()
                .is_some_and(music::Diagnostic::can_retry)
        {
            choices.push(("Retry match", make(Action::Retry)));
        }
        choices.push(("Keep local tags", make(Action::Skip)));
        choices
    }
    /// Keep the track list in place while comparing editions. Switching albums
    /// or asking for a decision must reveal the heading and confirmation.
    pub fn pane_key(&self) -> String {
        format!(
            "albums-{}-{:?}-{}",
            self.serial,
            self.selected,
            self.confirm.is_some()
        )
    }

    /// Scope and effect of the exact action about to be confirmed.
    pub fn confirmation(&self) -> Option<(&Decision, String)> {
        let choice = self.confirm.as_ref()?;
        let title = &self.album()?.title;
        let words = match &choice.action {
            Action::Choose(id) => {
                let c = self.candidate()?;
                let edition = credit(&c.artist, &c.edition, c.tracks.len());
                format!(
                    "Apply this MusicBrainz edition to “{title}”? {} · {edition} · {id}. This updates the album in Ferrex. Your files stay unchanged.",
                    c.title
                )
            }
            Action::Retry => format!(
                "Retry matching “{title}”? Ferrex will send the tagged release ID or the album and artist tags to MusicBrainz and compare the tracks locally."
            ),
            Action::Skip => format!(
                "Keep the local tags for {title}? This moves the album to Decided. You can undo it there."
            ),
            Action::Undo => format!(
                "Return {title} to Review? This removes the decision and restores the local metadata. Ferrex will leave the same evidence for manual review."
            ),
        };
        Some((choice, words))
    }

    pub(crate) fn close(&mut self) {
        *self = Self {
            serial: self.serial.wrapping_add(1),
            ..Self::default()
        };
    }
    pub(super) fn open(
        &mut self,
        library: Uuid,
        decided: bool,
    ) -> Vec<Request> {
        self.close();
        self.library = Some(library);
        self.decided = decided;
        self.load(None)
    }

    fn select(&mut self, id: Uuid) {
        if let Some(album) = self.rows().iter().find(|a| a.album == id) {
            let ready = self.filters.stage == Some(music::ReviewStage::Ready);
            self.edition = album.chosen.or_else(|| {
                album
                    .candidates
                    .iter()
                    .find(|c| !ready || c.selectable)
                    .map(|c| c.id)
            });
            self.selected = Some(id);
            self.confirm = None;
        }
    }

    pub(crate) fn act(&mut self, input: Input) -> Vec<Request> {
        if self.library.is_none() || self.busy() {
            return vec![];
        }
        match input {
            Input::Open(..) => return vec![],
            Input::Query(text) => {
                self.query = text;
                self.confirm = None;
                self.notice = None;
                return vec![];
            }
            Input::Find | Input::Clear => {
                let term = if matches!(input, Input::Clear) {
                    ""
                } else {
                    self.query.trim()
                };
                if term.len() > 256 || term.chars().any(char::is_control) {
                    self.notice = Some(
                        "Use a shorter album or artist name on one line."
                            .into(),
                    );
                    return vec![];
                }
                self.applied = (!term.is_empty()).then(|| term.to_owned());
                self.previous.clear();
                self.after = None;
            }
            Input::Decided(value) if value != self.decided => {
                self.decided = value;
                self.filters.stage = None;
                self.previous.clear();
                self.after = None;
            }
            Input::Filter(next)
                if self.offers_filters
                    && next != self.filters
                    && (next.stage.is_none()
                        || (!self.decided
                            && (!self.lookup_disabled()
                                || next.stage == self.filters.stage))) =>
            {
                self.filters = next;
                self.previous.clear();
                self.after = None;
            }
            Input::Previous if self.back() => {
                self.after = self.previous.pop().flatten()
            }
            Input::Next if self.more() => {
                self.previous.push(self.after);
                self.after = self.page.as_ref().and_then(|p| p.next);
            }
            Input::Reload => {}
            Input::Probe => {
                let Some(library) = self.library else {
                    return vec![];
                };
                let Ok(body) =
                    serde_json::to_string(&music::Reference { library })
                else {
                    return vec![];
                };
                self.confirm = None;
                self.serial = self.serial.wrapping_add(1);
                self.probing = true;
                self.notice = Some(
                    "Checking a public reference release from the server…"
                        .into(),
                );
                return vec![Request {
                    ask: Ask::Review(self.serial, About::MusicReference),
                    method: Method::Post,
                    path: music::REFERENCE.into(),
                    body: Some(body),
                }];
            }
            Input::Album(id) => {
                self.select(id);
                return vec![];
            }
            Input::Edition(album, id) => {
                if self.selected == Some(album)
                    && self.album().is_some_and(|a| {
                        a.candidates.iter().any(|c| c.id == id)
                    })
                {
                    self.edition = Some(id);
                    self.confirm = None;
                }
                return vec![];
            }
            Input::Cancel => {
                self.confirm = None;
                return vec![];
            }
            Input::Propose(d) => {
                self.confirm = self
                    .actions()
                    .into_iter()
                    .find(|(_, candidate)| candidate == &d)
                    .map(|(_, decision)| decision);
                return vec![];
            }
            Input::Confirm(d)
                if self.confirm.as_ref() == Some(&d)
                    && self
                        .actions()
                        .iter()
                        .any(|(_, candidate)| candidate == &d) =>
            {
                return self.load(Some(d));
            }
            _ => return vec![],
        }
        self.load(None)
    }

    pub(crate) fn probe_answer(
        &mut self,
        serial: u64,
        reply: Result<ReferenceReport, Trouble>,
    ) {
        if self.serial != serial || !self.probing {
            return;
        }
        self.probing = false;
        self.notice = Some(match reply {
            Ok(report) if report.status.stage == music::Stage::Reference => {
                let mut summary=describe(&report.status);
                if let Some(ms)=report.elapsed_ms{
                    summary.push_str(&format!(" · Server check {ms} ms"));
                }
                summary
            },
            Err(err) if err.is_denied() => {
                self.close();
                return;
            }
            _ => "The server could not run this check. Verify that MusicBrainz matching is enabled for this library.".into(),
        });
    }

    fn load(&mut self, decision: Option<Decision>) -> Vec<Request> {
        let Some(library) = self.library else {
            return vec![];
        };
        self.query = self.applied.clone().unwrap_or_default();
        let request = music::Request {
            library,
            after: self.after,
            decided: self.decided,
            decision,
            query: self.applied.clone(),
            filters: self.restricted().then_some(self.filters),
        };
        self.confirm = None;
        self.notice = None;
        self.page = None;
        self.selected = None;
        self.edition = None;
        let Ok(body) = serde_json::to_string(&request) else {
            self.notice = Some(
                "Could not prepare this request. Reload the albums.".into(),
            );
            return vec![];
        };
        self.serial = self.serial.wrapping_add(1);
        self.pending = Some(request);
        vec![Request {
            ask: Ask::Review(self.serial, About::Albums),
            method: Method::Post,
            path: music::PATH.into(),
            body: Some(body),
        }]
    }

    /// A response may adjust the outstanding count only after a confirmed write.
    pub(super) fn hear(
        &mut self,
        serial: u64,
        reply: Result<Page, Trouble>,
    ) -> Option<(Uuid, bool)> {
        if self.serial != serial {
            return None;
        }
        let request = self.pending.take()?;
        let page = match reply {
            Ok(page)
                if page.filters.unwrap_or_default()
                    != request.filters.unwrap_or_default() =>
            {
                self.offers_filters = false;
                self.filters = Default::default();
                self.after = None;
                self.previous.clear();
                self.notice=Some("The server did not apply these filters. Reload to check the album list and any recent decisions.".into());
                return None;
            }
            Ok(page) if valid(&page, &request) => page,
            Err(err) if err.is_denied() => {
                self.close();
                return None;
            }
            Err(err) if err.status == Some(409) => {
                self.notice=Some("This album changed. Reload the albums and check the latest evidence.".into());
                return None;
            }
            _ => {
                self.notice=Some(if request.decision.is_some(){
                    "Could not confirm the change. Reload the albums to check the current decision."
                }else{"Could not load album matches. Try reloading this page."}.into());
                return None;
            }
        };
        self.offers_filters = page.filters.is_some();
        self.page = Some(page);
        if let Some(first) = self.rows().first() {
            self.select(first.album);
        }
        let decision = request.decision?;
        self.notice = Some(
            match decision.action {
                Action::Retry => {
                    "Comparison queued. Reload to see the latest result."
                }
                Action::Choose(_) => {
                    "Edition applied. You can undo it in Decided."
                }
                Action::Skip => {
                    "Local tags kept. You can undo this in Decided."
                }
                Action::Undo => "Album returned to Review.",
            }
            .into(),
        );
        (decision.action != Action::Retry)
            .then_some((request.library, request.decided))
    }
}

fn valid(page: &Page, request: &music::Request) -> bool {
    if page.next.is_some()
        && (page.items.is_empty() || page.next == request.after)
    {
        return false;
    }
    let mut seen = HashSet::new();
    page.items.iter().all(|a| {
        let mut releases = HashSet::new();
        seen.insert(a.album)
            && (a.chosen.is_some() || a.skipped) == request.decided
            && !(a.chosen.is_some() && a.skipped)
            && a.candidates.iter().all(|c| releases.insert(c.id))
            && request
                .decision
                .as_ref()
                .is_none_or(|d| d.action == Action::Retry || d.album != a.album)
    })
}

/// Album credit and the available local tag evidence or edition details.
pub fn credit(artist: &str, edition: &str, n: usize) -> String {
    let tracks = if n == 1 {
        "1 track".to_owned()
    } else {
        format!("{n} tracks")
    };
    [artist, edition, &tracks]
        .into_iter()
        .filter(|v| !v.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The same disc and track number from each list, preserving repeated positions.
#[derive(Debug)]
pub struct Pair {
    /// Disc and track number as shown in both lists.
    pub number: String,
    /// Local title, credit and length.
    pub local: String,
    /// MusicBrainz title, credit and length.
    pub provider: String,
    /// A track is missing or the two descriptions differ.
    pub differs: bool,
}

fn track_line(track: Option<&Track>) -> String {
    let Some(track) = track else {
        return "—".into();
    };
    let mut line = track.title.clone();
    if !track.artist.is_empty() {
        line.push_str(" · ");
        line.push_str(&track.artist);
    }
    if let Some(ms) = track.duration_ms {
        let s = ms.saturating_add(500) / 1000;
        line.push_str(&format!(" · {}:{:02}", s / 60, s % 60));
    }
    line
}

/// A missing track must never shift the remaining titles into the wrong rows.
pub fn compare(album: &Album, candidate: Option<&Candidate>) -> Vec<Pair> {
    let mut ordered = BTreeMap::<_, (Vec<&Track>, Vec<&Track>)>::new();
    for t in &album.tracks {
        ordered.entry((t.disc, t.position)).or_default().0.push(t);
    }
    for t in candidate.into_iter().flat_map(|c| &c.tracks) {
        ordered.entry((t.disc, t.position)).or_default().1.push(t);
    }
    let mut out = Vec::new();
    for ((disc, position), (files, tracks)) in ordered {
        for n in 0..files.len().max(tracks.len()) {
            let local = track_line(files.get(n).copied());
            let provider = track_line(tracks.get(n).copied());
            out.push(Pair {
                number: format!("{disc} · {position:02}"),
                differs: candidate.is_some() && local != provider,
                local,
                provider,
            });
        }
    }
    out
}

/// Explain both fresh replies and comparisons stored by older servers.
/// A bad edition in the search results says nothing about network access.
pub fn release_problem(d: &music::Diagnostic) -> Option<&'static str> {
    use music::{Stage, Status};
    if d.stage != Stage::Release || d.retry_at.is_some() {
        return None;
    }
    match (d.status, d.http_status) {
        (Status::Http, Some(301 | 302 | 303 | 307 | 308)) => Some(
            "MusicBrainz redirected a release. Ferrex did not follow the redirect.",
        ),
        (Status::Http, Some(404 | 410)) => {
            Some("MusicBrainz could not find a release.")
        }
        (Status::Parse, Some(200)) => {
            Some("Ferrex could not verify one release from the returned data.")
        }
        (Status::TooLarge, Some(200)) => {
            Some("One release exceeded the comparison size limit.")
        }
        _ => None,
    }
}

/// Names and release facts shared between the two consoles.
pub fn status(a: &Album) -> String {
    let mut line = if a.skipped {
        "Kept local tags".into()
    } else if let Some(id) = a.chosen {
        a.candidates.iter().find(|c| c.id == id).map_or_else(
            || format!("Matched · {id}"),
            |c| format!("Matched · {}", c.edition),
        )
    } else {
        match &a.diagnostic {
            Some(d) => match (release_problem(d), d.http_status) {
                (Some(reason), Some(code)) => format!("{reason} · HTTP {code}"),
                _ => format!("{} · {}", a.reason, describe(d)),
            },
            None => a.reason.clone(),
        }
    };
    if let Some(cover) = &a.cover {
        line.push_str(" · ");
        line.push_str(&describe(cover));
    }
    line
}

pub(crate) fn describe(d: &music::Diagnostic) -> String {
    use music::{Stage, Status};
    let stage = match d.stage {
        Stage::Reference => "Server reference check",
        Stage::Tags => "Local tags",
        Stage::Search => "Album search",
        Stage::Release => "Release lookup",
        Stage::Edition => "Edition comparison",
        Stage::Cover => "Cover Art Archive",
    };
    let cause = d.cooldown_cause.unwrap_or(d.status);
    let result = match cause {
        Status::Verified => "MusicBrainz responded with the expected release",
        Status::LocalEvidence => "Insufficient evidence",
        Status::Dns => "DNS resolution failed",
        Status::Tls => "TLS verification failed",
        Status::Connect => "Connection failed",
        Status::Timeout => "Request timed out",
        Status::Transport => "Network request failed",
        Status::RateLimited => "Rate limited",
        Status::IpLimited => "Rate limit on the server's public IP address",
        Status::AgentLimited => "Rate limit on the application",
        Status::ProviderBusy => "MusicBrainz web service busy",
        Status::SearchBusy => "MusicBrainz search service busy",
        Status::Http if d.http_status == Some(429) => "Request rate limited",
        Status::Http if d.http_status == Some(503) => {
            "Service busy or rate limited"
        }
        Status::Http => "Request unsuccessful",
        Status::Cooldown => "Waiting to retry",
        Status::TooLarge => "Response exceeds the size limit",
        Status::Parse => "Unexpected response format",
        Status::Uncertain => "Edition uncertain",
        Status::NoResults => "No results",
        Status::CoverMiss => "No usable cover returned",
    };
    let mut line = if d.cooldown_cause.is_some() {
        format!("{stage} · Paused after previous request · {result}")
    } else {
        format!("{stage} · {result}")
    };
    if let Some(code) = d.http_status {
        line.push_str(&format!(" · HTTP {code}"));
    }
    if d.stage == Stage::Reference {
        let advice = match cause {
            Status::Dns => "Check DNS on the server.",
            Status::Tls => "Check the server clock and certificate chain.",
            Status::Connect | Status::Transport | Status::Timeout => {
                "Check outbound HTTPS on the server."
            }
            Status::Http if d.retry_at.is_none() => {
                "Check provider access on the server."
            }
            Status::Parse | Status::TooLarge => {
                "Check the provider response format."
            }
            _ => "",
        };
        if !advice.is_empty() {
            line.push_str(" · ");
            line.push_str(advice);
        }
    }
    if let Some(time) = d.retry_at {
        let when = time.format("%Y-%m-%d %H:%M:%S UTC");
        line.push_str(&format!(" · Earliest retry {when}"));
    }
    line
}

/// Explain why the choice is missing even when there were no provider results.
pub fn guidance(
    a: &Album,
    selection: Option<&Candidate>,
) -> Option<&'static str> {
    if a.skipped || a.chosen.is_some() {
        return None;
    }
    if let Some(d) = &a.diagnostic {
        if d.retry_at.is_some() {
            return Some(
                "Ferrex retries automatically when eligible. Reload for the latest result.",
            );
        }
        if release_problem(d).is_some() {
            return Some(if a.candidates.is_empty() {
                "Check the tagged release ID or album and artist before retrying."
            } else {
                "Compare the available editions with the local track list before choosing."
            });
        }
        if d.can_retry() {
            return Some(
                "Check server access and the release details before retrying.",
            );
        }
    }
    match selection {
        None => Some(
            "No edition to compare. Check the album and artist tags, then scan again, or keep the local tags.",
        ),
        Some(c) if !c.selectable => Some(
            "This edition cannot be applied safely. Compare another edition or keep the local tags.",
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }
    fn track(position: u32) -> Track {
        Track {
            disc: 1,
            position,
            title: format!("Track {position}"),
            artist: "Ela".into(),
            duration_ms: Some(185_100),
        }
    }
    fn preview() -> Page {
        let c = |n, selectable| Candidate {
            id: id(n),
            artist: "Ela".into(),
            title: "Hills".into(),
            edition: "Vinyl".into(),
            differences: vec![],
            tracks: vec![track(1), track(3)],
            selectable,
        };
        Page {
            lookup_disabled: false,
            filters: None,
            items: vec![Album {
                album: id(2),
                revision: 4,
                artist: "Ela".into(),
                title: "Hills".into(),
                edition: String::new(),
                tracks: vec![track(1), track(2), track(3)],
                reason: "Two editions".into(),
                diagnostic: None,
                cover: None,
                candidates: vec![c(7, false), c(8, true)],
                chosen: None,
                skipped: false,
            }],
            next: Some(id(2)),
        }
    }
    fn editor() -> Editor {
        let mut e = Editor::default();
        e.open(id(1), false);
        e.hear(e.serial, Ok(preview()));
        e
    }
    fn read(requests: &[Request]) -> music::Request {
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path, music::PATH);
        serde_json::from_str(requests[0].body.as_ref().unwrap()).unwrap()
    }

    #[test]
    fn musicbrainz_reference_duration_is_optional_for_earlier_consoles() {
        let status = music::Diagnostic::new(
            music::Stage::Reference,
            music::Status::Verified,
        );
        let before = serde_json::to_value(&status).unwrap();
        let legacy: ReferenceReport = serde_json::from_value(before).unwrap();
        assert_eq!(legacy.elapsed_ms, None);
        let latest = ReferenceReport {
            status: status.clone(),
            elapsed_ms: Some(901),
        };
        let wire = serde_json::to_value(latest).unwrap();
        assert_eq!(
            serde_json::from_value::<music::Diagnostic>(wire.clone()).unwrap(),
            status
        );
        assert_eq!(
            serde_json::from_value::<ReferenceReport>(wire)
                .unwrap()
                .elapsed_ms,
            Some(901)
        );
    }

    #[test]
    fn musicbrainz_probe_is_explicit_and_never_includes_a_filter_or_decision() {
        let mut e = editor();
        e.act(Input::Query("private".into()));
        let request = e.act(Input::Probe).pop().unwrap();
        assert_eq!(request.path, music::REFERENCE);
        assert_eq!(
            request.body.unwrap(),
            format!(r#"{{"library":"{}"}}"#, id(1))
        );
        assert!(e.busy() && e.act(Input::Probe).is_empty());
        let serial = e.serial;
        e.probe_answer(
            serial,
            Ok(ReferenceReport {
                status: music::Diagnostic::new(
                    music::Stage::Reference,
                    music::Status::Dns,
                ),
                elapsed_ms: Some(736),
            }),
        );
        assert!(e.notice.as_ref().unwrap().contains("DNS"));
        assert!(e.notice.as_ref().unwrap().contains("736 ms"));
        assert!(!e.busy() && e.album().is_some());
        e.open(id(3), false);
        e.probe_answer(
            serial,
            Ok(ReferenceReport {
                status: music::Diagnostic::new(
                    music::Stage::Reference,
                    music::Status::Verified,
                ),
                elapsed_ms: Some(736),
            }),
        );
        assert!(e.busy() && e.notice.is_none());
    }

    #[test]
    fn musicbrainz_redirect_does_not_diagnose_an_access_problem() {
        let mut page = preview();
        let a = &mut page.items[0];
        a.reason = "Check provider access.".into();
        let mut d =
            music::Diagnostic::new(music::Stage::Release, music::Status::Http);
        d.http_status = Some(301);
        a.diagnostic = Some(d.clone());
        let text = status(a);
        assert_eq!(
            text,
            "MusicBrainz redirected a release. Ferrex did not follow the redirect. · HTTP 301"
        );
        assert!(
            guidance(a, Some(&a.candidates[1]))
                .unwrap()
                .contains("track list")
        );
        a.candidates.clear();
        assert!(guidance(a, None).unwrap().contains("release ID"));
        d.stage = music::Stage::Reference;
        assert!(release_problem(&d).is_none());
        d.stage = music::Stage::Search;
        assert!(release_problem(&d).is_none());
    }

    #[test]
    fn musicbrainz_only_stopped_lookups_offer_a_confirmed_retry() {
        let mut e = editor();
        let mut page = preview();
        let mut d =
            music::Diagnostic::new(music::Stage::Release, music::Status::Http);
        d.http_status = Some(503);
        d.retry_at = Some("2026-01-01T12:00:00Z".parse().unwrap());
        page.items[0].diagnostic = Some(d.clone());
        e.page = Some(page.clone());
        let text = status(e.album().unwrap());
        assert!(text.contains("503") && text.contains("12:00:00 UTC"));
        assert!(e.actions().iter().all(|(_, d)| d.action != Action::Retry));
        d.retry_at = None;
        d.http_status = Some(403);
        page.items[0].diagnostic = Some(d);
        e.page = Some(page.clone());
        let retry = e
            .actions()
            .into_iter()
            .find(|(_, d)| d.action == Action::Retry)
            .unwrap()
            .1;
        assert!(e.act(Input::Confirm(retry.clone())).is_empty());
        e.act(Input::Propose(retry.clone()));
        assert_eq!(
            read(&e.act(Input::Confirm(retry.clone()))).decision,
            Some(retry)
        );
        assert!(e.hear(e.serial, Ok(page)).is_none());
        assert!(e.album().is_some());
    }

    #[test]
    fn edition_is_bound_to_the_displayed_album_and_revision() {
        let mut e = editor();
        let mut choice = Decision {
            album: id(2),
            revision: 4,
            action: Action::Choose(id(7)),
        };
        assert_eq!(e.actions().len(), 1);
        let pane = e.pane_key();
        e.act(Input::Propose(choice.clone()));
        assert!(e.confirmation().is_none());
        assert!(e.act(Input::Confirm(choice.clone())).is_empty());
        e.act(Input::Edition(id(2), id(8)));
        choice.action = Action::Choose(id(8));
        e.act(Input::Propose(Decision {
            revision: 3,
            ..choice.clone()
        }));
        assert!(e.confirmation().is_none());
        assert_eq!(pane, e.pane_key());
        e.act(Input::Propose(choice.clone()));
        assert_ne!(pane, e.pane_key());
        let question = e.confirmation().unwrap().1;
        assert!(
            question.contains("Vinyl") && question.contains(&id(8).to_string())
        );
        e.act(Input::Cancel);
        assert_eq!(pane, e.pane_key());
        assert!(e.act(Input::Confirm(choice.clone())).is_empty());
        e.act(Input::Propose(choice.clone()));
        e.act(Input::Edition(id(2), id(7)));
        assert!(e.act(Input::Confirm(choice.clone())).is_empty());
        e.act(Input::Edition(id(2), id(8)));
        e.act(Input::Propose(choice.clone()));
        assert_eq!(e.confirmation().unwrap().0, &choice);
        let body = read(&e.act(Input::Confirm(choice.clone())));
        assert_eq!(body.decision, Some(choice.clone()));
        assert!(e.act(Input::Confirm(choice.clone())).is_empty());
        e.hear(e.serial, Err(Trouble::unreachable()));
        assert!(e.album().is_none());
        assert!(e.act(Input::Confirm(choice)).is_empty());
        assert_eq!(read(&e.act(Input::Reload)).decision, None);
    }

    #[test]
    fn ignore_old_libraries_and_page_without_replaying_decisions() {
        let mut e = editor();
        let old = e.serial;
        assert_eq!(read(&e.act(Input::Next)).after, Some(id(2)));
        e.hear(old, Ok(preview()));
        assert!(e.busy() && e.album().is_none());
        e.hear(
            e.serial,
            Ok(Page {
                lookup_disabled: false,
                filters: None,
                items: vec![],
                next: None,
            }),
        );
        assert!(e.empty() && e.back());
        assert_eq!(read(&e.act(Input::Previous)).after, None);
        let old = e.serial;
        e.open(id(3), false);
        e.hear(old, Ok(preview()));
        assert!(e.busy() && e.album().is_none());
        let mut dup = preview();
        dup.items.push(dup.items[0].clone());
        e.hear(e.serial, Ok(dup));
        assert!(e.notice.is_some() && e.album().is_none());
    }

    #[test]
    fn keeping_tags_and_undo_both_need_a_confirmed_decision() {
        let mut e = editor();
        for action in [Action::Skip, Action::Undo] {
            let d = Decision {
                album: id(2),
                revision: 4,
                action,
            };
            assert!(e.act(Input::Propose(d.clone())).is_empty());
            let request = read(&e.act(Input::Confirm(d.clone())));
            assert_eq!(request.decision, Some(d));
            assert_eq!(
                e.hear(
                    e.serial,
                    Ok(Page {
                        lookup_disabled: false,
                        filters: None,
                        items: vec![],
                        next: None
                    })
                ),
                Some((id(1), request.decided))
            );
            if !request.decided {
                assert!(read(&e.act(Input::Decided(true))).decided);
                let mut page = preview();
                page.items[0].skipped = true;
                e.hear(e.serial, Ok(page));
                assert_eq!(e.actions().len(), 1);
            }
        }
    }
    #[test]
    fn missing_and_duplicate_positions_do_not_move_later_tracks() {
        let mut a = preview().items.remove(0);
        a.tracks.insert(0, track(1));
        let pairs = compare(&a, a.candidates.first());
        assert_eq!(pairs.len(), 4);
        assert!(pairs[1].differs && pairs[2].differs && !pairs[3].differs);
        assert_eq!(pairs[3].number, "1 · 03");
        assert!(pairs[3].local.contains("3:05"));
    }

    #[test]
    fn saved_evidence_survives_disabling_matching_without_offering_write_or_retry()
     {
        let mut e = editor();
        e.act(Input::Reload);
        let mut page = Page {
            lookup_disabled: true,
            filters: Some(Default::default()),
            ..preview()
        };
        page.items[0].diagnostic = Some(music::Diagnostic::new(
            music::Stage::Search,
            music::Status::Timeout,
        ));
        e.hear(e.serial, Ok(page));
        e.act(Input::Edition(id(2), id(8)));
        assert!(
            e.lookup_notice().is_some() && e.candidate().unwrap().selectable
        );
        assert_eq!(
            e.filters().iter().map(|v| v.0).collect::<Vec<_>>(),
            ["No cover"]
        );
        assert_eq!(
            e.actions().iter().map(|v| v.0).collect::<Vec<_>>(),
            ["Keep local tags"]
        );
        let ready = music::Filters {
            stage: Some(music::ReviewStage::Ready),
            missing_cover: false,
        };
        assert!(e.act(Input::Filter(ready)).is_empty());
    }

    #[test]
    fn album_filters_require_support_and_follow_search_paging_and_decisions() {
        let mut e = editor();
        assert!(e.filters().is_empty());
        let ready = music::Filters {
            stage: Some(music::ReviewStage::Ready),
            missing_cover: false,
        };
        assert!(e.act(Input::Filter(ready)).is_empty());
        e.act(Input::Query("Hills".into()));
        let plain = read(&e.act(Input::Find));
        assert!(plain.filters.is_none());
        let page = |scope| Page {
            filters: Some(scope),
            ..preview()
        };
        e.hear(e.serial, Ok(page(Default::default())));
        let choose = |e: &Editor, name: &str| {
            e.filters().into_iter().find(|f| f.0 == name).unwrap().2
        };
        let first = read(&e.act(choose(&e, "Ready")));
        assert_eq!(first.filters, Some(ready));
        assert_eq!(first.query.as_deref(), Some("Hills"));
        assert!(first.decision.is_none());
        e.hear(e.serial, Ok(page(ready)));
        assert_eq!(e.candidate().unwrap().id, id(8));
        let next = read(&e.act(Input::Next));
        assert_eq!(next.filters, Some(ready));
        e.hear(
            e.serial,
            Ok(Page {
                lookup_disabled: false,
                filters: Some(ready),
                items: vec![],
                next: None,
            }),
        );
        assert!(e.back());
        let both = music::Filters {
            missing_cover: true,
            ..ready
        };
        let with_art = read(&e.act(choose(&e, "No cover")));
        assert_eq!((with_art.filters, with_art.after), (Some(both), None));
        assert!(!e.back());
        e.hear(e.serial, Ok(page(both)));
        let decision = e.actions()[0].1.clone();
        assert_eq!(decision.action, Action::Choose(id(8)));
        assert!(e.act(Input::Propose(decision.clone())).is_empty());
        let waiting = read(&e.act(choose(&e, "Waiting")));
        let waiting_filter = music::Filters {
            stage: Some(music::ReviewStage::Waiting),
            missing_cover: true,
        };
        assert_eq!(waiting.filters, Some(waiting_filter));
        assert!(waiting.decision.is_none() && e.confirmation().is_none());
        e.hear(
            e.serial,
            Ok(Page {
                lookup_disabled: false,
                filters: Some(waiting_filter),
                items: vec![],
                next: None,
            }),
        );
        assert!(e.act(Input::Confirm(decision)).is_empty());
        let decided = read(&e.act(Input::Decided(true)));
        assert_eq!(
            decided.filters,
            Some(music::Filters {
                stage: None,
                missing_cover: true
            })
        );
        e.hear(
            e.serial,
            Ok(Page {
                lookup_disabled: false,
                filters: None,
                items: vec![],
                next: None,
            }),
        );
        assert!(
            e.filters().is_empty() && !e.restricted() && e.notice.is_some()
        );
    }

    #[test]
    fn album_search_stays_local_until_submitted_and_survives_paging() {
        let mut e = editor();
        let decision = e.actions().last().unwrap().1.clone();
        e.act(Input::Propose(decision.clone()));
        assert!(e.act(Input::Query("  Hills  ".into())).is_empty());
        assert!(e.act(Input::Confirm(decision)).is_empty());
        let first = read(&e.act(Input::Find));
        assert_eq!(first.query.as_deref(), Some("Hills"));
        assert_eq!(first.after, None);
        e.hear(e.serial, Ok(preview()));
        let page = read(&e.act(Input::Next));
        assert_eq!(page.query, first.query);
        assert_eq!(page.after, Some(id(2)));
        e.hear(
            e.serial,
            Ok(Page {
                lookup_disabled: false,
                filters: None,
                next: None,
                items: vec![],
            }),
        );
        assert!(e.filtered() && e.back());
        let cleared = read(&e.act(Input::Clear));
        assert!(!e.back() && !e.filtered());
        assert_eq!((cleared.after, cleared.query), (None, None));
        e.hear(e.serial, Ok(preview()));
        e.act(Input::Query("長".repeat(100)));
        assert!(e.act(Input::Find).is_empty());
        assert!(e.notice.is_some() && e.album().is_some());
    }
}
