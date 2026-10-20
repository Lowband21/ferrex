//! Authentication domain messages and event payloads.
//!
//! Messages in this module describe auth/setup/user-selection actions without
//! depending on a concrete UI framework or root application state.

use ferrex_core::{
    api::types::setup::{ConfirmClaimResponse, StartClaimResponse},
    player_prelude::{User, UserPermissions, UserWatchState},
};
use uuid::Uuid;

use crate::dto::UserListItemDto;
use crate::types::PinEntryTarget;
use ferrex_player_api::auth::{
    DeviceAuthStatus, PlayerAuthResult, SetupStatus as ApiSetupStatus,
};

pub mod commands;
pub mod subscriptions;

pub use commands::{AuthCommand, AuthCommandResult};

/// Setup field for first-run admin setup
#[derive(Clone, Debug)]
pub enum SetupField {
    Username(String),
    Password(String),
    ConfirmPassword(String),
    DisplayName(String),
    SetupToken(String),
    ClaimToken(String),
}

/// Local desktop server form intents. Endpoint replacement stays in the app.
#[derive(Clone)]
pub enum ServerRecoveryMessage {
    Open { endpoint: Uuid },
    Edit { visit: Uuid, value: String },
    Connect { visit: Uuid },
    Cancel { visit: Uuid },
}

#[derive(Clone)]
pub enum AuthMessage {
    // Core auth flow
    CheckAuthStatus,
    AuthStatusConfirmedWithPin,
    CheckSetupStatus,
    SetupStatusChecked(ApiSetupStatus),
    SetupStatusFailed(String),
    ServerRecovery(ServerRecoveryMessage),
    AutoLoginCheckComplete,
    AutoLoginFailed(String),
    AutoLoginSuccessful(User),

    // User management
    LoadUsers,
    UsersLoaded(Result<Vec<UserListItemDto>, String>),
    SelectUser(Uuid),
    ShowCreateUser,
    BackToUserSelection,

    // Pre-auth login
    PreAuthUpdateUsername(String),
    PreAuthTogglePasswordVisibility,
    PreAuthToggleRememberDevice,
    PreAuthSubmit,

    // Login results
    LoginSuccess(User, UserPermissions),
    WatchStatusLoaded(Result<UserWatchState, String>),
    Logout,
    LogoutComplete,
    LogoutFailed(String),
    SessionEnded,
    RetireRevokedSession(
        ferrex_player_api::admin::AdminSession,
        Option<String>,
    ),
    EndUnconfirmedSession(
        ferrex_player_api::admin::AdminSession,
        Option<String>,
    ),
    SessionRetired {
        session: ferrex_player_api::admin::AdminSession,
        notice: Option<String>,
        result: Result<Option<crate::manager::LocalSessionRetirement>, String>,
    },

    // Device auth flow
    DeviceStatusChecked(User, Result<DeviceAuthStatus, String>),
    UpdateCredential(String),
    SubmitCredential,
    TogglePasswordVisibility,
    ToggleRememberDevice,
    RememberDeviceSynced(bool),
    AuthResult(Result<PlayerAuthResult, String>),
    UsePasswordLogin,
    ResetLocalAuthState,
    LocalAuthStateReset(Result<(), String>),
    SetupPin,
    UpdatePin(String),
    UpdateConfirmPin(String),
    SelectPinEntryTarget(PinEntryTarget),
    SubmitPin,
    PinSet(Result<(), String>),
    Retry,
    Back,

    // Admin setup flow
    UpdateSetupField(SetupField),
    ToggleSetupPasswordVisibility,
    SubmitSetup,
    SetupComplete(String, String), // access_token, refresh_token
    SetupDeviceLoginFailed {
        username: String,
        error: String,
    },
    SetupCompletedWithWarning(User, UserPermissions, String),
    SetupError(String),

    // Setup wizard navigation
    SetupNextStep,
    SetupPreviousStep,
    SkipPinSetup,
    SetupAnimationTick(f32), // delta for transition animation

    // Device claim flow (secure setup verification)
    StartSetupClaim,
    ClaimStarted(Result<StartClaimResponse, String>),
    ConfirmSetupClaim,
    ClaimConfirmed(Result<ConfirmClaimResponse, String>),

    // Admin PIN unlock management
    EnableAdminPinUnlock,
    DisableAdminPinUnlock,
    AdminPinUnlockToggled(Result<bool, String>), // enabled, error

    // Command execution
    ExecuteCommand(AuthCommand),
    CommandResult(AuthCommand, AuthCommandResult),
}

impl std::fmt::Debug for AuthMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Core auth flow
            Self::CheckAuthStatus => write!(f, "CheckAuthStatus"),
            Self::AuthStatusConfirmedWithPin => {
                write!(f, "AuthStatusConfirmedWithPin")
            }
            Self::CheckSetupStatus => write!(f, "CheckSetupStatus"),
            Self::SetupStatusFailed(_) => write!(f, "SetupStatusFailed(...)"),
            Self::ServerRecovery(_) => write!(f, "ServerRecovery(...)"),
            Self::SetupStatusChecked(status) => {
                write!(
                    f,
                    "SetupStatusChecked(needs_setup={}, requires_token={})",
                    status.needs_setup, status.requires_setup_token
                )
            }
            Self::AutoLoginFailed(_) => write!(f, "AutoLoginFailed(...)"),
            Self::AutoLoginCheckComplete => write!(f, "AutoLoginCheckComplete"),
            Self::AutoLoginSuccessful(_) => {
                write!(f, "AutoLoginSuccessful(...)")
            }

            // User management
            Self::LoadUsers => write!(f, "LoadUsers"),
            Self::UsersLoaded(result) => {
                write!(f, "UsersLoaded({:?})", result.as_ref().map(|v| v.len()))
            }
            Self::SelectUser(uuid) => write!(f, "SelectUser({})", uuid),
            Self::ShowCreateUser => write!(f, "ShowCreateUser"),
            Self::BackToUserSelection => write!(f, "BackToUserSelection"),

            // Pre-auth login messages
            Self::PreAuthUpdateUsername(_) => {
                write!(f, "PreAuthUpdateUsername(***)")
            }
            Self::PreAuthTogglePasswordVisibility => {
                write!(f, "PreAuthTogglePasswordVisibility")
            }
            Self::PreAuthToggleRememberDevice => {
                write!(f, "PreAuthToggleRememberDevice")
            }
            Self::PreAuthSubmit => write!(f, "PreAuthSubmit"),

            // Login results
            Self::LoginSuccess(_, _) => write!(f, "LoginSuccess(...)"),
            Self::WatchStatusLoaded(_) => write!(f, "WatchStatusLoaded(...)"),
            Self::Logout => write!(f, "Logout"),
            Self::SessionEnded => write!(f, "SessionEnded"),
            Self::LogoutFailed(_) => write!(f, "LogoutFailed(...)"),
            Self::LogoutComplete => write!(f, "LogoutComplete"),
            Self::RetireRevokedSession(..) => {
                write!(f, "RetireRevokedSession(...)")
            }
            Self::EndUnconfirmedSession(..) => {
                write!(f, "EndUnconfirmedSession(...)")
            }
            Self::SessionRetired { .. } => {
                write!(f, "SessionRetired(...)")
            }

            // Device auth flow - hide sensitive data
            Self::DeviceStatusChecked(_, _) => {
                write!(f, "DeviceStatusChecked(...)")
            }
            Self::UpdateCredential(_) => write!(f, "UpdateCredential(***)"),
            Self::SubmitCredential => write!(f, "SubmitCredential"),
            Self::TogglePasswordVisibility => {
                write!(f, "TogglePasswordVisibility")
            }
            Self::ToggleRememberDevice => write!(f, "ToggleRememberDevice"),
            Self::RememberDeviceSynced(value) => {
                write!(f, "RememberDeviceSynced({})", value)
            }
            Self::AuthResult(_) => write!(f, "AuthResult(...)"),
            Self::UsePasswordLogin => write!(f, "UsePasswordLogin"),
            Self::ResetLocalAuthState => write!(f, "ResetLocalAuthState"),
            Self::LocalAuthStateReset(result) => {
                write!(f, "LocalAuthStateReset({:?})", result.is_ok())
            }
            Self::SetupPin => write!(f, "SetupPin"),
            Self::UpdatePin(_) => write!(f, "UpdatePin(***)"),
            Self::UpdateConfirmPin(_) => write!(f, "UpdateConfirmPin(***)"),
            Self::SelectPinEntryTarget(target) => {
                write!(f, "SelectPinEntryTarget({:?})", target)
            }
            Self::SubmitPin => write!(f, "SubmitPin"),
            Self::PinSet(result) => write!(f, "PinSet({:?})", result),
            Self::Retry => write!(f, "Retry"),
            Self::Back => write!(f, "Back"),

            // Admin setup flow - hide sensitive data
            Self::UpdateSetupField(field) => match field {
                SetupField::Username(u) => {
                    write!(f, "UpdateSetupField(Username({}))", u)
                }
                SetupField::DisplayName(d) => {
                    write!(f, "UpdateSetupField(DisplayName({}))", d)
                }
                SetupField::Password(_) => {
                    write!(f, "UpdateSetupField(Password(***)")
                }
                SetupField::ConfirmPassword(_) => {
                    write!(f, "UpdateSetupField(ConfirmPassword(***)")
                }
                SetupField::SetupToken(t) => {
                    write!(f, "UpdateSetupField(SetupToken({}))", t)
                }
                SetupField::ClaimToken(_) => {
                    write!(f, "UpdateSetupField(ClaimToken(***)")
                }
            },
            Self::ToggleSetupPasswordVisibility => {
                write!(f, "ToggleSetupPasswordVisibility")
            }
            Self::SubmitSetup => write!(f, "SubmitSetup"),
            Self::SetupComplete(_, _) => write!(f, "SetupComplete(***, ***)"),
            Self::SetupDeviceLoginFailed { username, error } => write!(
                f,
                "SetupDeviceLoginFailed(username={}, error={})",
                username, error
            ),
            Self::SetupCompletedWithWarning(_, _, warning) => {
                write!(f, "SetupCompletedWithWarning({})", warning)
            }
            Self::SetupError(error) => write!(f, "SetupError({})", error),

            // Setup wizard navigation
            Self::SetupNextStep => write!(f, "SetupNextStep"),
            Self::SetupPreviousStep => write!(f, "SetupPreviousStep"),
            Self::SkipPinSetup => write!(f, "SkipPinSetup"),
            Self::SetupAnimationTick(delta) => {
                write!(f, "SetupAnimationTick({:.2})", delta)
            }

            // Device claim flow
            Self::StartSetupClaim => write!(f, "StartSetupClaim"),
            Self::ClaimStarted(result) => {
                write!(f, "ClaimStarted({:?})", result.is_ok())
            }
            Self::ConfirmSetupClaim => write!(f, "ConfirmSetupClaim"),
            Self::ClaimConfirmed(result) => {
                write!(f, "ClaimConfirmed({:?})", result.is_ok())
            }

            // Admin PIN unlock management
            Self::EnableAdminPinUnlock => write!(f, "EnableAdminPinUnlock"),
            Self::DisableAdminPinUnlock => write!(f, "DisableAdminPinUnlock"),
            Self::AdminPinUnlockToggled(result) => {
                write!(f, "AdminPinUnlockToggled({:?})", result)
            }

            // Command execution
            Self::ExecuteCommand(cmd) => write!(f, "ExecuteCommand({:?})", cmd),
            Self::CommandResult(cmd, result) => {
                write!(f, "CommandResult({:?}, {:?})", cmd, result)
            }
        }
    }
}

impl AuthMessage {
    /// Returns a sanitized display string that hides sensitive credential data
    pub fn sanitized_display(&self) -> String {
        match self {
            // Sensitive credential messages - hide the actual values
            Self::UpdateCredential(_) => "UpdateCredential(***)".to_string(),
            Self::UpdatePin(_) => "UpdatePin(***)".to_string(),
            Self::UpdateConfirmPin(_) => "UpdateConfirmPin(***)".to_string(),
            Self::UpdateSetupField(SetupField::Password(_)) => {
                "UpdateSetupField(Password(***)".to_string()
            }
            Self::UpdateSetupField(SetupField::ConfirmPassword(_)) => {
                "UpdateSetupField(ConfirmPassword(***)".to_string()
            }
            Self::UpdateSetupField(SetupField::ClaimToken(_)) => {
                "UpdateSetupField(ClaimToken(***)".to_string()
            }

            // Non-sensitive messages - show full debug representation
            _ => format!("{:?}", self),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            // Core auth flow
            Self::CheckAuthStatus => "Auth::CheckAuthStatus",
            Self::AuthStatusConfirmedWithPin => {
                "Auth::AuthStatusConfirmedWithPin"
            }
            Self::CheckSetupStatus => "Auth::CheckSetupStatus",
            Self::SetupStatusChecked(_) => "Auth::SetupStatusChecked",
            Self::SetupStatusFailed(_) => "Auth::SetupStatusFailed",
            Self::ServerRecovery(_) => "Auth::ServerRecovery",
            Self::AutoLoginFailed(_) => "Auth::AutoLoginFailed",
            Self::AutoLoginCheckComplete => "Auth::AutoLoginCheckComplete",
            Self::AutoLoginSuccessful(_) => "Auth::AutoLoginSuccessful",

            // User management
            Self::LoadUsers => "Auth::LoadUsers",
            Self::UsersLoaded(_) => "Auth::UsersLoaded",
            Self::SelectUser(_) => "Auth::SelectUser",
            Self::ShowCreateUser => "Auth::ShowCreateUser",
            Self::BackToUserSelection => "Auth::BackToUserSelection",
            Self::PreAuthUpdateUsername(_) => "Auth::PreAuthUpdateUsername",
            Self::PreAuthTogglePasswordVisibility => {
                "Auth::PreAuthTogglePasswordVisibility"
            }
            Self::PreAuthToggleRememberDevice => {
                "Auth::PreAuthToggleRememberDevice"
            }
            Self::PreAuthSubmit => "Auth::PreAuthSubmit",

            // Login results
            Self::LoginSuccess(_, _) => "Auth::LoginSuccess",
            Self::WatchStatusLoaded(_) => "Auth::WatchStatusLoaded",
            Self::Logout => "Auth::Logout",
            Self::SessionEnded => "Auth::SessionEnded",
            Self::LogoutFailed(_) => "Auth::LogoutFailed",
            Self::LogoutComplete => "Auth::LogoutComplete",
            Self::RetireRevokedSession(..) => "Auth::RetireRevokedSession",
            Self::EndUnconfirmedSession(..) => "Auth::EndUnconfirmedSession",
            Self::SessionRetired { .. } => "Auth::SessionRetired",

            // Device auth flow
            Self::DeviceStatusChecked(_, _) => "Auth::DeviceStatusChecked",
            Self::UpdateCredential(_) => "Auth::UpdateCredential",
            Self::SubmitCredential => "Auth::SubmitCredential",
            Self::TogglePasswordVisibility => "Auth::TogglePasswordVisibility",
            Self::ToggleRememberDevice => "Auth::ToggleRememberDevice",
            Self::RememberDeviceSynced(_) => "Auth::RememberDeviceSynced",
            Self::AuthResult(_) => "Auth::AuthResult",
            Self::UsePasswordLogin => "Auth::UsePasswordLogin",
            Self::ResetLocalAuthState => "Auth::ResetLocalAuthState",
            Self::LocalAuthStateReset(_) => "Auth::LocalAuthStateReset",
            Self::SetupPin => "Auth::SetupPin",
            Self::UpdatePin(_) => "Auth::UpdatePin",
            Self::UpdateConfirmPin(_) => "Auth::UpdateConfirmPin",
            Self::SelectPinEntryTarget(_) => "Auth::SelectPinEntryTarget",
            Self::SubmitPin => "Auth::SubmitPin",
            Self::PinSet(_) => "Auth::PinSet",
            Self::Retry => "Auth::Retry",
            Self::Back => "Auth::Back",

            // Admin setup flow
            Self::UpdateSetupField(_) => "Auth::UpdateSetupField",
            Self::ToggleSetupPasswordVisibility => {
                "Auth::ToggleSetupPasswordVisibility"
            }
            Self::SubmitSetup => "Auth::SubmitSetup",
            Self::SetupComplete(_, _) => "Auth::SetupComplete",
            Self::SetupDeviceLoginFailed { .. } => {
                "Auth::SetupDeviceLoginFailed"
            }
            Self::SetupCompletedWithWarning(_, _, _) => {
                "Auth::SetupCompletedWithWarning"
            }
            Self::SetupError(_) => "Auth::SetupError",

            // Setup wizard navigation
            Self::SetupNextStep => "Auth::SetupNextStep",
            Self::SetupPreviousStep => "Auth::SetupPreviousStep",
            Self::SkipPinSetup => "Auth::SkipPinSetup",
            Self::SetupAnimationTick(_) => "Auth::SetupAnimationTick",

            // Device claim flow
            Self::StartSetupClaim => "Auth::StartSetupClaim",
            Self::ClaimStarted(_) => "Auth::ClaimStarted",
            Self::ConfirmSetupClaim => "Auth::ConfirmSetupClaim",
            Self::ClaimConfirmed(_) => "Auth::ClaimConfirmed",

            // Admin PIN unlock
            Self::EnableAdminPinUnlock => "Auth::EnableAdminPinUnlock",
            Self::DisableAdminPinUnlock => "Auth::DisableAdminPinUnlock",
            Self::AdminPinUnlockToggled(_) => "Auth::AdminPinUnlockToggled",

            // Command execution
            Self::ExecuteCommand(_) => "Auth::ExecuteCommand",
            Self::CommandResult(_, _) => "Auth::CommandResult",
        }
    }
}

/// Cross-domain events that auth domain can emit
#[derive(Clone, Debug)]
pub enum AuthEvent {
    UserAuthenticated(Box<User>, UserPermissions),
    UserLoggedOut,
    WatchStatusUpdated(Box<UserWatchState>),
    RequireSetup,
}
