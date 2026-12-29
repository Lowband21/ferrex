//! Thin wrapper around core user administration services for server use.

use ferrex_core::{
    application::rbac_bootstrap::RbacBootstrapService,
    database::repositories::people::Seen,
    domain::server_changes::Author,
    domain::users::{
        auth::domain::services::PasswordChangeRequest,
        user::User,
        user_management::{
            AccountRights, CreateUserCommand, DeleteUserCommand,
            ListUsersOptions, PaginatedUsers, UpdateUserCommand,
            UserAdminError, UserAdministrationService,
        },
    },
};
use std::fmt;
use tracing::info;
use uuid::Uuid;

use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};

/// Parameters for creating a new user via the server façade.
#[derive(Debug, Clone, Default)]
pub struct CreateUserParams {
    pub username: String,
    pub display_name: String,
    pub password: String,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub role_ids: Vec<Uuid>,
    pub is_active: bool,
    pub created_by: Option<Uuid>,
}

/// Parameters for updating an existing user.
#[derive(Debug, Clone, Default)]
pub struct UpdateUserParams {
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub is_active: Option<bool>,
    pub role_ids: Option<Vec<Uuid>>,
    pub updated_by: Uuid,
    pub password_change: Option<PasswordChangeRequest>,
}

/// High-level user management façade used by HTTP handlers.
pub struct UserService<'a> {
    state: &'a AppState,
    admin: UserAdministrationService,
}

impl<'a> fmt::Debug for UserService<'a> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserService")
            .field("state_ptr", &(self.state as *const AppState))
            .finish()
    }
}

impl<'a> UserService<'a> {
    pub fn new(state: &'a AppState) -> Self {
        let admin = UserAdministrationService::new(
            state.unit_of_work().users.clone(),
            state.unit_of_work().rbac.clone(),
            state.unit_of_work().security_settings.clone(),
            state.auth_crypto().clone(),
            state.auth_service(),
            state.postgres().pool().clone(),
        );

        Self { state, admin }
    }

    /// Where the changes come from, for the record of them.
    pub fn by(mut self, author: Author) -> Self {
        self.admin = self.admin.by(author);
        self
    }

    pub(crate) fn admin(&self) -> &UserAdministrationService {
        &self.admin
    }

    pub async fn ensure_admin_role_exists(&self) -> AppResult<()> {
        let bootstrap =
            RbacBootstrapService::new(self.state.unit_of_work().rbac.clone());
        bootstrap.ensure_defaults().await.map_err(AppError::from)
    }

    pub async fn list_users(
        &self,
        options: ListUsersOptions,
    ) -> AppResult<PaginatedUsers> {
        self.admin()
            .list_users(options)
            .await
            .map_err(map_admin_error)
    }

    pub async fn get_user_by_username(
        &self,
        username: &str,
    ) -> AppResult<Option<User>> {
        self.state
            .unit_of_work()
            .users
            .get_user_by_username(username)
            .await
            .map_err(AppError::from)
    }

    pub async fn create_user(
        &self,
        params: CreateUserParams,
    ) -> AppResult<User> {
        self.create_account(params, AccountRights::default()).await
    }

    /// Creates an account with rights of its own from the start.
    pub async fn create_account(
        &self,
        params: CreateUserParams,
        rights: AccountRights,
    ) -> AppResult<User> {
        let command = Self::creation(params)?;
        let record = self
            .admin()
            .create_account(command, rights)
            .await
            .map_err(map_admin_error)?;

        info!(
            target: "user.service",
            user_id = %record.user.id,
            username = %record.user.username,
            action = "create"
        );
        Ok(record.user)
    }

    /// Creates the first account of a new server.
    pub async fn set_up(&self, params: CreateUserParams) -> AppResult<User> {
        let command = Self::creation(params)?;
        let record = self
            .admin()
            .set_up(command)
            .await
            .map_err(map_admin_error)?;
        Ok(record.user)
    }

    fn creation(params: CreateUserParams) -> AppResult<CreateUserCommand> {
        Self::validate_username(&params.username)
            .map_err(AppError::bad_request)?;
        Ok(CreateUserCommand {
            username: params.username,
            display_name: params.display_name,
            password: params.password,
            email: params.email,
            avatar_url: params.avatar_url,
            role_ids: params.role_ids,
            is_active: params.is_active,
            created_by: params.created_by,
        })
    }

    pub async fn update_user(
        &self,
        user_id: Uuid,
        params: UpdateUserParams,
    ) -> AppResult<User> {
        self.update_account(user_id, params, AccountRights::default(), None)
            .await
    }

    /// Changes an account and its rights, or nothing at all, such as when the
    /// account is not what somebody has `seen` any more.
    pub async fn update_account(
        &self,
        user_id: Uuid,
        params: UpdateUserParams,
        rights: AccountRights,
        seen: Option<&Seen>,
    ) -> AppResult<User> {
        let revokes_remote =
            params.password_change.is_some() || params.is_active == Some(false);
        let command = UpdateUserCommand {
            display_name: params.display_name,
            email: params.email,
            avatar_url: params.avatar_url,
            is_active: params.is_active,
            role_ids: params.role_ids,
            updated_by: params.updated_by,
            password_change: params.password_change,
        };

        let record = self
            .admin()
            .update_account(user_id, command, rights, seen)
            .await
            .map_err(map_admin_error)?;

        if revokes_remote {
            self.state.context().remote().revoke_account(user_id).await;
        }
        info!(
            target: "user.service",
            user_id = %record.user.id,
            username = %record.user.username,
            action = "update"
        );
        Ok(record.user)
    }

    pub async fn set_auto_login_enabled(
        &self,
        user_id: Uuid,
        enabled: bool,
    ) -> AppResult<()> {
        self.admin()
            .set_auto_login_enabled(user_id, enabled)
            .await
            .map_err(map_admin_error)
    }

    pub async fn set_subtitle_mode(
        &self,
        user_id: Uuid,
        mode: ferrex_core::api::types::playback_defaults::SubtitleMode,
    ) -> AppResult<()> {
        self.admin()
            .set_subtitle_mode(user_id, mode)
            .await
            .map_err(map_admin_error)
    }

    pub async fn set_look(
        &self,
        user_id: Uuid,
        look: serde_json::Value,
        seconds_ago: u64,
    ) -> AppResult<serde_json::Value> {
        self.admin()
            .set_look(user_id, look, seconds_ago)
            .await
            .map_err(map_admin_error)
    }

    pub async fn delete_user(
        &self,
        user_id: Uuid,
        deleted_by: Uuid,
    ) -> AppResult<()> {
        self.admin()
            .delete_user(DeleteUserCommand {
                user_id,
                deleted_by,
                check_admin: true,
            })
            .await
            .map_err(map_admin_error)?;
        self.state.context().remote().revoke_account(user_id).await;
        Ok(())
    }

    /// Signs somebody out on all of their devices.
    pub async fn sign_out(&self, user_id: Uuid, by: Uuid) -> AppResult<()> {
        self.admin()
            .sign_out(user_id, by)
            .await
            .map_err(map_admin_error)?;
        self.state.context().remote().revoke_account(user_id).await;
        Ok(())
    }

    /// Signs one device of somebody out and forgets it.
    pub async fn remove_device(
        &self,
        user_id: Uuid,
        device_id: Uuid,
        by: Uuid,
    ) -> AppResult<()> {
        self.admin()
            .remove_device(user_id, device_id, by)
            .await
            .map_err(map_admin_error)
    }

    /// Refuses to go on where somebody who is no administrator is about to
    /// change one.
    pub async fn protect_administrators(
        &self,
        user_id: Uuid,
        by: Uuid,
    ) -> AppResult<()> {
        self.admin()
            .protect_administrators(user_id, by)
            .await
            .map_err(map_admin_error)
    }

    pub async fn needs_setup(&self) -> AppResult<bool> {
        self.admin()
            .needs_initial_setup()
            .await
            .map_err(map_admin_error)
    }

    pub fn validate_username(username: &str) -> Result<(), String> {
        UserAdministrationService::validate_username(username).map_err(|err| {
            match err {
                UserAdminError::Validation(message) => message,
                other => other.to_string(),
            }
        })
    }
}

fn map_admin_error(err: UserAdminError) -> AppError {
    match err {
        UserAdminError::UserNotFound => AppError::not_found("User not found"),
        UserAdminError::DeviceNotFound => {
            AppError::not_found("This device is not there any more")
        }
        UserAdminError::UsernameExists => {
            AppError::conflict("Username already exists")
        }
        UserAdminError::EmailExists => {
            AppError::conflict("Email already exists")
        }
        UserAdminError::Validation(message) => AppError::bad_request(message),
        UserAdminError::PermissionDenied(message) => {
            AppError::forbidden(message)
        }
        UserAdminError::Conflict(message) => AppError::conflict(message),
        UserAdminError::Internal(message) => AppError::internal(message),
    }
}
