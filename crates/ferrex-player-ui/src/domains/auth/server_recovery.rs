//! Desktop address editing owns no connection, credentials or service factory.
use crate::{
    common::{
        focus::{FocusArea, ids},
        input_focus,
        messages::{DomainMessage, DomainUpdateResult},
    },
    state::State,
};
use ferrex_player_api::ApiClient;
use ferrex_player_auth::{
    messages::{AuthMessage, ServerRecoveryMessage as Message},
    types::AuthenticationFlow,
};
use iced::Task;
use uuid::Uuid;

pub struct Draft {
    pub value: String,
    pub visit: Uuid,
    pub submitted: bool,
    epoch: u64,
}
impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerDraft")
            .field("visit", &self.visit)
            .finish_non_exhaustive()
    }
}

/// The editor serves the login flow and the lifecycle's access-error
/// screen, on the desktop.
fn editable(state: &State) -> bool {
    !state.interface_mode.is_tenfoot()
        && (crate::domains::ui::views::auth::access_error_shown(state)
            || (!state.is_authenticated
                && !state.domains.auth.state.is_authenticated
                && !matches!(
                    state.domains.auth.state.auth_flow,
                    AuthenticationFlow::Authenticated { .. }
                )))
}

/// A sign-in or setup request is in flight.
fn signing_in(state: &State) -> bool {
    matches!(
        state.domains.auth.state.auth_flow,
        AuthenticationFlow::PreAuthLogin { loading: true, .. }
            | AuthenticationFlow::EnteringCredentials { loading: true, .. }
            | AuthenticationFlow::FirstRunSetup { loading: true, .. }
            | AuthenticationFlow::CheckingDevice { .. }
    )
}

pub fn current(state: &State) -> Option<&Draft> {
    state.domains.auth.server_editor.as_ref().filter(|draft| {
        editable(state) && draft.epoch == state.connection.epoch()
    })
}

pub(crate) fn synchronize(state: &mut State) {
    if current(state).is_none() {
        state.domains.auth.server_editor = None;
    }
}

/// The lifecycle's server picker is open, but no editor shows it any more
/// (this one closed when it stopped being editable, or the ten-foot one was
/// never open) and no server change is replacing the services, which
/// reports the choice itself: no choice was made, so report `Cancelled`
/// (D6). Otherwise Change server stays disabled behind a picker nobody can
/// close. Runs after every update.
pub(crate) fn reconcile(state: &mut State) -> DomainUpdateResult {
    synchronize(state);
    let shown = state.domains.auth.server_editor.is_some()
        || crate::domains::ui::views::tenfoot::access::server_editing(state);
    if !state.connection.picker_open() || shown || state.endpoint.draining() {
        return DomainUpdateResult::task(Task::none());
    }
    crate::connection::picker_cancelled(state)
}

pub fn message(message: Message) -> DomainMessage {
    DomainMessage::Auth(AuthMessage::ServerRecovery(message))
}

fn close(state: &mut State) -> Task<DomainMessage> {
    state.domains.auth.server_editor = None;
    state.focus.clear();
    let return_area = match state.domains.auth.state.auth_flow {
        _ if crate::domains::ui::views::auth::recovery_shown(state) => {
            Some(FocusArea::AuthServerRecovery)
        }
        AuthenticationFlow::PreAuthLogin { .. } => {
            Some(FocusArea::AuthPreAuthLogin)
        }
        _ => None,
    };
    if let Some(area) = return_area {
        state.focus.activate(area);
        input_focus::main(ids::auth_server_change())
    } else {
        super::update::focus_task_for_current_auth_flow(state)
    }
}

pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    synchronize(state);
    if !editable(state) || state.endpoint.draining() {
        return DomainUpdateResult::task(Task::none());
    }
    let mut picker = DomainUpdateResult::task(Task::none());
    let task = match message {
        // The lifecycle's view offers Change server (D6), and no sign-in
        // that could still land is in flight.
        Message::Open { epoch }
            if epoch == state.connection.epoch()
                && !signing_in(state)
                && (state.connection.picker_open()
                    || state.connection.offers(
                        ferrex_presentation::connection_lifecycle::ConnectionActionKind::ChangeServer,
                    )) =>
        {
            // This editor is the lifecycle's server picker (D6).
            let (opened, result) = crate::connection::open_picker(state);
            picker = result;
            if !opened {
                return picker;
            }
            if current(state).is_none() {
                state.domains.auth.server_editor = Some(Draft {
                    value: state.selected_endpoint.clone(),
                    visit: Uuid::new_v4(),
                    submitted: false,
                    epoch,
                });
            }
            state.focus.activate(FocusArea::AuthServerEditor);
            input_focus::main(ids::auth_server_address())
        }
        Message::Edit { visit, value }
            if current(state).is_some_and(|draft| draft.visit == visit) =>
        {
            let draft = state.domains.auth.server_editor.as_mut().unwrap();
            draft.value = value;
            draft.submitted = false;
            Task::none()
        }
        Message::Cancel { visit }
            if current(state).is_some_and(|draft| draft.visit == visit) =>
        {
            picker = crate::connection::picker_cancelled(state);
            close(state)
        }
        Message::Connect { visit }
            if current(state).is_some_and(|draft| draft.visit == visit) =>
        {
            let value = current(state).unwrap().value.clone();
            let same_address = ApiClient::normalize_profile(&value)
                .ok()
                .zip(ApiClient::normalize_profile(&state.selected_endpoint).ok())
                .is_some_and(|(draft, current)| draft == current);
            if same_address {
                // The current address: no choice was made, and the
                // lifecycle's own retry keeps checking it (D6).
                picker = crate::connection::picker_cancelled(state);
                close(state)
            } else {
                // Validation, retirement and replacement all remain with Select.
                // Keep the form mounted so its authoritative error can be fixed.
                state.domains.auth.server_editor.as_mut().unwrap().submitted =
                    true;
                Task::done(DomainMessage::Endpoint(
                    crate::endpoint::Message::Select(value),
                ))
            }
        }
        // A stale visit or an unoffered action is refused with no work.
        _ => return DomainUpdateResult::task(Task::none()),
    };
    DomainUpdateResult::with_events(
        Task::batch([task, picker.task]),
        picker.events,
    )
}
