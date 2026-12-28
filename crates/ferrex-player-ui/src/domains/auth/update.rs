use super::update_handlers::*;
use crate::common::focus::{FocusArea, FocusMessage, ids};
use crate::common::input_focus;
use crate::common::messages::{
    CrossDomainEvent, DomainMessage, DomainUpdateResult,
};
use crate::domains::auth::messages as auth;
use crate::state::State;
use iced::Task;
use log::{error, info};

// Helper macro to wrap task results
macro_rules! wrap_task {
    ($task:expr_2021) => {
        DomainUpdateResult::task($task.map(DomainMessage::Auth))
    };
}

/// Only open the validated address that the player is currently showing.
fn provider_address(state: &State, open: bool) -> Task<DomainMessage> {
    use ferrex_player_auth::types::{AuthenticationFlow, CodeKind};
    let AuthenticationFlow::SignInCode {
        kind: CodeKind::Provider { url },
        loading: false,
        ..
    } = &state.domains.auth.state.auth_flow
    else {
        return Task::none();
    };
    if state.connection.player_sign_in_url() != Some(url.as_str()) {
        return Task::none();
    }
    if !open {
        return iced::clipboard::write(url.clone());
    }
    let address = url.clone();
    Task::perform(
        async move {
            let opened = crate::domains::console::browse(&address).await;
            (!opened).then_some(address)
        },
        |failed| match failed {
            Some(url) => DomainMessage::Auth(
                auth::AuthMessage::ProviderBrowserFailed(url),
            ),
            None => DomainMessage::NoOp,
        },
    )
}

fn focus_area_for_current_auth_flow(state: &State) -> Option<FocusArea> {
    use crate::domains::auth::types::{
        AuthenticationFlow, CredentialType, SetupStep,
    };

    if super::server_recovery::current(state).is_some() {
        return Some(FocusArea::AuthServerEditor);
    }
    if lifecycle_screen(state) && !state.interface_mode.is_tenfoot() {
        return Some(FocusArea::AuthServerRecovery);
    }
    match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::PreAuthLogin { .. } => {
            Some(FocusArea::AuthPreAuthLogin)
        }
        AuthenticationFlow::SignInCode { .. }
        | AuthenticationFlow::EnteringCredentials {
            input_type: CredentialType::Password,
            ..
        } => Some(FocusArea::AuthPasswordEntry),
        AuthenticationFlow::EnteringCredentials {
            input_type: CredentialType::Pin { .. },
            ..
        } => Some(FocusArea::AuthPinEntry),
        AuthenticationFlow::SettingUpPin {
            purpose:
                Some(ferrex_player_api::auth::EnrollmentPurpose::VerifyExisting),
            ..
        } => Some(FocusArea::AuthPinEntry),
        AuthenticationFlow::SettingUpPin { .. } => {
            Some(FocusArea::AuthPinSetup)
        }
        AuthenticationFlow::FirstRunSetup {
            current_step: SetupStep::Account,
            ..
        } => Some(FocusArea::AuthFirstRunSetup),
        AuthenticationFlow::FirstRunSetup {
            current_step: SetupStep::SetupToken,
            ..
        } => Some(FocusArea::AuthFirstRunCode),
        AuthenticationFlow::FirstRunSetup {
            current_step: SetupStep::Pin,
            ..
        } => Some(FocusArea::AuthFirstRunPinSetup),
        _ => None,
    }
}

/// The lifecycle's own view shows in place of the login flow or content:
/// its recovery card, or the access-error screen (D6).
pub(crate) fn lifecycle_screen(state: &State) -> bool {
    crate::domains::ui::views::auth::recovery_shown(state)
        || crate::domains::ui::views::auth::access_error_shown(state)
}

pub(crate) fn focus_task_for_current_auth_flow(
    state: &State,
) -> Task<DomainMessage> {
    match focus_area_for_current_auth_flow(state) {
        Some(area) => {
            Task::done(DomainMessage::Focus(FocusMessage::Activate(area)))
        }
        None => Task::done(DomainMessage::Focus(FocusMessage::Clear)),
    }
}

fn auth_task_with_current_focus(
    task: Task<auth::AuthMessage>,
    state: &State,
) -> DomainUpdateResult {
    DomainUpdateResult::task(Task::batch(vec![
        task.map(DomainMessage::Auth),
        focus_task_for_current_auth_flow(state),
    ]))
}

/// What follows from the server's answer in the setup. It may refuse a step
/// because somebody made the first account elsewhere, such as in a browser.
fn setup_answered(
    state: &State,
    task: Task<auth::AuthMessage>,
    refused: bool,
) -> DomainUpdateResult {
    let accounts = if refused {
        crate::connection::look_for_accounts(state)
    } else {
        Task::none()
    };
    DomainUpdateResult::task(Task::batch(vec![
        task.map(DomainMessage::Auth),
        accounts,
    ]))
}

fn auth_result_focus_task(state: &State) -> Task<DomainMessage> {
    use crate::domains::auth::types::{AuthenticationFlow, CredentialType};

    match &state.domains.auth.state.auth_flow {
        // The cells of a refused PIN are empty. Whoever sent it with the
        // button can type it again without another click. Their area is
        // active all the while, so activating it once more would do nothing.
        AuthenticationFlow::EnteringCredentials {
            input_type: CredentialType::Pin { .. },
            input,
            ..
        } if input.is_empty() && !state.interface_mode.is_tenfoot() => {
            input_focus::main(ids::auth_pin_entry())
        }
        AuthenticationFlow::SignInCode { .. }
            if !state.interface_mode.is_tenfoot() =>
        {
            input_focus::main(ids::auth_password_entry())
        }
        AuthenticationFlow::SettingUpPin {
            purpose:
                Some(ferrex_player_api::auth::EnrollmentPurpose::VerifyExisting),
            ..
        } => Task::done(DomainMessage::Focus(FocusMessage::Activate(
            FocusArea::AuthPinEntry,
        ))),
        AuthenticationFlow::SettingUpPin { .. } => {
            Task::done(DomainMessage::Focus(FocusMessage::Activate(
                FocusArea::AuthPinSetup,
            )))
        }
        AuthenticationFlow::Authenticated { .. } => {
            Task::done(DomainMessage::Focus(FocusMessage::Clear))
        }
        _ => Task::none(),
    }
}

/// A form that lacks something was refused by the app itself. Whoever sent it
/// with the button goes on typing in the field that is missing.
fn missing_field_focus_task(state: &State) -> Task<DomainMessage> {
    use crate::domains::auth::types::{AuthenticationFlow, SetupStep};

    // The television has a keyboard of its own for every field.
    if state.interface_mode.is_tenfoot() {
        return Task::none();
    }
    let field = match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::PreAuthLogin {
            username,
            error: Some(_),
            ..
        } => {
            if username.trim().is_empty() {
                ids::auth_pre_auth_username()
            } else {
                ids::auth_pre_auth_password()
            }
        }
        AuthenticationFlow::FirstRunSetup {
            current_step: SetupStep::Account,
            username,
            display_name,
            password,
            error: Some(_),
            ..
        } => {
            if username.trim().is_empty() {
                ids::auth_first_run_username()
            } else if display_name.trim().is_empty() {
                ids::auth_first_run_display_name()
            } else if password.is_empty() {
                ids::auth_first_run_password()
            } else {
                ids::auth_first_run_confirm_password()
            }
        }
        AuthenticationFlow::FirstRunSetup {
            current_step: SetupStep::SetupToken,
            error: Some(_),
            ..
        } => ids::auth_first_run_setup_token(),
        _ => return Task::none(),
    };
    input_focus::main(field)
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn update_auth(
    state: &mut State,
    message: auth::AuthMessage,
) -> DomainUpdateResult {
    match message {
        // Core auth flow
        auth::AuthMessage::ServerRecovery(message) => {
            super::server_recovery::update(state, message)
        }

        // User management
        auth::AuthMessage::LoadUsers => wrap_task!(handle_load_users(state)),

        auth::AuthMessage::UsersLoaded(result) => {
            let task = handle_users_loaded(state, result);
            auth_task_with_current_focus(task, state)
        }

        // Pre-auth login
        auth::AuthMessage::PreAuthUpdateUsername(value) => {
            wrap_task!(handle_pre_auth_update_username(state, value))
        }
        auth::AuthMessage::PreAuthTogglePasswordVisibility => {
            wrap_task!(handle_pre_auth_toggle_password_visibility(state))
        }
        auth::AuthMessage::PreAuthToggleRememberDevice => {
            wrap_task!(handle_pre_auth_toggle_remember_device(state))
        }
        auth::AuthMessage::PreAuthSubmit => {
            let task = handle_pre_auth_submit(state);
            DomainUpdateResult::task(Task::batch(vec![
                task.map(DomainMessage::Auth),
                missing_field_focus_task(state),
            ]))
        }

        auth::AuthMessage::SelectUser(user_id) => {
            wrap_task!(handle_select_user(state, user_id))
        }

        auth::AuthMessage::BackToUserSelection => {
            wrap_task!(handle_back_to_user_selection(state))
        }

        // Login results: a new login, which the connection lifecycle
        // verifies before the session counts as signed in (D6).
        auth::AuthMessage::LoginSuccess(user, permissions) => {
            crate::connection::login_succeeded(state, user, permissions)
        }

        auth::AuthMessage::WatchStatusLoaded(result) => {
            // Watch-state improves the UX, but should not control overall auth completion.
            // Auth completion is centralized in the LoginSuccess path only.
            let task = handle_watch_status_loaded(state, result);
            DomainUpdateResult::task(task.map(DomainMessage::Auth))
        }

        // Signing out ends the lifecycle's session; its `ClearSession`
        // runs the server sign-out (D6).
        auth::AuthMessage::Logout => crate::connection::activate(
            state,
            ferrex_presentation::connection_lifecycle::ConnectionActionKind::SignOut,
        ),

        auth::AuthMessage::RetireRevokedSession(session, notice) => {
            wrap_task!(handle_retire_session(state, session, notice, true))
        }
        auth::AuthMessage::EndUnconfirmedSession(session, notice) => {
            wrap_task!(handle_retire_session(state, session, notice, false))
        }

        // The native sign-out ended the session: the lifecycle ends its own
        // (D6). Its AuthorityChanged(none) runs the sign-out cleanup (the
        // root update ends the remote link once it signed out), and its
        // probe starts the login flow: the password form, with the
        // retirement notice.
        auth::AuthMessage::SessionRetired {
            session,
            notice,
            result,
        } => {
            let retirement = match result {
                Ok(Some(retirement)) if retirement.is_current() => retirement,
                Err(error) if session.is_current() => {
                    state.domains.settings.workspace.error = Some(error);
                    return DomainUpdateResult::task(Task::none());
                }
                _ => return DomainUpdateResult::task(Task::none()),
            };
            let messages: Vec<String> = notice
                .into_iter()
                .chain(retirement.cleanup_error().map(str::to_owned))
                .collect();
            let task = handle_session_retired(
                state,
                (!messages.is_empty()).then(|| messages.join(" ")),
            );
            let cleared = crate::connection::credentials_cleared(state);
            DomainUpdateResult::with_events(
                Task::batch([
                    task.map(DomainMessage::Auth),
                    cleared.task,
                    focus_task_for_current_auth_flow(state),
                ]),
                cleared.events,
            )
        }

        auth::AuthMessage::LogoutComplete
        | auth::AuthMessage::LogoutFailed(_) => {
            // Invalidate playback and media state even when remote revocation is unavailable.
            let task = match message {
                auth::AuthMessage::LogoutFailed(error) => {
                    handle_logout_failed(state, error)
                }
                _ => handle_logout_complete(state),
            };
            let events = vec![
                CrossDomainEvent::ClearMediaStore,
                CrossDomainEvent::ClearLibraries,
                CrossDomainEvent::ClearCurrentShowData,
                CrossDomainEvent::UserLoggedOut,
            ];
            DomainUpdateResult::with_events(
                task.map(DomainMessage::Auth),
                events,
            )
        }

        // Device auth flow
        auth::AuthMessage::DeviceStatusChecked(user, result) => {
            let device_task = handle_device_status_checked(state, user, result);
            auth_task_with_current_focus(device_task, state)
        }

        auth::AuthMessage::UpdateCredential(input) => {
            wrap_task!(handle_auth_flow_update_credential(state, input))
        }

        auth::AuthMessage::SubmitCredential => {
            wrap_task!(handle_auth_flow_submit_credential(state))
        }

        auth::AuthMessage::TogglePasswordVisibility => {
            wrap_task!(handle_auth_flow_toggle_password_visibility(state))
        }

        auth::AuthMessage::ToggleRememberDevice => {
            wrap_task!(handle_auth_flow_toggle_remember_device(state))
        }

        auth::AuthMessage::RememberDeviceSynced(enabled) => {
            wrap_task!(handle_remember_device_synced(state, enabled))
        }

        auth::AuthMessage::AuthResult(result) => {
            let accounts = if result.is_err() {
                crate::connection::look_for_accounts(state)
            } else {
                Task::none()
            };
            let task = handle_auth_flow_auth_result(state, result);
            DomainUpdateResult::task(Task::batch(vec![
                task.map(DomainMessage::Auth),
                auth_result_focus_task(state),
                accounts,
            ]))
        }

        auth::AuthMessage::RequireFactor | auth::AuthMessage::UseProvider => {
            let provider = matches!(message, auth::AuthMessage::UseProvider);
            let task = handle_sign_in_code(state, provider);
            auth_task_with_current_focus(task, state)
        }
        auth::AuthMessage::CopyProviderUrl | auth::AuthMessage::OpenProviderUrl => {
            let open = matches!(message, auth::AuthMessage::OpenProviderUrl);
            DomainUpdateResult::task(provider_address(state, open))
        }
        auth::AuthMessage::ProviderBrowserFailed(address) => {
            use ferrex_player_auth::types::{AuthenticationFlow, CodeKind};
            if let AuthenticationFlow::SignInCode {
                kind: CodeKind::Provider { url },
                error,
                loading: false,
                ..
            } = &mut state.domains.auth.state.auth_flow
                && *url == address && error.is_none()
            {
                *error = Some("Couldn’t open the browser. Copy the address and open it on another device.".into());
            }
            DomainUpdateResult::task(Task::none())
        }
        auth::AuthMessage::UsePasswordLogin => {
            let task = handle_auth_flow_use_password_login(state);
            auth_task_with_current_focus(task, state)
        }

        // The reset ends the lifecycle's session (D6): its
        // AuthorityChanged(none) runs the sign-out cleanup, and its probe
        // starts the login flow once the reset has cleared what it reads.
        auth::AuthMessage::ResetLocalAuthState => {
            let task = handle_reset_local_auth_state(state);
            state.connection.resetting = true;
            let cleared = crate::connection::credentials_cleared(state);
            DomainUpdateResult::with_events(
                Task::batch([task.map(DomainMessage::Auth), cleared.task]),
                cleared.events,
            )
        }

        auth::AuthMessage::LocalAuthStateReset(result) => {
            let task = handle_local_auth_state_reset(state, result);
            auth_task_with_current_focus(task, state)
        }

        auth::AuthMessage::SetupPin => {
            let task = handle_auth_flow_setup_pin(state);
            auth_task_with_current_focus(task, state)
        }

        auth::AuthMessage::UpdatePin(pin) => {
            wrap_task!(handle_auth_flow_update_pin(state, pin))
        }

        auth::AuthMessage::UpdateConfirmPin(pin) => {
            wrap_task!(handle_auth_flow_update_confirm_pin(state, pin))
        }

        auth::AuthMessage::SubmitPin => {
            wrap_task!(handle_auth_flow_submit_pin(state))
        }

        auth::AuthMessage::PinSet(result) => {
            wrap_task!(handle_auth_flow_pin_set(state, result))
        }

        auth::AuthMessage::Retry => {
            let task = handle_auth_flow_retry(state);
            auth_task_with_current_focus(task, state)
        }

        auth::AuthMessage::Back => {
            let task = handle_auth_flow_back(state);
            auth_task_with_current_focus(task, state)
        }

        // Admin PIN unlock management
        auth::AuthMessage::EnableAdminPinUnlock => {
            wrap_task!(handle_enable_admin_pin_unlock(state))
        }

        auth::AuthMessage::DisableAdminPinUnlock => {
            wrap_task!(handle_disable_admin_pin_unlock(state))
        }

        auth::AuthMessage::AdminPinUnlockToggled(result) => {
            wrap_task!(handle_admin_pin_unlock_toggled(state, result))
        }

        // Admin setup flow
        auth::AuthMessage::UpdateSetupField(field) => {
            wrap_task!(handle_update_setup_field(state, field))
        }

        auth::AuthMessage::ToggleSetupPasswordVisibility => {
            wrap_task!(handle_toggle_setup_password_visibility(state))
        }

        auth::AuthMessage::SubmitSetup => {
            wrap_task!(handle_submit_setup(state))
        }

        auth::AuthMessage::SetupComplete(access_token, refresh_token) => {
            wrap_task!(handle_setup_complete(
                state,
                access_token,
                refresh_token,
            ))
        }

        auth::AuthMessage::SetupDeviceLoginFailed { username, error } => {
            if let crate::domains::auth::types::AuthenticationFlow::FirstRunSetup {
                ..
            } = &state.domains.auth.state.auth_flow
            {
                state.domains.auth.state.auth_flow =
                    crate::domains::auth::types::AuthenticationFlow::PreAuthLogin {
                        username,
                        password: crate::domains::auth::security::secure_credential::SecureCredential::new(String::new()),
                        show_password: false,
                        remember_device: true,
                        error: Some(error),
                        loading: false,
                    };
            }
            DomainUpdateResult::task(Task::none())
        }

        auth::AuthMessage::SetupCompletedWithWarning(
            user,
            permissions,
            warning,
        ) => {
            state.domains.ui.state.error_message = Some(warning);
            DomainUpdateResult::task(Task::done(DomainMessage::Auth(
                auth::AuthMessage::LoginSuccess(user, permissions),
            )))
        }

        auth::AuthMessage::SetupError(error) => {
            let task = handle_setup_error(state, error);
            setup_answered(state, task, true)
        }

        // Setup wizard navigation
        auth::AuthMessage::SetupNextStep => {
            let task = handle_setup_next_step(state);
            DomainUpdateResult::task(Task::batch(vec![
                task.map(DomainMessage::Auth),
                focus_task_for_current_auth_flow(state),
                missing_field_focus_task(state),
            ]))
        }

        auth::AuthMessage::SetupPreviousStep => {
            let task = handle_setup_previous_step(state);
            auth_task_with_current_focus(task, state)
        }

        auth::AuthMessage::SkipPinSetup => {
            let task = handle_skip_pin_setup(state);
            auth_task_with_current_focus(task, state)
        }

        // Device claim flow
        auth::AuthMessage::StartSetupClaim => {
            wrap_task!(handle_start_setup_claim(state))
        }

        auth::AuthMessage::ClaimStarted(result) => {
            let refused = result.is_err();
            let task = handle_claim_started(state, result);
            setup_answered(state, task, refused)
        }

        auth::AuthMessage::ConfirmSetupClaim => {
            wrap_task!(handle_confirm_setup_claim(state))
        }

        auth::AuthMessage::ClaimConfirmed(result) => {
            let refused = result.is_err();
            let task = handle_claim_confirmed(state, result);
            setup_answered(state, task, refused)
        }

        // Command execution
        auth::AuthMessage::ExecuteCommand(command) => {
            handle_auth_command(state, command)
        }

        auth::AuthMessage::CommandResult(command, result) => {
            handle_auth_command_result(state, command, result)
        }
    }
}

/// Handle auth command execution
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
fn handle_auth_command(
    state: &mut State,
    command: auth::AuthCommand,
) -> DomainUpdateResult {
    info!("Executing auth command: {}", command.sanitized_display());

    // RUS-136: Use trait-based auth_service instead of auth_manager
    let auth_service = state.domains.auth.state.auth_service.clone();

    let task = Task::perform(
        async move {
            let result = execute_auth_command(&auth_service, &command).await;
            (command, result)
        },
        |(cmd, result)| auth::AuthMessage::CommandResult(cmd, result),
    );
    wrap_task!(task)
}

/// Execute an auth command using the auth service
async fn execute_auth_command(
    auth_service: &std::sync::Arc<
        dyn crate::infra::services::auth::AuthService,
    >,
    command: &auth::AuthCommand,
) -> auth::AuthCommandResult {
    match command {
        auth::AuthCommand::SetUserPin { pin } => {
            match auth_service
                .set_device_pin(pin.expose_secret().to_string())
                .await
            {
                Ok(()) => auth::AuthCommandResult::Success,
                Err(e) => auth::AuthCommandResult::Error(e.to_string()),
            }
        }

        auth::AuthCommand::RemoveUserPin { current_pin } => {
            match auth_service
                .remove_device_pin(current_pin.expose_secret().to_string())
                .await
            {
                Ok(()) => auth::AuthCommandResult::Success,
                Err(e) => auth::AuthCommandResult::Error(e.to_string()),
            }
        }

        auth::AuthCommand::EnableAdminPinUnlock => {
            match auth_service.enable_admin_pin_unlock().await {
                Ok(()) => auth::AuthCommandResult::Success,
                Err(e) => auth::AuthCommandResult::Error(e.to_string()),
            }
        }

        auth::AuthCommand::ChangeUserPin {
            current_pin,
            new_pin,
        } => match auth_service
            .change_device_pin(
                current_pin.expose_secret().to_string(),
                new_pin.expose_secret().to_string(),
            )
            .await
        {
            Ok(()) => auth::AuthCommandResult::Success,
            Err(e) => auth::AuthCommandResult::Error(e.to_string()),
        },
    }
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
fn handle_auth_command_result(
    _state: &mut State,
    command: auth::AuthCommand,
    result: auth::AuthCommandResult,
) -> DomainUpdateResult {
    match &result {
        auth::AuthCommandResult::Success => {
            info!("Auth command executed successfully: {}", command.name());

            // Emit completion event for other domains to handle
            let events = match command {
                auth::AuthCommand::EnableAdminPinUnlock => {
                    // Also emit configuration change event
                    vec![
                        crate::common::messages::CrossDomainEvent::AuthCommandCompleted(
                            command.clone(),
                            result.clone(),
                        ),
                        crate::common::messages::CrossDomainEvent::AuthConfigurationChanged,
                    ]
                }
                _ => vec![
                    crate::common::messages::CrossDomainEvent::AuthCommandCompleted(
                        command.clone(),
                        result.clone(),
                    ),
                ],
            };

            DomainUpdateResult::with_events(Task::none(), events)
        }
        auth::AuthCommandResult::Error(error) => {
            error!("Auth command failed: {} - {}", command.name(), error);

            // Emit completion event even for failures so settings can handle the error
            DomainUpdateResult::with_events(
                Task::none(),
                vec![
                    crate::common::messages::CrossDomainEvent::AuthCommandCompleted(
                        command, result,
                    ),
                ],
            )
        }
    }
}
