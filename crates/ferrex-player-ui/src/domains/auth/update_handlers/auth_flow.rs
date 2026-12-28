use std::sync::Arc;

use crate::domains::auth::messages::AuthMessage;
use crate::domains::auth::{AuthenticationFlow, DeviceError, NetworkError};
use crate::{
    domains::auth::security::secure_credential::SecureCredential,
    infra::services::auth::AuthService, state::State,
};
use ferrex_core::player_prelude as core;
use ferrex_player_api::auth::{
    DeviceAuthStatus, DeviceSignIn, EnrollmentPurpose,
};
use ferrex_player_auth::pin_policy::{
    PIN_MAX_LENGTH, PIN_MIN_LENGTH, PinPolicyRules, validate_pin_with_policy,
};
use ferrex_player_auth::types::CodeKind;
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
    let status = state.connection.setup_status().cloned().unwrap_or_default();
    match result {
        // Without an account on the server there is nothing to sign in to,
        // whatever is remembered here or was said about the last session.
        _ if status.needs_setup => {
            super::first_run::handle_setup_status(state, &status);
        }
        // A retired session needs a fresh password: the password form,
        // whatever accounts the server lists.
        _ if notice.password_form => {
            state.domains.auth.state.auth_flow =
                password_form(notice.remember_device, notice.message);
        }
        Ok(users) if !users.is_empty() => {
            log::info!("[Auth] Successfully loaded {} users", users.len());
            state.domains.auth.state.auth_flow =
                AuthenticationFlow::SelectingUser {
                    users,
                    error: notice.message,
                };
        }
        // No account to pick, or the list could not be read: the sign-in
        // form, as the status that the connection lifecycle's probe read
        // names accounts (D6). Its probe is the only reachability check, so
        // the status is never read again here.
        result => {
            if let Err(error) = result {
                log::error!("[Auth] Failed to load users: {}", error);
            }
            super::first_run::handle_setup_status(state, &status);
            if let AuthenticationFlow::PreAuthLogin { error, .. } =
                &mut state.domains.auth.state.auth_flow
            {
                *error = notice.message;
            }
        }
    }
    Task::none()
}

/// The empty password form, showing `error`.
fn password_form(
    remember_device: bool,
    error: Option<String>,
) -> AuthenticationFlow {
    AuthenticationFlow::PreAuthLogin {
        username: String::new(),
        password: SecureCredential::new(String::new()),
        show_password: false,
        remember_device,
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
        Ok(mut status) => {
            // What this device keeps about a person knows no rules, only
            // their defaults. The question that found the server read them.
            if let Some(server) = state.connection.setup_status() {
                status.pin_policy = server.pin_policy.clone();
                status.device_trust_policy = server.device_trust_policy.clone();
            }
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

    // Watch badges use a separate progress read. Home already includes
    // watch progress from the server, in either completion order.
    let api_service = state.domains.auth.state.api_service.clone();

    Task::perform(
        async move { api_service.get_watch_state().await },
        |result| {
            AuthMessage::WatchStatusLoaded(result.map_err(|e| e.to_string()))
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
        remember_device: false,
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
        remember_device: false,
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
            // Login reads the same server ledger as the first Home request.
            // Only a subsequent change needs to refresh that projection.
            state.domains.media.state.user_watch_state = Some(watch_state);
            state.domains.ui.state.watch_status_unavailable = false;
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

const LOCKED_PIN: &str =
    "This PIN is locked for a while after too many wrong attempts.";
const NO_PIN: &str =
    "This device can no longer sign in with a PIN. Use the password.";
const TOO_MANY: &str = "Too many attempts. Wait a few minutes, then try again.";

/// Why a server refused a sign-in, as far as it matters for what comes next.
#[derive(Clone, Copy)]
enum Refusal {
    Wrong,
    Locked,
    /// Somebody signed this device out, so that no PIN opens it any more.
    Untrusted,
    /// It may not have looked at the PIN or the password at all.
    Other,
}

impl Refusal {
    /// The layers below hand up nothing but words.
    fn of(error: &str) -> Self {
        let says = |answer: &dyn std::fmt::Display| {
            error.contains(&answer.to_string())
        };
        let forbidden = NetworkError::Status {
            status: 403,
            detail: String::new(),
        };
        if says(&NetworkError::RateLimited)
            || error.contains("locked")
            || error.contains("attempts")
        {
            Self::Locked
        } else if says(&NetworkError::InvalidCredentials) {
            Self::Wrong
        } else if says(&forbidden) || says(&DeviceError::NotRegistered) {
            Self::Untrusted
        } else {
            Self::Other
        }
    }

    /// How many tries are left at most when it were `before`. A server that
    /// calls a PIN wrong and does not lock it takes at least one more. If
    /// none was left, the lock has ended and it counts from the start.
    fn leaves(self, before: u8, tries: u8) -> u8 {
        match self {
            Self::Wrong => {
                let before = if before == 0 { tries } else { before };
                before.saturating_sub(1).max(1)
            }
            Self::Locked => 0,
            Self::Untrusted | Self::Other => before,
        }
    }
}

/// Whether a PIN is so long that no digit can follow. Where the longest is
/// shorter than usual, somebody may have a longer one from before.
fn complete(pin: &str, rules: PinPolicyRules) -> bool {
    rules.max_length >= PIN_MAX_LENGTH
        && pin.len() == rules.max_length
        && validate_pin_with_policy(pin, rules).is_ok()
}

/// Handle credential input update
pub fn handle_auth_flow_update_credential(
    state: &mut State,
    input: String,
) -> Task<AuthMessage> {
    use crate::domains::auth::types::{AuthenticationFlow, CredentialType};

    let server = state.connection.setup_status().map(|server| {
        let rules = PinPolicyRules::from(&server.pin_policy);
        (rules, server.device_trust_policy.pin_max_attempts)
    });

    match &mut state.domains.auth.state.auth_flow {
        AuthenticationFlow::SignInCode {
            input: current,
            error,
            loading: false,
            ..
        } => {
            *current = SecureCredential::new(input);
            *error = None;
        }
        AuthenticationFlow::EnteringCredentials {
            loading: false,
            input: current_input,
            input_type,
            error,
            attempts_remaining,
            ..
        } => {
            if current_input.as_str() == input {
                return Task::none();
            }
            let longer = input.len() > current_input.len();
            *current_input = SecureCredential::new(input);
            *error = None;

            // A complete PIN goes without Enter. As long as the server's
            // rules are not known nobody can tell that it is complete, and
            // after a refusal the tries are too few to guess.
            if let Some((rules, tries)) = server
                && matches!(input_type, CredentialType::Pin { .. })
                && longer
                && attempts_remaining.is_none_or(|left| left >= tries)
                && complete(current_input.as_str(), rules)
            {
                return Task::done(AuthMessage::SubmitCredential);
            }
        }

        // Allow PreAuthLogin password input to update via the same message
        AuthenticationFlow::PreAuthLogin {
            password,
            error,
            loading: false,
            ..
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
    use crate::domains::auth::types::{AuthenticationFlow, CredentialType};

    let flow = state.domains.auth.state.auth_flow.clone();

    if let AuthenticationFlow::SignInCode {
        kind,
        input,
        remember_device,
        loading,
        ..
    } = flow
    {
        if loading {
            return Task::none();
        }
        let input = input.as_str().trim();
        if input.is_empty() {
            return Task::none();
        }
        let sign_in = match kind {
            CodeKind::Authenticator { username, password } => {
                DeviceSignIn::Password {
                    username,
                    password: password.as_str().to_owned(),
                    two_factor_code: Some(input.to_owned()),
                }
            }
            CodeKind::Provider { .. } => DeviceSignIn::Provider {
                oidc_code: input.to_owned(),
            },
        };
        if let AuthenticationFlow::SignInCode { loading, error, .. } =
            &mut state.domains.auth.state.auth_flow
        {
            *loading = true;
            *error = None;
        }
        return submit_sign_in(
            state.domains.auth.state.auth_service.clone(),
            sign_in,
            remember_device,
            state.remote.proposed_name().to_owned(),
        );
    }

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
        // The rules of today are for choosing a PIN. This one may be older,
        // so only one that no server ever allowed is not worth a try.
        let pin = matches!(input_type, CredentialType::Pin { .. });
        let short = pin && input.len() < PIN_MIN_LENGTH;
        if let AuthenticationFlow::EnteringCredentials {
            error, loading, ..
        } = &mut state.domains.auth.state.auth_flow
        {
            *loading = !short;
            if short {
                *error = Some(format!(
                    "A PIN has at least {PIN_MIN_LENGTH} digits."
                ));
            }
        }
        if short {
            return Task::none();
        }

        let auth_service = &state.domains.auth.state.auth_service;
        let svc: Arc<dyn AuthService> = std::sync::Arc::clone(auth_service);
        let input_clone = input.clone();
        let device_name = state.remote.proposed_name().to_owned();

        match input_type {
            CredentialType::Password => {
                return submit_sign_in(
                    svc,
                    DeviceSignIn::Password {
                        username: user.username,
                        password: input_clone.as_str().to_owned(),
                        two_factor_code: None,
                    },
                    remember_device,
                    device_name,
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
        username: u,
        error,
        loading: false,
        ..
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
            *error = Some("Enter your user name.".to_string());
            return Task::none();
        }
        if password.as_str().is_empty() {
            *error = Some("Enter your password.".to_string());
            return Task::none();
        }

        let svc: Arc<dyn AuthService> =
            std::sync::Arc::clone(&state.domains.auth.state.auth_service);
        let username = username.clone();
        let password = password.as_str().to_string();
        let remember = *remember_device;
        let device_name = state.remote.proposed_name().to_owned();
        *loading = true;

        return submit_sign_in(
            svc,
            DeviceSignIn::Password {
                username,
                password,
                two_factor_code: None,
            },
            remember,
            device_name,
        );
    }
    Task::none()
}

fn submit_sign_in(
    svc: Arc<dyn AuthService>,
    sign_in: DeviceSignIn,
    remember: bool,
    name: String,
) -> Task<AuthMessage> {
    Task::perform(
        async move { svc.authenticate_device_named(sign_in, remember, name).await },
        |reply| match reply {
            Ok(Some(result)) => AuthMessage::AuthResult(Ok(result)),
            Ok(None) => AuthMessage::RequireFactor,
            Err(error) => AuthMessage::AuthResult(Err(error.to_string())),
        },
    )
}

/// A 428 challenges the submitted password. Never carry it over from
/// another screen or let typing replace it during the first request.
pub fn handle_sign_in_code(
    state: &mut State,
    provider: bool,
) -> Task<AuthMessage> {
    use ferrex_player_auth::types::CredentialType;
    let auth = &mut state.domains.auth.state;
    let (kind, remember_device) = if provider {
        let Some(url) =
            state.connection.player_sign_in_url().map(str::to_owned)
        else {
            return Task::none();
        };
        let remember = match &auth.auth_flow {
            AuthenticationFlow::PreAuthLogin {
                remember_device,
                loading: false,
                ..
            } => *remember_device,
            AuthenticationFlow::SelectingUser { .. } => auth.auto_login_enabled,
            _ => return Task::none(),
        };
        (CodeKind::Provider { url }, remember)
    } else {
        let (username, password, remember) = match &auth.auth_flow {
            AuthenticationFlow::PreAuthLogin {
                username,
                password,
                remember_device,
                loading: true,
                ..
            } => (username, password, remember_device),
            AuthenticationFlow::EnteringCredentials {
                user,
                input_type: CredentialType::Password,
                input,
                remember_device,
                loading: true,
                ..
            } => (&user.username, input, remember_device),
            AuthenticationFlow::SignInCode { .. } => {
                return handle_auth_flow_auth_result(
                    state,
                    Err("The server did not accept this code.".into()),
                );
            }
            _ => return Task::none(),
        };
        (
            CodeKind::Authenticator {
                username: username.clone(),
                password: password.clone(),
            },
            *remember,
        )
    };
    auth.auth_flow = AuthenticationFlow::SignInCode {
        kind,
        input: SecureCredential::new(String::new()),
        show_password: false,
        remember_device,
        error: None,
        loading: false,
    };
    Task::none()
}

/// Handle authentication result
pub fn handle_auth_flow_auth_result(
    state: &mut State,
    result: Result<ferrex_player_api::auth::PlayerAuthResult, String>,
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
                } | AuthenticationFlow::SignInCode {
                    remember_device: true,
                    ..
                } | AuthenticationFlow::EnteringCredentials {
                    input_type: CredentialType::Password,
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
            | AuthenticationFlow::SignInCode {
                remember_device, ..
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
                AuthenticationFlow::SignInCode {
                    remember_device, ..
                }
                | AuthenticationFlow::PreAuthLogin {
                    remember_device, ..
                } => *remember_device && !auth_result.device_has_pin,
                _ => false,
            };

            if needs_pin_setup {
                state.domains.auth.state.auth_flow =
                    AuthenticationFlow::SettingUpPin {
                        user: auth_result.user.clone(),
                        purpose: auth_result.pin_enrollment,
                        loading: false,
                        pin: SecureCredential::new(String::new()),
                        confirm_pin: SecureCredential::new(String::new()),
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
            let refusal = Refusal::of(&error);
            let auth = &mut state.domains.auth.state;
            let tries = auth.device_trust_policy.pin_max_attempts;
            match &mut auth.auth_flow {
                AuthenticationFlow::SignInCode {
                    kind,
                    input,
                    error: view_error,
                    loading,
                    ..
                } => {
                    *input = SecureCredential::new(String::new());
                    *view_error = Some(match (refusal, kind) {
                        (Refusal::Locked, _) => TOO_MANY.into(),
                        (_, CodeKind::Provider {..}) => "Could not sign in. Get a new code from the browser and try again.".into(),
                        _ => "Could not verify this code. Try a new authenticator or recovery code.".into(),
                    });
                    *loading = false;
                }
                AuthenticationFlow::EnteringCredentials {
                    input_type,
                    input,
                    error: view_error,
                    loading,
                    attempts_remaining,
                    ..
                } => {
                    let pin = matches!(input_type, CredentialType::Pin { .. });
                    // Whoever types it again starts with empty cells. A PIN
                    // that the server did not look at may be the right one.
                    if pin && !matches!(refusal, Refusal::Other) {
                        *input = SecureCredential::new(String::new());
                    }
                    if let Some(left) = attempts_remaining {
                        *left = refusal.leaves(*left, tries);
                    }
                    *view_error = Some(match (refusal, pin) {
                        (Refusal::Wrong, true) => "Wrong PIN.".into(),
                        (Refusal::Wrong, false) => "Wrong password.".into(),
                        (Refusal::Locked, true) => LOCKED_PIN.into(),
                        (Refusal::Locked, false) => TOO_MANY.into(),
                        (Refusal::Untrusted, true) => NO_PIN.into(),
                        (Refusal::Untrusted | Refusal::Other, _) => error,
                    });
                    *loading = false;
                }
                AuthenticationFlow::PreAuthLogin {
                    error: view_error,
                    loading,
                    ..
                } => {
                    *view_error = Some(match refusal {
                        Refusal::Wrong => "Wrong user name or password.".into(),
                        Refusal::Locked => TOO_MANY.into(),
                        Refusal::Untrusted | Refusal::Other => error,
                    });
                    *loading = false;
                }
                _ => {}
            }
            Task::none()
        }
    }
}

/// Handle PIN setup submission
pub fn handle_auth_flow_submit_pin(state: &mut State) -> Task<AuthMessage> {
    use crate::domains::auth::types::AuthenticationFlow;

    let policy = (&state.domains.auth.state.pin_policy).into();

    if let AuthenticationFlow::SettingUpPin {
        purpose,
        loading,
        pin,
        confirm_pin,
        error,
        ..
    } = &mut state.domains.auth.state.auth_flow
    {
        if *loading {
            return Task::none();
        }
        let purpose = *purpose;
        if purpose == Some(EnrollmentPurpose::VerifyExisting) {
            if pin.len() < PIN_MIN_LENGTH {
                *error = Some("Enter your existing PIN.".into());
                return Task::none();
            }
        } else {
            if pin != confirm_pin {
                *error = Some("The two PINs are not the same.".to_string());
                return Task::none();
            }
            if let Err(message) = validate_pin_with_policy(pin.as_str(), policy)
            {
                *error = Some(message);
                return Task::none();
            }
        }
        *loading = true;
        *error = None;
        let svc = Arc::clone(&state.domains.auth.state.auth_service);
        let pin_value = pin.as_str().to_string();

        return Task::perform(
            async move {
                match purpose {
                    Some(purpose) => {
                        svc.enroll_device_pin(pin_value, purpose).await
                    }
                    None => svc.set_device_pin(pin_value).await,
                }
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
                error: view_error,
                loading,
                pin,
                confirm_pin,
                purpose,
                ..
            } = &mut state.domains.auth.state.auth_flow
            {
                *loading = false;
                if purpose.is_some() {
                    *pin = SecureCredential::new(String::new());
                    *confirm_pin = SecureCredential::new(String::new());
                    *view_error = Some(match Refusal::of(&error) {
                        Refusal::Locked => LOCKED_PIN,
                        Refusal::Wrong => "Wrong PIN.",
                        _ if error.contains("Incorrect PIN") => "Wrong PIN.",
                        _ => "Could not remember this PIN. Try again or sign in again.",
                    }.into());
                } else {
                    *view_error = Some(error);
                }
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

    if let AuthenticationFlow::EnteringCredentials { show_password, .. }
    | AuthenticationFlow::SignInCode { show_password, .. } =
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
    }
    | AuthenticationFlow::SignInCode {
        remember_device,
        loading: false,
        ..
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
            purpose: None,
            loading: false,
            user,
            pin: SecureCredential::new(String::new()),
            confirm_pin: SecureCredential::new(String::new()),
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
            loading: false,
            pin,
            confirm_pin,
            error,
            ..
        } => {
            if pin.as_str() != raw_value {
                *confirm_pin = SecureCredential::new(String::new());
            }
            *pin = SecureCredential::new(raw_value);
            *error = None;
        }
        AuthenticationFlow::FirstRunSetup {
            pin,
            confirm_pin,
            error,
            ..
        } => {
            if pin.as_str() != raw_value {
                *confirm_pin = SecureCredential::new(String::new());
            }
            *pin = SecureCredential::new(raw_value);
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
            loading: false,
            confirm_pin,
            error,
            ..
        } => {
            *confirm_pin = SecureCredential::new(raw_value);
            *error = None;
        }
        AuthenticationFlow::FirstRunSetup {
            confirm_pin, error, ..
        } => {
            *confirm_pin = SecureCredential::new(raw_value);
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
                error: None,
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
            "Some saved sign-ins could not be removed: {}. You can still sign in with your password.",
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
            state.domains.auth.state.auth_flow =
                password_form(false, Some(error));
            return Task::none();
        }
        state.connection.notice = Some(crate::connection::LoginNotice {
            message: Some(error),
            password_form: false,
            remember_device: false,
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
        AuthenticationFlow::EnteringCredentials { .. }
        | AuthenticationFlow::SignInCode { .. } => {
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
        | AuthenticationFlow::SignInCode { loading: false, .. }
        | AuthenticationFlow::CheckingDevice { .. } => {
            handle_back_to_user_selection(state)
        }
        AuthenticationFlow::SettingUpPin { loading: false, .. } => {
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

    #[tokio::test]
    async fn player_sign_in_only_offers_the_configured_browser_page() {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.auth.state.auth_flow = AuthenticationFlow::PreAuthLogin {
            username: "viewer".into(),
            password: "original".into(),
            show_password: true,
            remember_device: true,
            error: None,
            loading: false,
        };
        for address in [
            "http://id.example/api/v1/auth/oidc/player",
            "https://other@id.example/api/v1/auth/oidc/player",
            "https://id.example/api/v1/auth/oidc/player?code=1",
            "https://id.example/api/v1/auth/oidc/player#here",
            "https://id.example/api/v1/auth/oidc/login",
            "file:///api/v1/auth/oidc/player",
        ] {
            state.connection.setup =
                Some(Box::new(ferrex_player_api::SetupStatus {
                    oidc_player_url: Some(address.into()),
                    ..Default::default()
                }));
            drop(handle_sign_in_code(&mut state, true));
            assert!(matches!(
                state.domains.auth.state.auth_flow,
                AuthenticationFlow::PreAuthLogin { .. }
            ));
        }
        let address = "https://home.example/api/v1/auth/oidc/player";
        state.connection.setup =
            Some(Box::new(ferrex_player_api::SetupStatus {
                oidc_player_url: Some(address.into()),
                ..Default::default()
            }));
        drop(handle_sign_in_code(&mut state, true));
        let AuthenticationFlow::SignInCode {
            kind: CodeKind::Provider { url },
            input,
            remember_device,
            ..
        } = &state.domains.auth.state.auth_flow
        else {
            panic!("expected a player code form");
        };
        assert_eq!(url, address);
        assert!(*remember_device && input.is_empty());
        drop(crate::domains::auth::update::update_auth(
            &mut state,
            AuthMessage::ProviderBrowserFailed(address.into()),
        ));
        assert!(
            matches!(&state.domains.auth.state.auth_flow, AuthenticationFlow::SignInCode { error: Some(problem), .. } if problem.contains("Copy the address"))
        );
    }

    #[tokio::test]
    async fn a_factor_challenge_only_applies_to_the_submitted_password() {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.auth.state.auth_flow = AuthenticationFlow::PreAuthLogin {
            username: "viewer".into(),
            password: "original".into(),
            show_password: true,
            remember_device: true,
            error: None,
            loading: true,
        };
        drop(handle_auth_flow_update_credential(
            &mut state,
            "replacement".into(),
        ));
        drop(handle_sign_in_code(&mut state, false));
        drop(handle_auth_flow_update_credential(
            &mut state,
            "012345".into(),
        ));
        let login = &state.domains.auth.state.auth_flow;
        let AuthenticationFlow::SignInCode {
            kind: CodeKind::Authenticator { username, password },
            input,
            show_password,
            remember_device,
            ..
        } = login
        else {
            panic!("expected challenge")
        };
        assert_eq!(username, "viewer");
        assert_eq!(password.as_str(), "original");
        assert_eq!(input.as_str(), "012345");
        assert!(!show_password && *remember_device);
        let debug = format!("{login:?}");
        assert!(!debug.contains("original") && !debug.contains("012345"));
        drop(handle_auth_flow_auth_result(
            &mut state,
            Err("Invalid credentials".into()),
        ));
        assert!(
            matches!(&state.domains.auth.state.auth_flow, AuthenticationFlow::SignInCode {input, ..} if input.is_empty())
        );
        state.domains.auth.state.auth_flow = AuthenticationFlow::LoadingUsers;
        drop(handle_sign_in_code(&mut state, false));
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::LoadingUsers
        ));
    }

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
                pin_enrollment: Some(EnrollmentPurpose::VerifyExisting),
            }),
        );
        assert!(iced_runtime::task::into_stream(task).is_none());
        assert!(
            !state.is_authenticated
                && !state.domains.auth.state.is_authenticated
        );
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::SettingUpPin {
                purpose: Some(EnrollmentPurpose::VerifyExisting),
                ..
            }
        ));
        assert!(
            crate::domains::library::startup::SessionScope::capture(&state)
                .is_none()
        );
        // An older PIN is verified once even if the creation policy has
        // changed. Repeated Return must not spend multiple attempts.
        state.domains.auth.state.pin_policy.min_length = 6;
        drop(handle_auth_flow_update_pin(&mut state, "2851".into()));
        let verify = handle_auth_flow_submit_pin(&mut state);
        assert!(iced_runtime::task::into_stream(verify).is_some());
        let duplicate = handle_auth_flow_submit_pin(&mut state);
        assert!(iced_runtime::task::into_stream(duplicate).is_none());
        drop(handle_auth_flow_back(&mut state));
        assert!(matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::SettingUpPin { loading: true, .. }
        ));
        drop(handle_auth_flow_pin_set(
            &mut state,
            Err("Incorrect PIN".into()),
        ));
        assert!(matches!(
            &state.domains.auth.state.auth_flow,
            AuthenticationFlow::SettingUpPin {
                pin, loading: false, error: Some(problem), ..
            } if pin.is_empty() && problem == "Wrong PIN."
        ));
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

#[cfg(test)]
mod pin_sign_in_tests {
    use super::*;
    use crate::{
        common::{
            focus::{FocusArea, FocusMessage},
            messages::DomainMessage,
        },
        connection::testing,
        domains::{
            auth::update_handlers::{
                handle_setup_next_step, handle_setup_status,
            },
            ui::windows::WindowKind,
        },
        testing::stage::Stage,
        view::view,
    };
    use ferrex_player_api::auth::PinPolicyResponse;
    use ferrex_player_api::{
        SetupStatus, services::api::ApiService, testing::TestApiService,
    };
    use futures::StreamExt;
    use iced_runtime::Action;
    use iced_test::selector;

    const REFUSED: &str = "Query failed: PIN authentication failed: ";

    /// Somebody who was chosen and has a PIN, in front of a server that
    /// allows `longest` digits. Without that it has not answered yet.
    async fn chosen(longest: Option<u16>) -> State {
        let mut state = State::new("http://127.0.0.1:9".into());
        if let Some(max_length) = longest {
            let pin_policy = PinPolicyResponse {
                max_length,
                ..Default::default()
            };
            let status = SetupStatus {
                pin_policy,
                ..Default::default()
            };
            testing::signed_out_with(&mut state, status);
        }
        let user = TestApiService::new("http://127.0.0.1:9")
            .fetch_current_user()
            .await
            .unwrap();
        let kept = DeviceAuthStatus {
            device_registered: true,
            has_pin: true,
            ..Default::default()
        };
        drop(handle_device_status_checked(&mut state, user, Ok(kept)));
        state
    }

    fn goes(task: Task<AuthMessage>) -> bool {
        iced_runtime::task::into_stream(task).is_some()
    }

    /// Types a PIN and says whether that sent it.
    fn typed(state: &mut State, pin: &str) -> bool {
        goes(handle_auth_flow_update_credential(state, pin.into()))
    }

    /// Sends the PIN, and the server answers with `answer`.
    fn refused(state: &mut State, answer: &str) {
        assert!(goes(handle_auth_flow_submit_credential(state)));
        let error = format!("{REFUSED}{answer}");
        assert!(!goes(handle_auth_flow_auth_result(state, Err(error))));
    }

    fn page(state: &State) -> (&str, Option<&str>, Option<u8>) {
        match &state.domains.auth.state.auth_flow {
            AuthenticationFlow::EnteringCredentials {
                input,
                error,
                attempts_remaining,
                loading: false,
                ..
            } => (input.as_str(), error.as_deref(), *attempts_remaining),
            other => panic!("the page for a PIN expected, got {other:?}"),
        }
    }

    /// Three wrong ones lock a PIN, so a key too many must not send one.
    #[tokio::test]
    async fn a_refused_pin_is_not_sent_again() {
        let mut state = chosen(Some(8)).await;
        assert!(!typed(&mut state, "2580258"));
        assert!(typed(&mut state, "25802580"), "no digit can follow");
        assert!(!typed(&mut state, "25802580"), "nothing was typed");

        refused(&mut state, "Network error: Invalid credentials");
        assert_eq!(page(&state), ("", Some("Wrong PIN."), Some(2)));
        assert!(!typed(&mut state, "25802581"), "now it wants Enter");
        assert_eq!(page(&state), ("25802581", None, Some(2)));

        refused(&mut state, "Network error: Rate limit exceeded");
        assert_eq!(page(&state), ("", Some(LOCKED_PIN), Some(0)));

        // The lock has ended, and the server counts from the start.
        assert!(!typed(&mut state, "2581"));
        refused(&mut state, "Network error: Invalid credentials");
        assert_eq!(page(&state), ("", Some("Wrong PIN."), Some(2)));
    }

    #[tokio::test]
    async fn only_a_pin_that_the_server_looked_at_is_gone() {
        let mut state = chosen(Some(8)).await;
        typed(&mut state, "2580");
        refused(&mut state, "Network error: Request failed: no route");
        let (pin, error, left) = page(&state);
        assert_eq!((pin, left), ("2580", Some(3)));
        assert!(error.unwrap().contains("no route"));

        refused(&mut state, "Network error: Request failed: 403 {}");
        assert_eq!(page(&state), ("", Some(NO_PIN), Some(3)));
    }

    #[tokio::test]
    async fn the_server_says_how_long_a_pin_can_be() {
        let mut state = chosen(Some(10)).await;
        assert_eq!(state.domains.auth.state.pin_policy.max_length, 10);
        assert!(!typed(&mut state, "25802580"), "two may follow");
        assert!(typed(&mut state, "2580258025"));

        // Somebody may have a longer one from before.
        let mut state = chosen(Some(4)).await;
        assert!(!typed(&mut state, "2580"));
        assert!(!typed(&mut state, "258025"));
        assert!(goes(handle_auth_flow_submit_credential(&mut state)));

        let mut state = chosen(None).await;
        assert!(!typed(&mut state, "25802580"), "nobody knows yet");
        assert!(goes(handle_auth_flow_submit_credential(&mut state)));
    }

    /// Gives the app a message and does in its window what follows from it.
    async fn hears(
        state: &mut State,
        stage: &mut Stage,
        message: impl Into<DomainMessage>,
    ) {
        let window = state.windows.get(WindowKind::Main).unwrap();
        let mut tasks = vec![Task::done(message.into())];
        while let Some(task) = tasks.pop() {
            let Some(mut actions) = iced_runtime::task::into_stream(task)
            else {
                continue;
            };
            while let Some(action) = actions.next().await {
                match action {
                    Action::Output(message) => {
                        tasks.push(crate::update::update(state, message));
                    }
                    Action::Widget(asked) => {
                        stage.operate(view(state, window), asked);
                    }
                    _ => {}
                }
            }
        }
    }

    #[tokio::test]
    async fn whoever_sent_a_wrong_pin_with_the_button_can_type_again() {
        let mut state = chosen(Some(8)).await;
        // After a refusal the app asks whether the server still has accounts.
        let server = TestApiService::new("http://127.0.0.1:9");
        server.set_setup_required(false);
        state.api_service = Arc::new(server);
        let window = iced::window::Id::unique();
        state.windows.set(WindowKind::Main, window);
        let mut stage = Stage::new(1280.0, 800.0);
        let cells = FocusMessage::Activate(FocusArea::AuthPinEntry);
        hears(&mut state, &mut stage, cells).await;
        typed(&mut state, "2581");

        let button = selector::id("auth-submit-credential");
        let button = stage.find(view(&state, window), button).unwrap();
        let (x, y) = (button.center_x(), button.center_y());
        stage.point(view(&state, window), x, y);
        let mut said = stage.press(view(&state, window));
        said.extend(stage.release(view(&state, window)));
        assert!(matches!(
            said[..],
            [DomainMessage::Auth(AuthMessage::SubmitCredential)]
        ));
        assert!(goes(handle_auth_flow_submit_credential(&mut state)));

        let error = format!("{REFUSED}Network error: Invalid credentials");
        let answer = AuthMessage::AuthResult(Err(error));
        hears(&mut state, &mut stage, answer).await;
        assert_eq!(page(&state), ("", Some("Wrong PIN."), Some(2)));

        let said = stage.letter(view(&state, window), "2");
        let [DomainMessage::Auth(AuthMessage::UpdateCredential(pin))] =
            &said[..]
        else {
            panic!("the cells do not have the keyboard: {said:?}");
        };
        assert_eq!(pin, "2");
    }

    /// Somebody can fill in a form with its button and the letters alone.
    #[tokio::test]
    async fn a_refused_form_leads_to_the_field_that_is_missing() {
        let forms = [
            (false, AuthMessage::PreAuthSubmit, 2),
            (true, AuthMessage::SetupNextStep, 4),
        ];
        for (needs_setup, send, fields) in forms {
            let status = SetupStatus {
                needs_setup,
                ..Default::default()
            };
            let mut state = State::new("http://127.0.0.1:9".into());
            testing::signed_out(&mut state);
            handle_setup_status(&mut state, &status);
            if needs_setup {
                drop(handle_setup_next_step(&mut state));
            }
            let window = iced::window::Id::unique();
            state.windows.set(WindowKind::Main, window);
            let mut stage = Stage::new(1280.0, 800.0);
            for _ in 0..fields {
                hears(&mut state, &mut stage, send.clone()).await;
                let typed = stage.letter(view(&state, window), "a");
                for message in typed {
                    hears(&mut state, &mut stage, message).await;
                }
            }
            let filled = match &state.domains.auth.state.auth_flow {
                AuthenticationFlow::PreAuthLogin {
                    username, password, ..
                } => vec![username.as_str(), password.as_str()],
                AuthenticationFlow::FirstRunSetup {
                    username,
                    display_name,
                    password,
                    confirm_password,
                    ..
                } => vec![
                    username.as_str(),
                    display_name.as_str(),
                    password.as_str(),
                    confirm_password.as_str(),
                ],
                other => panic!("a form expected, got {other:?}"),
            };
            assert_eq!(filled, vec!["a"; fields]);
        }
    }
}
