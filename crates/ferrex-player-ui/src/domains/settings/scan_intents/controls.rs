//! Visit-scoped library scan controls; the journal/transport remains in the parent.
use super::{Consent, Intent, Journal, Observation};
use crate::{
    common::{
        ViewState,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::{
        library::messages::LibraryMessage,
        settings::{
            SettingsSection,
            workspace::{self, Location},
        },
        ui::settings_ui::SettingsUiMessage,
    },
    state::State,
};
use ferrex_core::player_prelude::{LibraryId, ScanRunMode};
use ferrex_player_api::admin::AdminSession;
use iced::Task;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub library: LibraryId,
    pub correlation: Option<Uuid>,
    visit: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Start,
    Check,
    Prepare,
    New,
}
#[derive(Clone, Debug)]
pub struct Request {
    id: Uuid,
    target: Target,
    kind: Kind,
    session: AdminSession,
    consent: Option<Consent>,
    previous: Option<Uuid>,
}
#[derive(Clone, Debug)]
pub enum Message {
    Start(Target),
    Check(Target),
    CheckPrevious(Target, Uuid),
    PrepareScan(Target),
    ConfirmPrepareScan(Target, Uuid),
    CancelPrepareScan(Target, Uuid),
    ToggleDetails(Target, Uuid),
    CopyDetails(Target, Uuid),
    TraversePreview(Target, Uuid, bool),
    Finished(Request, Result<Observation, String>),
}
#[derive(Clone, Debug)]
pub struct Preview {
    pub id: Uuid,
    pub target: Target,
    pub observation: Observation,
}
#[derive(Debug, Default)]
pub struct Controls {
    visit: Option<u64>,
    pub entries: BTreeMap<LibraryId, Observation>,
    pub error: Option<String>,
    pub confirmation: Option<Preview>,
    /// Visit-local presentation state, never persisted with scan receipts.
    pub expanded_details: BTreeSet<Uuid>,
    pending: Option<Request>,
}
fn epoch(state: &State) -> Option<u64> {
    (!state.interface_mode.is_tenfoot()
        && matches!(state.domains.ui.state.view, ViewState::UserSettings)
        && workspace::location(state)
            == Location::Section(SettingsSection::Libraries))
    .then_some(())?;
    state
        .domains
        .settings
        .workspace
        .viewport
        .as_ref()
        .filter(|v| {
            v.scope.location == Location::Section(SettingsSection::Libraries)
        })
        .map(|v| v.scope.epoch)
}
pub fn begin_visit(state: &mut State) {
    let visit = epoch(state);
    let prefix = state
        .domains
        .auth
        .state
        .user_permissions
        .as_ref()
        .map(|p| format!("{}|{}|", state.server_url, p.user_id));
    let mut controls = Controls {
        visit,
        ..Default::default()
    };
    if let Some(prefix) = prefix {
        match Journal::open().and_then(|j| j.read()) {
            Ok(all) => {
                for (key, intent) in all {
                    if let Some(id) = key
                        .strip_prefix(&prefix)
                        .and_then(|s| s.parse::<Uuid>().ok())
                    {
                        controls
                            .entries
                            .insert(LibraryId(id), local(Some(intent)));
                    }
                }
            }
            Err(error) => controls.error = Some(error),
        }
    }
    state.domains.settings.workspace.scans = controls;
}
fn local(intent: Option<Intent>) -> Observation {
    Observation::local(intent)
}

pub fn target(state: &State, library: LibraryId) -> Option<Target> {
    let visit = epoch(state)?;
    let controls = &state.domains.settings.workspace.scans;
    (controls.visit == Some(visit)).then(|| Target {
        library,
        visit,
        correlation: controls
            .entries
            .get(&library)
            .and_then(|e| e.intent.as_ref())
            .map(|i| i.correlation),
    })
}

/// Only the identifiers displayed for this authorized visit and retained
/// request. The caller cannot supply clipboard text or substitute another run.
pub struct RequestDetails {
    pub request: Uuid,
    pub scan: Option<Uuid>,
    pub correlation: Option<Uuid>,
}
impl RequestDetails {
    fn clipboard_text(&self) -> String {
        let mut text = format!("Request {}", self.request);
        if let Some(scan) = self.scan {
            text.push_str(&format!("\nScan {scan}"));
        }
        if let Some(correlation) = self.correlation {
            text.push_str(&format!("\nRun correlation {correlation}"));
        }
        text
    }
}
pub fn request_details(
    state: &State,
    target: &Target,
    command: Uuid,
) -> Option<RequestDetails> {
    let workspace = &state.domains.settings.workspace;
    let session = workspace.session.as_ref()?;
    if !bound(state, target, session) {
        return None;
    }
    let observation = workspace.scans.entries.get(&target.library)?;
    let intent = observation.intent.as_ref()?;
    if target.correlation != Some(intent.correlation) {
        return None;
    }
    let (scan, correlation) = if command == intent.correlation {
        (
            observation
                .scan
                .as_ref()
                .map(|s| s.scan_id)
                .or(intent.accepted),
            observation
                .scan
                .as_ref()
                .and_then(|s| s.correlation_id)
                .or(intent.canonical),
        )
    } else {
        let previous =
            intent.previous.iter().find(|p| p.correlation == command)?;
        let checked = observation.previous.get(&command);
        (
            checked
                .map(|s| s.scan_id)
                .or_else(|| previous.terminal.as_ref().map(|f| f.scan_id))
                .or(previous.scan_id),
            checked
                .and_then(|s| s.correlation_id)
                .or_else(|| {
                    previous.terminal.as_ref().and_then(|f| f.canonical)
                })
                .or(previous.canonical),
        )
    };
    Some(RequestDetails {
        request: command,
        scan,
        correlation,
    })
}
pub fn blocking(state: &State) -> bool {
    let controls = &state.domains.settings.workspace.scans;
    controls.pending.is_some() || controls.confirmation.is_some()
}
pub fn preparing(state: &State) -> Option<(&Target, Uuid)> {
    state
        .domains
        .settings
        .workspace
        .scans
        .pending
        .as_ref()
        .filter(|r| r.kind == Kind::Prepare)
        .map(|r| (&r.target, r.id))
}
pub fn preview(state: &State) -> Option<(&Target, Uuid)> {
    let controls = &state.domains.settings.workspace.scans;
    let value = controls
        .confirmation
        .as_ref()
        .map(|p| (&p.target, p.id))
        .or_else(|| preparing(state))?;
    let session = state.domains.settings.workspace.session.as_ref()?;
    bound(state, value.0, session).then_some(value)
}
pub fn opener_id(target: &Target) -> iced::widget::Id {
    iced::widget::Id::from(format!(
        "scan-new:{}:{}",
        target.library, target.visit
    ))
}
pub fn preview_id(id: Uuid) -> iced::widget::Id {
    iced::widget::Id::from(format!("scan-preview:{id}"))
}
pub fn cancel_id(id: Uuid) -> iced::widget::Id {
    iced::widget::Id::from(format!("scan-preview-cancel:{id}"))
}
pub fn pending(state: &State, library: LibraryId) -> Option<Kind> {
    state
        .domains
        .settings
        .workspace
        .scans
        .pending
        .as_ref()
        .filter(|r| r.target.library == library)
        .map(|r| r.kind)
}
fn bound(state: &State, target: &Target, session: &AdminSession) -> bool {
    state.is_authenticated
        && state.domains.auth.state.is_authenticated
        && epoch(state) == Some(target.visit)
        && state.domains.settings.workspace.scans.visit == Some(target.visit)
        && session.is_current_for(&state.companion_api)
        && workspace::allowed(state, "libraries:scan")
        && state
            .domains
            .ui
            .state
            .repo_accessor
            .get_archived_library_yoke(&target.library.0)
            .ok()
            .flatten()
            .is_some()
}
pub fn enabled(state: &State, target: &Target, kind: Kind) -> bool {
    let w = &state.domains.settings.workspace;
    let Some(session) = w.session.as_ref() else {
        return false;
    };
    if !bound(state, target, session)
        || w.busy
        || w.confirm.is_some()
        || w.scans.pending.is_some()
        || (w.scans.confirmation.is_some() && kind != Kind::New)
        || state
            .domains
            .ui
            .state
            .library_maintenance_confirmation
            .is_some()
        || state
            .domains
            .ui
            .state
            .library_maintenance_in_flight
            .is_some()
    {
        return false;
    }
    if kind != Kind::Check {
        if w.scans.error.is_some() {
            return false;
        }
        let library = state
            .domains
            .ui
            .state
            .repo_accessor
            .get_archived_library_yoke(&target.library.0)
            .ok()
            .flatten();
        if !library.is_some_and(|l| l.get().enabled) {
            return false;
        }
        if state
            .domains
            .library
            .state
            .active_scan_by_library_mode(target.library, ScanRunMode::Manual)
            .is_some_and(|scan| scan.status.is_active())
            || state
                .domains
                .library
                .state
                .is_scan_start_pending(target.library, ScanRunMode::Manual)
        {
            return false;
        }
    }
    target.correlation
        == w.scans
            .entries
            .get(&target.library)
            .and_then(|e| e.intent.as_ref())
            .map(|i| i.correlation)
}
fn domain(message: Message) -> DomainMessage {
    DomainMessage::Ui(
        SettingsUiMessage::Workspace(workspace::Message::Scan(message)).into(),
    )
}
impl Controls {
    fn cancel(&mut self, target: &Target, preview: Uuid) {
        if self
            .confirmation
            .as_ref()
            .is_some_and(|p| p.target == *target && p.id == preview)
        {
            self.confirmation = None;
        }
        // Preparing is read-only. A late read cannot reopen a canceled preview.
        if self.pending.as_ref().is_some_and(|r| {
            r.kind == Kind::Prepare && r.target == *target && r.id == preview
        }) {
            self.pending = None;
        }
    }
    fn accept(&mut self, request: &Request, current: bool) -> bool {
        if !self.pending.as_ref().is_some_and(|r| r.id == request.id) {
            return false;
        }
        self.pending = None;
        current && self.visit == Some(request.target.visit)
    }
}
pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    let (target, kind, previous) = match message {
        Message::ToggleDetails(target, command) => {
            if request_details(state, &target, command).is_some() {
                let details = &mut state
                    .domains
                    .settings
                    .workspace
                    .scans
                    .expanded_details;
                if !details.remove(&command) {
                    details.insert(command);
                }
            }
            return DomainUpdateResult::task(Task::none());
        }
        Message::CopyDetails(target, command) => {
            return DomainUpdateResult::task(
                request_details(state, &target, command)
                    .map(|details| {
                        iced::clipboard::write(details.clipboard_text())
                    })
                    .unwrap_or_else(Task::none),
            );
        }
        Message::TraversePreview(target, id, backwards) => {
            if preview(state)
                .is_some_and(|(t, current)| *t == target && current == id)
            {
                use iced::advanced::widget::operation;
                let action: Box<dyn operation::Operation> = if backwards {
                    Box::new(operation::focusable::focus_previous())
                } else {
                    Box::new(operation::focusable::focus_next())
                };
                return DomainUpdateResult::task(
                    iced::advanced::widget::operate(operation::scope(
                        preview_id(id),
                        action,
                    ))
                    .map(|()| DomainMessage::NoOp),
                );
            }
            return DomainUpdateResult::task(Task::none());
        }
        Message::CancelPrepareScan(target, preview) => {
            let current = self::preview(state)
                .is_some_and(|(t, id)| *t == target && id == preview);
            state
                .domains
                .settings
                .workspace
                .scans
                .cancel(&target, preview);
            return DomainUpdateResult::task(if current {
                crate::common::input_focus::main(opener_id(&target))
            } else {
                Task::none()
            });
        }
        Message::Finished(request, result) => {
            let current = bound(state, &request.target, &request.session)
                && state
                    .domains
                    .ui
                    .state
                    .library_maintenance_confirmation
                    .is_none()
                && state
                    .domains
                    .ui
                    .state
                    .library_maintenance_in_flight
                    .is_none();
            if !state
                .domains
                .settings
                .workspace
                .scans
                .accept(&request, current)
            {
                return DomainUpdateResult::task(Task::none());
            }
            let controls = &mut state.domains.settings.workspace.scans;
            match result {
                Ok(observation) => {
                    if request.kind == Kind::Prepare {
                        if observation.can_start_new() {
                            let mut target = request.target.clone();
                            target.correlation = observation
                                .intent
                                .as_ref()
                                .map(|i| i.correlation);
                            controls.confirmation = Some(Preview {
                                id: request.id,
                                target,
                                observation: observation.clone(),
                            });
                        } else {
                            controls.error = Some("The previous request is active or unconfirmed. Its receipt was preserved; check its status again.".into());
                        }
                    } else {
                        controls.error = None;
                    }
                    controls
                        .entries
                        .insert(request.target.library, observation);
                    let task = if request.kind != Kind::Prepare {
                        Task::done(DomainMessage::Library(
                            LibraryMessage::FetchActiveScans,
                        ))
                    } else if controls.confirmation.is_some() {
                        crate::common::input_focus::main(cancel_id(request.id))
                    } else {
                        Task::none()
                    };
                    return DomainUpdateResult::task(task);
                }
                Err(error) => {
                    controls.error = Some(error);
                    // A failed start may already be durably dispatched. Reload its
                    // actual receipt instead of retaining a misleading Start label.
                    if let Some(key) = super::key(state, request.target.library)
                    {
                        match super::current(&key) {
                            Ok(intent) => {
                                state
                                    .domains
                                    .settings
                                    .workspace
                                    .scans
                                    .entries
                                    .insert(
                                        request.target.library,
                                        local(intent),
                                    );
                            }
                            Err(error) => {
                                state.domains.settings.workspace.scans.error =
                                    Some(error)
                            }
                        }
                    }
                }
            }
            return DomainUpdateResult::task(Task::none());
        }
        Message::Start(t) => (t, Kind::Start, None),
        Message::Check(t) => (t, Kind::Check, None),
        Message::CheckPrevious(t, previous) => (t, Kind::Check, Some(previous)),
        Message::PrepareScan(t) => (t, Kind::Prepare, None),
        Message::ConfirmPrepareScan(t, preview) => {
            if !state
                .domains
                .settings
                .workspace
                .scans
                .confirmation
                .as_ref()
                .is_some_and(|p| {
                    p.target == t
                        && p.id == preview
                        && p.observation.can_start_new()
                })
            {
                return DomainUpdateResult::task(Task::none());
            }
            (t, Kind::New, None)
        }
    };
    if !enabled(state, &target, kind) {
        return DomainUpdateResult::task(Task::none());
    }
    let Some(key) = super::key(state, target.library) else {
        return DomainUpdateResult::task(Task::none());
    };
    let session = state.domains.settings.workspace.session.clone().unwrap();
    let consent = state
        .domains
        .settings
        .workspace
        .scans
        .confirmation
        .as_ref()
        .and_then(|p| p.observation.consent());
    let request = Request {
        consent,
        previous,
        id: Uuid::new_v4(),
        target,
        kind,
        session,
    };
    let controls = &mut state.domains.settings.workspace.scans;
    controls.error = None;
    controls.confirmation = None;
    controls.pending = Some(request.clone());
    let callback = request.clone();
    let focus = (kind == Kind::Prepare)
        .then(|| crate::common::input_focus::main(cancel_id(request.id)))
        .unwrap_or_else(Task::none);
    DomainUpdateResult::task(Task::batch([
        focus,
        Task::perform(
            async move {
                match request.kind {
                    Kind::Check | Kind::Prepare => {
                        if let Some(previous) = request.previous {
                            super::check_previous(
                                &request.session,
                                &key,
                                request.target.library,
                                previous,
                            )
                            .await
                        } else {
                            super::check(
                                &request.session,
                                &key,
                                request.target.library,
                            )
                            .await
                        }
                    }
                    Kind::Start => {
                        super::start_observed(
                            &request.session,
                            &key,
                            request.target.library,
                            request.target.correlation,
                        )
                        .await
                    }
                    Kind::New => {
                        super::new_scan(
                            &request.session,
                            &key,
                            request.target.library,
                            request.target.correlation,
                            request.consent.ok_or(
                                "Separate-scan confirmation is required",
                            )?,
                        )
                        .await
                    }
                }
            },
            move |result| domain(Message::Finished(callback.clone(), result)),
        ),
    ]))
}

#[cfg(test)]
pub(crate) mod tests;
