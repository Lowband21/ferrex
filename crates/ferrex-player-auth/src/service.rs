//! Authentication service trait and implementations
//!
//! This is the runtime-facing contract the app uses to authenticate against
//! the server. The server is the authority for identity, device trust, PIN and
//! token issuance. For UI/testing stubs used by presets and demos, see
//! `infra::testing::stubs::StubAuthService`.

use crate::storage::StoredAuth;
use ferrex_player_foundation::repository::RepositoryResult;

use ferrex_core::player_prelude::{AuthToken, User, UserPermissions};
use ferrex_player_api::auth::{
    AutoLoginScope, DeviceAuthStatus, DeviceSignIn, EnrollmentPurpose,
    PlayerAuthResult,
};

use async_trait::async_trait;
use uuid::Uuid;

/// Authentication service trait for managing user authentication
#[async_trait]
pub trait AuthService: Send + Sync {
    /// Revoke synchronously, then wait for the old login publication lock.
    /// Endpoint selection must preserve credentials/recovery and never log out
    /// the old server remotely. Unsupported adapters refuse replacement.
    fn retire_endpoint(
        &self,
    ) -> RepositoryResult<
        std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    > {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "This authentication adapter cannot change servers".into(),
            ),
        )
    }
    /// Observe local session invalidation without polling the server.
    fn session_changes(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::state_types::AuthState>>
    {
        None
    }

    /// Authenticate a user (UI provides server_url and either password or PIN)
    async fn login(
        &self,
        username: String,
        pin: String,
        server_url: String,
    ) -> RepositoryResult<(User, UserPermissions)>;

    /// Logout the current user
    async fn logout(&self) -> RepositoryResult<()>;

    /// The connection lifecycle's `ValidateSession` for a stored session
    /// (D6): restore it and read its identity.
    async fn restore_session(
        &self,
        stored: StoredAuth,
    ) -> Result<(User, UserPermissions), crate::errors::SessionFailure>;

    /// The connection lifecycle's `ValidateSession` for the current token
    /// (D6). A rejected token is reported, not refreshed.
    async fn check_session(
        &self,
    ) -> Result<(User, UserPermissions), crate::errors::SessionFailure>;

    /// The connection lifecycle's `Refresh` (D6), through the native
    /// single-flight that the HTTP 401 hook shares.
    async fn refresh_session(
        &self,
    ) -> Result<(), crate::errors::SessionFailure>;

    /// The connection lifecycle's `ClearSession` for a login that expired
    /// (D6): forget it on this device only.
    async fn forget_session(&self) -> RepositoryResult<()>;

    /// Clear the originating login after a server operation revoked it.
    /// Stale/foreign sessions return None; this must not send remote logout.
    async fn retire_revoked_session(
        &self,
        _session: ferrex_player_api::admin::AdminSession,
    ) -> RepositoryResult<Option<crate::manager::LocalSessionRetirement>> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "This authentication adapter cannot retire a revoked session"
                    .into(),
            ),
        )
    }

    /// End only the originating local login after an unconfirmed operation.
    /// Preserve the completion fence; never add global revocation or mutation replay.
    async fn end_unconfirmed_session(
        &self,
        _session: ferrex_player_api::admin::AdminSession,
    ) -> RepositoryResult<Option<crate::manager::LocalSessionRetirement>> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "This authentication adapter cannot end an unconfirmed session"
                    .into(),
            ),
        )
    }

    /// Refresh access token if needed
    async fn refresh_access_token(&self) -> RepositoryResult<()>;

    /// Get the current authenticated user, if any
    async fn get_current_user(&self) -> RepositoryResult<Option<User>>;

    /// Get current user permissions, if any
    async fn get_current_permissions(
        &self,
    ) -> RepositoryResult<Option<UserPermissions>>;

    /// Check if this is first run (no users exist)
    async fn is_first_run(&self) -> RepositoryResult<bool>;

    /// Get all users for selection screen
    async fn get_all_users(
        &self,
    ) -> RepositoryResult<Vec<crate::dto::UserListItemDto>>;

    /// Check device authentication status for a user
    async fn check_device_auth(
        &self,
        user_id: Uuid,
    ) -> RepositoryResult<DeviceAuthStatus>;

    /// Bind a device without ever replacing an existing account PIN.
    async fn enroll_device_pin(
        &self,
        _pin: String,
        _purpose: EnrollmentPurpose,
    ) -> RepositoryResult<()> {
        Err(
            ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "This client cannot enroll a device PIN".into(),
            ),
        )
    }

    /// Set PIN for current device
    async fn set_device_pin(&self, pin: String) -> RepositoryResult<()>;

    /// Change PIN for current device
    async fn change_device_pin(
        &self,
        current_pin: String,
        new_pin: String,
    ) -> RepositoryResult<()>;

    /// Remove PIN for current device
    async fn remove_device_pin(
        &self,
        current_pin: String,
    ) -> RepositoryResult<()>;

    /// Clear local auth/device caches so the client can recover from stale trust.
    async fn reset_local_auth_state(&self) -> RepositoryResult<()>;

    /// Enable admin PIN unlock
    async fn enable_admin_pin_unlock(&self) -> RepositoryResult<()>;

    /// Disable admin PIN unlock
    async fn disable_admin_pin_unlock(&self) -> RepositoryResult<()>;

    /// Run one sign-in challenge. An implementation without device keys
    /// cannot sign TV requests.
    async fn sign_in_with_phone(
        &self,
        _name: String,
        _request: crate::manager::television::Login,
    ) -> Result<PlayerAuthResult, crate::manager::television::Failure> {
        Err(crate::manager::television::Failure::Unavailable)
    }

    /// Authenticate with username/password and device info
    async fn authenticate_device(
        &self,
        username: String,
        password: String,
        remember_device: bool,
    ) -> RepositoryResult<PlayerAuthResult>;

    /// Proposed display name for this sign-in. Existing server names win.
    /// A missing result means a local password needs a second factor.
    async fn authenticate_device_named(
        &self,
        sign_in: DeviceSignIn,
        remember: bool,
        _name: String,
    ) -> RepositoryResult<Option<PlayerAuthResult>> {
        let DeviceSignIn::Password {
            username,
            password,
            two_factor_code: None,
        } = sign_in
        else {
            return Err(ferrex_player_foundation::repository::RepositoryError::QueryFailed(
                "This adapter cannot verify a sign-in code".into(),
            ));
        };
        self.authenticate_device(username, password, remember)
            .await
            .map(Some)
    }

    /// Authenticate with PIN
    async fn authenticate_pin(
        &self,
        user_id: Uuid,
        pin: String,
    ) -> RepositoryResult<PlayerAuthResult>;

    /// Load stored authentication from keychain (for auto-login)
    async fn load_from_keychain(&self) -> RepositoryResult<Option<StoredAuth>>;

    /// None for unsupported sign-ins. A new store needs a verified server ID.
    async fn saved_library(
        &self,
        _account: Uuid,
        _create_for: Option<Uuid>,
    ) -> RepositoryResult<Option<std::sync::Arc<crate::manager::SavedLibrary>>>
    {
        Ok(None)
    }

    /// Apply stored authentication (restore session from keychain)
    async fn apply_stored_auth(
        &self,
        stored_auth: StoredAuth,
    ) -> RepositoryResult<()>;

    /// Check if auto-login is enabled for a specific user on this device
    async fn is_auto_login_enabled(
        &self,
        user_id: &Uuid,
    ) -> RepositoryResult<bool>;

    /// Validate the current session against the server returning fresh identity data
    async fn validate_session(
        &self,
    ) -> RepositoryResult<(User, UserPermissions)>;

    /// Check if auto-login is enabled for the current user (both server and device preferences)
    async fn is_current_user_auto_login_enabled(
        &self,
    ) -> RepositoryResult<bool>;

    /// Get the local client-generated identifier for the current device
    async fn current_device_id(&self) -> RepositoryResult<Uuid>;

    /// Get the server-side device session id for the current authenticated device, if any
    async fn current_device_session_id(&self)
    -> RepositoryResult<Option<Uuid>>;

    /// Authenticate and set current auth state (used after successful login)
    async fn authenticate(
        &self,
        user: User,
        token: AuthToken,
        permissions: UserPermissions,
        server_url: String,
    ) -> RepositoryResult<()>;

    /// Save current authentication to keychain for persistence
    async fn save_current_auth(&self) -> RepositoryResult<()>;

    /// Set auto-login preference for the current user with a specific scope.
    async fn set_auto_login_scope(
        &self,
        enabled: bool,
        scope: AutoLoginScope,
    ) -> RepositoryResult<()>;

    /// Backwards compatibility helper - calls into `set_auto_login_scope` with user scope.
    async fn set_auto_login(&self, enabled: bool) -> RepositoryResult<()> {
        self.set_auto_login_scope(enabled, AutoLoginScope::UserDefault)
            .await
    }
}
