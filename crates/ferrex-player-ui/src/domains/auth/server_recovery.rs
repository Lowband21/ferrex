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

/// The button that opens the editor in the settings.
pub const CHANGE_ID: &str = "settings-change-server";

pub struct Draft {
    pub value: String,
    pub visit: Uuid,
    pub submitted: bool,
    pub lookup: Option<Uuid>,
    epoch: u64,
}
impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerDraft")
            .field("visit", &self.visit)
            .finish_non_exhaustive()
    }
}

/// Somebody who is signed in changes the server on a page of the settings.
fn in_settings(state: &State) -> bool {
    use crate::domains::{settings::SettingsSection, ui::types::ViewState};
    matches!(state.domains.ui.state.view, ViewState::UserSettings)
        && state.domains.settings.current_section == SettingsSection::Connection
}

/// The editor serves the login flow, the lifecycle's access-error screen and
/// the settings, on the desktop.
fn editable(state: &State) -> bool {
    !state.interface_mode.is_tenfoot()
        && (crate::domains::ui::views::auth::access_error_shown(state)
            || in_settings(state)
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
    if in_settings(state) {
        return input_focus::main(CHANGE_ID);
    }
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
    } else if matches!(
        state.domains.auth.state.auth_flow,
        AuthenticationFlow::SelectingUser { .. }
            | AuthenticationFlow::FirstRunSetup { .. }
    ) {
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
                    lookup: None,
                    epoch,
                });
            }
            // There Tab reaches everything on the page.
            if !in_settings(state) {
                state.focus.activate(FocusArea::AuthServerEditor);
            }
            input_focus::main(ids::auth_server_address())
        }
        Message::Edit { visit, value }
            if current(state).is_some_and(|draft| draft.visit == visit) =>
        {
            let draft = state.domains.auth.server_editor.as_mut().unwrap();
            draft.value = value;
            draft.submitted = false;
            draft.lookup = None;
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
            if current(state).unwrap().lookup.is_some() { return DomainUpdateResult::task(Task::none()); }
            if let Err(error) = ferrex_connect::discovery::validate_chooser_input(&value) {
                state.domains.auth.server_editor.as_mut().unwrap().submitted = true;
                state.endpoint.error = Some(error.to_string());
                return DomainUpdateResult::task(Task::none());
            }
            if ferrex_connect::discovery::is_directory_connection_link(&value) {
                let Some(picker) = state.connection.picker_token() else { return DomainUpdateResult::task(Task::none()); };
                let request = Uuid::new_v4();
                let draft = state.domains.auth.server_editor.as_mut().unwrap();
                draft.lookup = Some(request); draft.submitted = true;
                state.endpoint.error = None;
                let task = Task::perform(async move {
                    ferrex_connect::NativeConnection::resolve_link(value).await.and_then(|descriptor| descriptor.to_link())
                        .map_err(|_| "Could not look up that connection. Check the code link or ask the owner for a new one.".to_owned())
                }, move |result| self::message(Message::Resolved { visit, request, picker, result }));
                return DomainUpdateResult::task(crate::endpoint::fence(task, state.connection.epoch()));
            }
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
        Message::Resolved { visit, request, picker: owner, result }
            if current(state).is_some_and(|draft| draft.visit == visit && draft.lookup == Some(request))
                && state.connection.picker_token() == Some(owner) => {
            match result {
                Ok(destination) => Task::done(DomainMessage::Endpoint(crate::endpoint::Message::SelectForPicker { destination, picker: owner, request })),
                Err(error) => { state.domains.auth.server_editor.as_mut().unwrap().lookup = None; state.endpoint.error = Some(error); Task::none() },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_settings_offer_another_server_to_whoever_is_signed_in() {
        use crate::domains::{settings::SettingsSection, ui::types::ViewState};
        let mut state = State::new("http://127.0.0.1:9".into());
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user: ferrex_core::player_prelude::User {
                    id: Uuid::new_v4(),
                    username: "anna".into(),
                    display_name: "Anna".into(),
                    avatar_url: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    last_login: None,
                    is_active: true,
                    email: None,
                    preferences: Default::default(),
                },
                mode: ferrex_player_auth::types::AuthenticationMode::Online,
            };
        crate::connection::testing::bind(&mut state);
        let epoch = state.connection.epoch();
        drop(update(&mut state, Message::Open { epoch }));
        assert!(current(&state).is_none(), "not from any other page");
        state.domains.ui.state.view = ViewState::UserSettings;
        state.domains.settings.current_section = SettingsSection::Connection;
        drop(update(&mut state, Message::Open { epoch }));
        assert!(current(&state).is_some());
        assert!(state.connection.picker_open());
        // Whoever goes elsewhere has chosen nothing.
        state.domains.settings.current_section = SettingsSection::Profile;
        drop(reconcile(&mut state));
        assert!(!state.connection.picker_open());
        assert_eq!(state.server_url, "http://127.0.0.1:9");
    }

    #[tokio::test]
    async fn edited_or_cancelled_lookup_cannot_choose_a_server() {
        let mut state = State::new("http://127.0.0.1:9".into());
        crate::connection::testing::signed_out(&mut state);
        let epoch = state.connection.epoch();
        drop(update(&mut state, Message::Open { epoch }));
        let visit = current(&state).unwrap().visit;
        drop(update(
            &mut state,
            Message::Edit {
                visit,
                value:
                    "https://directory.invalid/ferrex-connect/join/0123456789"
                        .into(),
            },
        ));
        drop(update(&mut state, Message::Connect { visit }));
        let request = current(&state).unwrap().lookup.unwrap();
        let picker = state.connection.picker_token().unwrap();
        let late = Message::Resolved {
            visit,
            request,
            picker,
            result: Ok("http://different.invalid".into()),
        };
        drop(update(
            &mut state,
            Message::Edit {
                visit,
                value: "new draft".into(),
            },
        ));
        assert!(
            iced_runtime::task::into_stream(
                update(&mut state, late.clone()).task
            )
            .is_none()
        );
        assert_eq!(current(&state).unwrap().value, "new draft");
        drop(update(&mut state, Message::Cancel { visit }));
        drop(update(&mut state, Message::Open { epoch }));
        assert_ne!(current(&state).unwrap().visit, visit);
        assert!(
            iced_runtime::task::into_stream(update(&mut state, late).task)
                .is_none()
        );
        assert_eq!(state.selected_endpoint, "http://127.0.0.1:9");
    }
}
