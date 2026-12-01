use std::sync::Arc;

use crate::domains::auth::AuthenticationFlow;
use crate::domains::auth::messages::AuthMessage;
use crate::domains::auth::types::PinEntryTarget;
use crate::domains::ui::update_handlers::home_tab;
use crate::{
    domains::auth::security::secure_credential::SecureCredential,
    infra::services::auth::AuthService, state::State,
};
use ferrex_core::player_prelude as core;
use ferrex_player_api::auth::DeviceAuthStatus;
use iced::Task;

/// Handle loading users for user selection screen
pub fn handle_load_users(state: &mut State) -> Task<AuthMessage> {
    log::info!("[Auth] handle_load_users called - loading users for selection");

    // Set auth flow to LoadingUsers to show the loading screen
    state.domains.auth.state.auth_flow = AuthenticationFlow::LoadingUsers;

    let auth_service = &state.domains.auth.state.auth_service;
    let svc: Arc<dyn AuthService> = std::sync::Arc::clone(auth_service);
    Task::perform(
        async move {
            log::info!("[Auth] Fetching all users from server via AuthService");
            svc.get_all_users().await.map_err(|e| e.to_string())
        },
        AuthMessage::UsersLoaded,
    )
}

/// Handle users loaded response
pub fn handle_users_loaded(
    state: &mut State,
    result: Result<Vec<crate::domains::auth::dto::UserListItemDto>, String>,
) -> Task<AuthMessage> {
    let notice = state.connection.notice.take().unwrap_or_default();
    match result {
        // A retired session needs a fresh password: the password form,
        // whatever accounts the server lists.
        _ if notice.password_form => {
            state.domains.auth.state.auth_flow = password_form(notice.message);
        }
        Ok(users) if !users.is_empty() => {
            log::info!("[Auth] Successfully loaded {} users", users.len());
            state.domains.auth.state.auth_flow =
                AuthenticationFlow::SelectingUser {
                    users,
                    error: notice.message,
                };
        }
        // No account to pick, or the list could not be read: the setup
        // wizard or the sign-in form, by the status the connection
        // lifecycle's probe read (D6). Its probe is the only reachability
        // check, so the status is never read again here.
        result => {
            if let Err(error) = result {
                log::error!("[Auth] Failed to load users: {}", error);
            }
            let status =
                state.connection.setup_status().cloned().unwrap_or_default();
            super::first_run::handle_setup_status(state, &status);
            if let AuthenticationFlow::FirstRunSetup { error, .. }
            | AuthenticationFlow::PreAuthLogin { error, .. } =
                &mut state.domains.auth.state.auth_flow
            {
                *error = notice.message;
            }
        }
    }
    Task::none()
}

/// The empty password form, showing `error`.
fn password_form(error: Option<String>) -> AuthenticationFlow {
    AuthenticationFlow::PreAuthLogin {
        username: String::new(),
        password: SecureCredential::new(String::new()),
        show_password: false,
        remember_device: false,
        error,
        loading: false,
    }
}

/// Handle user selection
pub fn handle_select_user(
    state: &mut State,
    user_id: uuid::Uuid,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    log::info!("[Auth] handle_select_user called for user_id: {}", user_id);

    // Clone the user before modifying state
    let selected_user_dto = match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::SelectingUser { users, .. } => {
            users.iter().find(|u| u.id == user_id).cloned()
        }
        _ => None,
    };

    if let Some(user_dto) = selected_user_dto {
        log::info!("[Auth] Found user: {}", user_dto.username);

        // We need to create a full User object from UserListItemDto for the auth flow
        // For now, we'll create a minimal User object with the info we have
        let user = core::User {
            id: user_dto.id,
            username: user_dto.username.clone(),
            display_name: user_dto.display_name.clone(),
            avatar_url: user_dto.avatar_url.clone(),
            email: None,     // Not available in UserListItemDto
            is_active: true, // Assume active users are shown in the list
            last_login: user_dto.last_login,
            preferences: core::UserPreferences::default(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };

        // Update state to checking device
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::CheckingDevice { user: user.clone() };

        // Check device authentication status
        let auth_service = &state.domains.auth.state.auth_service;
        let svc: Arc<dyn AuthService> = std::sync::Arc::clone(auth_service);
        let user_id = user.id;
        let user_clone = user.clone();

        log::info!(
            "[Auth] Checking device auth status for user {} via AuthService",
            user_id
        );

        return Task::perform(
            async move {
                svc.check_device_auth(user_id)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |result| AuthMessage::DeviceStatusChecked(user_clone, result),
        );
    } else {
        log::error!("[Auth] User {} not found in current auth flow", user_id);
    }

    Task::none()
}

/// Handle device status check result
pub fn handle_device_status_checked(
    state: &mut State,
    user: core::User,
    result: Result<DeviceAuthStatus, String>,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::{AuthenticationFlow, CredentialType};

    log::info!(
        "[Auth] handle_device_status_checked called for user {} with result: {:?}",
        user.username,
        result
    );

    let default_remember = state.domains.auth.state.auto_login_enabled;
    state.domains.auth.state.remember_device_explicit_override = false;
    let auth_service = Arc::clone(&state.domains.auth.state.auth_service);
    let user_id = user.id;

    match result {
        Ok(status) => {
            state.domains.auth.state.pin_policy = status.pin_policy.clone();
            state.domains.auth.state.device_trust_policy =
                status.device_trust_policy.clone();
            let remember_device = default_remember
                || status.device_trust_policy.remember_device_default;

            if status.device_registered && status.has_pin {
                state.domains.auth.state.auth_flow =
                    AuthenticationFlow::EnteringCredentials {
                        user,
                        input_type: CredentialType::Pin {
                            min_length: usize::from(
                                status.pin_policy.min_length,
                            ),
                            max_length: usize::from(
                                status.pin_policy.max_length,
                            ),
                        },
                        input: SecureCredential::new(String::new()),
                        show_password: false,
                        remember_device,
                        error: None,
                        attempts_remaining: Some(
                            status.remaining_attempts.unwrap_or(
                                status.device_trust_policy.pin_max_attempts,
                            ),
                        ),
                        loading: false,
                    };
            } else {
                state.domains.auth.state.auth_flow =
                    AuthenticationFlow::EnteringCredentials {
                        user,
                        input_type: CredentialType::Password,
                        input: SecureCredential::new(String::new()),
                        show_password: false,
                        remember_device,
                        error: None,
                        attempts_remaining: None,
                        loading: false,
                    };
            }
        }
        Err(_) => {
            state.domains.auth.state.auth_flow =
                AuthenticationFlow::EnteringCredentials {
                    user,
                    input_type: CredentialType::Password,
                    input: SecureCredential::new(String::new()),
                    show_password: false,
                    remember_device: default_remember,
                    error: None,
                    attempts_remaining: None,
                    loading: false,
                };
        }
    }

    Task::perform(
        async move {
            auth_service
                .is_auto_login_enabled(&user_id)
                .await
                .unwrap_or(false)
        },
        AuthMessage::RememberDeviceSynced,
    )
}

/// Handle enable admin PIN unlock
pub fn handle_enable_admin_pin_unlock(state: &mut State) -> Task<AuthMessage> {
    let auth_service = &state.domains.auth.state.auth_service;
    let svc: Arc<dyn AuthService> = std::sync::Arc::clone(auth_service);
    Task::future(async move {
        match svc.enable_admin_pin_unlock().await {
            Ok(_) => AuthMessage::AdminPinUnlockToggled(Ok(true)),
            Err(e) => AuthMessage::AdminPinUnlockToggled(Err(e.to_string())),
        }
    })
}

/// Handle disable admin PIN unlock
pub fn handle_disable_admin_pin_unlock(state: &mut State) -> Task<AuthMessage> {
    let auth_service = &state.domains.auth.state.auth_service;
    let svc: Arc<dyn AuthService> = std::sync::Arc::clone(auth_service);
    Task::future(async move {
        match svc.disable_admin_pin_unlock().await {
            Ok(_) => AuthMessage::AdminPinUnlockToggled(Ok(false)),
            Err(e) => AuthMessage::AdminPinUnlockToggled(Err(e.to_string())),
        }
    })
}

/// Handle admin PIN unlock toggle result
pub fn handle_admin_pin_unlock_toggled(
    state: &mut State,
    result: Result<bool, String>,
) -> Task<AuthMessage> {
    match result {
        Ok(enabled) => {
            // Update any UI state if needed
            log::info!(
                "Admin PIN unlock is now {}",
                if enabled { "enabled" } else { "disabled" }
            );
            // Could show a notification or update UI state here
            Task::none()
        }
        Err(error) => {
            log::error!("Failed to toggle admin PIN unlock: {}", error);
            state.domains.ui.state.error_message =
                Some(format!("Failed to toggle admin PIN unlock: {}", error));
            Task::none()
        }
    }
}

// Legacy PIN entry handlers removed - replaced by AuthFlow handlers

/// Handle login success
pub fn handle_login_success(
    state: &mut State,
    user: core::User,
    permissions: core::UserPermissions,
    auth_mode: crate::domains::auth::types::AuthenticationMode,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    log::info!("Login successful for user: {}", user.username);

    // Mark as authenticated (both top-level and domain state)
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;

    // Store permissions
    state.domains.auth.state.user_permissions = Some(permissions.clone());

    // Set authenticated state with proper mode
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user: user.clone(),
        mode: auth_mode,
    };

    // API client should already be initialized from main.rs
    // The auth_manager already set the token in the shared api_client instance

    // Metadata service is already initialized during app startup in main.rs

    // BatchMetadataFetcher initialization moved to handle_auth_flow_completed
    // to ensure it's only initialized once after full auth flow completes

    // After successful login, fetch watch status and then trigger library loading
    // We'll chain the watch status loading with a completion message
    let api_service = state.domains.auth.state.api_service.clone();
    //let user_clone = user.clone();
    //let permissions_clone = permissions.clone();

    Task::perform(
        async move { api_service.get_watch_state().await },
        move |result| {
            // First handle the watch status result
            match result {
                Ok(watch_state) => {
                    // Store watch state and signal authentication complete
                    AuthMessage::WatchStatusLoaded(Ok(watch_state))
                }
                Err(e) => {
                    // Even on error, we're still authenticated
                    AuthMessage::WatchStatusLoaded(Err(e.to_string()))
                }
            }
        },
    )
}

/// Handle back to user selection
pub fn handle_back_to_user_selection(state: &mut State) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    state.domains.auth.state.auth_flow = AuthenticationFlow::LoadingUsers;

    // Reload users
    handle_load_users(state)
}

/// Handle logout
pub fn handle_logout(state: &mut State) -> Task<AuthMessage> {
    // Use trait-based auth service
    let auth_service = &state.domains.auth.state.auth_service;
    let svc: Arc<dyn AuthService> = std::sync::Arc::clone(auth_service);
    Task::perform(
        async move { svc.logout().await.map_err(|e| e.to_string()) },
        |result| match result {
            Ok(()) => AuthMessage::LogoutComplete,
            Err(error) => AuthMessage::LogoutFailed(error),
        },
    )
}

/// Keep both session-ending requests bound to the original login and completion.
pub fn handle_retire_session(
    state: &State,
    session: ferrex_player_api::admin::AdminSession,
    notice: Option<String>,
    server_revoked: bool,
) -> Task<AuthMessage> {
    let service = state.domains.auth.state.auth_service.clone();
    let expected = session.clone();
    Task::perform(
        async move {
            if server_revoked {
                service.retire_revoked_session(session).await
            } else {
                service.end_unconfirmed_session(session).await
            }
            .map_err(|e| e.to_string())
        },
        move |result| AuthMessage::SessionRetired {
            session: expected.clone(),
            notice: notice.clone(),
            result,
        },
    )
}

/// Handle logout complete
pub fn handle_logout_complete(state: &mut State) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    // Reset authentication state (both top-level and domain state)
    state.is_authenticated = false;
    state.domains.auth.state.is_authenticated = false;
    state.domains.auth.state.auth_flow = AuthenticationFlow::LoadingUsers;
    state.domains.auth.state.user_permissions = None;

    // Load users after logout
    handle_load_users(state)
}

/// The ended login requires a fresh password; its operation outcome stays
/// visible. The native sign-out already ended it; the caller tells the
/// lifecycle (D6 `CredentialsCleared`), whose `SignedOut` starts the login
/// flow: the password form, showing `cleanup_error`.
pub fn handle_session_retired(
    state: &mut State,
    cleanup_error: Option<String>,
) -> Task<AuthMessage> {
    state.domains.auth.state.reset_runtime_auth_state();
    state.connection.notice = Some(crate::connection::LoginNotice {
        message: cleanup_error,
        password_form: true,
    });
    Task::none()
}

// Legacy create user handler removed

// Legacy password login handlers removed - replaced by AuthFlow handlers

/// A sign-out the server could not confirm: show the login flow with why.
pub fn handle_logout_failed(
    state: &mut State,
    error: String,
) -> Task<AuthMessage> {
    state.connection.notice = Some(crate::connection::LoginNotice {
        message: Some(error.clone()),
        password_form: true,
    });
    state.is_authenticated = false;
    state.domains.auth.state.is_authenticated = false;
    state.domains.auth.state.user_permissions = None;
    state.domains.auth.state.auth_flow = AuthenticationFlow::PreAuthLogin {
        username: String::new(),
        password: SecureCredential::new(String::new()),
        show_password: false,
        remember_device: false,
        error: Some(error),
        loading: false,
    };
    Task::none()
}

/// Handle watch status loaded
pub fn handle_watch_status_loaded(
    state: &mut State,
    result: Result<core::UserWatchState, String>,
) -> Task<AuthMessage> {
    match result {
        Ok(watch_state) => {
            log::info!(
                "Watch status loaded successfully: {} in progress, {} completed",
                watch_state.in_progress.len(),
                watch_state.completed.len()
            );
            state.domains.media.state.user_watch_state = Some(watch_state);
            state.domains.ui.state.watch_status_unavailable = false;
            // Update curated carousels now that we have watch state
            home_tab::invalidate_home_rows(state);
            home_tab::emit_initial_all_tab_snapshots_combined(state);
        }
        Err(e) => {
            log::error!("Failed to load watch status: {}", e);
            state.domains.ui.state.watch_status_unavailable =
                state.domains.media.state.user_watch_state.is_none();
        }
    }
    Task::none()
}

// New device authentication flow handlers

/// Handle credential input update
pub fn handle_auth_flow_update_credential(
    state: &mut State,
    input: String,
) -> Task<AuthMessage> {
    use crate::domains::auth::{
        pin_policy::{PinPolicyRules, validate_pin_with_policy},
        types::{AuthenticationFlow, CredentialType},
    };

    let base_policy: PinPolicyRules =
        (&state.domains.auth.state.pin_policy).into();

    match &mut state.domains.auth.state.auth_flow {
        AuthenticationFlow::EnteringCredentials {
            input: current_input,
            input_type,
            error,
            ..
        } => {
            *current_input = SecureCredential::new(input);
            *error = None;

            // Only auto-submit variable-length PINs at the configured maximum;
            // otherwise a valid minimum-length prefix would prematurely submit
            // a longer configured PIN. Shorter valid PINs remain
            // submit-button driven.
            if let CredentialType::Pin {
                min_length,
                max_length,
            } = input_type
            {
                let policy = PinPolicyRules {
                    min_length: *min_length,
                    max_length: *max_length,
                    ..base_policy
                };
                if current_input.len() == *max_length
                    && validate_pin_with_policy(current_input.as_str(), policy)
                        .is_ok()
                {
                    return Task::done(AuthMessage::SubmitCredential);
                }
            }
        }

        // Allow PreAuthLogin password input to update via the same message
        AuthenticationFlow::PreAuthLogin {
            password, error, ..
        } => {
            *password = SecureCredential::new(input);
            *error = None;
        }

        _ => {}
    }
    Task::none()
}

/// Handle credential submission
pub fn handle_auth_flow_submit_credential(
    state: &mut State,
) -> Task<AuthMessage> {
    use crate::domains::auth::{
        pin_policy::{PinPolicyRules, validate_pin_with_policy},
        types::{AuthenticationFlow, CredentialType},
    };

    let base_policy: PinPolicyRules =
        (&state.domains.auth.state.pin_policy).into();
    let flow = state.domains.auth.state.auth_flow.clone();

    // Enter, the max-length PIN auto-submit and Retry still reach here while
    // a sign-in is in flight; a second login would retire the first one.
    if let AuthenticationFlow::EnteringCredentials { loading: true, .. } = flow
    {
        return Task::none();
    }

    if let AuthenticationFlow::EnteringCredentials {
        user,
        input_type,
        input,
        remember_device,
        ..
    } = flow
    {
        if let CredentialType::Pin {
            min_length,
            max_length,
        } = &input_type
        {
            let policy = PinPolicyRules {
                min_length: *min_length,
                max_length: *max_length,
                ..base_policy
            };
            if let Err(message) =
                validate_pin_with_policy(input.as_str(), policy)
            {
                if let AuthenticationFlow::EnteringCredentials {
                    error,
                    loading,
                    ..
                } = &mut state.domains.auth.state.auth_flow
                {
                    *error = Some(message);
                    *loading = false;
                }
                return Task::none();
            }
        }

        if let AuthenticationFlow::EnteringCredentials { loading, .. } =
            &mut state.domains.auth.state.auth_flow
        {
            *loading = true;
        }

        let auth_service = &state.domains.auth.state.auth_service;
        let svc: Arc<dyn AuthService> = std::sync::Arc::clone(auth_service);
        let input_clone = input.clone();
        let device_name = state.remote.proposed_name().to_owned();

        match input_type {
            CredentialType::Password => {
                return Task::perform(
                    async move {
                        svc.authenticate_device_named(
                            user.username,
                            input_clone.as_str().to_string(),
                            remember_device,
                            device_name,
                        )
                        .await
                        .map_err(|e| e.to_string())
                    },
                    AuthMessage::AuthResult,
                );
            }
            CredentialType::Pin { .. } => {
                return Task::perform(
                    async move {
                        svc.authenticate_pin(
                            user.id,
                            input_clone.as_str().to_string(),
                        )
                        .await
                        .map_err(|e| e.to_string())
                    },
                    AuthMessage::AuthResult,
                );
            }
        }
    }
    Task::none()
}

/// Handle pre-auth username updates
pub fn handle_pre_auth_update_username(
    state: &mut State,
    username: String,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;
    if let AuthenticationFlow::PreAuthLogin {
        username: u, error, ..
    } = &mut state.domains.auth.state.auth_flow
    {
        *u = username;
        *error = None;
    }
    Task::none()
}

/// Handle pre-auth password visibility toggle
pub fn handle_pre_auth_toggle_password_visibility(
    state: &mut State,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;
    if let AuthenticationFlow::PreAuthLogin { show_password, .. } =
        &mut state.domains.auth.state.auth_flow
    {
        *show_password = !*show_password;
    }
    Task::none()
}

/// Handle pre-auth remember device toggle
pub fn handle_pre_auth_toggle_remember_device(
    state: &mut State,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;
    if let AuthenticationFlow::PreAuthLogin {
        remember_device, ..
    } = &mut state.domains.auth.state.auth_flow
    {
        *remember_device = !*remember_device;
        state.domains.auth.state.auto_login_enabled = *remember_device;
        state.domains.auth.state.remember_device_explicit_override = true;
    }
    Task::none()
}

/// Handle pre-auth submit
pub fn handle_pre_auth_submit(state: &mut State) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    if let AuthenticationFlow::PreAuthLogin {
        username,
        password,
        remember_device,
        loading,
        error,
        ..
    } = &mut state.domains.auth.state.auth_flow
    {
        // Enter still submits while a sign-in is in flight.
        if *loading {
            return Task::none();
        }
        *error = None;
        if username.trim().is_empty() {
            *error = Some("Username is required".to_string());
            return Task::none();
        }
        if password.as_str().is_empty() {
            *error = Some("Password is required".to_string());
            return Task::none();
        }

        let svc: Arc<dyn AuthService> =
            std::sync::Arc::clone(&state.domains.auth.state.auth_service);
        let username = username.clone();
        let password = password.as_str().to_string();
        let remember = *remember_device;
        let device_name = state.remote.proposed_name().to_owned();
        *loading = true;

        return Task::perform(
            async move {
                svc.authenticate_device_named(
                    username,
                    password,
                    remember,
                    device_name,
                )
                .await
                .map_err(|e| e.to_string())
            },
            AuthMessage::AuthResult,
        );
    }
    Task::none()
}

/// Handle authentication result
pub fn handle_auth_flow_auth_result(
    state: &mut State,
    result: Result<crate::domains::auth::manager::PlayerAuthResult, String>,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::{
        AuthenticationFlow, AuthenticationMode, CredentialType,
    };

    match result {
        Ok(auth_result) => {
            let auto_login_enabled =
                auth_result.user.preferences.auto_login_enabled;
            let requested_remember = matches!(
                &state.domains.auth.state.auth_flow,
                AuthenticationFlow::PreAuthLogin {
                    remember_device: true,
                    ..
                } | AuthenticationFlow::EnteringCredentials {
                    remember_device: true,
                    ..
                }
            );
            if requested_remember && !auto_login_enabled {
                state.domains.ui.state.error_message = Some(
                    "Signed in, but this device could not save your sign-in. Check that the app can write to its data folder, then enable remembering again.".into());
            }

            if let AuthenticationFlow::EnteringCredentials {
                remember_device,
                ..
            }
            | AuthenticationFlow::PreAuthLogin {
                remember_device, ..
            } = &mut state.domains.auth.state.auth_flow
            {
                *remember_device = auto_login_enabled;
            }

            state.domains.auth.state.auto_login_enabled = auto_login_enabled;

            // The manager has verified credentials, but the UI flow may still
            // need PIN setup. LoginSuccess alone opens protected content and
            // starts its access-verified bootstrap after Skip/Set PIN.
            state.is_authenticated = false;
            state.domains.auth.state.is_authenticated = false;
            state.domains.auth.state.user_permissions =
                Some(auth_result.permissions.clone());

            // Check if we need to set up a PIN
            // Support both regular flow and pre-auth password flow
            let needs_pin_setup = match &state.domains.auth.state.auth_flow {
                AuthenticationFlow::EnteringCredentials {
                    input_type: CredentialType::Password,
                    remember_device: true,
                    ..
                } => !auth_result.device_has_pin,
                AuthenticationFlow::PreAuthLogin {
                    remember_device, ..
                } => *remember_device && !auth_result.device_has_pin,
                _ => false,
            };

            if needs_pin_setup {
                state.domains.auth.state.auth_flow =
                    AuthenticationFlow::SettingUpPin {
                        user: auth_result.user.clone(),
                        pin: SecureCredential::new(String::new()),
                        confirm_pin: SecureCredential::new(String::new()),
                        pin_entry_target: PinEntryTarget::Pin,
                        error: None,
                    };
                return Task::none();
            }

            // Successfully authenticated
            state.domains.auth.state.auth_flow =
                AuthenticationFlow::Authenticated {
                    user: auth_result.user.clone(),
                    mode: AuthenticationMode::Online,
                };

            // Unify with auto-login path: dispatch LoginSuccess immediately so
            // AuthenticationComplete is emitted regardless of watch-state outcome.
            Task::done(AuthMessage::LoginSuccess(
                auth_result.user,
                auth_result.permissions,
            ))
        }
        Err(error) => {
            let mut flow = state.domains.auth.state.auth_flow.clone();
            match &mut flow {
                AuthenticationFlow::EnteringCredentials {
                    error: view_error,
                    loading,
                    attempts_remaining,
                    ..
                } => {
                    let is_lockout =
                        error.contains("locked") || error.contains("attempts");
                    *view_error = Some(error);
                    *loading = false;
                    if is_lockout && let Some(remaining) = attempts_remaining {
                        *remaining = remaining.saturating_sub(1);
                    }
                }
                AuthenticationFlow::PreAuthLogin {
                    error: view_error,
                    loading,
                    ..
                } => {
                    *view_error = Some(error);
                    *loading = false;
                }
                _ => {}
            }

            state.domains.auth.state.auth_flow = flow;
            Task::none()
        }
    }
}

/// Handle PIN setup submission
pub fn handle_auth_flow_submit_pin(state: &mut State) -> Task<AuthMessage> {
    use crate::domains::auth::{
        pin_policy::validate_pin_with_policy, types::AuthenticationFlow,
    };

    let policy = (&state.domains.auth.state.pin_policy).into();

    if let AuthenticationFlow::SettingUpPin {
        pin,
        confirm_pin,
        error,
        ..
    } = &mut state.domains.auth.state.auth_flow
    {
        if pin != confirm_pin {
            *error = Some("PINs do not match".to_string());
            return Task::none();
        }

        if let Err(message) = validate_pin_with_policy(pin.as_str(), policy) {
            *error = Some(message);
            return Task::none();
        }

        let auth_service = &state.domains.auth.state.auth_service;
        let svc = std::sync::Arc::clone(auth_service);
        let pin_value = pin.as_str().to_string();

        return Task::perform(
            async move {
                svc.set_device_pin(pin_value)
                    .await
                    .map_err(|e| e.to_string())
            },
            AuthMessage::PinSet,
        );
    }
    Task::none()
}

/// Handle PIN set result
pub fn handle_auth_flow_pin_set(
    state: &mut State,
    result: Result<(), String>,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::{AuthenticationFlow, AuthenticationMode};

    match result {
        Ok(()) => {
            let auth_flow = &state.domains.auth.state.auth_flow.clone();
            // PIN set successfully, complete authentication
            if let AuthenticationFlow::SettingUpPin { user, .. } = auth_flow {
                state.domains.auth.state.auth_flow =
                    AuthenticationFlow::Authenticated {
                        user: user.clone(),
                        mode: AuthenticationMode::Online,
                    };

                // BatchMetadataFetcher initialization moved to handle_auth_flow_completed
                // to ensure it's only initialized once after full auth flow completes

                // Reuse the LoginSuccess path to ensure AuthenticationComplete
                // is emitted even if watch-state retrieval fails.
                let permissions = state
                    .domains
                    .auth
                    .state
                    .user_permissions
                    .clone()
                    .unwrap_or_else(|| {
                        ferrex_core::player_prelude::UserPermissions {
                            user_id: user.id,
                            roles: Vec::new(),
                            permissions: std::collections::HashMap::new(),
                            permission_details: None,
                        }
                    });
                return Task::done(AuthMessage::LoginSuccess(
                    user.clone(),
                    permissions,
                ));
            }
        }
        Err(error) => {
            if let AuthenticationFlow::SettingUpPin {
                error: view_error, ..
            } = &mut state.domains.auth.state.auth_flow
            {
                *view_error = Some(error);
            }
        }
    }
    Task::none()
}

/// Handle password visibility toggle
pub fn handle_auth_flow_toggle_password_visibility(
    state: &mut State,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    if let AuthenticationFlow::EnteringCredentials { show_password, .. } =
        &mut state.domains.auth.state.auth_flow
    {
        *show_password = !*show_password;
    }
    Task::none()
}

/// Handle remember device toggle
pub fn handle_auth_flow_toggle_remember_device(
    state: &mut State,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    if let AuthenticationFlow::EnteringCredentials {
        remember_device, ..
    } = &mut state.domains.auth.state.auth_flow
    {
        *remember_device = !*remember_device;
        state.domains.auth.state.auto_login_enabled = *remember_device;
        state.domains.auth.state.remember_device_explicit_override = true;
    }
    Task::none()
}

pub fn handle_remember_device_synced(
    state: &mut State,
    enabled: bool,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    let explicit_override =
        state.domains.auth.state.remember_device_explicit_override;
    let remember_device_default = state
        .domains
        .auth
        .state
        .device_trust_policy
        .remember_device_default;
    let mut synced_enabled = enabled;

    if let AuthenticationFlow::EnteringCredentials {
        remember_device, ..
    } = &mut state.domains.auth.state.auth_flow
    {
        synced_enabled = if explicit_override {
            *remember_device
        } else {
            // Local storage returns false for both disabled and absent choices;
            // keep the server-provided default unless the user changed the box.
            enabled || remember_device_default
        };
        *remember_device = synced_enabled;
    }

    state.domains.auth.state.auto_login_enabled = synced_enabled;

    Task::none()
}

/// Transition into PIN setup when we have an authenticated user context.
pub fn handle_auth_flow_setup_pin(state: &mut State) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    let user = match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::Authenticated { user, .. } => Some(user.clone()),
        AuthenticationFlow::EnteringCredentials { user, .. } => {
            Some(user.clone())
        }
        AuthenticationFlow::SettingUpPin { .. } => None,
        _ => None,
    };

    if let Some(user) = user {
        state.domains.auth.state.auth_flow = AuthenticationFlow::SettingUpPin {
            user,
            pin: SecureCredential::new(String::new()),
            confirm_pin: SecureCredential::new(String::new()),
            pin_entry_target: PinEntryTarget::Pin,
            error: None,
        };
    }

    Task::none()
}

/// Update the PIN being entered during setup.
pub fn handle_auth_flow_update_pin(
    state: &mut State,
    raw_value: String,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    match &mut state.domains.auth.state.auth_flow {
        AuthenticationFlow::SettingUpPin {
            pin,
            confirm_pin,
            pin_entry_target,
            error,
            ..
        } => {
            if pin.as_str() != raw_value {
                *confirm_pin = SecureCredential::new(String::new());
            }
            *pin = SecureCredential::new(raw_value);
            *pin_entry_target = PinEntryTarget::Pin;
            *error = None;
        }
        AuthenticationFlow::FirstRunSetup {
            pin,
            confirm_pin,
            pin_entry_target,
            error,
            ..
        } => {
            if pin.as_str() != raw_value {
                *confirm_pin = SecureCredential::new(String::new());
            }
            *pin = SecureCredential::new(raw_value);
            *pin_entry_target = PinEntryTarget::Pin;
            *error = None;
        }
        _ => {}
    }

    Task::none()
}

/// Update the confirmation PIN during setup.
pub fn handle_auth_flow_update_confirm_pin(
    state: &mut State,
    raw_value: String,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    match &mut state.domains.auth.state.auth_flow {
        AuthenticationFlow::SettingUpPin {
            confirm_pin,
            pin_entry_target,
            error,
            ..
        } => {
            *confirm_pin = SecureCredential::new(raw_value);
            *pin_entry_target = PinEntryTarget::ConfirmPin;
            *error = None;
        }
        AuthenticationFlow::FirstRunSetup {
            confirm_pin,
            pin_entry_target,
            error,
            ..
        } => {
            *confirm_pin = SecureCredential::new(raw_value);
            *pin_entry_target = PinEntryTarget::ConfirmPin;
            *error = None;
        }
        _ => {}
    }

    Task::none()
}

/// Select which PIN setup field receives typed input.
pub fn handle_auth_flow_select_pin_entry_target(
    state: &mut State,
    target: PinEntryTarget,
) -> Task<AuthMessage> {
    use crate::domains::auth::{
        pin_policy::validate_pin_with_policy, types::AuthenticationFlow,
    };

    let policy = (&state.domains.auth.state.pin_policy).into();

    match &mut state.domains.auth.state.auth_flow {
        AuthenticationFlow::SettingUpPin {
            pin,
            pin_entry_target,
            error,
            ..
        } => {
            if target == PinEntryTarget::ConfirmPin
                && let Err(message) =
                    validate_pin_with_policy(pin.as_str(), policy)
            {
                *error = Some(message);
                return Task::none();
            }
            *pin_entry_target = target;
            *error = None;
        }
        AuthenticationFlow::FirstRunSetup {
            pin,
            pin_entry_target,
            error,
            ..
        } => {
            if target == PinEntryTarget::ConfirmPin
                && let Err(message) =
                    validate_pin_with_policy(pin.as_str(), policy)
            {
                *error = Some(message);
                return Task::none();
            }
            *pin_entry_target = target;
            *error = None;
        }
        _ => {}
    }

    Task::none()
}

/// Switch a selected known-device user to password login.
pub fn handle_auth_flow_use_password_login(
    state: &mut State,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::{AuthenticationFlow, CredentialType};

    let user = match state.domains.auth.state.auth_flow.clone() {
        AuthenticationFlow::EnteringCredentials { user, .. }
        | AuthenticationFlow::CheckingDevice { user } => Some(user),
        _ => None,
    };

    if let Some(user) = user {
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::EnteringCredentials {
                user,
                input_type: CredentialType::Password,
                input: SecureCredential::new(String::new()),
                show_password: false,
                remember_device: true,
                error: Some(
                    "Sign in with your password to repair this device's trusted login."
                        .to_string(),
                ),
                attempts_remaining: None,
                loading: false,
            };
    }

    Task::none()
}

/// Clear local auth/device state so stale trusted-device data cannot trap login.
pub fn handle_reset_local_auth_state(state: &mut State) -> Task<AuthMessage> {
    let svc: Arc<dyn AuthService> =
        Arc::clone(&state.domains.auth.state.auth_service);

    state.is_authenticated = false;
    state.domains.auth.state.is_authenticated = false;
    state.domains.auth.state.user_permissions = None;
    state.domains.auth.state.auto_login_enabled = false;
    state.domains.settings.preferences.auto_login_enabled = false;
    state.domains.auth.state.auth_flow = AuthenticationFlow::LoadingUsers;

    Task::perform(
        async move {
            svc.reset_local_auth_state()
                .await
                .map_err(|e| e.to_string())
        },
        AuthMessage::LocalAuthStateReset,
    )
}

/// Handle local auth/device reset completion. The login flow starts from
/// the connection lifecycle's probe, which the reset asked for (D6), and
/// waited for the reset to finish, so its reads cannot cache again what the
/// reset clears; only a reset that could not clear everything says so.
pub fn handle_local_auth_state_reset(
    state: &mut State,
    result: Result<(), String>,
) -> Task<AuthMessage> {
    use ferrex_presentation::connection_lifecycle::ConnectionState;
    let held = std::mem::take(&mut state.connection.resetting);
    let shown = matches!(
        state.domains.auth.state.auth_flow,
        AuthenticationFlow::SelectingUser { .. }
            | AuthenticationFlow::FirstRunSetup { .. }
            | AuthenticationFlow::PreAuthLogin { .. }
    );
    if let Err(error) = result {
        let error = format!(
            "Could not clear all local auth state: {}. You can still sign in with your password.",
            error
        );
        // A login flow the lifecycle started is shown: it shows the error
        // now. Before that (the probe is still answering, the flow waited
        // for this reset, or one from before the reset is left) the flow it
        // starts shows it.
        let signed_out = matches!(
            state.connection.state(),
            Some(
                ConnectionState::SignedOut { .. }
                    | ConnectionState::LoginExpired { .. }
            )
        );
        if signed_out && shown {
            state.domains.auth.state.auth_flow = password_form(Some(error));
            return Task::none();
        }
        state.connection.notice = Some(crate::connection::LoginNotice {
            message: Some(error),
            password_form: false,
        });
    }
    // The lifecycle signed out while the reset was clearing: start the
    // login flow it held back.
    let waiting = matches!(
        state.domains.auth.state.auth_flow,
        AuthenticationFlow::LoadingUsers
    );
    if held
        && waiting
        && matches!(
            state.connection.state(),
            Some(ConnectionState::SignedOut { .. })
        )
    {
        return handle_load_users(state);
    }
    Task::none()
}

/// Retry the current authentication step.
pub fn handle_auth_flow_retry(state: &mut State) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::LoadingUsers
        | AuthenticationFlow::SelectingUser { .. } => handle_load_users(state),
        AuthenticationFlow::CheckingDevice { user } => {
            let svc: Arc<dyn AuthService> =
                Arc::clone(&state.domains.auth.state.auth_service);
            let user_clone = user.clone();
            let user_id = user_clone.id;

            Task::perform(
                async move {
                    svc.check_device_auth(user_id)
                        .await
                        .map_err(|e| e.to_string())
                },
                move |result| {
                    AuthMessage::DeviceStatusChecked(user_clone, result)
                },
            )
        }
        AuthenticationFlow::EnteringCredentials { .. } => {
            handle_auth_flow_submit_credential(state)
        }
        AuthenticationFlow::PreAuthLogin { .. } => {
            handle_pre_auth_submit(state)
        }
        _ => Task::none(),
    }
}

/// Handle local back navigation for the auth flow.
pub fn handle_auth_flow_back(state: &mut State) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    match state.domains.auth.state.auth_flow.clone() {
        AuthenticationFlow::EnteringCredentials { .. }
        | AuthenticationFlow::CheckingDevice { .. } => {
            handle_back_to_user_selection(state)
        }
        AuthenticationFlow::SettingUpPin { .. } => {
            handle_auth_flow_pin_set(state, Ok(()))
        }
        _ => Task::none(),
    }
}

#[cfg(test)]
mod remembered_transition_tests {
    use super::*;
    use ferrex_core::player_prelude::UserPermissions;
    use ferrex_player_api::{
        auth::PlayerAuthResult, services::api::ApiService,
        testing::TestApiService,
    };
    use futures::StreamExt;

    // Run in a dedicated process with all XDG directories below /tmp: State
    // constructs real local services even though this test performs no HTTP.
    #[tokio::test]
    async fn remembered_password_keeps_pin_setup_visible_then_completes_once() {
        for name in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            let path = std::path::PathBuf::from(
                std::env::var_os(name)
                    .expect("isolated XDG directory required"),
            );
            assert!(
                path.starts_with(std::env::temp_dir())
                    && path != std::env::temp_dir()
            );
        }
        let api = TestApiService::new("http://127.0.0.1:9");
        let mut user = api.fetch_current_user().await.unwrap();
        user.preferences.auto_login_enabled = true;
        let permissions = UserPermissions {
            user_id: user.id,
            ..Default::default()
        };
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.auth.state.auth_flow = AuthenticationFlow::PreAuthLogin {
            username: user.username.clone(),
            password: SecureCredential::new("fixture".into()),
            show_password: false,
            remember_device: true,
            error: None,
            loading: true,
        };
        let task = handle_auth_flow_auth_result(
            &mut state,
            Ok(PlayerAuthResult {
                user,
                permissions,
                device_has_pin: false,
            }),
        );
        assert!(iced_runtime::task::into_stream(task).is_none());
        assert!(
            !state.is_authenticated
                && !state.domains.auth.state.is_authenticated
        );
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::SettingUpPin { .. }
        ));
        assert!(
            crate::domains::library::startup::SessionScope::capture(&state)
                .is_none()
        );
        let mut stream =
            iced_runtime::task::into_stream(handle_auth_flow_back(&mut state))
                .unwrap();
        let Some(iced_runtime::Action::Output(AuthMessage::LoginSuccess(
            user,
            permissions,
        ))) = stream.next().await
        else {
            panic!("Skip PIN must complete through LoginSuccess")
        };
        assert!(stream.next().await.is_none());
        let _ = handle_login_success(
            &mut state,
            user,
            permissions,
            crate::domains::auth::types::AuthenticationMode::Online,
        );
        assert!(
            state.is_authenticated && state.domains.auth.state.is_authenticated
        );
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::Authenticated { .. }
        ));
    }
}

#[cfg(test)]
mod session_retirement_tests {
    use crate::common::messages::CrossDomainEvent;
    use crate::connection::testing;
    use crate::domains::auth::{messages::AuthMessage, update::update_auth};
    use crate::{domains::auth::AuthenticationFlow, state::State};
    use ferrex_core::domain::users::auth::domain::value_objects::SessionScope;
    use ferrex_core::player_prelude::AuthToken;
    use ferrex_player_auth::{manager::AuthManager, storage::AuthStorage};
    use std::sync::Arc;

    /// Settings › Sessions retires the signed-in session (D6): the native
    /// sign-out ends it, then the lifecycle ends its own, runs the sign-out
    /// cleanup once and probes the server. The login flow its `SignedOut`
    /// starts is the password form with the retirement notice, though the
    /// server lists accounts.
    #[tokio::test]
    async fn a_retired_session_signs_out_through_the_lifecycle_to_the_password_form()
     {
        let mut state = State::new("http://127.0.0.1:9".into());
        testing::sign_in(&mut state);
        assert!(state.connection.authority().is_some());
        let user_id = match &state.domains.auth.state.auth_flow {
            AuthenticationFlow::Authenticated { user, .. } => user.id,
            other => panic!("signed in expected, got {other:?}"),
        };

        // The login Settings manages, retired natively on its own client.
        let temporary = tempfile::tempdir().unwrap();
        let client =
            ferrex_player_api::ApiClient::new(state.server_url.clone());
        let manager = AuthManager::with_context(
            client.clone(),
            Arc::new(AuthStorage::with_cache_path(
                temporary.path().join("auth.enc"),
            )),
            temporary.path().join("device.json"),
        );
        client
            .set_token(Some(AuthToken {
                access_token: "synthetic-retired-login".into(),
                refresh_token: "synthetic-refresh".into(),
                expires_in: 900,
                session_id: Some(uuid::Uuid::now_v7()),
                device_session_id: None,
                user_id: Some(user_id),
                scope: SessionScope::Full,
            }))
            .await;
        let session = client.admin_session().unwrap();
        let retirement = manager
            .retire_revoked_session(&session)
            .await
            .expect("the retired login is current");
        assert!(client.get_token().await.is_none());

        let notice = "This session was signed out on the server.";
        let retired = update_auth(
            &mut state,
            AuthMessage::SessionRetired {
                session,
                notice: Some(notice.into()),
                result: Ok(Some(retirement)),
            },
        );
        let cleanups = retired
            .events
            .iter()
            .filter(|event| matches!(event, CrossDomainEvent::UserLoggedOut))
            .count();
        assert_eq!(cleanups, 1, "the lifecycle's sign-out cleanup, once");
        drop(crate::connection::settle(&mut state, retired));
        assert!(!state.is_authenticated);
        assert!(state.connection.authority().is_none());
        assert_eq!(testing::requested(&state), Some("probe"));

        // The server answers; the account list it reads names an account.
        drop(testing::answer_probe(&mut state, Default::default()));
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::LoadingUsers
        ));
        let _ = update_auth(
            &mut state,
            AuthMessage::UsersLoaded(Ok(vec![
                ferrex_player_auth::UserListItemDto {
                    id: user_id,
                    username: "fixture".into(),
                    display_name: "Fixture".into(),
                    avatar_url: None,
                    has_pin: false,
                    last_login: None,
                },
            ])),
        );
        let AuthenticationFlow::PreAuthLogin { error, .. } =
            &state.domains.auth.state.auth_flow
        else {
            panic!(
                "the password form expected, got {:?}",
                state.domains.auth.state.auth_flow
            );
        };
        assert_eq!(error.as_deref(), Some(notice));
        assert!(state.connection.notice.is_none());
    }
}

#[cfg(test)]
mod repeated_submit_tests {
    use super::*;
    use crate::domains::auth::types::CredentialType;
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };

    /// Enter, the max-length PIN auto-submit and Retry still submit while a
    /// sign-in is in flight. The repeat starts no second login, which would
    /// retire the first, and no PIN check that would end the loading state.
    #[tokio::test]
    async fn a_repeated_submit_while_signing_in_starts_nothing() {
        let user = TestApiService::new("http://127.0.0.1:9")
            .fetch_current_user()
            .await
            .unwrap();
        let entering = |input_type, input: &str, loading| {
            AuthenticationFlow::EnteringCredentials {
                user: user.clone(),
                input_type,
                input: SecureCredential::new(input.into()),
                show_password: false,
                remember_device: false,
                error: None,
                attempts_remaining: None,
                loading,
            }
        };
        let pin = CredentialType::Pin {
            min_length: 4,
            max_length: 4,
        };
        let mut state = State::new("http://127.0.0.1:9".into());

        for flow in [
            entering(CredentialType::Password, "fixture", true),
            entering(pin, "12345", true),
        ] {
            state.domains.auth.state.auth_flow = flow;
            let task = handle_auth_flow_submit_credential(&mut state);
            assert!(iced_runtime::task::into_stream(task).is_none());
            assert!(matches!(
                state.domains.auth.state.auth_flow,
                AuthenticationFlow::EnteringCredentials {
                    loading: true,
                    error: None,
                    ..
                }
            ));
        }

        state.domains.auth.state.auth_flow = AuthenticationFlow::PreAuthLogin {
            username: user.username.clone(),
            password: SecureCredential::new("fixture".into()),
            show_password: false,
            remember_device: false,
            error: None,
            loading: true,
        };
        let task = handle_pre_auth_submit(&mut state);
        assert!(iced_runtime::task::into_stream(task).is_none());
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::PreAuthLogin {
                loading: true,
                error: None,
                ..
            }
        ));

        // A first submit still signs in; its task is never run.
        state.domains.auth.state.auth_flow =
            entering(CredentialType::Password, "fixture", false);
        let task = handle_auth_flow_submit_credential(&mut state);
        assert!(iced_runtime::task::into_stream(task).is_some());
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::EnteringCredentials { loading: true, .. }
        ));
    }
}
