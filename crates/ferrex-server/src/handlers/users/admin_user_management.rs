//! Admin-only user management endpoints.
//!
//! Thin wrappers over the shared `UserService` so we avoid business logic
//! duplication while providing a clearly separated admin API surface.

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use ferrex_core::{
    api::types::ApiResponse,
    domain::server_changes::Author,
    domain::users::{
        auth::domain::services::{PasswordChangeActor, PasswordChangeRequest},
        rbac::{UserPermissions, permissions::USERS_MANAGE_ROLES},
        user::User,
    },
};
use uuid::Uuid;

use crate::handlers::users::user_management::{
    map_auth_facade_error, require_permission,
};
use crate::handlers::users::{CreateUserParams, UpdateUserParams, UserService};
use crate::infra::app_state::AppState;
use crate::infra::errors::{AppError, AppResult};
use ferrex_core::api::types::users_admin::{
    AdminUserInfo, CreateUserRequest, UpdateUserRequest,
};

/// Create a user via the admin API.
pub async fn admin_create_user(
    State(state): State<AppState>,
    Extension(admin): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(permissions): Extension<UserPermissions>,
    Json(request): Json<CreateUserRequest>,
) -> AppResult<Json<ApiResponse<AdminUserInfo>>> {
    if !request.role_ids.is_empty() {
        require_permission(&permissions, &[USERS_MANAGE_ROLES])?;
    }
    let service = UserService::new(&state).by(author);
    let created = service
        .create_user(CreateUserParams {
            username: request.username,
            display_name: request.display_name,
            password: request.password,
            email: request.email,
            avatar_url: request.avatar_url,
            role_ids: request.role_ids,
            is_active: request.is_active,
            created_by: Some(admin.id),
        })
        .await?;

    // Resolve roles and sessions
    let permissions = state
        .unit_of_work()
        .rbac
        .get_user_permissions(created.id)
        .await?;
    let role_names: Vec<String> =
        permissions.roles.into_iter().map(|r| r.name).collect();

    let sessions = state
        .auth_facade()
        .list_user_sessions(created.id)
        .await
        .map_err(map_auth_facade_error)?;

    let dto = AdminUserInfo {
        id: created.id,
        username: created.username,
        display_name: created.display_name,
        roles: role_names,
        created_at: created.created_at.timestamp(),
        session_count: sessions.len() as i64,
    };

    Ok(Json(ApiResponse::success(dto)))
}

/// Update a user via the admin API.
pub async fn admin_update_user(
    State(state): State<AppState>,
    Extension(admin): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(permissions): Extension<UserPermissions>,
    Path(user_id): Path<Uuid>,
    Json(request): Json<UpdateUserRequest>,
) -> AppResult<Json<ApiResponse<AdminUserInfo>>> {
    if request.role_ids.is_some() {
        require_permission(&permissions, &[USERS_MANAGE_ROLES])?;
    }
    let service = UserService::new(&state).by(author);
    let user = service
        .update_user(
            user_id,
            UpdateUserParams {
                display_name: request.display_name.clone(),
                email: request.email.clone(),
                avatar_url: request.avatar_url.clone(),
                is_active: request.is_active,
                role_ids: request.role_ids.clone(),
                updated_by: admin.id,
                password_change: request.new_password.clone().map(
                    |new_password| PasswordChangeRequest {
                        user_id,
                        new_password,
                        current_password: None,
                        actor: PasswordChangeActor::AdminInitiated {
                            admin_user_id: admin.id,
                        },
                        context: None,
                    },
                ),
            },
        )
        .await?;

    let permissions = state
        .unit_of_work()
        .rbac
        .get_user_permissions(user.id)
        .await?;
    let role_names: Vec<String> =
        permissions.roles.into_iter().map(|r| r.name).collect();
    let sessions = state
        .auth_facade()
        .list_user_sessions(user.id)
        .await
        .map_err(map_auth_facade_error)?;

    let dto = AdminUserInfo {
        id: user.id,
        username: user.username,
        display_name: user.display_name,
        roles: role_names,
        created_at: user.created_at.timestamp(),
        session_count: sessions.len() as i64,
    };

    Ok(Json(ApiResponse::success(dto)))
}

/// Delete a user via the admin API.
pub async fn admin_delete_user(
    State(state): State<AppState>,
    Extension(admin): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(_perms): Extension<UserPermissions>,
    Path(user_id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if admin.id == user_id {
        return Err(AppError::bad_request("Cannot delete your own account"));
    }

    // Forbid deleting users that currently have the admin role (policy parity with existing handler)
    let user_perms = state
        .unit_of_work()
        .rbac
        .get_user_permissions(user_id)
        .await?;
    if user_perms.has_role("admin") {
        return Err(AppError::forbidden("Cannot delete users with admin role"));
    }

    let service = UserService::new(&state).by(author);
    service.delete_user(user_id, admin.id).await?;

    Ok(StatusCode::NO_CONTENT)
}
