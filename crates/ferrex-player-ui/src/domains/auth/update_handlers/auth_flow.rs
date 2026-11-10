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
use ferrex_core::player_prelude::{User, UserPermissions};
use ferrex_player_api::auth::DeviceAuthStatus;
use iced::Task;

/// Handle loading users for user selection screen
pub fn handle_load_users(state: &mut State) -> Task<AuthMessage> {
    state.domains.auth.state.setup_status_failed = false;
    log::info!("[Auth] handle_load_users called - loading users for selection");

    // Set auth flow to LoadingUsers to show the loading screen
    state.domains.auth.state.auth_flow = AuthenticationFlow::LoadingUsers;

    // Directly load users - we'll check setup status only if no users exist
    let auth_service = &state.domains.auth.state.auth_service;
    let svc: Arc<dyn AuthService> = std::sync::Arc::clone(auth_service);
    Task::perform(
        async move {
            log::info!("[Auth] Fetching all users from server via AuthService");
            svc.get_all_users().await.map_err(|e| e.to_string())
        },
        |result| match result {
            Ok(users) => {
                if users.is_empty() {
                    // No users found, check if setup is needed
                    log::info!("[Auth] No users found, checking setup status");
                    AuthMessage::CheckSetupStatus
                } else {
                    log::info!(
                        "[Auth] Successfully loaded {} users",
                        users.len()
                    );
                    AuthMessage::UsersLoaded(Ok(users))
                }
            }
            Err(e) => {
                log::error!("[Auth] Failed to load users: {}", e);
                // On error, check setup status as fallback
                AuthMessage::CheckSetupStatus
            }
        },
    )
}

/// Transition into the auto-login check flow when setup is not required.
pub fn transition_to_auto_login_check(state: &mut State) -> Task<AuthMessage> {
    state.domains.auth.state.retry_saved_auth = false;
    log::info!("[Auth] No setup needed, checking for auto-login");
    state.domains.auth.state.auth_flow = AuthenticationFlow::CheckingAutoLogin;

    let auth_service = &state.domains.auth.state.auth_service;
    let svc: Arc<dyn AuthService> = Arc::clone(auth_service);

    Task::perform(
        async move {
            log::info!("[Auth] Checking for cached auth and auto-login");

            match svc.load_from_keychain().await {
                Ok(Some(stored_auth)) => {
                    let device_auto_login = svc
                        .is_auto_login_enabled(&stored_auth.user.id)
                        .await
                        .unwrap_or(false);

                    let auto_login_enabled =
                        stored_auth.user.preferences.auto_login_enabled
                            && device_auto_login;

                    log::info!(
                        "[Auth] Auto-login check - Server: {}, Device: {}, Combined: {}",
                        stored_auth.user.preferences.auto_login_enabled,
                        device_auto_login,
                        auto_login_enabled
                    );

                    if auto_login_enabled {
                        match svc.apply_stored_auth(stored_auth.clone()).await {
                            Ok(_) => {
                                log::info!("[Auth] Auto-login successful");
                                return match svc.get_current_user().await {
                                    Ok(Some(user)) => {
                                        AuthMessage::AutoLoginSuccessful(user)
                                    }
                                    _ => AuthMessage::AutoLoginCheckComplete,
                                };
                            }
                            Err(e) => {
                                return AuthMessage::AutoLoginFailed(
                                    e.to_string(),
                                );
                            }
                        }
                    } else {
                        log::info!(
                            "[Auth] Auto-login disabled, proceeding to user selection"
                        );
                    }
                }
                Ok(None) => {
                    log::info!("[Auth] No cached auth found");
                }
                Err(e) => {
                    return AuthMessage::AutoLoginFailed(e.to_string());
                }
            }

            AuthMessage::AutoLoginCheckComplete
        },
        |msg| msg,
    )
}

/// Handle users loaded response
pub fn handle_users_loaded(
    state: &mut State,
    result: Result<Vec<crate::domains::auth::dto::UserListItemDto>, String>,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    log::info!(
        "[Auth] handle_users_loaded called with result: {:?}",
        result.as_ref().map(|users| users.len())
    );

    match result {
        Ok(loaded_users) => {
            log::info!(
                "[Auth] Setting auth_flow to SelectingUser with {} users",
                loaded_users.len()
            );
            if loaded_users.is_empty() {
                // No cached users and not in setup flow -> show pre-auth login
                state.domains.auth.state.auth_flow =
                    AuthenticationFlow::PreAuthLogin {
                        username: String::new(),
                        password: SecureCredential::new(String::new()),
                        show_password: false,
                        remember_device: state
                            .domains
                            .auth
                            .state
                            .auto_login_enabled,
                        error: None,
                        loading: false,
                    };
            } else {
                state.domains.auth.state.auth_flow =
                    AuthenticationFlow::SelectingUser {
                        users: loaded_users,
                        error: None,
                    };
            }
        }
        Err(err) => {
            log::error!("[Auth] Error loading users: {}", err);
            state.domains.auth.state.auth_flow =
                AuthenticationFlow::SelectingUser {
                    users: Vec::new(),
                    error: Some(err),
                };
        }
    }

    log::info!(
        "[Auth] Auth flow after update: {:?}",
        state.domains.auth.state.auth_flow
    );
    Task::none()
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
) -> Task<AuthMessage> {
    use crate::domains::auth::types::{AuthenticationFlow, AuthenticationMode};

    log::info!("Login successful for user: {}", user.username);

    // Mark as authenticated (both top-level and domain state)
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.setup_status_failed = false;

    // Store permissions
    state.domains.auth.state.user_permissions = Some(permissions.clone());

    // Determine authentication mode based on current flow
    let auth_mode = match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::CheckingAutoLogin => AuthenticationMode::AutoLogin,
        _ => AuthenticationMode::Online,
    };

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

/// The ended login requires a fresh password; its operation outcome stays visible.
pub fn handle_session_retired(
    state: &mut State,
    cleanup_error: Option<String>,
) -> Task<AuthMessage> {
    state.is_authenticated = false;
    state.domains.auth.state.reset_runtime_auth_state();
    state.domains.auth.state.auth_flow = AuthenticationFlow::PreAuthLogin {
        username: String::new(),
        password: SecureCredential::new(String::new()),
        show_password: false,
        remember_device: false,
        error: cleanup_error,
        loading: false,
    };
    Task::none()
}

// Legacy create user handler removed

// Legacy password login handlers removed - replaced by AuthFlow handlers

/// Handle auth status check (when stored auth is loaded from keychain)
pub fn handle_check_auth_status(state: &mut State) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    log::info!(
        "[Auth] handle_check_auth_status called - auto-login successful"
    );

    state.domains.auth.state.auth_flow = AuthenticationFlow::CheckingAutoLogin;

    let auth_service = &state.domains.auth.state.auth_service;
    let svc: Arc<dyn AuthService> = Arc::clone(auth_service);

    Task::perform(
        async move { svc.validate_session().await.map_err(|e| e.to_string()) },
        |result| match result {
            Ok((user, permissions)) => {
                AuthMessage::LoginSuccess(user, permissions)
            }
            Err(err) => {
                log::warn!("[Auth] Auto-login validation failed: {}", err);
                AuthMessage::AutoLoginFailed(err)
            }
        },
    )
}

/// Handle auth status confirmed with PIN (user has valid stored auth and PIN)
pub fn handle_auth_status_confirmed_with_pin(
    state: &mut State,
) -> Task<AuthMessage> {
    log::info!(
        "[Auth] User has valid stored auth and PIN, proceeding to load libraries"
    );

    // Mark as authenticated (both top-level and domain state)
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;

    // Unify completion signaling with the LoginSuccess path so that
    // AuthenticationComplete is always emitted from a single branch.
    // We synchronously fetch the current user and permissions and
    // immediately dispatch LoginSuccess; the LoginSuccess handler
    // will take care of watch-state fetching and further initialization.

    // Obtain current identity synchronously in this non-async context
    let auth_service = &state.domains.auth.state.auth_service;
    let svc: Arc<dyn AuthService> = std::sync::Arc::clone(auth_service);

    let (maybe_user, maybe_perms) = tokio::task::block_in_place(move || {
        tokio::runtime::Handle::current().block_on(async move {
            let user = svc.get_current_user().await.ok().flatten();
            let perms = svc.get_current_permissions().await.ok().flatten();
            (user, perms)
        })
    });

    // Fallbacks in case the service doesn't return identity immediately
    let user =
        maybe_user.or_else(|| match &state.domains.auth.state.auth_flow {
            AuthenticationFlow::EnteringCredentials { user, .. } => {
                Some(user.clone())
            }
            AuthenticationFlow::Authenticated { user, .. } => {
                Some(user.clone())
            }
            _ => None,
        });

    // Update cached permissions if available
    if let Some(perms) = maybe_perms.clone() {
        state.domains.auth.state.user_permissions = Some(perms);
    }

    match (user, maybe_perms) {
        (Some(user), Some(perms)) => {
            Task::done(AuthMessage::LoginSuccess(user, perms))
        }
        // If permissions are unavailable, synthesize an empty set so we can still
        // drive the unified LoginSuccess path and emit AuthenticationComplete.
        (Some(user), None) => {
            let perms = ferrex_core::player_prelude::UserPermissions {
                user_id: user.id,
                roles: Vec::new(),
                permissions: std::collections::HashMap::new(),
                permission_details: None,
            };
            Task::done(AuthMessage::LoginSuccess(user, perms))
        }
        // If the user can't be determined (shouldn't happen in this path),
        // fall back to previous behavior: proceed with watch-state only.
        (None, _) => {
            let api_service = &state.domains.auth.state.api_service;
            let api_service = api_service.clone();
            Task::perform(
                async move { api_service.get_watch_state().await },
                |result| match result {
                    Ok(watch_state) => {
                        AuthMessage::WatchStatusLoaded(Ok(watch_state))
                    }
                    Err(e) => {
                        AuthMessage::WatchStatusLoaded(Err(e.to_string()))
                    }
                },
            )
        }
    }
}

/// Handle auto-login check complete - proceed to load users
pub fn handle_auto_login_check_complete(
    state: &mut State,
) -> Task<AuthMessage> {
    log::info!("[Auth] Auto-login check complete, loading users");

    // Reset auth state and reuse the existing user-loading flow logic
    state.is_authenticated = false;
    state.domains.auth.state.is_authenticated = false;
    state.domains.auth.state.user_permissions = None;

    handle_load_users(state)
}

/// Keep failed restoration visible and allow retry without discarding saved credentials.
pub fn handle_auto_login_failed(
    state: &mut State,
    error: String,
) -> Task<AuthMessage> {
    state.is_authenticated = false;
    state.domains.auth.state.is_authenticated = false;
    state.domains.auth.state.user_permissions = None;
    state.domains.auth.state.retry_saved_auth = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::PreAuthLogin {
        username: String::new(),
        password: SecureCredential::new(String::new()),
        show_password: false,
        remember_device: false,
        error: Some(format!(
            "Could not restore your sign-in: {error}. Retry when the server is available, or sign in with your password."
        )),
        loading: false,
    };
    Task::none()
}

pub fn handle_logout_failed(
    state: &mut State,
    error: String,
) -> Task<AuthMessage> {
    let _ = handle_auto_login_failed(state, error.clone());
    state.domains.auth.state.retry_saved_auth = false;
    if let AuthenticationFlow::PreAuthLogin { error: message, .. } =
        &mut state.domains.auth.state.auth_flow
    {
        *message = Some(error);
    }
    Task::none()
}

/// Handle successful auto-login
pub fn handle_auto_login_successful(
    state: &mut State,
    user: User,
) -> Task<AuthMessage> {
    log::info!("[Auth] Auto-login successful for user: {}", user.username);

    state.domains.auth.state.auto_login_enabled =
        user.preferences.auto_login_enabled;
    state.domains.settings.preferences.auto_login_enabled =
        user.preferences.auto_login_enabled;

    // Query permissions from auth service
    let auth_service = &state.domains.auth.state.auth_service;
    let svc: Arc<dyn AuthService> = std::sync::Arc::clone(auth_service);
    let user_clone = user.clone();
    Task::perform(
        async move {
            (
                user_clone,
                svc.get_current_permissions().await.ok().flatten(),
            )
        },
        |(user, permissions)| {
            if let Some(perms) = permissions {
                AuthMessage::LoginSuccess(user, perms)
            } else {
                let user_id = user.id;
                AuthMessage::LoginSuccess(
                    user,
                    UserPermissions {
                        user_id,
                        roles: Vec::new(),
                        permissions: std::collections::HashMap::new(),
                        permission_details: None,
                    },
                )
            }
        },
    )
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

        match input_type {
            CredentialType::Password => {
                return Task::perform(
                    async move {
                        svc.authenticate_device(
                            user.username,
                            input_clone.as_str().to_string(),
                            remember_device,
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
        *loading = true;

        return Task::perform(
            async move {
                svc.authenticate_device(username, password, remember)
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
            state.domains.auth.state.retry_saved_auth = false;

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

/// Handle local auth/device reset completion.
pub fn handle_local_auth_state_reset(
    state: &mut State,
    result: Result<(), String>,
) -> Task<AuthMessage> {
    match result {
        Ok(()) => {
            // The server may have been reset at the same time as the local
            // credentials (for example, Clear All Data). Reconcile setup
            // status before choosing between login and first-run setup.
            state.domains.auth.state.auth_flow =
                AuthenticationFlow::LoadingUsers;
            return Task::done(AuthMessage::CheckSetupStatus);
        }
        Err(error) => {
            state.domains.auth.state.auth_flow =
                AuthenticationFlow::PreAuthLogin {
                    username: String::new(),
                    password: SecureCredential::new(String::new()),
                    show_password: false,
                    remember_device: false,
                    error: Some(format!(
                        "Could not clear all local auth state: {}. You can still sign in with your password.",
                        error
                    )),
                    loading: false,
                };
        }
    }

    Task::none()
}

/// Retry the current authentication step.
pub fn handle_auth_flow_retry(state: &mut State) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    if state.domains.auth.state.retry_saved_auth {
        return transition_to_auto_login_check(state);
    }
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

pub fn handle_show_create_user(_state: &mut State) -> Task<AuthMessage> {
    // Legacy handler - replaced by AuthFlow
    Task::none()
}

#[cfg(test)]
mod remembered_transition_tests {
    use super::*;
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
        let _ = handle_login_success(&mut state, user, permissions);
        assert!(
            state.is_authenticated && state.domains.auth.state.is_authenticated
        );
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::Authenticated { .. }
        ));
    }
}
