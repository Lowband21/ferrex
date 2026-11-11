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
    endpoint: Uuid,
}
impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerDraft")
            .field("visit", &self.visit)
            .finish_non_exhaustive()
    }
}

fn pre_auth(state: &State) -> bool {
    !state.interface_mode.is_tenfoot()
        && !state.is_authenticated
        && !state.domains.auth.state.is_authenticated
        && !matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::Authenticated { .. }
        )
}

pub fn current(state: &State) -> Option<&Draft> {
    state.domains.auth.server_editor.as_ref().filter(|draft| {
        pre_auth(state) && draft.endpoint == state.endpoint.generation
    })
}

pub(crate) fn synchronize(state: &mut State) {
    if current(state).is_none() {
        state.domains.auth.server_editor = None;
    }
}

pub fn message(message: Message) -> DomainMessage {
    DomainMessage::Auth(AuthMessage::ServerRecovery(message))
}

fn close(state: &mut State) -> Task<DomainMessage> {
    state.domains.auth.server_editor = None;
    state.focus.clear();
    let return_area = match state.domains.auth.state.auth_flow {
        AuthenticationFlow::SetupStatusUnavailable => {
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
    if !pre_auth(state) || state.endpoint.retiring {
        return DomainUpdateResult::task(Task::none());
    }
    let mut picker = DomainUpdateResult::task(Task::none());
    let task = match message {
        Message::Open { endpoint }
            if endpoint == state.endpoint.generation
                && (state.domains.auth.state.setup_status_failed
                    || matches!(
                        state.connection.state(),
                        Some(
                            ferrex_presentation::connection_lifecycle::ConnectionState::Unavailable { .. }
                                | ferrex_presentation::connection_lifecycle::ConnectionState::NoServer { .. }
                        )
                    )
                    || matches!(
                        state.domains.auth.state.auth_flow,
                        AuthenticationFlow::PreAuthLogin { loading: false, .. }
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
                    value: state.server_url.clone(),
                    visit: Uuid::new_v4(),
                    submitted: false,
                    endpoint,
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
            let same_address = ApiClient::normalize_endpoint(&value)
                .ok()
                .zip(ApiClient::normalize_endpoint(&state.server_url).ok())
                .is_some_and(|(draft, current)| draft == current);
            if same_address {
                // The current address: no choice was made. The login flow
                // reads its status again; the lifecycle retries itself.
                state.domains.auth.server_editor = None;
                state.focus.clear();
                picker = crate::connection::picker_cancelled(state);
                Task::done(DomainMessage::Auth(AuthMessage::CheckSetupStatus))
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
        _ => Task::none(),
    };
    DomainUpdateResult::with_events(
        Task::batch([task, picker.task]),
        picker.events,
    )
}
