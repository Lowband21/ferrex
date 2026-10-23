//! Authentication domain surfaces for Ferrex player clients.
//!
//! This crate owns dependency-light authentication state, messages, the
//! `AuthService` contract, the concrete `AuthManager` adapter, encrypted local
//! auth storage, hardware fingerprinting, PIN policy helpers, security helpers,
//! and auth-specific testkit. UI crates provide view rendering and app-level
//! message routing around these primitives.

/// Adapter that exposes `AuthManager` through the `AuthService` trait.
pub mod adapter;
/// Authentication DTOs used inside player clients.
pub mod dto;
/// Authentication error hierarchy.
pub mod errors;
/// Hardware fingerprinting for official device identity.
pub mod hardware_fingerprint;
/// Concrete authentication manager and local-token orchestration.
pub mod manager;
/// Authentication messages and command/subscription DTOs.
pub mod messages;
/// Official-client PIN policy helpers.
pub mod pin_policy;
/// Process-lifetime ownership of the existing desktop profile.
pub mod profile_instance;
/// Credential, password, and sensitive-data helpers.
pub mod security;
/// Authentication service trait used by app/domain code.
pub mod service;
/// Authentication state-machine helper types.
pub mod state_types;
/// Encrypted local authentication storage.
pub mod storage;
/// Authentication test doubles.
pub mod testkit;
/// Authentication flow/domain types.
pub mod types;
/// UI-agnostic authentication update handler namespace.
pub mod update_handlers;

use ferrex_core::player_prelude::UserPermissions;
use ferrex_player_api::services::api::ApiService;
use std::sync::Arc;

/// Adapter that wraps the concrete auth manager.
pub use adapter::AuthManagerAdapter;
/// Authentication DTO re-exports.
pub use dto::*;
/// Authentication error re-exports.
pub use errors::*;
/// API-bound authentication policy/result DTOs.
pub use ferrex_player_api::auth::{
    AutoLoginScope, DeviceAuthStatus, DeviceTrustPolicyResponse,
    PinPolicyResponse, PlayerAuthResult,
};
/// Concrete authentication manager and device identity type.
pub use manager::{AuthManager, DeviceIdentity};
/// Authentication service contract.
pub use service::AuthService;
/// Mock authentication service for tests.
pub use testkit::MockAuthService;
/// Authentication flow state-machine type.
pub use types::AuthenticationFlow;

/// Runtime authentication state shared by player frontends.
pub struct AuthDomainState {
    /// API service used for server-backed authentication calls.
    pub api_service: Arc<dyn ApiService>,
    /// Whether the current session has an authenticated user.
    pub is_authenticated: bool,
    /// Active authentication/setup flow shown by UI frontends.
    pub auth_flow: AuthenticationFlow,
    /// The current endpoint's setup read failed; this is no setup/account verdict.
    pub setup_status_failed: bool,
    /// Authenticated user's permissions, when available.
    pub user_permissions: Option<UserPermissions>,
    /// Whether device-bound automatic login is enabled locally.
    pub auto_login_enabled: bool,
    /// Retry the saved session after a recoverable startup failure.
    pub retry_saved_auth: bool,
    /// Tracks whether the active remember-device checkbox was changed by the user.
    pub remember_device_explicit_override: bool,
    /// Server-provided PIN policy used by login/setup UI.
    pub pin_policy: PinPolicyResponse,
    /// Server-provided device trust policy used by remember-device flows.
    pub device_trust_policy: DeviceTrustPolicyResponse,
    /// Authentication service used for local and server-backed auth operations.
    pub auth_service: Arc<dyn AuthService>,
}

impl AuthDomainState {
    /// Build authentication domain state from API and auth service adapters.
    pub fn new(
        api_service: Arc<dyn ApiService>,
        auth_service: Arc<dyn AuthService>,
    ) -> Self {
        Self {
            api_service,
            is_authenticated: false,
            auth_flow: AuthenticationFlow::default(),
            setup_status_failed: false,
            user_permissions: None,
            auto_login_enabled: false,
            retry_saved_auth: false,
            remember_device_explicit_override: false,
            pin_policy: PinPolicyResponse::default(),
            device_trust_policy: DeviceTrustPolicyResponse::default(),
            auth_service,
        }
    }

    /// Reset in-memory authentication state after destructive local data cleanup.
    pub fn reset_runtime_auth_state(&mut self) {
        self.is_authenticated = false;
        self.user_permissions = None;
        self.auth_flow = AuthenticationFlow::default();
        self.setup_status_failed = false;
        self.auto_login_enabled = false;
        self.retry_saved_auth = false;
        self.remember_device_explicit_override = false;
    }
}

impl std::fmt::Debug for AuthDomainState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthDomainState")
            .field("api_service", &"ApiService(..)")
            .field("is_authenticated", &self.is_authenticated)
            .field("auth_flow", &self.auth_flow)
            .field("setup_status_failed", &self.setup_status_failed)
            .field("user_permissions", &self.user_permissions)
            .field("auto_login_enabled", &self.auto_login_enabled)
            .field(
                "remember_device_explicit_override",
                &self.remember_device_explicit_override,
            )
            .field("pin_policy", &self.pin_policy)
            .field("device_trust_policy", &self.device_trust_policy)
            .field("auth_service", &"AuthService(..)")
            .finish()
    }
}
